//! Receiving deploys, and showing what they changed.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use hotfoil_deploy::{
    Hash, MAX_BLOB_BYTES, MAX_CLOCK_SKEW, MAX_MANIFEST_BYTES, Manifest, ManifestError, PublicKey,
    ReleaseId, Retention, SecretKey, Store, StoreError, message,
};
use http_body_util::{BodyExt, Either, Full};
use hyper::body::{Body as HttpBody, Bytes};
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use serde_json::{Value, json};

use crate::clock;
use crate::log::{Level, Log};
use crate::release::{LoadError, Release};
use crate::respond::Body;

/// What the addresses for deploys start with.
pub(crate) const DEPLOY: &str = "/_hotfoil/deploy/";
/// Visiting this with a token shows a preview from then on.
pub(crate) const PREVIEW: &str = "/_hotfoil/preview/";
/// In front of the signature in `Authorization`.
const SCHEME: &str = "HotFoil ";

/// A site whose releases come from a store.
#[derive(Clone, Debug)]
pub struct Deployable {
    /// The directory of the store.
    pub store: PathBuf,
    /// Who can deploy, with a name for the log.
    pub keys: Vec<(String, PublicKey)>,
    /// What to keep.
    pub keep: Retention,
}

/// What visitors can see at the moment.
#[derive(Debug, Default)]
pub(crate) struct Live {
    pub(crate) release: Arc<Release>,
    pub(crate) previews: HashMap<String, Arc<Release>>,
}

/// A store in use. There is one for each directory, however often the
/// configuration is loaded again, so that a deploy is never forgotten.
#[derive(Debug)]
pub(crate) struct Stage {
    store: Store,
    live: RwLock<Arc<Live>>,
    /// Held while loading, so that the last to finish has the newest state.
    loading: Mutex<()>,
}

impl Stage {
    pub(crate) fn open(path: PathBuf) -> Result<Self, LoadError> {
        let stage = Self {
            store: Store::open(path)?,
            live: RwLock::default(),
            loading: Mutex::new(()),
        };
        stage.load()?;
        Ok(stage)
    }

    pub(crate) fn live(&self) -> Arc<Live> {
        let live = self.live.read().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&live)
    }

    /// Shows what the store has now.
    pub(crate) fn load(&self) -> Result<(), LoadError> {
        let _loading = self.loading.lock().unwrap_or_else(PoisonError::into_inner);
        let old = self.live();
        let release = match self.store.current()? {
            Some(id) => Release::from_store(&self.store, &id, &old.release)?,
            None => Release::default(),
        };
        let mut previews = HashMap::new();
        for preview in self.store.previews()? {
            // One that is broken is no reason to hold up the site.
            if let Ok(shown) = Release::from_store(&self.store, &preview.release, &release) {
                previews.insert(preview.token, Arc::new(shown));
            }
        }
        let live = Arc::new(Live {
            release: Arc::new(release),
            previews,
        });
        *self.live.write().unwrap_or_else(PoisonError::into_inner) = live;
        Ok(())
    }
}

/// The numbers that were used in signatures lately, and when to forget them.
#[derive(Debug, Default)]
pub(crate) struct Nonces(Mutex<HashMap<String, i64>>);

impl Nonces {
    /// Returns whether this one is new.
    fn insert(&self, nonce: &str, now: i64) -> bool {
        let mut seen = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        seen.retain(|_, until| *until > now);
        let until = now + 2 * MAX_CLOCK_SKEW.as_secs() as i64;
        seen.insert(nonce.to_owned(), until).is_none()
    }
}

/// A problem, as a status and a sentence for whoever deploys.
struct Refusal(StatusCode, String);

