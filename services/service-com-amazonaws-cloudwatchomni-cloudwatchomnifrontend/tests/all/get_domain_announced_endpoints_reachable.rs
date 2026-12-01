// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the READ path a client re-reads a domain's addresses from: the two
//! endpoint members `GetDomain` hands back — `Domain.domainEndpointUrl` ("The HTTPS endpoint
//! URL for accessing the domain", required) and every `Domain.customEndpointUrls` entry
//! ("Additional endpoint URLs derived from the domain name")
//! (`smithy_query(query="shape",shape="Domain")`). The model fixes no hostname, so what is
//! required of these members is that the caller holding them can OPEN them.
//!
//! The RULE this suite asserts: a URL an operation hands a caller to fetch later carries the
//! resource identity as the leftmost host label over a suffix that leads back to THIS
//! emulator — the zone and port of the address the request that reported it arrived at — and a
//! fetch of that URL, byte for byte as it was handed out, reaches the resource it names. The
//! sibling suites assert the composition of the members; this one closes the loop the read
//! opens: whatever `GetDomain` reports is dialled back, by the reader's own address, through
//! the inverse reader and through an actual fetch.
//!
//! The rows span what the rule generalises over: the address shapes a client reaches this
//! emulator at (an IPv4 literal with a port, the loopback name on another port, a bracketed
//! IPv6 literal, an address with no port, a second address of the interface), the form the
//! request carried that address in (a `Host` header, an absolute-form target), a caller that
//! addressed a named host instead (one of AWS's own, or any other name), and both members of
//! the reported envelope. Every assertion names its case and the actual value.

use crate::domain_endpoint_addressing::{
    reached_addresses, signed_parts, Omni, MODELLED_TARGET, REGION,
};

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::state::DomainEndpointRoute;

/// The address the CREATE of each row is reached at — deliberately not any row's own reading
/// address, so a member the read reports on the reader's address cannot have been frozen by
/// the create.
const CREATING_ADDRESS: &str = "127.0.0.9:19297";

/// The `host[:port]` and the path `url` carries, as a client dialling it reads them — taken off
/// the URL as written, because the published value is exactly what a client dials.
fn authority_and_path(case: &str, url: &str) -> (String, String) {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: {url:?} is not an https URL"));
    match rest.find('/') {
        Some(end) => (rest[..end].to_string(), rest[end..].to_string()),
        None => (rest.to_string(), String::new()),
    }
}

/// RULE: every endpoint URL `GetDomain` reports carries its identity as the leftmost host
/// label over the suffix the READ was reached at, reads back to the domain it names, and is
/// answered when fetched exactly as it was handed out.
#[tokio::test]
async fn every_endpoint_the_read_hands_out_is_fetchable_at_the_readers_own_address() {
    // Rows pair the address the READ arrived on — in a header or in an absolute-form target —
    // with the suffix its answer must therefore be dialled at (see [`reached_addresses`]).
    for (case, host, uri, suffix) in reached_addresses() {
        // One emulator per row: an account holds at most one domain, so each row creates its
        // own — through an address no row reads at.
        let omni = Omni::new();
        let created = omni
            .create_domain(
                &signed_parts(Some(CREATING_ADDRESS), MODELLED_TARGET),
                "omni-read-reachable",
            )
            .await;

        let read = omni
            .get_domain(&signed_parts(host, uri), &created.domain_id)
            .await;
        let name = read
            .name
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: the read domain carries no name"));
        let custom = read.custom_endpoint_urls.clone().unwrap_or_default();
        assert_eq!(
            custom.len(),
            1,
            "case {case:?}: a domain carrying a name publishes exactly one custom endpoint, got \
             {custom:?}"
        );

        for (member, url, identity) in [
            (
                "domainEndpointUrl",
                read.domain_endpoint_url.clone(),
                read.domain_id.clone(),
            ),
            ("customEndpointUrls[0]", custom[0].clone(), name.clone()),
        ] {
            let (authority, path) = authority_and_path(case, &url);
            // The announced authority is the identity over the suffix the READ was reached
            // at: the label says which domain, and the suffix leads back to this emulator.
            let expected = format!("{identity}.{suffix}");
            assert_eq!(
                authority, expected,
                "case {case:?}: {member} must be dialled at {expected:?}, got {authority:?} in \
                 {url:?}"
            );
            assert!(
                matches!(path.as_str(), "" | "/"),
                "case {case:?}: {member} addresses the root of its own host, got {path:?} in \
                 {url:?}"
            );

            // What is advertised is what is answered: the URL's host reads back to the
            // identity it names, and a fetch of it as handed out renders that domain's page.
            let route = omni::state::domain_endpoint_host_route(&authority);
            assert_eq!(
                route,
                Some(DomainEndpointRoute::ByIdentityLabel(identity.as_str())),
                "case {case:?}: {member} must read back to the identity {identity:?}, got \
                 {route:?} for {url:?}"
            );
            let (status, media_type, body) = omni.fetch("GET", &url).await;
            assert_eq!(
                status, 200,
                "case {case:?}: fetching {member} at {url:?} answered {status}: {body:?}"
            );
            assert!(
                media_type.starts_with("text/html"),
                "case {case:?}: expected a web page at {member}, got content-type {media_type:?}"
            );
            for stated in [read.domain_id.as_str(), REGION] {
                assert!(
                    body.contains(stated),
                    "case {case:?}: expected the page at {member} to state {stated:?}, got \
                     {body:?}"
                );
            }
        }

        // Both members are one domain's two addresses, so they share the one suffix the read
        // was reached at.
        let (id_authority, _) = authority_and_path(case, &read.domain_endpoint_url);
        let (custom_authority, _) = authority_and_path(case, &custom[0]);
        assert_eq!(
            custom_authority.split_once('.').map(|(_, suffix)| suffix),
            id_authority.split_once('.').map(|(_, suffix)| suffix),
            "case {case:?}: both members must share one suffix, got {id_authority:?} and \
             {custom_authority:?}"
        );
    }
}

