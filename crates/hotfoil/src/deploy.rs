//! `hotfoil deploy`, `rollback`, `releases` and `key`.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, fs, io};

use hotfoil_deploy::{Hash, Manifest, ReleaseInfo, SecretKey};
use hotfoil_server::authorization;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::{Method, Request, StatusCode, Uri, header};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::task::JoinSet;

use crate::build;
use crate::project::count;
use crate::say;

/// The options of a site, next to its pages.
const OPTIONS: &str = "hotfoil.toml";
/// For machines that have no home directory to keep a key in, such as CI.
const KEY_VARIABLE: &str = "HOTFOIL_KEY";
/// Files that are uploaded at the same time.
const UPLOADS: usize = 8;
/// How often to try a request that could not be sent.
const ATTEMPTS: u32 = 4;
const TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_ANSWER: usize = 16 * 1024 * 1024;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    #[serde(default)]
    deploy: DeployOptions,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeployOptions {
    to: Option<String>,
}

/// Where to deploy, from the command line.
pub(crate) struct Target {
    pub(crate) dir: PathBuf,
    pub(crate) to: Option<String>,
    pub(crate) ca: Option<PathBuf>,
}

/// Builds the site and makes it live, or a preview of it.
pub(crate) fn deploy(target: &Target, preview: bool) -> Result<(), String> {
    let started = Instant::now();
    let server = Server::new(target)?;
    let built = build::for_deploy(&target.dir)?;
    let (manifest, paths) =
        Manifest::of_directory(built.path()).map_err(|error| format!("error: {error}"))?;
    let json = manifest.to_json().map_err(|e| format!("error: {e}"))?;

    in_runtime(async {
        let Missing { missing } = server
            .ask(Method::POST, "check", json.clone().into())
            .await?;
        let uploaded = missing.len();
        server.upload(missing, &paths).await?;
        let action = if preview { "preview" } else { "commit" };
        let done: Done = server.ask(Method::POST, action, json.into()).await?;
        let what = format!(
            "{} of {} uploaded in {:.1} s",
            uploaded,
            count(paths.len(), "file"),
            started.elapsed().as_secs_f64()
        );
        match done.path {
            Some(path) => {
                say(&format!("Preview {}: {what}", done.release));
                say(&format!("{}{path}", server.origin));
            }
            None => say(&format!(
                "Release {} is live at {}/: {what}",
                done.release, server.origin
            )),
        }
        Ok(())
    })
}

/// Makes an earlier release live.
pub(crate) fn roll_back(target: &Target, release: Option<String>) -> Result<(), String> {
    let server = Server::new(target)?;
    in_runtime(async {
        let body = release.unwrap_or_default().into();
        let done: Done = server.ask(Method::POST, "rollback", body).await?;
        say(&format!(
            "Release {} is live at {}/",
            done.release, server.origin
        ));
        Ok(())
    })
}

/// Lists the releases that the server still has.
pub(crate) fn releases(target: &Target) -> Result<(), String> {
    let server = Server::new(target)?;
    in_runtime(async {
        let Releases { releases } = server.ask(Method::GET, "releases", Bytes::new()).await?;
        for release in releases {
            say(&format!(
                "{} {}  {}  {}",
                if release.is_current { "*" } else { " " },
                release.id,
                hotfoil_server::format_time(release.created),
                release.by
            ));
        }
        Ok(())
    })
}

/// Shows the public key of this user, and makes one first if there is none.
pub(crate) fn key() -> Result<(), String> {
    let key = match read_key()? {
        Some(key) => key,
        None => {
            let key = SecretKey::generate().map_err(|error| format!("error: {error}"))?;
            let path = key_path()?;
            write_private(&path, &format!("{}\n", key.reveal()))
                .map_err(|error| format!("error: cannot write {}: {error}", path.display()))?;
            key
        }
    };
    say(&key.public().to_string());
    Ok(())
}

fn key_path() -> Result<PathBuf, String> {
    let set = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
    let directory = set("XDG_CONFIG_HOME")
        .or_else(|| set("APPDATA"))
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(set("HOME")?).join(".config")))
        .ok_or("error: there is no home directory to keep the key in")?;
    Ok(directory.join("hotfoil").join("key"))
}

