// SPDX-License-Identifier: CC0-1.0

//! The routability of the IP address range an access source names, driven end-to-end over
//! this service's own `restJson1` wire through the parent suite's emulator.
//!
//! The rule, asserted over a table that spans the class rather than one recorded shape:
//! `CreateAccessSource` refuses a `cidr` that holds no address routable on the public
//! Internet — every address of it reserved for private or local use, or not a unicast address
//! of a host at all — with the modelled `ValidationException` (HTTP 400) in this service's own
//! wording, and it decides that refusal from the request's own members, BEFORE it resolves the
//! `dnsViewId` against the store. A range that holds any routable address, including one that
//! merely overlaps a reserved block and including the documentation space, is stored and
//! reported back.

use serde_json::{json, Value};

use super::{Emulator, REGION};

/// The message this service answers a range of only non-routable addresses with: fixed text
/// for the error class, so no part of it comes from the request.
const NON_ROUTABLE_MESSAGE: &str = "[GR-ERR00302] Provided CIDR only includes non-routable IPs";

/// Ranges that hold no routable address, one per block reserved for private or local use or
/// for something other than a host: "this network" (0.0.0.0/8), the three private-use blocks
/// (10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16), shared address space (100.64.0.0/10),
/// loopback (127.0.0.0/8), link-local (169.254.0.0/16), multicast (224.0.0.0/4), the space
/// reserved for future use including the limited broadcast address (240.0.0.0/4), and for
/// IPv6 the unspecified and loopback addresses, unique-local (fc00::/7), link-local unicast
/// (fe80::/10) and multicast (ff00::/8).
///
/// Each row differs from the next along what the rule generalises over: the family, the
/// block, and whether the range is the whole block, a narrower one inside it or a single
/// address of it.
const ONLY_NON_ROUTABLE: &[(&str, &str)] = &[
    ("the whole \"this network\" block", "0.0.0.0/8"),
    ("the unspecified address alone", "0.0.0.0/32"),
    ("the whole 10/8 private block", "10.0.0.0/8"),
    ("a block inside the 10/8 private block", "10.0.0.0/24"),
    ("the whole shared address space", "100.64.0.0/10"),
    ("the whole loopback block", "127.0.0.0/8"),
    ("one loopback address", "127.0.0.1/32"),
    ("the whole link-local block", "169.254.0.0/16"),
    ("one link-local address", "169.254.10.20/32"),
    ("a block inside the 172.16/12 private block", "172.20.0.0/14"),
    ("the whole 192.168/16 private block", "192.168.0.0/16"),
    ("one private host", "192.168.1.1/32"),
    ("the whole multicast block", "224.0.0.0/4"),
    ("a block inside multicast", "239.255.0.0/16"),
    ("the whole reserved-for-future-use block", "240.0.0.0/4"),
    ("the limited broadcast address", "255.255.255.255/32"),
    ("the IPv6 unspecified address", "::/128"),
    ("the IPv6 loopback address", "::1/128"),
    ("an IPv6 unique-local block", "fd00:1234::/32"),
    ("an IPv6 link-local block", "fe80::/64"),
    ("an IPv6 multicast block", "ff02::/16"),
];

/// Ranges that hold routable addresses: ordinary public blocks and hosts of both families;
/// the documentation blocks, which are ordinary global unicast space set aside for writing
/// about; a prefix one bit shorter than a reserved block's, which spans routable addresses as
/// well as reserved ones; a block just past a reserved one; and the widest range of a family,
/// which holds every address there is.
const HOLDS_ROUTABLE: &[(&str, &str)] = &[
    ("a public IPv4 block", "52.94.0.0/16"),
    ("one public IPv4 host", "9.9.9.9/32"),
    ("an IPv4 documentation block", "203.0.113.0/24"),
    ("another IPv4 documentation block", "192.0.2.0/24"),
    ("a prefix one bit wider than 10/8", "10.0.0.0/7"),
    ("a prefix one bit wider than loopback", "126.0.0.0/7"),
    ("a prefix one bit wider than link-local", "169.254.0.0/15"),
    ("a block just past the 172.16/12 private block", "172.32.0.0/12"),
    ("a block just past the shared address space", "100.128.0.0/10"),
    ("every IPv4 address", "0.0.0.0/0"),
    ("a public IPv6 block", "2600:1f18::/32"),
    ("the IPv6 documentation block", "2001:db8::/32"),
    ("one public IPv6 host", "2606:4700:4700::1111/128"),
    ("every IPv6 address", "::/0"),
];

