//! Forms: what visitors send goes into SQLite.

use std::collections::HashMap;
use std::io::Write;
use std::net::{IpAddr, Ipv6Addr};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{fmt, io};

use hotfoil_server::{Dynamic, DynamicRequest, DynamicResponse, StatusCode, format_time};
use hyper::Method;
use hyper::header::{self, HeaderValue};
use rusqlite::Connection;
use serde_json::{Map, Value};

const MAX_FIELDS: usize = 100;
/// One visitor can send so many in the time below. That is more than anyone
/// needs, and little enough that nobody can fill the disk quickly.
const MAX_PER_CLIENT: u32 = 20;
const WINDOW: Duration = Duration::from_secs(60 * 60);
/// How many visitors are remembered. With more than that, all have to wait.
const MAX_CLIENTS: usize = 100_000;

/// A form and what happens to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormConfig {
    /// The `action` of the form. Also names it in the database.
    pub path: String,
    /// Where to send visitors after that, for example `/thanks`.
    pub then: String,
    /// Fields that cannot be empty.
    pub required: Vec<String>,
    /// A field that people do not see. Whoever fills it in is a program, and
    /// is told that all went well.
    pub trap: Option<String>,
}

/// Why the database cannot be used.
#[derive(Debug)]
pub struct FormError(rusqlite::Error);

impl fmt::Display for FormError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for FormError {}

impl From<rusqlite::Error> for FormError {
    fn from(error: rusqlite::Error) -> Self {
        Self(error)
    }
}

/// A database of everything that was sent.
#[derive(Clone)]
pub struct Database(Arc<Mutex<Connection>>);

