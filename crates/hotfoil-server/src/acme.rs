//! Getting certificates and renewing them, with the ACME protocol.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, NewAccount,
    NewOrder, OrderStatus, RetryPolicy,
};

use tokio::sync::watch;

use crate::clock;
use crate::log::{Level, Log};
use crate::tls::{Certificate, Certificates};

/// Where the certificate authority looks for proof that this is the right
/// server.
pub(crate) const CHALLENGE: &str = "/.well-known/acme-challenge/";

/// How often to check whether something has to be renewed.
const CHECK: Duration = Duration::from_secs(60 * 60);
/// How long to wait after a failure. Doubles each time, because authorities
/// limit how often one can fail.
const FIRST_RETRY: Duration = Duration::from_secs(60);
const LONGEST_RETRY: Duration = Duration::from_secs(12 * 60 * 60);
const PATIENCE: Duration = Duration::from_secs(90);

/// Where certificates come from, and where to keep them.
#[derive(Clone, Debug)]
pub struct Acme {
    /// The address of the authority's directory.
    pub directory: String,
    /// Where to tell someone about problems.
    pub email: Option<String>,
    /// Keeps the account, the certificates and their keys.
    pub storage: PathBuf,
    /// The root certificate of the authority, if this system does not know it.
    pub root: Option<PathBuf>,
}

/// The answers to challenges that are under way.
#[derive(Debug, Default)]
pub(crate) struct Challenges(RwLock<HashMap<String, String>>);

impl Challenges {
    pub(crate) fn answer(&self, token: &str) -> Option<String> {
        let all = self.0.read().unwrap_or_else(PoisonError::into_inner);
        all.get(token).cloned()
    }

    fn set(&self, token: String, answer: String) {
        let mut all = self.0.write().unwrap_or_else(PoisonError::into_inner);
        all.insert(token, answer);
    }

    fn remove(&self, tokens: &[String]) {
        let mut all = self.0.write().unwrap_or_else(PoisonError::into_inner);
        for token in tokens {
            all.remove(token);
        }
    }
}

/// Keeps the certificates for `sites` up to date, which are lists of the names
/// that share one. Returns when there can be no more changes to them.
pub(crate) async fn run(
    acme: Acme,
    mut sites: watch::Receiver<Vec<Vec<String>>>,
    challenges: Arc<Challenges>,
    certificates: Arc<Certificates>,
    log: Log,
) {
    let mut current: HashMap<Vec<String>, Certificate> = HashMap::new();
    let mut retry = FIRST_RETRY;
    loop {
        let mut failed = false;
        let wanted = sites.borrow_and_update().clone();
        // The server forgets the certificates of sites that are gone, so one
        // that comes back has to start over here as well.
        current.retain(|hosts, _| wanted.contains(hosts));
        // Those from before go into use first, even if they are due.
        for hosts in &wanted {
            if !current.contains_key(hosts)
                && let Some(certificate) = load(&acme.storage, hosts)
            {
                certificates.set(hosts, &certificate);
                current.insert(hosts.clone(), certificate);
            }
        }
        for hosts in &wanted {
            if current.get(hosts).is_some_and(|c| !is_due(c)) {
                continue;
            }
            let name = &hosts[0];
            match obtain(&acme, hosts, &challenges).await {
                Ok(certificate) => {
                    certificates.set(hosts, &certificate);
                    let until = clock::format(certificate.until);
                    log.event(
                        Level::Info,
                        &format!("certificate for {name} is valid until {until}"),
                    );
                    current.insert(hosts.clone(), certificate);
                }
                Err(error) => {
                    failed = true;
                    log.event(
                        Level::Error,
                        &format!(
                            "no certificate for {name}: {error}; trying again in {} minutes",
                            retry.as_secs().div_ceil(60)
                        ),
                    );
                }
            }
        }
        let pause = if failed { retry } else { CHECK };
        retry = if failed {
            (retry * 2).min(LONGEST_RETRY)
        } else {
            FIRST_RETRY
        };
        if let Ok(Err(_)) = tokio::time::timeout(pause, sites.changed()).await {
            return;
        }
    }
}

/// Renews after two thirds of the time, which works for certificates of any
/// length and leaves time for problems to be noticed.
fn is_due(certificate: &Certificate) -> bool {
    let total = certificate.until - certificate.from;
    clock::unix_now() >= certificate.from + total / 3 * 2
}

async fn obtain(acme: &Acme, hosts: &[String], challenges: &Challenges) -> io::Result<Certificate> {
    let mut tokens = Vec::new();
    let result = order(acme, hosts, challenges, &mut tokens).await;
    challenges.remove(&tokens);
    let (chain, key) = result.map_err(io::Error::other)?;
    let certificate = Certificate::from_pem(chain.as_bytes(), key.as_bytes())?;
    // It works from here on, so failing to keep it is only worth a retry
    // after the next start.
    save(&acme.storage, hosts, &chain, &key)?;
    Ok(certificate)
}