fn read_key() -> Result<Option<SecretKey>, String> {
    if let Ok(key) = env::var(KEY_VARIABLE) {
        let key = key.parse();
        return key
            .map(Some)
            .map_err(|error| format!("error: {KEY_VARIABLE}: {error}"));
    }
    let path = key_path()?;
    match fs::read_to_string(&path) {
        Ok(key) => key
            .parse()
            .map(Some)
            .map_err(|error| format!("error: {}: {error}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("error: cannot read {}: {error}", path.display())),
    }
}

/// Writes a new file that only this user can read.
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    let mut options = fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(text.as_bytes())
}

fn in_runtime(work: impl Future<Output = Result<(), String>>) -> Result<(), String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("error: cannot start: {error}"))?
        .block_on(work)
}

#[derive(Deserialize)]
struct Missing {
    missing: Vec<Hash>,
}

#[derive(Deserialize)]
struct Done {
    release: String,
    path: Option<String>,
}

#[derive(Deserialize)]
struct Releases {
    releases: Vec<ReleaseInfo>,
}

#[derive(Deserialize)]
struct Problem {
    error: String,
}

#[derive(Deserialize)]
struct Nothing {}

/// The server to talk to.
#[derive(Clone)]
struct Server {
    /// `https://example.com`, without a slash at the end.
    origin: String,
    /// Without the port, because that is what the server knows itself by.
    host: String,
    key: std::sync::Arc<SecretKey>,
    client: Client<HttpsConnector<HttpConnector>, Full<Bytes>>,
}

impl Server {
    fn new(target: &Target) -> Result<Self, String> {
        let to = match &target.to {
            Some(to) => to.clone(),
            None => configured(&target.dir)?,
        };
        let origin = to.trim_end_matches('/').to_owned();
        let uri: Uri = origin
            .parse()
            .map_err(|_| format!("error: `{to}` is not a URL"))?;
        let host = uri.host().unwrap_or_default().to_owned();
        let is_local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]");
        let is_plain = uri.scheme_str() == Some("http");
        let only_origin = uri.path() == "/" && uri.query().is_none();
        if !(uri.scheme_str() == Some("https") || (is_plain && is_local)) || !only_origin {
            return Err(format!(
                "error: `{to}` is not where a site can be; write it like `https://example.com`"
            ));
        }
        let key = read_key()?.ok_or(
            "error: there is no key yet; make one with `hotfoil key` and add it to the server",
        )?;
        Ok(Self {
            client: client(target.ca.as_deref())?,
            origin,
            host,
            key: key.into(),
        })
    }

    /// Sends a request and reads the answer. Tries again if the connection
    /// fails, which is safe because every action can be repeated.
    async fn ask<T: DeserializeOwned>(
        &self,
        method: Method,
        action: &str,
        body: Bytes,
    ) -> Result<T, String> {
        let mut attempt = 1;
        loop {
            match self.ask_once(&method, action, body.clone()).await {
                Ok(answer) => return answer,
                Err(error) if attempt == ATTEMPTS => {
                    return Err(format!("error: cannot reach {}: {error}", self.origin));
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(250) * 4_u32.pow(attempt)).await,
            }
            attempt += 1;
        }
    }

    /// The outer error is one that may go away by itself, the inner one an
    /// answer.
    async fn ask_once<T: DeserializeOwned>(
        &self,
        method: &Method,
        action: &str,
        body: Bytes,
    ) -> Result<Result<T, String>, String> {
        let path = format!("/_hotfoil/deploy/{action}");
        let signed = authorization(&self.key, method, &self.host, &path, Hash::of(&body));
        let signed = signed.map_err(|error| error.to_string())?;
        let request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.origin))
            .header(header::AUTHORIZATION, signed)
            .body(Full::from(body))
            .map_err(|error| error.to_string())?;
        let exchange = async {
            let response = match self.client.request(request).await {
                Ok(response) => response,
                // Its certificate will be the same the next time.
                Err(error) if is_about_tls(&error) => {
                    let error = chain(&error);
                    return Ok(Err(format!("error: cannot trust {}: {error}", self.origin)));
                }
                Err(error) => return Err(chain(&error)),
            };
            let (head, body) = response.into_parts();
            let body = Limited::new(body, MAX_ANSWER).collect().await;
            let body = body.map_err(|error| error.to_string())?.to_bytes();
            Ok::<_, String>(Ok((head, body)))
        };
        let exchanged = tokio::time::timeout(TIMEOUT, exchange).await;
        let (head, body) = match exchanged.map_err(|_| "it took too long".to_owned())?? {
            Ok(answer) => answer,
            Err(error) => return Ok(Err(error)),
        };
        if head.status == StatusCode::OK {
            let answer = serde_json::from_slice(&body);
            return Ok(answer.map_err(|_| self.is_no_server()));
        }
        if let Some(location) = head.headers.get(header::LOCATION) {
            let location = location.to_str().unwrap_or_default();
            let to = location.split("/_hotfoil/").next().unwrap_or_default();
            return Ok(Err(format!(
                "error: {} redirects to {to}; deploy there",
                self.origin
            )));
        }
        Ok(Err(match serde_json::from_slice::<Problem>(&body) {
            Ok(problem) => format!("error: {} says: {}", self.host, problem.error),
            Err(_) => self.is_no_server(),
        }))
    }

    fn is_no_server(&self) -> String {
        format!(
            "error: {} is not a site that hotfoil can deploy to; it needs a `store` in the configuration of the server",
            self.origin
        )
    }

    async fn upload(
        &self,
        missing: Vec<Hash>,
        paths: &BTreeMap<Hash, PathBuf>,
    ) -> Result<(), String> {
        let mut running = JoinSet::new();
        for hash in missing {
            if running.len() == UPLOADS
                && let Some(result) = running.join_next().await
            {
                result.map_err(|error| format!("error: {error}"))??;
            }
            let path = paths
                .get(&hash)
                .ok_or("error: the server asked for a file that is not in the site")?;
            let body = fs::read(path)
                .map_err(|error| format!("error: cannot read {}: {error}", path.display()))?;
            let server = self.clone();
            running.spawn(async move {
                let action = format!("blob/{hash}");
                let answer = server.ask(Method::PUT, &action, body.into()).await;
                answer.map(|Nothing {}| ())
            });
        }
        while let Some(result) = running.join_next().await {
            result.map_err(|error| format!("error: {error}"))??;
        }
        Ok(())
    }
}

