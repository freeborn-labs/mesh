use anyhow::{Context, Result, bail, ensure};
use rustls::RootCertStore;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::{fs::File, io::BufRead, io::BufReader, net::IpAddr, path::Path};

pub fn load_certificates(path: &Path) -> Result<Vec<CertificateDer<'static>>> {
    let file = File::open(path)?;
    let certificates = rustls_pemfile::certs(&mut BufReader::new(file))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if certificates.is_empty() {
        bail!("TLS certificate file is empty");
    }
    Ok(certificates)
}

pub fn trust_anchors(mut input: impl BufRead) -> Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    for item in rustls_pemfile::read_all(&mut input) {
        let rustls_pemfile::Item::X509Certificate(cert) = item? else {
            bail!("expected only certificates");
        };
        roots.add(cert)?;
    }
    ensure!(!roots.is_empty(), "empty trust set");
    Ok(roots)
}

pub fn load_private_key(path: &Path) -> Result<PrivateKeyDer<'static>> {
    let file = File::open(path)?;
    rustls_pemfile::private_key(&mut BufReader::new(file))?.context("TLS key file is empty")
}

pub fn is_private_or_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            address.is_private() || address.is_loopback() || address.is_link_local()
        }
        IpAddr::V6(address) => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
    }
}
