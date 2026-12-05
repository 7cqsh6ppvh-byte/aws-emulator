// SPDX-License-Identifier: CC0-1.0

//! WHERE this emulator announces a cache's address and its URLs.
//!
//! An endpoint a service publishes is an address a client DIALS, and a URL it hands back is
//! one the client FETCHES, so both have to lead back to this emulator. A name under
//! ElastiCache's own DNS zone resolves to nothing on the machine this emulator runs on — or,
//! worse, to genuine AWS infrastructure. A name this emulator COMPOSES is no better: a label
//! of its own on the loopback zone is a host no resolver on this machine answers, so a client
//! dialling it reaches nothing either (the same reading the workspace's open issues against
//! published `*.rds.localhost` and `*.vpce.localhost` names take).
//!
//! So what a cache publishes is an ADDRESS of the EMULATOR'S OWN:
//!
//! * the socket the core opened for the cache, where this emulator serves one
//!   ([`CacheClusterRecord::served_endpoint`]);
//! * otherwise an address of its OWN in the loopback block
//!   ([`announced_endpoint_address`]), derived from the NAME ElastiCache gives that endpoint —
//!   so a cluster's `.cfg` configuration endpoint, each of its nodes, and a group's `master.`
//!   / `replica.` / `clustercfg` endpoints each keep an identity of their own, distinct
//!   between resources and stable across reads, the way each node of a cache placed in a VPC
//!   is published at an address of its own
//!   (`cache_data_plane::own_node_address`);
//! * and, where this emulator is reached at something other than a loopback address — a host
//!   name an operator serves it under, a routable bind — the host it is reached at, which is
//!   the only address of this emulator a client of that deployment can dial.
//!
//! The client-download page is composed on that same endpoint.
//!
//! The base URL the emulator is reached at is read ONCE, when the cache is created
//! ([`CacheClusterRecord::announced_base`](crate::state::CacheClusterRecord::announced_base)),
//! and stored on the record, so every later read of that cache reports the same address — a
//! published address is stable for the life of the resource.

use ::sha2::{Digest, Sha256};

use ::service_common::data_plane_addressing as addressing;

/// The path AWS's own console serves the ElastiCache client-download page at, which
/// `CacheCluster$ClientDownloadLandingPage` ("the URL of the web page where you can
/// download the latest ElastiCache client library") names on that host.
///
/// What this emulator reports is that path on the endpoint IT is reached at
/// ([`client_download_landing_page`]): this emulator serves no web page at all, and what the
/// member must not be is a URL leading OUT of the emulated environment — a client that
/// follows it is answered by the endpoint it is already talking to.
const CLIENT_DOWNLOAD_PATH: &str = "/elasticache/home#client-download:";

/// The HOST this emulator answers at, for a process whose own endpoint is `served_base`
/// (`OperationContext::endpoint`): the host that base names, or the loopback address the core
/// binds its listeners on for an emulator that is served on no port at all.
#[must_use]
pub fn announced_host_of_base(served_base: &str) -> String {
    match addressing::served_endpoint_authority(served_base) {
        Some(authority) => addressing::host_only(&authority).to_string(),
        None => ::std::net::Ipv4Addr::LOCALHOST.to_string(),
    }
}

/// The address ONE endpoint this emulator opened no socket for is published at, for an
/// emulator reached at `served_base`: the endpoint's OWN address in the loopback block
/// ([`own_loopback_address`]) where that base names a loopback address, and the host the
/// emulator is reached at otherwise.
///
/// `endpoint_name` is the name ElastiCache gives this endpoint — the cluster's labels and
/// `.cfg`, a shard's `master.` / `replica.`, a sharded group's `clustercfg`, a node's own
/// label — composed by the record that publishes it. It is what makes the ADDRESS the
/// endpoint's own: two endpoints of one resource, and the endpoints of two resources of the
/// account, carry different names and so are published at different addresses, and the same
/// endpoint read twice is published at the same one.
///
/// The name itself is NOT published: a client dials what it is handed, and no resolver on
/// this machine answers a name of this service's own composing — which is why the identity
/// travels in the address instead. Where this emulator is reached under a host NAME or at a
/// routable address, it has no block of its own to carve an address out of, so what it
/// publishes is the one address of it a client of that deployment can dial.
#[must_use]
pub fn announced_endpoint_address(served_base: &str, endpoint_name: &str) -> String {
    let host = announced_host_of_base(served_base);
    match host.parse::<::std::net::IpAddr>() {
        Ok(::std::net::IpAddr::V4(address)) if address.is_loopback() => {
            own_loopback_address(endpoint_name)
        }
        _ => host,
    }
}