impl Emulator {
    /// A DNS View to define access sources on.
    async fn routability_view(&self, name: &str) -> String {
        let resolver = self
            .create_resolver(json!({ "name": format!("{name}-resolver"), "regions": [REGION] }))
            .await;
        assert_eq!(
            resolver.status, 200,
            "case {name:?}: setup must mint a resolver, got {} with {}",
            resolver.status, resolver.body
        );
        let view = self
            .create_view(
                &resolver.text("id"),
                json!({ "name": format!("{name}-view") }),
            )
            .await;
        assert_eq!(
            view.status, 200,
            "case {name:?}: setup must mint a DNS view, got {} with {}",
            view.status, view.body
        );
        view.text("id")
    }

    async fn source_for(&self, view_id: &str, cidr: &str) -> super::Answer {
        self.call(
            "POST",
            "/access-sources",
            Some(json!({ "dnsViewId": view_id, "protocol": "DO53", "cidr": cidr })),
        )
        .await
    }
}

#[tokio::test]
async fn a_range_of_only_non_routable_addresses_is_refused_for_its_own_member() {
    let emulator = Emulator::new();
    let view_id = emulator.routability_view("routability").await;

    for (case, cidr) in ONLY_NON_ROUTABLE {
        let answer = emulator.source_for(&view_id, cidr).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?} ({cidr:?}): expected the modelled 400, got {} with {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_type, "ValidationException",
            "case {case:?} ({cidr:?}): expected the modelled error, got {:?}",
            answer.error_type
        );
        assert_eq!(
            answer.text("message"),
            NON_ROUTABLE_MESSAGE,
            "case {case:?} ({cidr:?}): expected this service's wording, got {:?}",
            answer.text("message")
        );
    }

    // A refused create persists nothing: the view still reports no access source at all.
    let listed = emulator
        .call("GET", &format!("/access-sources?dnsViewId={view_id}"), None)
        .await;
    assert_eq!(
        listed.status, 200,
        "expected the list to be served, got {} with {}",
        listed.status, listed.body
    );
    let held = listed
        .member("accessSources")
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        held.is_empty(),
        "expected a refused create to store nothing, got {held:?}"
    );
}

#[tokio::test]
async fn the_range_is_refused_before_the_dns_view_id_is_resolved() {
    let emulator = Emulator::new();

    // No view of this id was ever created, so the SAME request with a range this service can
    // store is the 404 for the view: the member-level refusal is decided first.
    let missing_view = "dnsv-ffffffffffff";
    for (case, cidr) in ONLY_NON_ROUTABLE {
        let answer = emulator.source_for(missing_view, cidr).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?} ({cidr:?}): expected the range to be refused ahead of the view, \
             got {} with {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.text("message"),
            NON_ROUTABLE_MESSAGE,
            "case {case:?} ({cidr:?}): expected this service's wording, got {:?}",
            answer.text("message")
        );
    }

    let routable = emulator.source_for(missing_view, "52.94.0.0/16").await;
    assert_eq!(
        routable.status, 404,
        "expected the unknown view to be the refusal once the range is storable, got {} with \
         {}",
        routable.status, routable.body
    );
    assert_eq!(
        routable.text("message"),
        format!("[GR-ERR00309] No DnsView found with the ID: {missing_view}"),
        "expected this service's not-found wording, got {:?}",
        routable.text("message")
    );
}

#[tokio::test]
async fn a_range_holding_routable_addresses_is_stored_and_reported_back() {
    let emulator = Emulator::new();
    let view_id = emulator.routability_view("routable").await;

    for (case, cidr) in HOLDS_ROUTABLE {
        let created = emulator.source_for(&view_id, cidr).await;
        assert_eq!(
            created.status, 200,
            "case {case:?} ({cidr:?}): expected the create to be served, got {} with {}",
            created.status, created.body
        );
        assert_eq!(
            created.text("cidr"),
            *cidr,
            "case {case:?}: expected the range as supplied, got {:?}",
            created.text("cidr")
        );

        // ROUND TRIP: the stored record reports the same range on a read.
        let id = created.text("id");
        let fetched = emulator
            .call("GET", &format!("/access-sources/{id}"), None)
            .await;
        assert_eq!(
            fetched.status, 200,
            "case {case:?} ({cidr:?}): expected the read to be served, got {} with {}",
            fetched.status, fetched.body
        );
        assert_eq!(
            fetched.text("cidr"),
            *cidr,
            "case {case:?}: expected the read to report the stored range, got {:?}",
            fetched.text("cidr")
        );
    }

    // A source naming no range at all is still the member's own default, not a refusal.
    let unnamed = emulator
        .call(
            "POST",
            "/access-sources",
            Some(json!({ "dnsViewId": view_id, "protocol": "DO53" })),
        )
        .await;
    assert_eq!(
        unnamed.status, 200,
        "expected a source naming no range to be served, got {} with {}",
        unnamed.status, unnamed.body
    );
    assert_eq!(
        unnamed.member("cidr"),
        &Value::String(String::new()),
        "expected the member's own default, got {:?}",
        unnamed.member("cidr")
    );
}