async fn order(
    acme: &Acme,
    hosts: &[String],
    challenges: &Challenges,
    tokens: &mut Vec<String>,
) -> Result<(String, String), Box<dyn std::error::Error + Send + Sync>> {
    let account = account(acme).await?;
    let names: Vec<_> = hosts.iter().cloned().map(Identifier::Dns).collect();
    let mut order = account.new_order(&NewOrder::new(&names)).await?;
    let mut authorizations = order.authorizations();
    while let Some(authorization) = authorizations.next().await {
        let mut authorization = authorization?;
        match authorization.status {
            AuthorizationStatus::Pending => {}
            AuthorizationStatus::Valid => continue,
            status => return Err(format!("the authority answered {status:?}").into()),
        }
        let mut challenge = authorization
            .challenge(ChallengeType::Http01)
            .ok_or("the authority does not offer the HTTP challenge")?;
        let answer = challenge.key_authorization().as_str().to_owned();
        tokens.push(challenge.token.clone());
        challenges.set(challenge.token.clone(), answer);
        challenge.set_ready().await?;
    }
    let retries = RetryPolicy::new().timeout(PATIENCE);
    let status = order.poll_ready(&retries).await?;
    if status != OrderStatus::Ready {
        let mut reasons = String::new();
        let mut authorizations = order.authorizations();
        while let Some(Ok(authorization)) = authorizations.next().await {
            for challenge in &authorization.challenges {
                if let Some(problem) = &challenge.error {
                    reasons.push_str(&format!("; {problem}"));
                }
            }
        }
        return Err(format!(
            "the authority could not reach this server on port 80 under every name{reasons}"
        )
        .into());
    }
    let key = order.finalize().await?;
    let chain = order.poll_certificate(&retries).await?;
    Ok((chain, key))
}

/// Uses the account from before, or makes one.
async fn account(acme: &Acme) -> Result<Account, Box<dyn std::error::Error + Send + Sync>> {
    let builder = || match &acme.root {
        Some(root) => Account::builder_with_root(root),
        None => Account::builder(),
    };
    // One for each authority, because it means nothing to another one.
    let directory = blake3::hash(acme.directory.as_bytes()).to_hex();
    let path = acme.storage.join(format!("account-{}", &directory[..16]));
    if let Ok(saved) = std::fs::read(&path) {
        let saved: AccountCredentials = serde_json::from_slice(&saved)
            .map_err(|error| format!("{} is damaged: {error}", path.display()))?;
        return Ok(builder()?.from_credentials(saved).await?);
    }
    let contact = acme.email.as_ref().map(|email| format!("mailto:{email}"));
    let contact: Vec<_> = contact.iter().map(String::as_str).collect();
    let new = NewAccount {
        contact: &contact,
        // The configuration cannot be loaded without agreeing to them.
        terms_of_service_agreed: true,
        only_return_existing: false,
    };
    let (account, credentials) = builder()?
        .create(&new, acme.directory.clone(), None)
        .await?;
    write_private(&path, serde_json::to_string(&credentials)?.as_bytes())?;
    Ok(account)
}

/// Where the certificate for these names is. Other names need another one.
fn stored(storage: &Path, hosts: &[String]) -> PathBuf {
    let names = blake3::hash(hosts.join(" ").as_bytes()).to_hex();
    // The first name is only there for people. It was checked before.
    storage.join(format!("{}-{}.pem", hosts[0], &names[..16]))
}

fn load(storage: &Path, hosts: &[String]) -> Option<Certificate> {
    let pem = std::fs::read(stored(storage, hosts)).ok()?;
    let certificate = Certificate::from_pem(&pem, &pem).ok()?;
    (certificate.until > clock::unix_now()).then_some(certificate)
}

fn save(storage: &Path, hosts: &[String], chain: &str, key: &str) -> io::Result<()> {
    // In one file, so that they always belong together.
    write_private(
        &stored(storage, hosts),
        format!("{key}\n{chain}").as_bytes(),
    )
}

/// Writes a file that only this user can read, and all of it or nothing.
fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write;

    let fail = |error: io::Error| {
        io::Error::new(
            error.kind(),
            format!("cannot write {}: {error}", path.display()),
        )
    };
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory).map_err(fail)?;
    }
    let temporary = path.with_extension("tmp");
    // One that was left behind could be readable by others.
    let _ = std::fs::remove_file(&temporary);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(fail)?;
    file.write_all(contents).map_err(fail)?;
    file.sync_all().map_err(fail)?;
    std::fs::rename(&temporary, path).map_err(fail)
}
