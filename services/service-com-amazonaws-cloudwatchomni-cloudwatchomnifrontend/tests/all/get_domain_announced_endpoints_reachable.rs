// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the READ path a client re-reads a domain's addresses from: the two
//! endpoint members `GetDomain` hands back — `Domain.domainEndpointUrl` ("The HTTPS endpoint
//! URL for accessing the domain", required) and every `Domain.customEndpointUrls` entry
//! ("Additional endpoint URLs derived from the domain name")
//! (`smithy_query(query="shape",shape="Domain")`). The model fixes no hostname, so what is
//! required of these members is that the caller holding them can OPEN them.
//!
//! The RULE this suite asserts: a URL an operation hands a caller to fetch later is rooted on
//! an authority THIS emulator answers on — exactly the `host[:port]` the request that reported
//! it was reached at, with nothing prepended and no name invented beneath it — and a fetch of
//! that URL, byte for byte as it was handed out, reaches the resource it names. The sibling
//! suites assert the composition of the members; this one closes the loop the read opens:
//! whatever `GetDomain` reports is dialled back, by the reader's own address, through the
//! inverse reader and through an actual fetch.
//!
//! The rows span what the rule generalises over: the address shapes a client reaches this
//! emulator at (an IPv4 literal with a port, the loopback name on another port, a bracketed
//! IPv6 literal, an address with no port, a second address of the interface), the form the
//! request carried that address in (a `Host` header, an absolute-form target), a caller that
//! addressed a named host instead (one of AWS's own, or any other name), and both members of
//! the reported envelope. Every assertion names its case and the actual value.

use crate::domain_endpoint_addressing::{signed_parts, Omni, MODELLED_TARGET, REGION};

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::state::DomainEndpointRoute;

/// The address the CREATE of each row is reached at — deliberately not any row's own reading
/// address, so a member the read reports on the reader's address cannot have been frozen by
/// the create.
const CREATING_ADDRESS: &str = "127.0.0.9:19297";

/// The address an emulator served on no port at all reports, which is what a caller that
/// addressed a NAMED host rather than this emulator's own endpoint is answered.
fn unserved_authority() -> String {
    smithy_server_runtime::UNSERVED_URL_BASE
        .split_once("://")
        .map_or(smithy_server_runtime::UNSERVED_URL_BASE, |(_, rest)| rest)
        .to_string()
}

/// The `host[:port]` and the path `url` carries, as a client dialling it reads them — taken off
/// the URL as written, because the published value is exactly what a client dials.
fn authority_and_path(case: &str, url: &str) -> (String, String) {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: {url:?} is not an https URL"));
    match rest.find('/') {
        Some(end) => (rest[..end].to_string(), rest[end..].to_string()),
        None => (rest.to_string(), "/".to_string()),
    }
}

/// RULE: every endpoint URL `GetDomain` reports is rooted on the authority the READ was
/// reached at — not a name beneath it, not a host AWS publishes — reads back to the domain it
/// names, and is answered when fetched exactly as it was handed out.
#[tokio::test]
async fn every_endpoint_the_read_hands_out_is_fetchable_at_the_readers_own_address() {
    let unserved = unserved_authority();
    // Rows pair the address the READ arrived on — in a header or in an absolute-form target —
    // with the authority its answer must therefore be dialled at.
    let rows: Vec<(&str, Option<&str>, &str, String)> = vec![
        (
            "an IPv4 literal with a port",
            Some("127.0.0.1:9297"),
            MODELLED_TARGET,
            "127.0.0.1:9297".to_string(),
        ),
        (
            "the loopback name on another port",
            Some("localhost:38975"),
            MODELLED_TARGET,
            "localhost:38975".to_string(),
        ),
        (
            "a bracketed IPv6 literal",
            Some("[::1]:443"),
            MODELLED_TARGET,
            "[::1]:443".to_string(),
        ),
        (
            "an address with no port",
            Some("127.0.0.1"),
            MODELLED_TARGET,
            "127.0.0.1".to_string(),
        ),
        (
            "another loopback address of the interface",
            Some("127.0.0.2:19297"),
            MODELLED_TARGET,
            "127.0.0.2:19297".to_string(),
        ),
        (
            "an absolute-form target and no header",
            None,
            "https://192.0.2.10:8443/service/CloudWatchOmniFrontend/operation/Unused",
            "192.0.2.10:8443".to_string(),
        ),
        // A request that addressed a NAMED host — one of AWS's own endpoints, or any other
        // name whose first label the front door reads a service out of — did not address this
        // emulator's own endpoint, so it is answered the one address this process answers on
        // rather than a host belonging to someone else.
        (
            "a caller that addressed one of AWS's own hosts",
            Some("cloudwatch-omni.us-west-2.amazonaws.com"),
            MODELLED_TARGET,
            unserved.clone(),
        ),
        (
            "a caller that addressed some other named host",
            Some("omni.endpoint.example.test:8443"),
            MODELLED_TARGET,
            unserved.clone(),
        ),
    ];

    for (case, host, uri, reached) in rows {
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

        for (member, url, expected_route) in [
            (
                "domainEndpointUrl",
                read.domain_endpoint_url.clone(),
                DomainEndpointRoute::ById(read.domain_id.as_str()),
            ),
            (
                "customEndpointUrls[0]",
                custom[0].clone(),
                DomainEndpointRoute::ByName(name.as_str()),
            ),
        ] {
            let (authority, _path) = authority_and_path(case, &url);
            // The announced authority is the one the READ was reached at, byte for byte: a
            // label in front of that address, or any other host, is a name nothing here
            // answers for.
            assert_eq!(
                authority, reached,
                "case {case:?}: {member} must be dialled at the address this read was reached \
                 at ({reached:?}), got {authority:?} in {url:?}"
            );
            for identity in [read.domain_id.as_str(), name.as_str()] {
                assert!(
                    !authority.contains(identity),
                    "case {case:?}: {member}'s authority must name no resource identity \
                     ({identity:?}), got {url:?}"
                );
            }

            // What is advertised is what is answered: the URL reads back to the domain it
            // names, and a fetch of it as handed out renders that domain's page.
            let route = omni::state::domain_endpoint_route(&url);
            assert_eq!(
                route,
                Some(expected_route),
                "case {case:?}: {member} must read back to {expected_route:?}, got {route:?} \
                 for {url:?}"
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

        // Both members are one domain's two addresses, so they share the one authority the
        // read was reached at.
        let (id_authority, _) = authority_and_path(case, &read.domain_endpoint_url);
        let (custom_authority, _) = authority_and_path(case, &custom[0]);
        assert_eq!(
            custom_authority, id_authority,
            "case {case:?}: both members must share one authority, got {id_authority:?} and \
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
    // repeat, so no read can be answered from a value another one left behind.
    let mut handed_out: Vec<(String, String)> = Vec::new();
    for (case, reader) in [
        ("another address of the interface", "127.0.0.2:9297"),
        ("the loopback name on another port", "localhost:38975"),
        ("the create's own address", CREATING_ADDRESS),
        ("the first reader's address again", "127.0.0.2:9297"),
    ] {
        let read = omni
            .get_domain(&signed_parts(Some(reader), MODELLED_TARGET), &created.domain_id)
            .await;
        let (authority, _path) = authority_and_path(case, &read.domain_endpoint_url);
        assert_eq!(
            authority, reader,
            "case {case:?}: the read must announce its own address ({reader:?}), got \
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