/// RULE: the read is a read — re-reading a domain through several addresses reports each
/// reader's own address and leaves the stored domain alone, so the addresses the first caller
/// was handed still reach it afterwards.
#[tokio::test]
async fn re_reading_through_several_addresses_keeps_every_handed_out_address_reachable() {
    let omni = Omni::new();
    let created = omni
        .create_domain(
            &signed_parts(Some(CREATING_ADDRESS), MODELLED_TARGET),
            "omni-read-again",
        )
        .await;

    // Rows differ along the address the reader is reached at, including the create's own and a
    // repeat, so no read can be answered from a value another one left behind. Each is paired
    // with the suffix its zone and port make.
    let mut handed_out: Vec<(String, String)> = Vec::new();
    for (case, reader, suffix) in [
        ("another address of the interface", "127.0.0.2:9297", "localhost:9297"),
        ("the loopback name on another port", "localhost:38975", "localhost:38975"),
        ("the create's own address", CREATING_ADDRESS, "localhost:19297"),
        ("the first reader's address again", "127.0.0.2:9297", "localhost:9297"),
    ] {
        let read = omni
            .get_domain(&signed_parts(Some(reader), MODELLED_TARGET), &created.domain_id)
            .await;
        let (authority, _path) = authority_and_path(case, &read.domain_endpoint_url);
        let expected = format!("{}.{suffix}", read.domain_id);
        assert_eq!(
            authority, expected,
            "case {case:?}: the read must announce its own address ({expected:?}), got \
             {authority:?} in {:?}",
            read.domain_endpoint_url
        );
        assert_eq!(
            (
                read.domain_id.as_str(),
                read.name.as_deref(),
                read.domain_arn.as_str(),
                read.status.as_str()
            ),
            (
                created.domain_id.as_str(),
                created.name.as_deref(),
                created.domain_arn.as_str(),
                created.status.as_str()
            ),
            "case {case:?}: a read changed the domain it reports, got {read:?}"
        );
        handed_out.push((case.to_string(), read.domain_endpoint_url.clone()));
    }

    // Every address any of those readers was handed still reaches the stored domain: the read
    // path hands out addresses that keep working, whichever reader minted them.
    for (case, url) in handed_out {
        let (status, _media_type, body) = omni.fetch("GET", &url).await;
        assert_eq!(
            status, 200,
            "case {case:?}: fetching {url:?} afterwards answered {status}: {body:?}"
        );
        assert!(
            body.contains(&created.domain_id),
            "case {case:?}: expected the page at {url:?} to state the stored domain, got {body:?}"
        );
    }
}