/// The address in the IPv4 loopback block that the endpoint named `endpoint_name` is
/// published at: `127.<a>.<b>.<c>`, derived from that name so it is the same on every read
/// and differs for every other endpoint.
///
/// RFC 1122 reserves `127.0.0.0/8` for host loopback, so every address here names the
/// interface the core binds its listeners on. The second octet is never zero: `127.0.x.y` is
/// the block a NODE of a cache this emulator serves is published at, derived from its own
/// socket's port (`cache_data_plane::own_node_address`), and these two readings must
/// not collide. The last octet is neither `0` nor `255`, which name a block rather than a
/// host.
 fn own_loopback_address(endpoint_name: &str) -> String {
    let digest = Sha256::digest(endpoint_name.as_bytes());
    let high = 1 + u32::from(digest[0]) % 127;
    let middle = u32::from(digest[1]);
    let low = 1 + u32::from(digest[2]) % 254;
    format!("127.{high}.{middle}.{low}")
}

/// The URL `CacheCluster$ClientDownloadLandingPage` reports: the client-download path
/// [`CLIENT_DOWNLOAD_PATH`] names, rooted at the endpoint this emulator is reached at rather
/// than at the AWS console's host.
///
/// `served_base` is the base URL this emulator serves its surface at, as the create that
/// stored the cluster was reached on; a cluster created on an emulator that is served on no
/// port at all reports the page on the loopback address, which is where its endpoints are
/// published too.
#[must_use]
pub fn client_download_landing_page(served_base: &str) -> String {
    let authority = addressing::served_endpoint_authority(served_base)
        .unwrap_or_else(|| ::std::net::Ipv4Addr::LOCALHOST.to_string());
    format!("https://{authority}{CLIENT_DOWNLOAD_PATH}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bases `OperationContext::endpoint` reports, and the host this emulator answers at
    /// for each: a loopback literal with a port, a name an operator serves this emulator
    /// under, a routable address, a bracketed IPv6 literal, an emulator served on no port at
    /// all, and a base in a zone AWS serves.
    const BASES: &[(&str, &str, &str)] = &[
        ("a loopback literal", "https://127.0.0.1:9297", "127.0.0.1"),
        (
            "a name of its own",
            "https://emulator.test:39355",
            "emulator.test",
        ),
        (
            "a routable address",
            "https://198.51.100.7:8443",
            "198.51.100.7",
        ),
        ("a bracketed IPv6 literal", "https://[::1]:8443", "[::1]"),
        (
            "an emulator served on no port",
            ::smithy_server_runtime::UNSERVED_URL_BASE,
            "127.0.0.1",
        ),
        (
            "a base in a zone AWS serves",
            "https://elasticache.us-west-2.amazonaws.com",
            "elasticache.us-west-2.amazonaws.com",
        ),
    ];

    /// RULE: the address a cache is published at is the host this emulator is reached at, with
    /// no label of this service's composed onto it — a name nothing resolves is no address.
    #[test]
    fn the_announced_host_is_the_one_this_emulator_answers_at() {
        for (case, base, expected) in BASES {
            let host = announced_host_of_base(base);
            assert_eq!(
                &host, expected,
                "case {case:?}: expected the host {expected:?}, got {host:?}"
            );
            assert!(
                addressing::is_host_shaped(&host),
                "case {case:?}: a published address must be host-shaped, got {host:?}"
            );
        }
    }

    /// RULE: an endpoint this emulator opened no socket for is published at an address of its
    /// own in the loopback block — one per endpoint NAME, so two endpoints of one resource and
    /// the endpoints of two resources differ, and the same endpoint reads back the same — and
    /// at the host this emulator is reached at where that host is not a loopback address.
    #[test]
    fn an_unserved_endpoint_is_published_at_an_address_of_its_own() {
        // The names ElastiCache gives the endpoints this service publishes: a cluster's
        // configuration endpoint, two nodes of that cluster, another cluster's, and a group's
        // three roles.
        let names = [
            "a cluster's configuration endpoint",
            "mem-1.cfg.us-west-2",
            "its first node",
            "mem-1-0001.us-west-2",
            "its second node",
            "mem-1-0002.us-west-2",
            "another cluster's configuration endpoint",
            "mem-2.cfg.us-west-2",
            "a shard's writer",
            "master.group-1.us-west-2",
            "a shard's reader",
            "replica.group-1.us-west-2",
            "a sharded group's configuration endpoint",
            "group-1.clustercfg.us-west-2",
        ];
        let mut published: Vec<(&str, String)> = Vec::new();
        for pair in names.chunks(2) {
            let (case, name) = (pair[0], pair[1]);
            let address = announced_endpoint_address("https://127.0.0.1:9297", name);
            let parsed: ::std::net::Ipv4Addr = address
                .parse()
                .unwrap_or_else(|_| panic!("case {case:?}: expected an address, got {address:?}"));
            assert!(
                parsed.is_loopback(),
                "case {case:?}: an unserved endpoint is published in the loopback block, got \
                 {address:?}"
            );
            let octets = parsed.octets();
            assert_ne!(
                octets[1], 0,
                "case {case:?}: 127.0.x.y is the block a served node's own address comes from, \
                 got {address:?}"
            );
            assert!(
                octets[3] != 0 && octets[3] != 255,
                "case {case:?}: the host octet names a host rather than a block, got {address:?}"
            );
            assert_eq!(
                announced_endpoint_address("https://127.0.0.1:9297", name),
                address,
                "case {case:?}: the same endpoint must read back the same address"
            );
            if let Some((other, taken)) = published.iter().find(|(_, taken)| *taken == address) {
                panic!(
                    "case {case:?}: {address} is already published by {other:?} ({taken})"
                );
            }
            published.push((case, address));
        }

        // Where this emulator is reached at something other than a loopback address, there is
        // no block of its own to carve: what it publishes is the one address of it a client of
        // that deployment can dial.
        for (case, base, expected) in BASES {
            if *expected == "127.0.0.1" {
                continue;
            }
            let address = announced_endpoint_address(base, "mem-1.cfg.us-west-2");
            assert_eq!(
                &address, expected,
                "case {case:?}: expected the host this emulator is reached at, got {address:?}"
            );
        }
    }

    /// RULE: the client-download page is a URL rooted at the endpoint this emulator is
    /// reached at, never one on a host of AWS's own.
    #[test]
    fn the_client_download_page_is_rooted_at_this_emulators_endpoint() {
        // The same axis as above: the page follows whatever base the emulator answers on.
        let rows: &[(&str, &str, &str)] = &[
            (
                "a loopback literal",
                "https://127.0.0.1:9297",
                "https://127.0.0.1:9297/elasticache/home#client-download:",
            ),
            (
                "a name of its own",
                "https://emulator.test:39355",
                "https://emulator.test:39355/elasticache/home#client-download:",
            ),
            (
                "a bracketed IPv6 literal",
                "https://[::1]:8443",
                "https://[::1]:8443/elasticache/home#client-download:",
            ),
            (
                "an emulator served on no port",
                ::smithy_server_runtime::UNSERVED_URL_BASE,
                "https://127.0.0.1/elasticache/home#client-download:",
            ),
        ];
        for (case, base, expected) in rows {
            let page = client_download_landing_page(base);
            assert_eq!(
                &page, expected,
                "case {case:?}: expected {expected:?}, got {page:?}"
            );
        }
    }
}
