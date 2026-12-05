// SPDX-License-Identifier: CC0-1.0

//! The TRANSPORT one served call arrived over, as an audit record states it: the protocol
//! version and the cipher suite its connection settled on, and the host the client itself
//! addressed.
//!
//! ONE reading for every service that records a call, beside the caller
//! ([`crate::management_events::recorded_caller`]) and the address the call came FROM
//! ([`crate::management_events::recorded_source_address`]), so two services recording a call
//! cannot state its transport two ways. It is read while the call is being SERVED and stored
//! on the record ([`crate::management_events::ServedApiCall::transport`]), so a later reader
//! of that record reports the recorded call's transport rather than its own.
//!
//! The VERSION and the SUITE are the endpoint's: this emulator's API is one TLS-terminated
//! listener whose configuration this process owns, and a handshake it answers settles on the
//! newest protocol version that listener offers and, among the suites both ends hold, the one
//! the listener itself prefers — so both are computed from the very provider every handshake
//! of this process is run with ([`crate::acm_certificate_termination::provider`]) rather than
//! left out of the record. It is the same reading the ADDRESS of a call that reached this
//! endpoint is made with: what the listener is decides what is reported for a connection the
//! core hands a handler nothing about.
//!
//! The HOST is the client's own claim, so it is read off the request and nothing else: an
//! audit consumer compares it against the endpoint it published, which only works if the
//! value is what the client wrote. It is the host ALONE — no scheme and no port — because
//! that is the part a published endpoint is compared by.

use std::sync::OnceLock;

/// What a record states about the transport ONE call arrived over.
///
/// The three facts CloudTrail's `tlsDetails` carries, in the form a record spells them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedTransport {
    /// The protocol version the connection settled on, as `TLSv1.<minor>`.
    pub tls_version: String,
    /// The name of the cipher suite it settled on.
    pub cipher_suite: String,
    /// The host the CLIENT addressed, taken from the request's `Host` header — host only.
    /// `None` for a request that named no host at all, which carries no such claim to
    /// report.
    pub client_provided_host_header: Option<String>,
}

/// The transport the call being served arrived over, or `None` where no handshake of this
/// process can be described at all — a record then states no transport rather than an empty
/// version and an empty suite.
///
/// Called while the call is being served, where the request is at hand; what it answers
/// belongs on the record of THAT call and on no other.
#[must_use]
pub fn recorded_transport(parts: &::http::request::Parts) -> Option<RecordedTransport> {
    let (tls_version, cipher_suite) = endpoint_handshake().clone()?;
    Some(RecordedTransport {
        tls_version,
        cipher_suite,
        client_provided_host_header: client_provided_host(parts),
    })
}

/// The host the client itself addressed: the `Host` header's own host, and — for a request
/// that named the authority in its target instead, as an absolute-form request line does —
/// the host of that authority.
///
/// The PORT is dropped: the member names the host a client addressed, which is what is
/// compared against a published endpoint's host.
#[must_use]
pub fn client_provided_host(parts: &::http::request::Parts) -> Option<String> {
    let stated = parts
        .headers
        .get(::http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .or_else(|| parts.uri.authority().map(|authority| authority.to_string()))?;
    let authority: ::http::uri::Authority = stated.parse().ok()?;
    let host = authority.host();
    (!host.is_empty()).then(|| host.to_string())
}

/// The protocol version and the cipher suite a handshake this emulator's endpoint answers
/// settles on, computed once: the configuration is the process's own and does not change
/// while it runs. `None` where no suite can be negotiated at all, which describes no
/// handshake.
///
/// The provider is the one the LISTENER's own configuration is built from: a server
/// configuration of this process is built by `rustls::ServerConfig::builder()`, which takes
/// the provider installed as this process's default, so that is the provider read here — and
/// the one this tree terminates its own handshakes with
/// ([`crate::acm_certificate_termination::provider`]) where no default is installed yet,
/// which is the same provider a listener then installs.
fn endpoint_handshake() -> &'static Option<(String, String)> {
    static HANDSHAKE: OnceLock<Option<(String, String)>> = OnceLock::new();
    HANDSHAKE.get_or_init(|| {
        let provider = ::rustls::crypto::CryptoProvider::get_default()
            .cloned()
            .unwrap_or_else(crate::acm_certificate_termination::provider);
        // The newest protocol version the listener's suites negotiate: a handshake settles
        // on the newest version both ends hold, and a current client holds every one of
        // these.
        let newest = provider
            .cipher_suites
            .iter()
            .map(protocol_version_code)
            .max()?;
        // … and, among the suites that negotiate it, the one the listener prefers: the
        // provider's list is in preference order, and the SERVER's preference decides.
        let preferred = provider
            .cipher_suites
            .iter()
            .find(|suite| protocol_version_code(suite) == newest)?;
        Some((protocol_version_name(newest), suite_name(preferred)))
    })
}

