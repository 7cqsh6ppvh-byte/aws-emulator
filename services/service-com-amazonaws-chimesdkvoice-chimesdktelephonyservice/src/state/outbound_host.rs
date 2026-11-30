// SPDX-License-Identifier: CC0-1.0

//! WHERE a Voice Connector's SIP traffic is ANNOUNCED: the one value every projection of a
//! connector reports as its `OutboundHostName`.
//!
//! `OutboundHostName` is "The outbound host name for the Voice Connector"
//! (`smithy_query(query="shape", shape="VoiceConnector")`): not a label a client displays
//! but a host it RESOLVES and then directs SIP traffic at. So it has to name a host THIS
//! emulator answers on. AWS publishes a connector's signalling host beneath its own Voice
//! Connector domain, and a client on the machine this emulator runs on resolves no such
//! name: announcing one sends that client off this process entirely, carrying whatever
//! credentials it holds, and in a sealed environment the lookup simply fails.
//!
//! The address announced is therefore the endpoint the creating request reached, in three
//! cases:
//!
//! * a request that reached the EMULATOR'S OWN endpoint comes from a client configured with
//!   that one endpoint and resolving nothing else, so the connector is announced there;
//! * a request that addressed some other host on an emulator that IS served on a port is
//!   announced that port's address — the one address this process answers on — so a
//!   connector minted by an in-process call of another service announces an address that
//!   caller can reach too;
//! * an emulator served on no port at all, or one reached at an address no hostname can
//!   carry, announces the loopback zone RFC 6761 reserves for the interface the core binds
//!   its listeners on ([`addressing::LOOPBACK_ZONE`]) — the only name left that leads back
//!   here.
//!
//! The value is a bare HOSTNAME: the authority's `:port` is dropped, because a SIP client
//! dials the name on the signalling port exactly as it does the name AWS publishes.
//!
//! The choice is made ONCE, when the connector is created, and persisted on the record
//! ([`super::VoiceConnectorRecord::outbound_host_name`]): the create answer, every
//! `GetVoiceConnector`, every `ListVoiceConnectors` element and every `UpdateVoiceConnector`
//! project that stored value, so a connector is announced at one stable address however it
//! is read.
//!
//! Nothing here opens a connection or resolves a name: both readings are taken off the
//! request's parts and the base URL the runtime reports for this emulator.

use ::service_common::data_plane_addressing as addressing;

/// The host a Voice Connector created by `parts` ANNOUNCES its outbound SIP traffic at,
/// which is what this service stores and reports as that connector's `OutboundHostName`.
///
/// See the module docs for the three cases. `parts` is the request that creates the
/// connector and `served_base` the base URL
/// [`::smithy_server_runtime::OperationContext::endpoint`] reports for this emulator.
#[must_use]
pub fn announced_outbound_host(parts: &::http::request::Parts, served_base: &str) -> String {
    let authority = addressing::reached_emulator_endpoint_of_parts(parts)
        .or_else(|| addressing::served_endpoint_authority(served_base))
        .unwrap_or_default();
    let host = addressing::host_only(&authority);
    if is_outbound_host(host) && !addressing::addresses_an_aws_endpoint(host) {
        return host.to_string();
    }
    addressing::LOOPBACK_ZONE.to_string()
}

