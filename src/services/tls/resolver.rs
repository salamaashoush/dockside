//! `rustls::ResolvesServerCert` implementation that lazy-mints leaf certs
//! per SNI host out of the local CA. Caches issued certs in an LRU keyed
//! by hostname so repeated handshakes skip the keygen+sign cost.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result};
use parking_lot::Mutex;
use rustls::crypto::CryptoProvider;
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;

use super::ca::LocalCa;

const CACHE_LIMIT: usize = 256;

#[derive(Debug)]
pub struct DocksideCertResolver {
  ca: Arc<LocalCa>,
  provider: Arc<CryptoProvider>,
  cache: Mutex<HashMap<String, Arc<CertifiedKey>>>,
  /// FIFO insertion order so we can evict the oldest entry when the LRU is full.
  insertion_order: Mutex<Vec<String>>,
  suffix: Arc<str>,
}

impl DocksideCertResolver {
  pub fn new(ca: Arc<LocalCa>, suffix: Arc<str>) -> Self {
    let provider = Arc::new(default_provider());
    Self {
      ca,
      provider,
      cache: Mutex::new(HashMap::new()),
      insertion_order: Mutex::new(Vec::new()),
      suffix,
    }
  }

  fn issue(&self, dns_name: &str) -> Result<Arc<CertifiedKey>> {
    let leaf = self.ca.issue_leaf(dns_name).context("issue leaf cert")?;
    let cert_der = parse_cert_chain(&leaf.cert_pem).context("parse leaf cert PEM")?;
    let key_der = parse_private_key(&leaf.key_pem).context("parse leaf key PEM")?;
    let certified = CertifiedKey::from_der(cert_der, key_der, &self.provider).context("build CertifiedKey")?;
    Ok(Arc::new(certified))
  }

  fn cached_or_issue(&self, dns_name: &str) -> Option<Arc<CertifiedKey>> {
    {
      let cache = self.cache.lock();
      if let Some(ck) = cache.get(dns_name) {
        return Some(ck.clone());
      }
    }
    match self.issue(dns_name) {
      Ok(ck) => {
        let mut cache = self.cache.lock();
        let mut order = self.insertion_order.lock();
        if cache.len() >= CACHE_LIMIT
          && let Some(oldest) = order.first().cloned()
        {
          cache.remove(&oldest);
          order.remove(0);
        }
        cache.insert(dns_name.to_string(), ck.clone());
        order.push(dns_name.to_string());
        Some(ck)
      }
      Err(e) => {
        tracing::warn!("tls: failed to issue leaf for {dns_name}: {e}");
        None
      }
    }
  }
}

impl ResolvesServerCert for DocksideCertResolver {
  fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
    let host = client_hello.server_name()?.to_ascii_lowercase();
    // Only mint inside our zone. Off-zone SNIs get None → handshake fails.
    let suffix_no_dot = self.suffix.trim_end_matches('.');
    if !in_zone(&host, suffix_no_dot) {
      return None;
    }
    self.cached_or_issue(&host)
  }
}

fn parse_cert_chain(pem: &str) -> Result<Vec<CertificateDer<'static>>> {
  let chain = CertificateDer::pem_slice_iter(pem.as_bytes())
    .collect::<Result<Vec<_>, _>>()
    .context("reading certificate PEM")?;
  anyhow::ensure!(!chain.is_empty(), "no certificates found in PEM");
  Ok(chain)
}

fn parse_private_key(pem: &str) -> Result<PrivateKeyDer<'static>> {
  PrivateKeyDer::from_pem_slice(pem.as_bytes()).context("reading private key PEM")
}

/// Whether `host` is `zone` itself or a name below it.
fn in_zone(host: &str, zone: &str) -> bool {
  host
    .strip_suffix(zone)
    .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('.'))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_names_inside_the_zone_match() {
    assert!(in_zone("web.dockside.test", "dockside.test"));
    assert!(in_zone("dockside.test", "dockside.test"));
    assert!(!in_zone("evildockside.test", "dockside.test"));
    assert!(!in_zone("example.com", "dockside.test"));
  }

  #[test]
  fn generated_pem_becomes_a_usable_key_pair() {
    let generated = rcgen::generate_simple_self_signed(vec!["web.dockside.test".to_string()]).unwrap();
    let chain = parse_cert_chain(&generated.cert.pem()).unwrap();
    let key = parse_private_key(&generated.signing_key.serialize_pem()).unwrap();
    let certified = CertifiedKey::from_der(chain, key, &default_provider()).unwrap();
    assert!(certified.keys_match().is_ok());
  }

  #[test]
  fn malformed_pem_is_an_error() {
    assert!(parse_cert_chain("").is_err());
    assert!(parse_private_key("not a key").is_err());
  }
}