impl Database {
    /// Opens a database, or makes a new one.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be used.
    pub fn open(path: &Path) -> Result<Self, FormError> {
        let connection = Connection::open(path)?;
        // Another process may be reading it.
        connection.busy_timeout(Duration::from_secs(5))?;
        // Readers then do not block the server, nor the other way round.
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS submissions (
                 id INTEGER PRIMARY KEY,
                 time INTEGER NOT NULL,
                 form TEXT NOT NULL,
                 fields TEXT NOT NULL
             ) STRICT;",
        )?;
        Ok(Self(Arc::new(Mutex::new(connection))))
    }

    fn insert(&self, form: &str, fields: &Map<String, Value>) -> Result<(), FormError> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        let fields = Value::Object(fields.clone()).to_string();
        let connection = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        connection
            .prepare_cached("INSERT INTO submissions (time, form, fields) VALUES (?, ?, ?)")?
            .execute((i64::try_from(time).unwrap_or(0), form, fields))?;
        Ok(())
    }

    /// Writes every submission as a JSON object on a line of its own, oldest
    /// first.
    ///
    /// # Errors
    ///
    /// Fails if the database cannot be read or `out` cannot be written.
    pub fn export(&self, out: &mut impl Write) -> io::Result<()> {
        let connection = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut statement = connection
            .prepare("SELECT id, time, form, fields FROM submissions ORDER BY id")
            .map_err(io::Error::other)?;
        let mut rows = statement.query(()).map_err(io::Error::other)?;
        while let Some(row) = rows.next().map_err(io::Error::other)? {
            let read = || {
                Ok::<_, rusqlite::Error>((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            };
            let (id, time, form, fields) = read().map_err(io::Error::other)?;
            let line = serde_json::json!({
                "id": id,
                "time": format_time(time.unsigned_abs()),
                "form": form,
                "fields": serde_json::from_str::<Value>(&fields)?,
            });
            writeln!(out, "{line}")?;
        }
        Ok(())
    }

    /// Something that answers requests for a form.
    #[must_use]
    pub fn form(&self, config: FormConfig) -> Dynamic {
        let database = self.clone();
        let config = Arc::new(config);
        let limits = Arc::new(Limits::default());
        Arc::new(move |request| {
            let (database, config) = (database.clone(), Arc::clone(&config));
            let limits = Arc::clone(&limits);
            Box::pin(async move { receive(&request, &database, &config, &limits).await })
        })
    }
}

/// How many forms each visitor sent lately.
#[derive(Default)]
struct Limits(Mutex<HashMap<IpAddr, (Instant, u32)>>);

impl Limits {
    fn allow(&self, client: IpAddr, now: Instant) -> bool {
        // One home usually has a whole /64.
        let client = match client.to_canonical() {
            IpAddr::V6(v6) => IpAddr::V6(Ipv6Addr::from_bits(v6.to_bits() >> 64 << 64)),
            v4 @ IpAddr::V4(_) => v4,
        };
        let mut clients = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if clients.len() >= MAX_CLIENTS {
            clients.retain(|_, (since, _)| now.duration_since(*since) < WINDOW);
            if clients.len() >= MAX_CLIENTS {
                return false;
            }
        }
        let (since, count) = clients.entry(client).or_insert((now, 0));
        if now.duration_since(*since) >= WINDOW {
            (*since, *count) = (now, 0);
        }
        *count += 1;
        *count <= MAX_PER_CLIENT
    }
}

async fn receive(
    request: &DynamicRequest,
    database: &Database,
    config: &FormConfig,
    limits: &Limits,
) -> DynamicResponse {
    if request.method != Method::POST {
        let mut response = say(StatusCode::METHOD_NOT_ALLOWED, "Send the form with POST.\n");
        let allow = HeaderValue::from_static("POST");
        response.headers.insert(header::ALLOW, allow);
        return response;
    }
    // Browsers say where a form was. Another site must not send forms in the
    // name of its visitors.
    if let Some(origin) = request.headers.get(header::ORIGIN)
        && origin.as_bytes() != request.origin.as_bytes()
    {
        return say(
            StatusCode::FORBIDDEN,
            "This form belongs to another site.\n",
        );
    }
    let kind = request.headers.get(header::CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    if !kind.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
        return say(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "This form cannot take files.\n",
        );
    }
    let Some(mut fields) = parse(&request.body) else {
        return say(StatusCode::BAD_REQUEST, "The form arrived damaged.\n");
    };
    if let Some(trap) = &config.trap
        && let Some(value) = fields.remove(trap)
        && value != ""
    {
        return redirect(&config.then);
    }
    let is_empty = |name: &String| match fields.get(name) {
        Some(Value::String(text)) => text.trim().is_empty(),
        Some(_) => false,
        None => true,
    };
    if let Some(name) = config.required.iter().find(|name| is_empty(name)) {
        let message = format!("Please go back and fill in “{name}”.\n");
        return say(StatusCode::UNPROCESSABLE_ENTITY, message);
    }
    if !limits.allow(request.client, Instant::now()) {
        return say(
            StatusCode::TOO_MANY_REQUESTS,
            "That was a lot. Please try again in an hour.\n",
        );
    }
    let (database, form) = (database.clone(), config.path.clone());
    let saved = tokio::task::spawn_blocking(move || database.insert(&form, &fields)).await;
    match saved {
        Ok(Ok(())) => redirect(&config.then),
        // Better an error than a visitor who waits for an answer in vain.
        failed => {
            let mut response = say(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The form could not be saved. Please try again later.\n",
            );
            let reason = match failed {
                Ok(Err(error)) => error.to_string(),
                _ => "the thread crashed".to_owned(),
            };
            response.log = Some(format!("cannot save a form: {reason}"));
            response
        }
    }
}

fn say(status: StatusCode, message: impl Into<String>) -> DynamicResponse {
    let mut response = DynamicResponse::new(status, message.into());
    response.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

/// Sends the browser on with GET, so that reloading does not send it again.
fn redirect(to: &str) -> DynamicResponse {
    let mut response = DynamicResponse::new(StatusCode::SEE_OTHER, String::new());
    // The configuration was checked, so this is always a valid header.
    if let Ok(to) = HeaderValue::from_str(to) {
        response.headers.insert(header::LOCATION, to);
    }
    response
}

/// Reads `a=1&b=two+words`. A name that comes several times, such as that of
/// some checkboxes, becomes a list.
fn parse(body: &[u8]) -> Option<Map<String, Value>> {
    let body = std::str::from_utf8(body).ok()?;
    let mut fields = Map::new();
    for (i, pair) in body.split('&').filter(|pair| !pair.is_empty()).enumerate() {
        if i == MAX_FIELDS {
            return None;
        }
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (name, value) = (decode(name)?, Value::String(decode(value)?));
        match fields.get_mut(&name) {
            None => {
                fields.insert(name, value);
            }
            Some(Value::Array(values)) => values.push(value),
            Some(first) => *first = Value::Array(vec![first.take(), value]),
        }
    }
    Some(fields)
}

fn decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        out.push(match byte {
            b'+' => b' ',
            b'%' => {
                let mut digit = || char::from(bytes.next()?).to_digit(16);
                let (high, low) = (digit()?, digit()?);
                (high * 16 + low) as u8
            }
            byte => byte,
        });
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fields() {
        let parsed = parse("a=1&b=two+w%C3%B6rds%0A&c&x=1&x=2&x=3".as_bytes()).unwrap();
        let expected = serde_json::json!({
            "a": "1", "b": "two wörds\n", "c": "", "x": ["1", "2", "3"],
        });
        assert_eq!(Value::Object(parsed), expected);
        for bad in ["a=%", "a=%2", "a=%zz", "a=%ff"] {
            assert_eq!(parse(bad.as_bytes()), None, "{bad}");
        }
        assert_eq!(parse(&[b"a="[..].to_vec(), vec![0xff]].concat()), None);
        assert_eq!(parse("a&".repeat(MAX_FIELDS + 1).as_bytes()), None);
    }

    #[test]
    fn limits_each_client() {
        let limits = Limits::default();
        let now = Instant::now();
        let [one, neighbor, other] = ["2001:db8::1", "2001:db8::2", "192.0.2.1"]
            .map(|address| address.parse::<IpAddr>().unwrap());
        for _ in 0..MAX_PER_CLIENT {
            assert!(limits.allow(one, now));
        }
        assert!(!limits.allow(one, now));
        assert!(!limits.allow(neighbor, now));
        assert!(limits.allow(other, now));
        assert!(limits.allow(one, now + WINDOW));
    }
}
