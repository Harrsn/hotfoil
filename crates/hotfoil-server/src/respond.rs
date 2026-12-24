//! From a request to a response, the same for every version of HTTP.

use std::io::{self, SeekFrom};

use http_body_util::channel::{Channel, Sender};
use http_body_util::{Either, Full};
use hyper::body::Bytes;
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Response, StatusCode};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::release::{Content, Entry, FileContent, Release, Variant};

pub(crate) type Body = Either<Full<Bytes>, Channel<Bytes, io::Error>>;

const FILE_CHUNK: usize = 64 * 1024;

/// Sends visitors of one address, or of many, to another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redirect {
    /// The path it applies to. With `*` at the end, any path that starts with
    /// what is before it.
    pub from: String,
    /// A path or a whole URL. With `*` at the end, that is replaced by
    /// whatever `*` stood for in `from`.
    pub to: String,
    /// 301, 302, 307 or 308.
    pub status: StatusCode,
}

impl Redirect {
    /// Where to go from `path`, if this applies to it.
    fn target(&self, path: &str) -> Option<String> {
        let Some(prefix) = self.from.strip_suffix('*') else {
            return (path == self.from).then(|| self.to.clone());
        };
        let rest = path.strip_prefix(prefix)?;
        Some(match self.to.strip_suffix('*') {
            Some(to) => format!("{to}{rest}"),
            None => self.to.clone(),
        })
    }
}

/// The parts of a request that matter.
pub(crate) struct Asked<'a> {
    pub(crate) method: &'a Method,
    pub(crate) path: &'a str,
    pub(crate) query: Option<&'a str>,
    pub(crate) headers: &'a HeaderMap,
    /// `https://example.com`, for redirects.
    pub(crate) origin: &'a str,
}

pub(crate) async fn respond(
    asked: &Asked<'_>,
    release: &Release,
    redirects: &[Redirect],
) -> Response<Body> {
    if asked.method != Method::GET && asked.method != Method::HEAD {
        let mut response = plain(StatusCode::METHOD_NOT_ALLOWED, "Use GET or HEAD.\n");
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return response;
    }
    if let Some(entry) = release.find(asked.path) {
        return found(entry, StatusCode::OK, asked).await;
    }
    for redirect in redirects {
        if let Some(target) = redirect.target(asked.path) {
            return redirect_to(redirect.status, &target, asked);
        }
    }
    // Hosts differ on whether a page has a slash at the end. Send visitors to
    // the one address, so that links and search engines agree on it.
    if let Some(path) = asked.path.strip_suffix('/')
        && release.find(path).is_some()
    {
        return redirect_to(StatusCode::PERMANENT_REDIRECT, path, asked);
    }
    match release.not_found() {
        Some(entry) => found(entry, StatusCode::NOT_FOUND, asked).await,
        None => plain(StatusCode::NOT_FOUND, "Not found.\n"),
    }
}

/// Redirects to a path or a URL, and keeps the query. A path is made into a
/// whole URL, because `//example.com` would otherwise lead somewhere else.
fn redirect_to(status: StatusCode, target: &str, asked: &Asked<'_>) -> Response<Body> {
    let mut location = String::new();
    if target.starts_with('/') {
        location.push_str(asked.origin);
    }
    location.push_str(target);
    if let Some(query) = asked.query
        && !target.contains('?')
    {
        location.push('?');
        location.push_str(query);
    }
    let Ok(location) = HeaderValue::from_str(&location) else {
        return plain(StatusCode::NOT_FOUND, "Not found.\n");
    };
    let mut response = plain(status, "");
    response.headers_mut().insert(header::LOCATION, location);
    response
}

