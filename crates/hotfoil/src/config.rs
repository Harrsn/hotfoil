//! The configuration file of the production server.

use std::collections::{BTreeMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hotfoil_deploy::Retention;

use hotfoil_server::{
    Acme, Deployable, HeaderName, HeaderValue, Host, Redirect, Release, ServerConfig, Source,
    StatusCode, Tls,
};
use serde::Deserialize;

use crate::dynamic;

/// All bodies together can have twice as much in the server.
const MAX_BODY_KB: u32 = 64 * 1024;
const LETS_ENCRYPT: &str = "https://acme-v02.api.letsencrypt.org/directory";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    #[serde(default)]
    listen: Listen,
    acme: Option<AcmeTable>,
    #[serde(rename = "site", default)]
    sites: Vec<Site>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Listen {
    http: SocketAddr,
    https: SocketAddr,
    http3: bool,
    metrics: Option<SocketAddr>,
    trusted_proxies: Vec<IpAddr>,
}

impl Default for Listen {
    fn default() -> Self {
        // On Linux and macOS this takes IPv4 as well.
        Self {
            http: SocketAddr::from(([0; 16], 80)),
            https: SocketAddr::from(([0; 16], 443)),
            http3: false,
            metrics: None,
            trusted_proxies: Vec::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AcmeTable {
    #[serde(default)]
    accept_terms: bool,
    email: Option<String>,
    storage: PathBuf,
    directory: Option<String>,
    ca: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Site {
    #[serde(default)]
    hosts: Vec<String>,
    root: Option<PathBuf>,
    store: Option<PathBuf>,
    /// Names and public keys.
    #[serde(default)]
    deploy_keys: BTreeMap<String, String>,
    keep_releases: Option<usize>,
    keep_previews_days: Option<u32>,
    https: Option<bool>,
    certificate: Option<PathBuf>,
    key: Option<PathBuf>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    redirects: Vec<RedirectTable>,
    #[serde(default)]
    forms: Vec<dynamic::Form>,
    #[serde(default)]
    functions: Vec<dynamic::Function>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RedirectTable {
    from: String,
    to: String,
    #[serde(default = "permanent")]
    status: u16,
}

fn permanent() -> u16 {
    308
}

/// Reads and checks a file. Paths in it are relative to where it is.
pub(crate) fn read(path: &Path) -> Result<Config, String> {
    let name = path.display();
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("error: cannot read {name}: {error}"))?;
    let mut config: Config =
        toml::from_str(&text).map_err(|error| format!("error: in {name}: {error}"))?;
    config
        .check()
        .map_err(|error| format!("error: in {name}: {error}"))?;
    let directory = path.parent().unwrap_or(Path::new(""));
    let resolve = |path: &mut PathBuf| *path = directory.join(&path);
    for site in &mut config.sites {
        site.root.iter_mut().for_each(resolve);
        site.store.iter_mut().for_each(resolve);
        site.certificate.iter_mut().for_each(resolve);
        site.key.iter_mut().for_each(resolve);
        site.forms
            .iter_mut()
            .for_each(|form| resolve(&mut form.database));
        site.functions
            .iter_mut()
            .for_each(|function| resolve(&mut function.module));
    }
    if let Some(acme) = &mut config.acme {
        resolve(&mut acme.storage);
        acme.ca.iter_mut().for_each(resolve);
    }
    Ok(config)
}

impl Config {
    fn check(&self) -> Result<(), String> {
        if self.sites.is_empty() {
            return Err("there is no `[[site]]`".into());
        }
        if self.acme.as_ref().is_some_and(|acme| !acme.accept_terms) {
            return Err("`[acme]` needs `accept_terms = true`, which means that you agree to the terms of the certificate authority".into());
        }
        let mut names = HashSet::new();
        let mut unnamed = 0;
        for site in &self.sites {
            for host in &site.hosts {
                if !is_host(host) {
                    return Err(format!(
                        "`{host}` is not a host name; write it in lowercase and without a port"
                    ));
                }
                if !names.insert(host) {
                    return Err(format!("`{host}` belongs to two sites"));
                }
            }
            unnamed += usize::from(site.hosts.is_empty());
            if unnamed > 1 {
                return Err("only one site can be without `hosts`".into());
            }
            let secure = site.tls(self.acme.is_some())? != Tls::Off;
            if secure && site.hosts.is_empty() {
                return Err("a site with HTTPS needs `hosts`".into());
            }
            site.parts()?;
            site.deployable()?;
            site.check_dynamic()?;
            let stores = self.sites.iter().filter(|other| other.store == site.store);
            if site.store.is_some() && stores.count() > 1 {
                return Err("two sites have the same `store`".into());
            }
        }
        Ok(())
    }

    pub(crate) fn server(&self) -> ServerConfig {
        ServerConfig {
            http: Some(self.listen.http),
            https: Some(self.listen.https),
            http3: self.listen.http3,
            metrics: self.listen.metrics,
            proxies: self.listen.trusted_proxies.clone(),
            acme: self.acme.as_ref().map(|acme| Acme {
                directory: acme.directory.as_deref().unwrap_or(LETS_ENCRYPT).to_owned(),
                email: acme.email.clone(),
                storage: acme.storage.clone(),
                root: acme.ca.clone(),
            }),
        }
    }

    /// Loads every site into memory.
    pub(crate) fn hosts(&self) -> Result<Vec<Host>, String> {
        let has_acme = self.acme.is_some();
        self.sites.iter().map(|site| site.load(has_acme)).collect()
    }
}

type Headers = Vec<(HeaderName, Option<HeaderValue>)>;

impl Site {
    /// A site without a configuration file.
    pub(crate) fn preview(root: &Path) -> Self {
        Self {
            hosts: Vec::new(),
            root: Some(root.to_owned()),
            store: None,
            deploy_keys: BTreeMap::new(),
            keep_releases: None,
            keep_previews_days: None,
            https: Some(false),
            certificate: None,
            key: None,
            headers: BTreeMap::new(),
            redirects: Vec::new(),
            forms: Vec::new(),
            functions: Vec::new(),
        }
    }

    pub(crate) fn load(&self, has_acme: bool) -> Result<Host, String> {
        let source = match (&self.root, self.deployable()?) {
            (_, Some(deployable)) => Source::Store(deployable),
            (Some(root), None) => {
                let release = Release::load(root).map_err(|error| format!("error: {error}"))?;
                if release.is_empty() {
                    return Err(format!(
                        "error: {} is empty; write a site there with `hotfoil build`",
                        root.display()
                    ));
                }
                Source::Release(Arc::new(release))
            }
            // Checked when the file was read.
            (None, None) => return Err("error: a site needs a `root` or a `store`".into()),
        };
        let (headers, redirects) = self.parts()?;
        Ok(Host {
            names: self.hosts.clone(),
            source,
            redirects,
            dynamic: dynamic::routes(&self.forms, &self.functions)?,
            headers,
            tls: self.tls(has_acme)?,
        })
    }

    fn check_dynamic(&self) -> Result<(), String> {
        let forms = self.forms.iter().map(|form| &form.path);
        let functions = self.functions.iter().map(|function| &function.path);
        if let Some(function) = self.functions.iter().find(|f| f.max_body_kb > MAX_BODY_KB) {
            return Err(format!(
                "the function at `{}` has a `max_body_kb` over {MAX_BODY_KB}",
                function.path
            ));
        }
        let mut paths = HashSet::new();
        for path in forms.chain(functions) {
            let valid = path.starts_with('/')
                && !path.starts_with("/_hotfoil/")
                && path
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !b"?#%".contains(&b));
            if !valid {
                return Err(format!("`{path}` cannot be the path of a form or function"));
            }
            if !paths.insert(path) {
                return Err(format!("`{path}` belongs to two forms or functions"));
            }
        }
        let is_target =
            |to: &String| to.starts_with('/') && to.bytes().all(|b| b.is_ascii_graphic());
        match self.forms.iter().find(|form| !is_target(&form.then)) {
            Some(form) => Err(format!(
                "`{}` is not a path to go to after a form",
                form.then
            )),
            None => Ok(()),
        }
    }

    /// How this site can be deployed, if its files come from a store.
    fn deployable(&self) -> Result<Option<Deployable>, String> {
        let options = self.keep_releases.is_some() || self.keep_previews_days.is_some();
        let store = match (&self.root, &self.store) {
            (Some(_), None) if self.deploy_keys.is_empty() && !options => return Ok(None),
            (None, Some(store)) => store.clone(),
            (Some(_), None) => {
                return Err(
                    "only a site with a `store` can be deployed, not one with a `root`".into(),
                );
            }
            _ => return Err("a site needs a `root` or a `store`, and not both".into()),
        };
        let mut keys = Vec::new();
        for (name, key) in &self.deploy_keys {
            let key = key.parse().map_err(|_| {
                format!(
                    "the deploy key of `{name}` is not valid; `hotfoil key` shows the right one"
                )
            })?;
            keys.push((name.clone(), key));
        }
        let mut keep = Retention::default();
        if let Some(releases) = self.keep_releases {
            keep.releases = releases;
        }
        if let Some(days) = self.keep_previews_days {
            keep.previews = Duration::from_secs(u64::from(days) * 24 * 60 * 60);
        }
        Ok(Some(Deployable { store, keys, keep }))
    }

    fn tls(&self, has_acme: bool) -> Result<Tls, String> {
        match (&self.certificate, &self.key, self.https) {
            (Some(certificate), Some(key), None | Some(true)) => Ok(Tls::Files {
                certificate: certificate.clone(),
                key: key.clone(),
            }),
            (None, None, Some(false)) => Ok(Tls::Off),
            (None, None, _) if has_acme => Ok(Tls::Acme),
            (None, None, None) => Ok(Tls::Off),
            (None, None, Some(true)) => {
                Err("a site has `https = true`, but neither a `certificate` nor `[acme]`".into())
            }
            (Some(_), Some(_), Some(false)) => {
                Err("a site has a `certificate` and `https = false`".into())
            }
            _ => Err("`certificate` and `key` belong together".into()),
        }
    }

    fn parts(&self) -> Result<(Headers, Vec<Redirect>), String> {
        let headers = self.headers.iter().map(|(name, value)| {
            let bad = || format!("`{name}: {value}` is not a valid header");
            let parsed: HeaderName = name.parse().map_err(|_| bad())?;
            let value = match value.as_str() {
                "" => None,
                value => Some(HeaderValue::from_str(value).map_err(|_| bad())?),
            };
            // These follow from the response, and a wrong one breaks it.
            let ours = [
                "connection",
                "content-encoding",
                "content-length",
                "content-range",
                "transfer-encoding",
            ];
            if ours.contains(&parsed.as_str()) {
                return Err(format!("the header `{name}` cannot be set"));
            }
            Ok((parsed, value))
        });
        let redirects = self.redirects.iter().map(|redirect| {
            let RedirectTable { from, to, status } = redirect;
            let star_is_last = |text: &str| !text.trim_end_matches('*').contains('*');
            let is_path = |text: &str| text.starts_with('/') && !text.starts_with("//");
            let valid = is_path(from)
                && (is_path(to) || to.starts_with("https://") || to.starts_with("http://"))
                && star_is_last(from)
                && star_is_last(to)
                && !from.ends_with("**")
                && !to.ends_with("**")
                && (from.ends_with('*') || !to.ends_with('*'))
                && from != to
                && from.bytes().chain(to.bytes()).all(|b| b.is_ascii_graphic());
            if !valid {
                return Err(format!(
                    "cannot redirect from `{from}` to `{to}`; `from` is a path, `to` is a path or URL, and each can end with `*`"
                ));
            }
            let status = StatusCode::from_u16(*status)
                .ok()
                .filter(|status| matches!(status.as_u16(), 301 | 302 | 307 | 308))
                .ok_or("a redirect has the status 301, 302, 307 or 308")?;
            Ok(Redirect {
                from: from.clone(),
                to: to.clone(),
                status,
            })
        });
        Ok((
            headers.collect::<Result<_, String>>()?,
            redirects.collect::<Result<_, String>>()?,
        ))
    }
}

fn is_host(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(text: &str) -> String {
        match toml::from_str::<Config>(text) {
            Ok(config) => config.check().err().unwrap_or_default(),
            Err(error) => error.message().to_owned(),
        }
    }

    #[test]
    fn a_full_example() {
        let config: Config = toml::from_str(
            r#"
            [listen]
            http = "0.0.0.0:8080"
            metrics = "127.0.0.1:9600"

            [acme]
            accept_terms = true
            storage = "/var/lib/hotfoil"

            [[site]]
            hosts = ["example.com", "www.example.com"]
            root = "dist"

            [site.headers]
            X-Frame-Options = "DENY"
            Referrer-Policy = ""

            [[site.redirects]]
            from = "/old/*"
            to = "/new/*"
            status = 301

            [[site]]
            hosts = ["plain.example.com"]
            root = "other"
            https = false
            "#,
        )
        .unwrap();
        config.check().unwrap();
        assert_eq!(config.sites[0].tls(true), Ok(Tls::Acme));
        assert_eq!(config.sites[1].tls(true), Ok(Tls::Off));
        let (headers, redirects) = config.sites[0].parts().unwrap();
        assert_eq!(headers.len(), 2);
        assert!(headers.iter().any(|(_, value)| value.is_none()));
        assert_eq!(redirects[0].status, StatusCode::MOVED_PERMANENTLY);
        let server = config.server();
        assert_eq!(server.acme.unwrap().directory, LETS_ENCRYPT);
        assert_eq!(server.https.unwrap().port(), 443);
    }

    #[test]
    fn the_examples_in_the_documentation_work() {
        let text = include_str!("../../../docs/SERVER.md").replace("\r\n", "\n");
        let mut blocks: Vec<_> = text
            .split("```toml\n")
            .skip(1)
            .map(|rest| rest.split("```").next().unwrap().to_owned())
            .collect();
        assert_eq!(blocks.len(), 7);
        // The second continues the first, and the fourth is another file.
        let options = blocks.remove(1);
        blocks[0].push_str(&options);
        blocks.remove(2);
        // These two belong to any site.
        let functions = blocks.remove(3);
        let forms = blocks.remove(2);
        blocks[0].push_str(&(forms + &functions));
        blocks[1] = blocks[1].replace('…', &"0".repeat(64));
        for block in blocks {
            assert_eq!(problem(&block), "", "{block}");
        }
    }

    #[test]
    fn problems() {
        let site = "[[site]]\nroot = \"a\"\n";
        for (text, expected) in [
            ("", "there is no `[[site]]`"),
            ("[[site]]\nroot = \"a\"\nhost = 1", "unknown field `host`"),
            (
                &format!("{site}hosts = [\"A.b\"]"),
                "`A.b` is not a host name",
            ),
            (
                &format!("{site}hosts = [\"a.b:80\"]"),
                "`a.b:80` is not a host name",
            ),
            (
                &format!("{site}hosts = [\"a.b\"]\n{site}hosts = [\"a.b\"]"),
                "`a.b` belongs to two sites",
            ),
            (&format!("{site}{site}"), "only one site can be without"),
            (&format!("{site}https = true"), "a site has `https = true`"),
            (
                &format!("{site}key = \"k\""),
                "`certificate` and `key` belong together",
            ),
            (
                &format!("[acme]\nstorage = \"s\"\n{site}"),
                "`[acme]` needs `accept_terms = true`",
            ),
            (
                &format!("[acme]\naccept_terms = true\nstorage = \"s\"\n{site}"),
                "a site with HTTPS needs `hosts`",
            ),
            (
                &format!("{site}forms = [{{ path = \"a\", then = \"/\", database = \"d\" }}]"),
                "`a` cannot be the path of a form",
            ),
            (
                &format!("{site}forms = [{{ path = \"/a\", then = \"x\", database = \"d\" }}]"),
                "`x` is not a path to go to",
            ),
            (
                &format!(
                    "{site}forms = [{{ path = \"/a\", then = \"/\", database = \"d\" }}]\nfunctions = [{{ path = \"/a\", module = \"m\" }}]"
                ),
                "`/a` belongs to two",
            ),
            (
                &format!(
                    "{site}functions = [{{ path = \"/a\", module = \"m\", max_body_kb = 65537 }}]"
                ),
                "the function at `/a` has a `max_body_kb` over 65536",
            ),
            (
                "[[site]]\nhosts = [\"a.b\"]",
                "a site needs a `root` or a `store`",
            ),
            (
                &format!("{site}store = \"b\""),
                "a site needs a `root` or a `store`",
            ),
            (
                &format!("{site}deploy_keys = {{ me = \"x\" }}"),
                "only a site with a `store` can be deployed",
            ),
            (
                "[[site]]\nstore = \"b\"\ndeploy_keys = { me = \"x\" }",
                "the deploy key of `me` is not valid",
            ),
            (
                &format!("{site}headers = {{ \"a b\" = \"c\" }}"),
                "`a b: c` is not a valid header",
            ),
            (
                &format!("{site}headers = {{ Content-Length = \"3\" }}"),
                "the header `Content-Length` cannot be set",
            ),
            (
                &format!("{site}redirects = [{{ from = \"/a\", to = \"/b\", status = 200 }}]"),
                "a redirect has the status",
            ),
        ] {
            let found = problem(text);
            assert!(found.starts_with(expected), "{text}\n{found}");
        }
        for (from, to) in [
            ("a", "/b"),
            ("/a", "b"),
            ("/a", "//evil.example"),
            ("/a", "/b/*"),
            ("/*/a", "/b"),
            ("/a**", "/b"),
            ("/a", "/a"),
            ("/a b", "/c"),
            ("/a", "javascript:x"),
        ] {
            let text = format!("{site}redirects = [{{ from = {from:?}, to = {to:?} }}]");
            assert!(
                problem(&text).starts_with("cannot redirect from"),
                "{from} {to}"
            );
        }
    }
}