impl From<StoreError> for Refusal {
    fn from(error: StoreError) -> Self {
        let status = match &error {
            StoreError::Missing(_) => StatusCode::CONFLICT,
            StoreError::WrongHash => StatusCode::BAD_REQUEST,
            StoreError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            StoreError::NoRelease => StatusCode::NOT_FOUND,
            StoreError::Io(..) | StoreError::Damaged(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self(status, error.to_string())
    }
}

impl From<LoadError> for Refusal {
    fn from(error: LoadError) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
    }
}

impl From<ManifestError> for Refusal {
    fn from(error: ManifestError) -> Self {
        Self(StatusCode::BAD_REQUEST, error.to_string())
    }
}

/// Answers a request below [`DEPLOY`]. `host` is the name of the site.
pub(crate) async fn receive<B>(
    request: &mut Request<B>,
    host: &str,
    stage: &Arc<Stage>,
    config: &Deployable,
    nonces: &Nonces,
    log: &Log,
) -> Response<Body>
where
    B: HttpBody<Data = Bytes> + Unpin,
{
    let result = run(request, host, stage, config, nonces, log).await;
    let (status, value) = match result {
        Ok(value) => (StatusCode::OK, value),
        Err(Refusal(status, error)) => {
            let path = request.uri().path();
            log.event(Level::Error, &format!("refused {path} for {host}: {error}"));
            (status, json!({ "error": error }))
        }
    };
    let body = value.to_string();
    let len = body.len();
    let mut response = Response::new(Either::Left(Full::from(body)));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn run<B>(
    request: &mut Request<B>,
    host: &str,
    stage: &Arc<Stage>,
    config: &Deployable,
    nonces: &Nonces,
    log: &Log,
) -> Result<Value, Refusal>
where
    B: HttpBody<Data = Bytes> + Unpin,
{
    // Before anything of the body is read.
    let (name, body_hash) = authorize(request, host, config, nonces)?;
    let path = request.uri().path().to_owned();
    let action = path.strip_prefix(DEPLOY).unwrap_or_default();
    let method = request.method().clone();
    let keep = config.keep;
    match (&method, action) {
        (&Method::PUT, action) if action.starts_with("blob/") => {
            // The hash of the body is the hash in the address.
            let hash = action["blob/".len()..].parse::<Hash>().ok();
            let hash = hash.filter(|hash| *hash == body_hash).ok_or_else(|| {
                Refusal(StatusCode::BAD_REQUEST, "the hashes do not match".into())
            })?;
            store_blob(request, stage, hash).await?;
            Ok(json!({}))
        }
        (&Method::POST, "check") => {
            let manifest = read_manifest(request, body_hash).await?;
            let missing = blocking(stage, move |stage| Ok(stage.store.missing(&manifest)?)).await?;
            Ok(json!({ "missing": missing }))
        }
        (&Method::POST, "commit") => {
            let manifest = read_manifest(request, body_hash).await?;
            let by = name.clone();
            let id = blocking(stage, move |stage| {
                let id = stage.store.commit(&manifest, &by, keep)?;
                stage.load()?;
                Ok(id)
            })
            .await?;
            log.event(
                Level::Info,
                &format!("{name} deployed release {id} of {host}"),
            );
            Ok(json!({ "release": id }))
        }
        (&Method::POST, "preview") => {
            let manifest = read_manifest(request, body_hash).await?;
            let token = SecretKey::nonce()
                .map_err(|e| Refusal(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            let by = name.clone();
            let preview = blocking(stage, move |stage| {
                let preview = stage.store.preview(&manifest, &by, &token, keep)?;
                stage.load()?;
                Ok(preview)
            })
            .await?;
            let id = preview.release;
            log.event(
                Level::Info,
                &format!("{name} made a preview of release {id} of {host}"),
            );
            Ok(json!({ "release": id, "path": format!("{PREVIEW}{}", preview.token) }))
        }
        (&Method::POST, "rollback") => {
            let body = read_body(request, body_hash, 1024).await?;
            let to = match std::str::from_utf8(&body) {
                Ok("") => None,
                Ok(text) => Some(text.parse::<ReleaseId>()),
                Err(_) => Some(Err("invalid release")),
            };
            let to = to
                .transpose()
                .map_err(|error| Refusal(StatusCode::BAD_REQUEST, error.into()))?;
            let id = blocking(stage, move |stage| {
                let id = stage.store.roll_back(to.as_ref())?;
                stage.load()?;
                Ok(id)
            })
            .await?;
            log.event(
                Level::Info,
                &format!("{name} rolled {host} back to release {id}"),
            );
            Ok(json!({ "release": id }))
        }
        (&Method::GET, "releases") => {
            let releases = blocking(stage, |stage| Ok(stage.store.releases()?)).await?;
            Ok(json!({ "releases": releases }))
        }
        _ => Err(Refusal(
            StatusCode::NOT_FOUND,
            "there is no such action".into(),
        )),
    }
}

/// Checks the signature. Returns who signed, and the hash that the body has
/// to have.
fn authorize<B>(
    request: &Request<B>,
    host: &str,
    config: &Deployable,
    nonces: &Nonces,
) -> Result<(String, Hash), Refusal> {
    let refuse = |why: &str| Refusal(StatusCode::UNAUTHORIZED, why.to_owned());
    let parts: Vec<_> = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok()?.strip_prefix(SCHEME))
        .map(|text| text.split(';').collect())
        .unwrap_or_default();
    let [key, time, nonce, body, signature] = parts[..] else {
        return Err(refuse("the request is not signed"));
    };
    let known = key
        .parse::<PublicKey>()
        .ok()
        .and_then(|key| config.keys.iter().find(|(_, known)| *known == key));
    let Some((name, key)) = known else {
        return Err(refuse("this key cannot deploy here"));
    };
    let (Ok(time), Ok(body)) = (time.parse::<u64>(), body.parse::<Hash>()) else {
        return Err(refuse("the request is not signed correctly"));
    };
    let signed = message(
        request.method().as_str(),
        host,
        request.uri().path(),
        time,
        nonce,
        body,
    );
    if !key.verify(&signed, signature) {
        return Err(refuse("the request is not signed correctly"));
    }
    let now = clock::unix_now();
    if now.unsigned_abs().abs_diff(time) > MAX_CLOCK_SKEW.as_secs() {
        return Err(refuse(
            "the clocks of this computer and the server are too far apart",
        ));
    }
    // Only now, or anyone could fill the memory with them.
    if !nonces.insert(nonce, now) {
        return Err(refuse("this request was sent before"));
    }
    Ok((name.clone(), body))
}

/// The header that [`authorize`] checks.
///
/// # Errors
///
/// Fails if the system has no random numbers.
pub fn authorization(
    key: &SecretKey,
    method: &Method,
    host: &str,
    path: &str,
    body: Hash,
) -> Result<String, hotfoil_deploy::KeyError> {
    let time = clock::unix_now().unsigned_abs();
    let nonce = SecretKey::nonce()?;
    let signature = key.sign(&message(method.as_str(), host, path, time, &nonce, body));
    let public = key.public();
    Ok(format!(
        "{SCHEME}{public};{time};{nonce};{body};{signature}"
    ))
}

/// Runs work on files on a thread that is meant for it.
async fn blocking<T: Send + 'static>(
    stage: &Arc<Stage>,
    work: impl FnOnce(&Stage) -> Result<T, Refusal> + Send + 'static,
) -> Result<T, Refusal> {
    let stage = Arc::clone(stage);
    tokio::task::spawn_blocking(move || work(&stage))
        .await
        .unwrap_or_else(|_| Err(crashed()))
}

fn crashed() -> Refusal {
    Refusal(
        StatusCode::INTERNAL_SERVER_ERROR,
        "the server failed".into(),
    )
}

async fn read_manifest<B>(request: &mut Request<B>, hash: Hash) -> Result<Manifest, Refusal>
where
    B: HttpBody<Data = Bytes> + Unpin,
{
    let json = read_body(request, hash, MAX_MANIFEST_BYTES).await?;
    Ok(Manifest::from_json(&json)?)
}

async fn read_body<B>(request: &mut Request<B>, hash: Hash, limit: usize) -> Result<Bytes, Refusal>
where
    B: HttpBody<Data = Bytes> + Unpin,
{
    match read_limited(request.body_mut(), limit).await {
        Some(body) if Hash::of(&body) == hash => Ok(body),
        Some(_) => Err(StoreError::WrongHash.into()),
        None => Err(Refusal(
            StatusCode::BAD_REQUEST,
            "the request is too large or was cut off".into(),
        )),
    }
}

/// Reads all of a body, or returns `None` if it is too large or cut off.
pub(crate) async fn read_limited<B>(body: &mut B, limit: usize) -> Option<Bytes>
where
    B: HttpBody<Data = Bytes> + Unpin,
{
    let mut whole = Vec::new();
    while let Some(frame) = body.frame().await {
        if let Ok(part) = frame.ok()?.into_data() {
            if whole.len() + part.len() > limit {
                return None;
            }
            whole.extend_from_slice(&part);
        }
    }
    Some(whole.into())
}

async fn store_blob<B>(
    request: &mut Request<B>,
    stage: &Arc<Stage>,
    hash: Hash,
) -> Result<(), Refusal>
where
    B: HttpBody<Data = Bytes> + Unpin,
{
    let len = request.body().size_hint().exact();
    if len.is_some_and(|len| len > MAX_BLOB_BYTES) {
        return Err(StoreError::TooLarge.into());
    }
    // Writing can wait for the disk, so another thread does it. If the body
    // is cut off, its hash is wrong, which is noticed there.
    let (sender, mut parts) = tokio::sync::mpsc::channel::<Bytes>(4);
    let stage = Arc::clone(stage);
    let writer = tokio::task::spawn_blocking(move || {
        let mut upload = stage.store.upload(hash)?;
        while let Some(part) = parts.blocking_recv() {
            upload.write(&part)?;
        }
        upload.finish()
    });
    while let Some(Ok(frame)) = request.body_mut().frame().await {
        if let Ok(part) = frame.into_data()
            && sender.send(part).await.is_err()
        {
            // The writer gave up, and says why below.
            break;
        }
    }
    drop(sender);
    match writer.await {
        Ok(result) => Ok(result?),
        Err(_) => Err(crashed()),
    }
}

/// The name of the cookie. Browsers accept the first one only over HTTPS and
/// from this very host.
fn cookie_name(is_secure: bool) -> &'static str {
    if is_secure {
        "__Host-hotfoil-preview"
    } else {
        "hotfoil-preview"
    }
}

/// The preview that this browser asked to see, if it still exists.
pub(crate) fn previewed(live: &Live, headers: &HeaderMap, is_secure: bool) -> Option<Arc<Release>> {
    if live.previews.is_empty() {
        return None;
    }
    let name = cookie_name(is_secure);
    let token = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|cookie| cookie.trim().strip_prefix(name)?.strip_prefix('='))?;
    live.previews.get(token).map(Arc::clone)
}