async fn found(entry: &Entry, status: StatusCode, asked: &Asked<'_>) -> Response<Body> {
    let headers = asked.headers;
    let is_ok = status == StatusCode::OK;
    // A range is of the original, so it cannot be combined with compression.
    let range = headers
        .get(header::RANGE)
        .filter(|_| is_ok && asked.method == Method::GET);
    let (variant, encoding) = choose(entry, headers, range.is_some());

    let mut response = Response::new(Either::Left(Full::default()));
    *response.status_mut() = status;
    let out = response.headers_mut();
    let cache = if entry.is_immutable && is_ok {
        "public, max-age=31536000, immutable"
    } else {
        // Keep it, but ask every time whether it is still the same.
        "no-cache"
    };
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if entry.brotli.is_some() || entry.gzip.is_some() {
        out.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    }
    if is_ok {
        out.insert(header::ETAG, variant.etag.clone());
        if matches_etag(headers, &variant.etag) {
            *response.status_mut() = StatusCode::NOT_MODIFIED;
            return response;
        }
        if entry.brotli.is_none() && entry.gzip.is_none() {
            out.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        }
    }
    out.insert(header::CONTENT_TYPE, entry.content_type.clone());
    if let Some(encoding) = encoding {
        out.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
    }

    let len = variant.content.len();
    let (mut start, mut end) = (0, len);
    if let Some(range) = range
        && headers
            .get(header::IF_RANGE)
            .is_none_or(|etag| *etag == variant.etag)
    {
        match parse_range(range, len) {
            Range::Whole => {}
            Range::Part(from, to) => {
                (start, end) = (from, to);
                *response.status_mut() = StatusCode::PARTIAL_CONTENT;
                set_range(&mut response, &format!("bytes {from}-{}/{len}", to - 1));
            }
            Range::Unsatisfiable => {
                *response.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
                set_range(&mut response, &format!("bytes */{len}"));
                return response;
            }
        }
    }
    response
        .headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(end - start));
    if asked.method == Method::HEAD {
        return response;
    }
    match &variant.content {
        Content::Memory(bytes) => {
            // It is in memory, so its size fits.
            let bytes = bytes.slice(start as usize..end as usize);
            *response.body_mut() = Either::Left(Full::new(bytes));
        }
        Content::File(file) => match open(file, start).await {
            Ok(open) => {
                let (sender, body) = Channel::new(1);
                tokio::spawn(send_file(open, end - start, sender));
                *response.body_mut() = Either::Right(body);
            }
            // The directory was changed without telling the server.
            Err(_) => {
                return plain(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "This file is not available right now.\n",
                );
            }
        },
    }
    response
}

fn set_range(response: &mut Response<Body>, range: &str) {
    if let Ok(value) = HeaderValue::from_str(range) {
        response.headers_mut().insert(header::CONTENT_RANGE, value);
    }
}

/// The smallest form of the content that the client can read.
fn choose<'e>(
    entry: &'e Entry,
    headers: &HeaderMap,
    needs_original: bool,
) -> (&'e Variant, Option<&'static str>) {
    if !needs_original {
        for (variant, name) in [(&entry.brotli, "br"), (&entry.gzip, "gzip")] {
            if let Some(variant) = variant
                && accepts(headers, name)
            {
                return (variant, Some(name));
            }
        }
    }
    (&entry.plain, None)
}

/// Whether `Accept-Encoding` names an encoding, and not with `q=0`.
fn accepts(headers: &HeaderMap, encoding: &str) -> bool {
    list(headers, header::ACCEPT_ENCODING).any(|item| {
        let mut parts = item.split(';');
        let name = parts.next().unwrap_or_default().trim();
        let refused = parts.any(|part| {
            let weight = part.trim().strip_prefix("q=");
            weight.is_some_and(|q| q.parse() == Ok(0.0))
        });
        name.eq_ignore_ascii_case(encoding) && !refused
    })
}

fn matches_etag(headers: &HeaderMap, etag: &HeaderValue) -> bool {
    list(headers, header::IF_NONE_MATCH).any(|item| {
        // A proxy that compressed the response marks the tag as weak.
        let item = item.strip_prefix("W/").unwrap_or(item);
        item == "*" || item.as_bytes() == etag.as_bytes()
    })
}

/// The items of a header that is a list, which can also be sent several times.
fn list(headers: &HeaderMap, name: HeaderName) -> impl Iterator<Item = &str> {
    headers
        .get_all(name)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
}

#[derive(Debug, PartialEq, Eq)]
enum Range {
    /// There is no usable range, so send everything.
    Whole,
    /// From the first byte to before the second.
    Part(u64, u64),
    Unsatisfiable,
}

