//! What the server serves.

use std::collections::HashMap;
use std::sync::Arc;

use crate::PublicFile;

/// Everything that can be requested. Built once, then never changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Site {
    routes: HashMap<String, Route>,
    failure: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    Page(Arc<str>),
    File(PublicFile),
}

impl Site {
    /// A site that could not be built. Every request shows `report`.
    #[must_use]
    pub fn failed(report: String) -> Self {
        Self {
            routes: HashMap::new(),
            failure: Some(report),
        }
    }

    /// Adds a compiled page, for example at `/about`.
    pub fn add_page(&mut self, url: String, html: impl Into<Arc<str>>) {
        self.routes.insert(url, Route::Page(html.into()));
    }

    /// Adds a static file at its own URL.
    pub fn add_file(&mut self, file: PublicFile) {
        self.routes.insert(file.url.clone(), Route::File(file));
    }

    pub(crate) fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// Looks up the path of a request. This is only ever a table lookup, so a
    /// path such as `/../secret` is simply not found.
    pub(crate) fn route(&self, path: &str) -> Option<&Route> {
        let path = percent_decode(path)?;
        if let Some(route) = self.routes.get(&path) {
            return Some(route);
        }
        // Hosts differ on whether `about/index.html` is `/about` or `/about/`.
        let path = path.strip_suffix('/').filter(|path| *path != "/")?;
        match self.routes.get(path) {
            Some(page @ Route::Page(_)) => Some(page),
            _ => None,
        }
    }
}

pub(crate) fn percent_decode(path: &str) -> Option<String> {
    if !path.contains('%') {
        return Some(path.to_owned());
    }
    let mut out = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut digit = || char::from(bytes.next()?).to_digit(16);
            let (high, low) = (digit()?, digit()?);
            out.push((high * 16 + low) as u8);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_paths() {
        assert_eq!(percent_decode("/a b"), Some("/a b".into()));
        assert_eq!(percent_decode("/%C3%a9%20x"), Some("/é x".into()));
        for bad in ["/%", "/%2", "/%zz", "/%+1", "/%ff"] {
            assert_eq!(percent_decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_pages_ignore_a_trailing_slash() {
        let mut site = Site::default();
        site.add_page("/".into(), "home");
        site.add_page("/about".into(), "about");
        site.add_file(PublicFile {
            url: "/a.txt".into(),
            path: "a.txt".into(),
            len: 0,
            modified: None,
        });
        let page = |html: &str| Some(Route::Page(html.into()));
        assert_eq!(site.route("/").cloned(), page("home"));
        assert_eq!(site.route("/about").cloned(), page("about"));
        assert_eq!(site.route("/about/").cloned(), page("about"));
        assert_eq!(site.route("/%61bout").cloned(), page("about"));
        for missing in ["", "//", "/about//", "/a.txt/", "/../about", "about"] {
            assert_eq!(site.route(missing), None, "{missing}");
        }
    }
}