/// The address in `hotfoil.toml`.
fn configured(dir: &Path) -> Result<String, String> {
    let path = dir.join(OPTIONS);
    let help = "say where to deploy with `--to https://example.com`, or in `hotfoil.toml`:\n\n[deploy]\nto = \"https://example.com\"";
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(format!("error: {help}"));
        }
        Err(error) => return Err(format!("error: cannot read {}: {error}", path.display())),
    };
    let options: Options =
        toml::from_str(&text).map_err(|error| format!("error: in {}: {error}", path.display()))?;
    options.deploy.to.ok_or(format!("error: {help}"))
}

fn client(ca: Option<&Path>) -> Result<Client<HttpsConnector<HttpConnector>, Full<Bytes>>, String> {
    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let builder = hyper_rustls::HttpsConnectorBuilder::new();
    let builder = match ca {
        None => builder
            .with_provider_and_platform_verifier(provider)
            .map_err(|error| {
                format!("error: cannot use the certificates of this system: {error}")
            })?,
        Some(path) => {
            let mut roots = rustls::RootCertStore::empty();
            let certificate = CertificateDer::from_pem_file(path)
                .map_err(|error| error.to_string())
                .and_then(|cert| roots.add(cert).map_err(|error| error.to_string()));
            certificate.map_err(|error| format!("error: {}: {error}", path.display()))?;
            let config = rustls::ClientConfig::builder_with_provider(provider.into())
                .with_safe_default_protocol_versions()
                .map_err(|error| format!("error: {error}"))?
                .with_root_certificates(roots)
                .with_no_client_auth();
            builder.with_tls_config(config)
        }
    };
    let connector = builder
        .https_or_http()
        .enable_http1()
        .enable_http2()
        .build();
    Ok(Client::builder(TokioExecutor::new()).build(connector))
}

fn is_about_tls(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        let inner = error
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref);
        if error.is::<rustls::Error>() || inner.is_some_and(|inner| inner.is::<rustls::Error>()) {
            return true;
        }
        next = error.source();
    }
    false
}

/// An error with its causes, because the first only says that it failed.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(error) = source {
        text = format!("{text}: {error}");
        source = error.source();
    }
    text
}