/// Answers a request below [`PREVIEW`]: turns a preview on, or off again.
pub(crate) fn switch(live: &Live, token: &str, is_secure: bool) -> Response<Body> {
    let mut response = Response::new(Either::Left(Full::default()));
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(0));
    // The address holds the token, so it must not be passed on.
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    let (value, age) = match token {
        "off" => ("", 0),
        token if live.previews.contains_key(token) => (token, 14 * 24 * 60 * 60),
        _ => {
            *response.status_mut() = StatusCode::NOT_FOUND;
            return response;
        }
    };
    let name = cookie_name(is_secure);
    let secure = if is_secure { "; Secure" } else { "" };
    let cookie = format!("{name}={value}; Path=/; Max-Age={age}; HttpOnly; SameSite=Lax{secure}");
    if let Ok(cookie) = HeaderValue::from_str(&cookie) {
        headers.insert(header::SET_COOKIE, cookie);
    }
    headers.insert(header::LOCATION, HeaderValue::from_static("/"));
    *response.status_mut() = StatusCode::SEE_OTHER;
    response
}

/// Keeps a preview out of caches and search engines.
pub(crate) fn mark_as_preview(response: &mut Response<Body>) {
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    headers.insert("x-robots-tag", HeaderValue::from_static("noindex"));
}