/// Whether `value` is the bare hostname this member carries: dotted labels of letters,
/// digits and hyphens, with no port, no scheme, no path, no userinfo and none of the
/// brackets an IPv6 literal is written in — which is not a form a host handed to a resolver
/// or dialled by a SIP client can take.
#[must_use]
pub fn is_outbound_host(value: &str) -> bool {
    !value.is_empty()
        && value.split('.').all(|label| {
            !label.is_empty()
                && label
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The request parts a reading is taken off: a `Host` header and nothing else, which is
    /// the form a client on the wire sends.
    fn parts_addressed_to(host: &str) -> ::http::request::Parts {
        ::http::Request::builder()
            .method("POST")
            .uri("/voice-connectors")
            .header("host", host)
            .body(())
            .expect("a well-formed request")
            .into_parts()
            .0
    }

    /// RULE: the announced host is the address this emulator is reached at — the endpoint
    /// the request itself addressed when that is the emulator's own, else the address this
    /// process is served at — as a bare hostname, and the loopback zone wherever neither
    /// names a host this emulator can be dialled by.
    ///
    /// The rows span both readings and the forms each takes: a loopback literal with a port,
    /// a name with another port, a name with no port, a routable address, a bracketed IPv6
    /// literal (which no bare hostname can carry), the base of an emulator served on no port
    /// at all, and a request that addressed one of Amazon Web Services' own hosts.
    #[test]
    fn the_announced_host_is_the_address_this_emulator_is_reached_at() {
        let loopback = addressing::LOOPBACK_ZONE;
        // (case, the host the request addressed, the base this emulator is served at, the
        // host a connector is announced at)
        let rows: &[(&str, &str, &str, &str)] = &[
            (
                "a request that reached the emulator's own endpoint",
                "127.0.0.1:9297",
                "https://127.0.0.1:9297",
                "127.0.0.1",
            ),
            (
                "a request that reached it by a loopback name",
                "localhost:39355",
                "https://localhost:39355",
                "localhost",
            ),
            (
                "a request that addressed an AWS host on an emulator served at an address",
                "voice-chime.us-east-1.amazonaws.com",
                "https://127.0.0.1:9297",
                "127.0.0.1",
            ),
            (
                "an emulator served at a name with a port",
                "voice-chime.us-east-1.amazonaws.com",
                "https://emulator.test:39355",
                "emulator.test",
            ),
            (
                "an emulator served at a name with no port",
                "voice-chime.us-east-1.amazonaws.com",
                "https://emulator-host",
                "emulator-host",
            ),
            (
                "an emulator served at a routable address",
                "voice-chime.us-east-1.amazonaws.com",
                "https://198.51.100.7:8443",
                "198.51.100.7",
            ),
            (
                "an emulator served at a bracketed IPv6 literal",
                "voice-chime.us-east-1.amazonaws.com",
                "https://[::1]:8443",
                loopback,
            ),
            (
                "an emulator served on no port at all",
                "voice-chime.us-east-1.amazonaws.com",
                ::smithy_server_runtime::UNSERVED_URL_BASE,
                loopback,
            ),
            (
                "a request carrying no host at all",
                "",
                ::smithy_server_runtime::UNSERVED_URL_BASE,
                loopback,
            ),
        ];
        for (case, addressed, served_base, want) in rows {
            let announced = announced_outbound_host(&parts_addressed_to(addressed), served_base);
            assert_eq!(
                announced, *want,
                "case {case:?}: expected {want:?}, got {announced:?}"
            );
            assert!(
                is_outbound_host(&announced),
                "case {case:?}: {announced:?} must be a bare hostname"
            );
            assert!(
                !addressing::addresses_an_aws_endpoint(&announced),
                "case {case:?}: {announced:?} must name no host Amazon Web Services \
                 publishes its own endpoints at"
            );
            assert!(
                !announced.contains("chime.aws"),
                "case {case:?}: {announced:?} must name no zone of the real service's"
            );
        }
    }

    /// RULE: a bare hostname is what the member carries — anything carrying a port, a
    /// scheme, a path, userinfo or an IPv6 literal's brackets is not one.
    #[test]
    fn only_a_bare_hostname_is_an_outbound_host() {
        // (case, the value, whether it is a bare hostname)
        let rows: &[(&str, &str, bool)] = &[
            ("a loopback literal", "127.0.0.1", true),
            ("the loopback zone", "localhost", true),
            ("a hyphenated name", "emulator-host.internal", true),
            ("a host carrying a port", "127.0.0.1:9297", false),
            ("a URL", "https://127.0.0.1:9297", false),
            ("a host carrying a path", "127.0.0.1/sip", false),
            ("a host carrying userinfo", "user@127.0.0.1", false),
            ("a bracketed IPv6 literal", "[::1]", false),
            ("an empty label", "emulator..internal", false),
            ("nothing at all", "", false),
        ];
        for (case, value, want) in rows {
            let admitted = is_outbound_host(value);
            assert_eq!(
                admitted, *want,
                "case {case:?}: expected {want:?} for {value:?}, got {admitted:?}"
            );
        }
    }
}
