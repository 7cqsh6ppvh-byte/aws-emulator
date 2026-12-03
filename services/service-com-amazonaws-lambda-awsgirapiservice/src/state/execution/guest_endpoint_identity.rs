// SPDX-License-Identifier: CC0-1.0

//! The TLS IDENTITY the API endpoint of this emulator answers a handshake with inside the
//! execution environment, and the trust anchor the environment's own TLS client verifies it
//! against.
//!
//! A client library the deployment package SHIPS brings its own HTTP stack: it resolves a
//! service's own endpoint host, opens a socket to it ([`super::guest_service_endpoint`]), runs
//! the TLS client itself and then VERIFIES THE NAME IT DIALLED against the certificate the
//! peer presented — the identity check of RFC 6125, which a client performs on the parsed
//! certificate whether the TLS library did it too. So the endpoint has to present a
//! certificate ISSUED FOR THE NAME the client asked for, or every such client refuses the
//! session it just negotiated.
//!
//! This module is that identity:
//!
//! * ONE certificate authority per process, generated on first use by the generator this tree
//!   mints certificates with. It certifies the names the endpoint is dialled by and serves
//!   none itself;
//! * a LEAF per server name, minted from that authority when a client asks for that name in
//!   its hello and held for the names asked for since — a real certificate, carrying the name
//!   as its subject and as the alternative name a client matches against, marked for server
//!   authentication. A client that asked for NO name (one that dialled an address rather than
//!   a name) is answered under the names of THIS MACHINE, which is the name such a client
//!   verifies;
//! * the authority's own certificate as the trust anchor, for the TLS client of this execution
//!   environment ([`super::guest_socket`]) — so the handshake a function's own library opens
//!   is verified against a certificate authority, as it is anywhere else, and the certificate
//!   it then reads back is the one that handshake received.
//!
//! The private keys are generated here, used for the handshake they belong to and never leave
//! this process: nothing writes one to a file, carries one in a response or renders one in a
//! log — the types below carry a `Debug` that reports how many names are held and nothing of
//! the keys.

use ::std::collections::BTreeMap;
use ::std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ::rustls::server::{ClientHello, ResolvesServerCert};
use ::rustls::sign::CertifiedKey;
// The cryptographic provider every handshake this tree terminates is run with, stated once
// for the whole tree rather than picked again here.
use ::service_common::acm_certificate_termination::provider;

/// How many minted leaves are held at once: a function may dial several services, each under
/// its own regional and global endpoint host, and a library that reconnects asks for the same
/// name again. A name arriving once the set is full is still answered — its leaf is minted for
/// that handshake rather than held — so the memory one process spends on them is bounded
/// however many names a run dials.
const MAX_HELD_NAMES: usize = 64;

/// The names a certificate covers for a client that asked for NONE: this machine's own, which
/// is what a client that dialled the address a service endpoint resolves to verifies against.
const NAMES_OF_THIS_MACHINE: &[&str] = &["localhost", "127.0.0.1", "::1"];

/// The subject common name the authority itself is issued under: it names the emulator's own
/// endpoint identity rather than any one service, because every service endpoint of this
/// process is certified by it.
const AUTHORITY_COMMON_NAME: &str = "aws emulator endpoint authority";

/// The TLS server configuration the API endpoint answers a handshake with, presenting a
/// certificate for the server name the client asked for.
///
/// Built once for this process and cloned: the authority behind it is one per process, so
/// every connection of every invocation is answered under the same trust anchor. `None` when
/// this process could generate no key pair at all, and then a client that dialled TLS is
/// dropped rather than answered in the clear.
#[must_use]
pub fn presented() -> Option<Arc<::rustls::ServerConfig>> {
    static HELD: OnceLock<Option<Arc<::rustls::ServerConfig>>> = OnceLock::new();
    HELD.get_or_init(|| {
        let authority = authority()?;
        let config = ::rustls::ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .ok()?
            .with_no_client_auth()
            .with_cert_resolver(authority);
        Some(Arc::new(config))
    })
    .clone()
}

/// The certificate authority every leaf the endpoint presents is issued by, as the trust
/// anchor a client verifies the chain against.
///
/// `None` for a process that could generate none, which is a process whose endpoint answers no
/// handshake either.
#[must_use]
pub fn trust_anchor() -> Option<::rustls::pki_types::CertificateDer<'static>> {
    Some(authority()?.certificate.der().clone())
}