/// Reads a single range. Several at once are allowed to be ignored.
fn parse_range(value: &HeaderValue, len: u64) -> Range {
    let bounds = value
        .to_str()
        .ok()
        .and_then(|value| value.strip_prefix("bytes="))
        .and_then(|range| range.trim().split_once('-'));
    let Some((first, last)) = bounds else {
        return Range::Whole;
    };
    let number = |text: &str| {
        // `parse` would also take a plus sign.
        let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| text.parse().unwrap_or(u64::MAX))
    };
    match (number(first), number(last)) {
        (Some(first), _) if first >= len && (last.is_empty() || number(last).is_some()) => {
            Range::Unsatisfiable
        }
        (Some(first), None) if last.is_empty() => Range::Part(first, len),
        (Some(first), Some(last)) if first <= last => {
            Range::Part(first, last.saturating_add(1).min(len))
        }
        (None, Some(0)) if first.is_empty() => Range::Unsatisfiable,
        // The last so many bytes.
        (None, Some(count)) if first.is_empty() && len > 0 => {
            Range::Part(len.saturating_sub(count), len)
        }
        _ => Range::Whole,
    }
}

/// Opens a file at `start`, if it is still the one that was loaded.
async fn open(content: &FileContent, start: u64) -> io::Result<File> {
    let mut file = File::open(&content.path).await?;
    let metadata = file.metadata().await?;
    let is_same = content.modified.is_none() || metadata.modified().ok() == content.modified;
    if metadata.len() != content.len || !is_same {
        return Err(io::Error::other("the file has changed"));
    }
    file.seek(SeekFrom::Start(start)).await?;
    Ok(file)
}

async fn send_file(file: File, len: u64, mut sender: Sender<Bytes, io::Error>) {
    let mut file = file.take(len);
    let mut left = len;
    while left > 0 {
        let mut chunk = Vec::with_capacity(FILE_CHUNK);
        match file.read_buf(&mut chunk).await {
            Ok(0) => {
                // Ending early has to look like an error, not like the end.
                sender.abort(io::ErrorKind::UnexpectedEof.into());
                return;
            }
            Ok(count) => {
                left = left.saturating_sub(count as u64);
                if sender.send_data(Bytes::from(chunk)).await.is_err() {
                    return;
                }
            }
            Err(error) => {
                sender.abort(error);
                return;
            }
        }
    }
}

pub(crate) fn plain(status: StatusCode, text: &'static str) -> Response<Body> {
    let mut response = Response::new(Either::Left(Full::from(text)));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(text.len()));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        for (value, expected) in [
            ("bytes=0-0", Range::Part(0, 1)),
            ("bytes=5-", Range::Part(5, 10)),
            ("bytes=5-99", Range::Part(5, 10)),
            ("bytes=-3", Range::Part(7, 10)),
            ("bytes=-30", Range::Part(0, 10)),
            ("bytes=10-", Range::Unsatisfiable),
            ("bytes=-0", Range::Unsatisfiable),
            ("bytes=99999999999999999999-", Range::Unsatisfiable),
            ("bytes=3-1", Range::Whole),
            ("bytes=+1-2", Range::Whole),
            ("bytes=0-1,3-4", Range::Whole),
            ("bytes=-", Range::Whole),
            ("lines=0-1", Range::Whole),
            ("", Range::Whole),
        ] {
            let header = HeaderValue::from_static(value);
            assert_eq!(parse_range(&header, 10), expected, "{value}");
        }
        assert_eq!(
            parse_range(&HeaderValue::from_static("bytes=-5"), 0),
            Range::Whole
        );
    }

    #[test]
    fn encodings() {
        for (value, br) in [
            ("br", true),
            ("gzip, deflate, BR;q=0.5", true),
            ("gzip", false),
            ("br;q=0, gzip", false),
            ("br; q=0.0", false),
            ("brotli", false),
            ("", false),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static(value));
            assert_eq!(accepts(&headers, "br"), br, "{value}");
        }
    }

    #[test]
    fn redirect_targets() {
        let redirect = |from: &str, to: &str| Redirect {
            from: from.into(),
            to: to.into(),
            status: StatusCode::MOVED_PERMANENTLY,
        };
        let exact = redirect("/a", "/b");
        assert_eq!(exact.target("/a").as_deref(), Some("/b"));
        assert_eq!(exact.target("/a/"), None);
        let all = redirect("/old/*", "/new/*");
        assert_eq!(all.target("/old/x/y").as_deref(), Some("/new/x/y"));
        assert_eq!(all.target("/old"), None);
        let one = redirect("/old/*", "https://example.com/");
        assert_eq!(
            one.target("/old/x").as_deref(),
            Some("https://example.com/")
        );
    }
}
