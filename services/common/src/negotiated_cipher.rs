// SPDX-License-Identifier: CC0-1.0

//! The ONE spelling of the cipher suite a handshake of this process SETTLED on, for every
//! reader that reports one.
//!
//! Two surfaces report a negotiated suite — the `cipherSuite` of an audit record of a served
//! call ([`crate::recorded_transport`]) and the name a load balancer reports for a connection
//! its listener terminated — and both spell it the way the published cipher catalogues do, so
//! the table is stated once here rather than per service: two copies would name one handshake
//! two ways, and a reader that looks the name up in a catalogue would find only one of them.
//!
//! The spelling follows the protocol version, because that is how the registries and the
//! catalogues name them: a TLS 1.3 suite by the name the TLS cipher suites registry gives it
//! (`TLS_AES_128_GCM_SHA256`), and a TLS 1.2 suite by the name OpenSSL gives it
//! (`ECDHE-RSA-AES128-GCM-SHA256`).

/// How a negotiated `suite` is spelled, or `None` for a suite this table does not name —
/// nothing is reported for a suite that cannot be looked up rather than a spelling invented
/// for it.
#[must_use]
pub fn cipher_name(suite: ::rustls::CipherSuite) -> Option<&'static str> {
    CIPHER_NAMES
        .iter()
        .find(|(negotiated, _name)| *negotiated == suite)
        .map(|(_negotiated, name)| *name)
}

/// Every suite this emulator's TLS implementation can negotiate, each with the name the
/// published cipher catalogues spell it by (see the module docs for the two conventions).
const CIPHER_NAMES: &[(::rustls::CipherSuite, &str)] = &[
    (
        ::rustls::CipherSuite::TLS13_AES_128_GCM_SHA256,
        "TLS_AES_128_GCM_SHA256",
    ),
    (
        ::rustls::CipherSuite::TLS13_AES_256_GCM_SHA384,
        "TLS_AES_256_GCM_SHA384",
    ),
    (
        ::rustls::CipherSuite::TLS13_CHACHA20_POLY1305_SHA256,
        "TLS_CHACHA20_POLY1305_SHA256",
    ),
    (
        ::rustls::CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256,
        "ECDHE-ECDSA-AES128-GCM-SHA256",
    ),
    (
        ::rustls::CipherSuite::TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384,
        "ECDHE-ECDSA-AES256-GCM-SHA384",
    ),
    (
        ::rustls::CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256,
        "ECDHE-RSA-AES128-GCM-SHA256",
    ),
    (
        ::rustls::CipherSuite::TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384,
        "ECDHE-RSA-AES256-GCM-SHA384",
    ),
    (
        ::rustls::CipherSuite::TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256,
        "ECDHE-ECDSA-CHACHA20-POLY1305",
    ),
    (
        ::rustls::CipherSuite::TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256,
        "ECDHE-RSA-CHACHA20-POLY1305",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every suite the provider this tree runs its handshakes with offers has a name, and it
    /// is the name its own protocol version's convention gives it.
    #[test]
    fn every_negotiable_suite_is_named_by_its_versions_convention() {
        for suite in crate::acm_certificate_termination::provider()
            .cipher_suites
            .iter()
        {
            let named = cipher_name(suite.suite());
            let Some(named) = named else {
                panic!(
                    "case {:?}: every suite this process can negotiate must be named, got \
                     {named:?}",
                    suite.suite()
                );
            };
            let tls13 = suite.tls13().is_some();
            assert_eq!(
                named.starts_with("TLS_"),
                tls13,
                "case {named:?}: expected a TLS 1.3 suite to carry its registered name and a \
                 TLS 1.2 suite its OpenSSL name, got tls13={tls13}"
            );
        }
    }

    /// A suite outside the table is named by nothing rather than by a spelling invented for
    /// it.
    #[test]
    fn a_suite_the_table_does_not_hold_is_named_by_nothing() {
        // Rows the table holds none of: a suite with no forward secrecy, one with CBC, and
        // the null suite the registry opens with.
        for suite in [
            ::rustls::CipherSuite::TLS_RSA_WITH_AES_128_GCM_SHA256,
            ::rustls::CipherSuite::TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA,
            ::rustls::CipherSuite::TLS_NULL_WITH_NULL_NULL,
        ] {
            let named = cipher_name(suite);
            assert_eq!(
                named, None,
                "case {suite:?}: expected no name for a suite outside the table, got {named:?}"
            );
        }
    }
}