/// The one authority of this process, generated on first use.
fn authority() -> Option<Arc<EndpointAuthority>> {
    static HELD: OnceLock<Option<Arc<EndpointAuthority>>> = OnceLock::new();
    HELD.get_or_init(|| EndpointAuthority::generated().map(Arc::new))
        .clone()
}

/// The authority that certifies the names this emulator's API endpoint is dialled by, and the
/// leaves it has minted so far.
struct EndpointAuthority {
    /// The authority's own certificate, which is the trust anchor a client verifies against.
    certificate: ::rcgen::Certificate,
    /// The key that signs a leaf with it.
    key: ::rcgen::KeyPair,
    /// The leaves minted so far, by the name they were minted for.
    minted: Mutex<BTreeMap<String, Arc<CertifiedKey>>>,
}

/// Written by hand rather than derived: the authority holds a private key, and a derived
/// rendering would put it in every log line that printed the value. What is diagnosable is how
/// many names are held.
impl ::std::fmt::Debug for EndpointAuthority {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("EndpointAuthority")
            .field("held", &self.held().len())
            .finish_non_exhaustive()
    }
}

impl EndpointAuthority {
    /// A fresh authority: a self-signed certificate marked as a certificate authority, with
    /// the key usages a certificate authority signs certificates with, and no alternative name
    /// of its own.
    fn generated() -> Option<Self> {
        let key = ::rcgen::KeyPair::generate().ok()?;
        let mut params = ::rcgen::CertificateParams::new(Vec::<String>::new()).ok()?;
        let mut subject = ::rcgen::DistinguishedName::new();
        subject.push(::rcgen::DnType::CommonName, AUTHORITY_COMMON_NAME);
        params.distinguished_name = subject;
        params.is_ca = ::rcgen::IsCa::Ca(::rcgen::BasicConstraints::Unconstrained);
        params.key_usages = vec![
            ::rcgen::KeyUsagePurpose::KeyCertSign,
            ::rcgen::KeyUsagePurpose::CrlSign,
            ::rcgen::KeyUsagePurpose::DigitalSignature,
        ];
        let certificate = params.self_signed(&key).ok()?;
        Some(Self {
            certificate,
            key,
            minted: Mutex::new(BTreeMap::new()),
        })
    }

    /// The certificate and key the endpoint presents for the name a client asked for, minting
    /// one for a name it has none for yet.
    fn for_the_name(&self, asked_for: Option<&str>) -> Option<Arc<CertifiedKey>> {
        let names: Vec<String> = match asked_for.map(str::trim).filter(|name| !name.is_empty()) {
            Some(name) => vec![name.to_ascii_lowercase()],
            None => NAMES_OF_THIS_MACHINE
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
        };
        let held_under = names.join(",");
        if let Some(held) = self.held().get(&held_under) {
            return Some(Arc::clone(held));
        }
        let minted = Arc::new(self.mint(&names)?);
        let mut held = self.held();
        if held.len() < MAX_HELD_NAMES {
            held.insert(held_under, Arc::clone(&minted));
        }
        Some(minted)
    }

