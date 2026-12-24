//! Certificates, and choosing one for each connection.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::sync::{Arc, PoisonError, RwLock};

use rustls::crypto::aws_lc_rs;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ServerConfig, version};

use crate::clock;

/// A certificate with its key and the time in which it is valid.
#[derive(Clone, Debug)]
pub(crate) struct Certificate {
    key: Arc<CertifiedKey>,
    /// Seconds since 1970.
    pub(crate) from: i64,
    pub(crate) until: i64,
}

impl Certificate {
    pub(crate) fn from_pem(chain: &[u8], key: &[u8]) -> io::Result<Self> {
        let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
        let chain: Vec<_> = CertificateDer::pem_slice_iter(chain)
            .collect::<Result<_, _>>()
            .map_err(|error| invalid(&format!("invalid certificate: {error}")))?;
        let first = chain
            .first()
            .ok_or_else(|| invalid("there is no certificate in the file"))?;
        let (from, until) = validity(first).ok_or_else(|| invalid("the certificate is damaged"))?;
        let key = PrivateKeyDer::from_pem_slice(key)
            .map_err(|error| invalid(&format!("invalid key: {error}")))?;
        let key = CertifiedKey::from_der(chain, key, &aws_lc_rs::default_provider())
            .map_err(|error| invalid(&format!("the certificate and key do not work: {error}")))?;
        Ok(Self {
            key: Arc::new(key),
            from,
            until,
        })
    }
}

/// The certificates in use, by host.
#[derive(Default)]
pub(crate) struct Certificates(RwLock<HashMap<String, Certificate>>);

impl Certificates {
    pub(crate) fn set(&self, hosts: &[String], certificate: &Certificate) {
        // Nothing can panic while the lock is held, so it is never poisoned.
        let mut all = self.0.write().unwrap_or_else(PoisonError::into_inner);
        for host in hosts {
            all.insert(host.clone(), certificate.clone());
        }
    }

    /// Forgets the certificates of all other hosts.
    pub(crate) fn keep_only(&self, hosts: &HashSet<String>) {
        let mut all = self.0.write().unwrap_or_else(PoisonError::into_inner);
        all.retain(|host, _| hosts.contains(host));
    }

    pub(crate) fn expiries(&self) -> Vec<(String, i64)> {
        let all = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let mut expiries: Vec<_> = all.iter().map(|(h, c)| (h.clone(), c.until)).collect();
        expiries.sort();
        expiries
    }
}

impl fmt::Debug for Certificates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.expiries()).finish()
    }
}

impl ResolvesServerCert for Certificates {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let host = hello.server_name()?.to_ascii_lowercase();
        let all = self.0.read().unwrap_or_else(PoisonError::into_inner);
        all.get(&host).map(|found| Arc::clone(&found.key))
    }
}

/// TLS 1.2 and 1.3, with the defaults of rustls for everything else.
pub(crate) fn server_config(certificates: Arc<Certificates>) -> io::Result<ServerConfig> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&version::TLS13, &version::TLS12])
        .map_err(io::Error::other)?
        .with_no_client_auth()
        .with_cert_resolver(certificates);
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    // Lets a returning visitor skip part of the handshake. The keys for that
    // are only in memory and change every few hours.
    config.ticketer = aws_lc_rs::Ticketer::new().map_err(io::Error::other)?;
    Ok(config)
}

/// The time in which a certificate is valid. It is at a fixed place in its
/// structure, so this only has to step over what comes before it.
fn validity(der: &[u8]) -> Option<(i64, i64)> {
    const SEQUENCE: u8 = 0x30;
    const VERSION: u8 = 0xa0;
    let (tag, certificate, _) = element(der)?;
    let (inner_tag, mut rest, _) = element(certificate)?;
    if (tag, inner_tag) != (SEQUENCE, SEQUENCE) {
        return None;
    }
    if rest.first() == Some(&VERSION) {
        rest = element(rest)?.2;
    }
    // The serial number, the algorithm and the issuer.
    for _ in 0..3 {
        rest = element(rest)?.2;
    }
    let (_, validity, _) = element(rest)?;
    let (from_tag, from, rest) = element(validity)?;
    let (until_tag, until, _) = element(rest)?;
    Some((time(from_tag, from)?, time(until_tag, until)?))
}

/// Splits off the first element: its tag, its contents and what follows.
fn element(der: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = der.split_first()?;
    let (&first, mut rest) = rest.split_first()?;
    let mut len = usize::from(first);
    if first & 0x80 != 0 {
        let count = usize::from(first & 0x7f);
        if count > 4 {
            return None;
        }
        let (bytes, after) = rest.split_at_checked(count)?;
        len = bytes.iter().fold(0, |n, b| (n << 8) | usize::from(*b));
        rest = after;
    }
    let (contents, after) = rest.split_at_checked(len)?;
    Some((tag, contents, after))
}

/// `YYMMDDHHMMSSZ`, or with a four-digit year.
fn time(tag: u8, text: &[u8]) -> Option<i64> {
    let mut numbers = [0; 7];
    let digits = text.strip_suffix(b"Z")?;
    let (year_len, short) = match tag {
        0x17 => (2, true),
        0x18 => (4, false),
        _ => return None,
    };
    if digits.len() != year_len + 10 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let number = |digits: &[u8]| digits.iter().fold(0, |n, d| n * 10 + i64::from(d - b'0'));
    let (year, rest) = digits.split_at(year_len);
    numbers[0] = number(year);
    if short {
        numbers[0] += if numbers[0] < 50 { 2000 } else { 1900 };
    }
    for (slot, pair) in numbers[1..].iter_mut().zip(rest.chunks(2)) {
        *slot = number(pair);
    }
    let [year, month, day, hour, minute, second, _] = numbers;
    ((1..=12).contains(&month) && (1..=31).contains(&day))
        .then(|| clock::seconds([year, month, day], [hour, minute, second]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(
            time(0x17, b"261223215104Z").map(clock::format).as_deref(),
            Some("2026-12-23T21:51:04Z")
        );
        assert_eq!(
            time(0x18, b"20510102030405Z").map(clock::format).as_deref(),
            Some("2051-01-02T03:04:05Z")
        );
        for bad in [
            &b""[..],
            b"Z",
            b"2612232151Z",
            b"26122321510xZ",
            b"269923215104Z",
        ] {
            assert_eq!(time(0x17, bad), None);
        }
    }

    #[test]
    fn damaged_structures_do_not_panic() {
        for bad in [
            &b""[..],
            b"\x30",
            b"\x30\x84\xff\xff\xff\xff",
            b"\x30\x89\x01",
            b"\x30\x05\x30\x03\x02\x01\x01",
        ] {
            assert_eq!(validity(bad), None);
        }
    }
}
