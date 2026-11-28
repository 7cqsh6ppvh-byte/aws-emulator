// SPDX-License-Identifier: CC0-1.0

//! WHERE a listener the core opened for a resource of this service is PUBLISHED.
//!
//! An endpoint member the control plane publishes is an ADDRESS a client resolves and then
//! dials, so its host is the host the CORE says that resource's listener is dialable at — read
//! through the one shared reading of it
//! ([`::service_common::data_plane_addressing::listener_authority`], which reports a bind that
//! took every local address of the interface as loopback, and keeps an IPv6 literal's
//! brackets) — beside the port the core assigned that listener.
//!
//! Never the address the socket was BOUND on (`ResourceListener::host`): the two differ exactly
//! when the core took every address of its interface, where the bind address names no single
//! host a client can open a connection to. The register an IN-PROCESS client of this emulator
//! dials through records the dialable reading as well ([`super::dialable_plane`]), so a member
//! published from the bind address would be an authority neither end of the endpoint answers
//! at.
//!
//! The ONE place this service turns a listener into a published address, so an endpoint member
//! and the address the endpoint is reached at cannot drift apart: a resource's own engine
//! endpoint ([`super::open_engine_endpoint`], whose host every DB instance, DB cluster and
//! cluster-member envelope publishes) and a DB proxy's ([`super::proxy_endpoint`]) read it
//! alike.

use super::ServedEndpoint;

/// The address a control plane publishes for `listener`: see the module docs.
pub(crate) fn published_listener_address(
    listener: &::emulator_server::ResourceListener,
) -> ServedEndpoint {
    published_address_of(
        &::service_common::data_plane_addressing::listener_authority(listener),
        listener.port(),
    )
}

/// [`published_listener_address`] read off the `authority` the core reported for a listener:
/// its HOST, which is the member a control plane publishes, and the port that authority
/// carries — `assigned_port`, the port the core assigned the listener, for an authority
/// carrying none.
///
/// Split from the listener so the reading is stated once and can be read on its own.
fn published_address_of(authority: &str, assigned_port: u16) -> ServedEndpoint {
    ServedEndpoint {
        host: ::service_common::data_plane_addressing::host_only(authority).to_string(),
        port: ::service_common::data_plane_addressing::addressed_port(Some(authority))
            .unwrap_or_else(|| i32::from(assigned_port)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the address this service publishes for a listener is read off the authority the
    /// CORE says that listener is dialable at — its host, and the port that authority carries —
    /// so the published pair is the pair a client opens a connection to and never an interface
    /// no connection would be accepted at.
    #[test]
    fn a_published_address_is_the_host_and_port_of_the_dialable_authority() {
        // The rows span the forms the core's reading of a listener takes: the loopback address
        // it binds by default, the loopback it reports a bind that took every address of the
        // interface as, an IPv6 literal (which keeps the brackets its own colons live in), an
        // address the operator exposed the port on, the reserved loopback NAME, and an
        // authority carrying no port at all, where the port the core assigned is the pair's.
        let rows: &[(&str, &str, u16, &str, i32)] = &[
            ("the interface the core binds by default", "127.0.0.1:38189", 38189, "127.0.0.1", 38189),
            ("the loopback a wildcard bind is dialable at", "127.0.0.1:44367", 44367, "127.0.0.1", 44367),
            ("an IPv6 loopback", "[::1]:38190", 38190, "[::1]", 38190),
            ("another port of that same address", "[::1]:3306", 3306, "[::1]", 3306),
            ("an address the port was exposed on", "10.4.1.9:5432", 5432, "10.4.1.9", 5432),
            ("the reserved loopback name", "localhost:37833", 37833, "localhost", 37833),
            ("an authority carrying no port", "127.0.0.1", 40000, "127.0.0.1", 40000),
        ];
        for (case, authority, assigned_port, host, port) in rows {
            let published = published_address_of(authority, *assigned_port);
            assert_eq!(
                (published.host.as_str(), published.port),
                (*host, *port),
                "case {case:?}: expected the address {host}:{port} read off {authority:?}, got \
                 {published:?}"
            );
            assert!(
                !published.host.contains(':') || published.host.contains("::"),
                "case {case:?}: a published host carries no port of its own, got {:?}",
                published.host
            );
        }
    }
}