/// The registry code point of the protocol version `suite` negotiates.
fn protocol_version_code(suite: &::rustls::SupportedCipherSuite) -> u16 {
    u16::from(suite.version().version)
}

/// The name a record spells a protocol version with, from the version's own registry code
/// point.
///
/// The TLS protocol versions registry assigns TLS 1.`<minor>` the code point
/// `0x03<minor + 1>` — 0x0303 is TLS 1.2 and 0x0304 is TLS 1.3 — and a record spells that
/// version `TLSv1.<minor>`.
fn protocol_version_name(code: u16) -> String {
    format!("TLSv1.{}", (code & 0x00ff).saturating_sub(1))
}

/// The name a record spells `suite` with: the one spelling every reader of this tree reports
/// a negotiated suite by ([`crate::negotiated_cipher::cipher_name`]), and the library's own
/// name for a suite that table does not hold — which names the suite that was settled on
/// either way.
fn suite_name(suite: &::rustls::SupportedCipherSuite) -> String {
    crate::negotiated_cipher::cipher_name(suite.suite())
        .map_or_else(|| format!("{:?}", suite.suite()), ToString::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The request a case reads its transport off.
    fn request(host: Option<&str>, target: &str) -> ::http::request::Parts {
        let mut built = ::http::Request::builder().method("POST").uri(target);
        if let Some(host) = host {
            built = built.header(::http::header::HOST, host);
        }
        built
            .body(())
            .expect("the test request is well formed")
            .into_parts()
            .0
    }

    /// The host a record reports is the client's own claim, with the port dropped.
    #[test]
    fn the_reported_host_is_the_one_the_client_addressed_without_its_port() {
        // (case, the `Host` header the client wrote, the request target, the host reported)
        let rows: [(&str, Option<&str>, &str, Option<&str>); 7] = [
            (
                "a service endpoint's own name",
                Some("cloudtrail.us-east-1.amazonaws.com"),
                "/",
                Some("cloudtrail.us-east-1.amazonaws.com"),
            ),
            (
                "a name carrying the port the client dialled",
                Some("cloudtrail.us-east-1.amazonaws.com:9297"),
                "/",
                Some("cloudtrail.us-east-1.amazonaws.com"),
            ),
            (
                "an address literal with a port",
                Some("127.0.0.1:9297"),
                "/",
                Some("127.0.0.1"),
            ),
            (
                "an IPv6 literal with a port",
                Some("[::1]:9297"),
                "/",
                Some("[::1]"),
            ),
            (
                "a header padded with space",
                Some("  localhost:9297  "),
                "/",
                Some("localhost"),
            ),
            (
                "no header at all, the authority in the target",
                None,
                "https://cloudtrail.eu-west-1.amazonaws.com:443/",
                Some("cloudtrail.eu-west-1.amazonaws.com"),
            ),
            ("no host stated anywhere", None, "/", None),
        ];
        for (case, host, target, expected) in rows {
            let actual = client_provided_host(&request(host, target));
            assert_eq!(
                actual.as_deref(),
                expected,
                "case {case:?}: expected the host {expected:?}, got {actual:?}"
            );
        }
    }

    /// The version and the suite are the endpoint's own, in the forms a record spells them.
    #[test]
    fn the_endpoints_handshake_is_named_the_way_a_record_spells_it() {
        let (version, suite) = endpoint_handshake()
            .clone()
            .unwrap_or_else(|| panic!("this process can negotiate a handshake"));
        let minor: u32 = version
            .strip_prefix("TLSv1.")
            .and_then(|minor| minor.parse().ok())
            .unwrap_or_else(|| panic!("expected a TLSv1.<minor> version, got {version:?}"));
        assert!(
            minor >= 2,
            "expected the endpoint to negotiate TLS 1.2 or better, got {version:?}"
        );
        assert!(
            !suite.is_empty() && !suite.contains(char::is_whitespace),
            "expected the name of one negotiated suite, got {suite:?}"
        );
    }

    /// A version is named by its registry code point, over every version the registry
    /// assigns one to and one past the newest.
    #[test]
    fn a_version_is_named_by_its_registry_code_point() {
        for (code, expected) in [
            (0x0301_u16, "TLSv1.0"),
            (0x0302, "TLSv1.1"),
            (0x0303, "TLSv1.2"),
            (0x0304, "TLSv1.3"),
            (0x0305, "TLSv1.4"),
        ] {
            let actual = protocol_version_name(code);
            assert_eq!(
                actual, expected,
                "case {code:#06x}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