    /// A leaf certificate for `names`, signed by this authority, with the key that answers the
    /// handshake it is presented in.
    ///
    /// The names are the certificate's alternative names — which is where a client that
    /// verifies the host it dialled looks — and the first of them is its subject common name.
    fn mint(&self, names: &[String]) -> Option<CertifiedKey> {
        let key = ::rcgen::KeyPair::generate().ok()?;
        let mut params = ::rcgen::CertificateParams::new(names.to_vec()).ok()?;
        let mut subject = ::rcgen::DistinguishedName::new();
        subject.push(::rcgen::DnType::CommonName, names.first()?.clone());
        params.distinguished_name = subject;
        params.is_ca = ::rcgen::IsCa::ExplicitNoCa;
        params.use_authority_key_identifier_extension = true;
        params.key_usages = vec![
            ::rcgen::KeyUsagePurpose::DigitalSignature,
            ::rcgen::KeyUsagePurpose::KeyEncipherment,
        ];
        // A SERVER certificate, which is the purpose a verifying client checks it was issued
        // for.
        params.extended_key_usages = vec![::rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let certificate = params
            .signed_by(&key, &self.certificate, &self.key)
            .ok()?;
        let signing = provider()
            .key_provider
            .load_private_key(::rustls::pki_types::PrivateKeyDer::Pkcs8(
                key.serialize_der().into(),
            ))
            .ok()?;
        Some(CertifiedKey::new(
            vec![certificate.der().clone()],
            signing,
        ))
    }

    /// The leaves held so far, under the lock that is never held while a handshake runs.
    fn held(&self) -> ::std::sync::MutexGuard<'_, BTreeMap<String, Arc<CertifiedKey>>> {
        self.minted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The endpoint presents the certificate for the name the `ClientHello` asked for (RFC 6066
/// §3), and the names of this machine for a client that asked for none.
impl ResolvesServerCert for EndpointAuthority {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.for_the_name(hello.server_name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the endpoint presents a certificate issued for the server name the client asked
    /// for, and one for this machine's own names when it asked for none — all issued by the
    /// one authority of this process.
    ///
    /// The rows differ along what the rule generalises over: a regional endpoint host, a
    /// global one, a host in another endpoint zone, the same host in another spelling, and no
    /// name at all.
    #[test]
    fn a_certificate_is_issued_for_the_name_the_client_asked_for() {
        let authority = authority().expect("the process can generate an authority");
        let rows: &[(&str, Option<&str>, &str)] = &[
            (
                "a regional endpoint host",
                Some("dynamodb.us-east-1.amazonaws.com"),
                "dynamodb.us-east-1.amazonaws.com",
            ),
            (
                "a global endpoint host",
                Some("iam.amazonaws.com"),
                "iam.amazonaws.com",
            ),
            (
                "the dual-stack zone",
                Some("dynamodb.us-east-1.api.aws"),
                "dynamodb.us-east-1.api.aws",
            ),
            (
                "the same host in capitals",
                Some("DynamoDB.US-East-1.amazonaws.com"),
                "dynamodb.us-east-1.amazonaws.com",
            ),
            ("no name at all", None, "localhost"),
        ];
        for (case, asked_for, expected) in rows {
            let presented = authority
                .for_the_name(*asked_for)
                .unwrap_or_else(|| panic!("case {case:?}: a certificate must be presented"));
            let leaf = presented
                .end_entity_cert()
                .unwrap_or_else(|error| panic!("case {case:?}: a leaf is presented: {error}"));
            let fields = super::super::guest_peer_certificate::fields_of(leaf)
                .unwrap_or_else(|| panic!("case {case:?}: the leaf must parse"));
            let covered: Vec<String> = fields["subjectAltName"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|entry| entry[1].as_str().map(str::to_string))
                .collect();
            assert!(
                covered.iter().any(|name| name == expected),
                "case {case:?}: expected a certificate covering {expected:?}, got {covered:?}"
            );
            assert_eq!(
                fields["issuer"],
                ::serde_json::json!([[["commonName", AUTHORITY_COMMON_NAME]]]),
                "case {case:?}: expected the one authority of this process as the issuer, got {}",
                fields["issuer"]
            );
        }
        // The same name asked for twice is answered with the same certificate: a library that
        // reconnects is not handed a fresh identity per connection.
        let first = authority
            .for_the_name(Some("sts.us-west-2.amazonaws.com"))
            .expect("a certificate");
        let again = authority
            .for_the_name(Some("sts.us-west-2.amazonaws.com"))
            .expect("a certificate");
        assert!(
            Arc::ptr_eq(&first, &again),
            "case a name asked for twice: expected the certificate to be held, got two"
        );
    }

    /// RULE: the authority's own certificate is the trust anchor of the chain it signs, and it
    /// serves no name itself.
    #[test]
    fn the_authority_is_the_trust_anchor_and_serves_no_name() {
        let anchor = trust_anchor().expect("the process can generate an authority");
        let fields = super::super::guest_peer_certificate::fields_of(&anchor)
            .expect("the authority's certificate must parse");
        assert_eq!(
            fields["subject"],
            ::serde_json::json!([[["commonName", AUTHORITY_COMMON_NAME]]]),
            "expected the authority's own subject, got {}",
            fields["subject"]
        );
        assert!(
            fields.get("subjectAltName").is_none(),
            "expected a certificate authority to serve no name of its own, got {}",
            fields["subjectAltName"]
        );
        assert!(
            presented().is_some(),
            "expected the endpoint to answer a handshake"
        );
    }
}
