// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the AUTHORITY the two endpoint members of a CloudWatchOmni domain are
//! announced on — `Domain.domainEndpointUrl` ("The HTTPS endpoint URL for accessing the
//! domain", required) and every `Domain.customEndpointUrls` entry ("Additional endpoint URLs
//! derived from the domain name") (`smithy_query(query="shape",shape="Domain")`). The model
//! fixes no hostname, so what is required of these members is the published form and that a
//! caller can OPEN them.
//!
//! The RULE this suite asserts: a URL an operation hands a caller to fetch later carries the
//! resource identity as the LEFTMOST host label over the ONE zone this service publishes its
//! domain endpoints in — a global zone, so the announced authority carries no Region, no port
//! and no path, and is the same for every domain and every request — and that authority is one
//! this emulator ANSWERS the domain at.
//!
//! The rows span what the rule generalises over: the address shapes a client reaches this
//! emulator at (an IPv4 literal with a port, the loopback name on another port, a bracketed
//! IPv6 literal, an address with no port, a second address of the interface), the form the
//! request carried its host in (a `Host` header, an absolute-form target, neither), a caller
//! that addressed a named host instead, and all three operations that report a domain. Every
//! assertion names its case and the actual value.

use crate::domain_endpoint_addressing::{
    reached_addresses, signed_parts, Omni, DOMAIN_ENDPOINT_ZONE, MODELLED_TARGET, REGION,
};

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::types::Domain;
use omni::state::DomainEndpointRoute;

/// The `host[:port]` and the path `url` carries, as a client dialling it reads them — taken
/// off the URL as written rather than through a parser that normalises the default port away,
/// because the published value is exactly what a client dials.
fn authority_and_path(case: &str, url: &str) -> (String, String) {
    let rest = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: both members are documented HTTPS endpoints, got {url:?}"));
    let (authority, path) = match rest.find('/') {
        Some(end) => (&rest[..end], &rest[end..]),
        None => (rest, ""),
    };
    (authority.to_string(), path.to_string())
}

/// Assert the rule over one reported `domain`: each member carries its own identity as the
/// leftmost label over `suffix` — the zone this service publishes its domain endpoints in —
/// and carries no port and no path.
fn assert_rooted_on_the_announced_suffix(case: &str, domain: &Domain, suffix: &str) {
    let name = domain
        .name
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: the reported domain carries no name"));
    let custom = domain.custom_endpoint_urls.clone().unwrap_or_default();
    assert_eq!(
        custom.len(),
        1,
        "case {case:?}: a domain carrying a name publishes exactly one custom endpoint, got \
         {custom:?}"
    );
    for (member, url, identity) in [
        (
            "domainEndpointUrl",
            domain.domain_endpoint_url.clone(),
            domain.domain_id.clone(),
        ),
        ("customEndpointUrls[0]", custom[0].clone(), name.clone()),
    ] {
        let (authority, path) = authority_and_path(case, &url);
        let expected = format!("{identity}.{suffix}");
        assert_eq!(
            authority, expected,
            "case {case:?}: {member} must be dialled at {expected:?} — the identity as the \
             leftmost label over the zone this service publishes its domain endpoints in — got \
             {authority:?} in {url:?}"
        );
        assert!(
            matches!(path.as_str(), "" | "/"),
            "case {case:?}: {member} addresses the root of its own host, got {path:?} in \
             {url:?}"
        );
        assert!(
            !authority.contains(':') && !authority.contains(REGION),
            "case {case:?}: {member} is a global endpoint dialled on the scheme's own port, so \
             it carries no port and no Region, got {url:?}"
        );
    }
}

/// RULE: the create, the read and the patch all announce both endpoint members as the
/// identity over the published zone, whatever shape the address this emulator was reached at
/// has and whichever way the request carried it.
#[tokio::test]
async fn every_announced_endpoint_is_rooted_on_the_published_zone() {
    // Rows pair the request's host (as a header, in an absolute-form target, or absent) with
    // the suffix its answer must therefore sit on — see [`reached_addresses`].
    for (case, host, uri, suffix) in reached_addresses() {
        // One emulator per row: an account holds at most one domain, so each row creates its
        // own.
        let omni = Omni::new();
        let parts = signed_parts(host, uri);
        let created = omni.create_domain(&parts, "omni-reached-address").await;
        assert_rooted_on_the_announced_suffix(&format!("{case} (CreateDomain)"), &created, &suffix);

        let fetched = omni.get_domain(&parts, &created.domain_id).await;
        assert_rooted_on_the_announced_suffix(&format!("{case} (GetDomain)"), &fetched, &suffix);

        let renamed = omni
            .rename_domain(&parts, &created.domain_id, "omni-reached-renamed")
            .await;
        assert_rooted_on_the_announced_suffix(&format!("{case} (UpdateDomain)"), &renamed, &suffix);
    }
}

/// RULE: the authority an endpoint is announced on is one this emulator ANSWERS the domain at
/// — the announced host reads back to the identity it names, and a fetch carrying that host is
/// served that domain's page — whatever address the announcing request was reached at.
#[tokio::test]
async fn the_announced_authority_is_one_this_emulator_answers_the_domain_at() {
    for (case, host, uri, suffix) in reached_addresses() {
        let omni = Omni::new();
        let parts = signed_parts(host, uri);
        let created = omni.create_domain(&parts, "omni-suffix-reaches").await;
        let (authority, _path) = authority_and_path(case, &created.domain_endpoint_url);
        let announced = authority
            .split_once('.')
            .map(|(_label, suffix)| suffix.to_string())
            .unwrap_or_default();
        assert_eq!(
            announced, suffix,
            "case {case:?}: expected the suffix {suffix:?}, got {announced:?} in {authority:?}"
        );

        // The announced host reads back to the domain its label names, and the fetch a client
        // holding it sends — the host in a `Host` header, at the root of that host — is
        // answered that domain's page.
        let route = omni::state::domain_endpoint_host_route(&authority);
        assert_eq!(
            route,
            Some(DomainEndpointRoute::ByIdentityLabel(
                created.domain_id.as_str()
            )),
            "case {case:?}: the announced host must read back to {:?}, got {route:?}",
            created.domain_id
        );
        let (status, media_type, body) = omni.fetch_at_host("GET", &authority, "/").await;
        assert_eq!(
            status, 200,
            "case {case:?}: a fetch at {authority:?} answered {status}: {body:?}"
        );
        assert!(
            media_type.starts_with("text/html"),
            "case {case:?}: expected a web page at {authority:?}, got content-type {media_type:?}"
        );
        assert!(
            body.contains(&created.domain_id),
            "case {case:?}: expected the page at {authority:?} to state the stored domain, got \
             {body:?}"
        );
    }
}

/// RULE: the announced address is the SERVED address — a fetch of the URL exactly as the
/// create handed it out reaches the stored domain, for each member and whichever address the
/// creating request was reached at.
#[tokio::test]
async fn a_fetch_of_the_announced_url_as_handed_out_reaches_the_stored_domain() {
    // Rows differ along the address the creating request arrived at: the announced URL is the
    // same in each one, which is itself the rule.
    for (case, host) in [
        ("an IPv4 literal with a port", "127.0.0.1:9297"),
        ("the loopback name on another port", "localhost:19297"),
        ("an address with no port", "127.0.0.1"),
    ] {
        let omni = Omni::new();
        let parts = signed_parts(Some(host), MODELLED_TARGET);
        let created = omni.create_domain(&parts, "omni-fetch-announced").await;
        let custom = created
            .custom_endpoint_urls
            .clone()
            .unwrap_or_default()
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the create reports a custom endpoint"));
        for (member, url) in [
            ("domainEndpointUrl", created.domain_endpoint_url.clone()),
            ("customEndpointUrls[0]", custom),
        ] {
            assert!(
                url.ends_with(DOMAIN_ENDPOINT_ZONE),
                "case {case:?}: {member} must be announced in the published zone, got {url:?}"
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
            for stated in [created.domain_id.as_str(), REGION] {
                assert!(
                    body.contains(stated),
                    "case {case:?}: expected the page at {member} to state {stated:?}, got \
                     {body:?}"
                );
            }
        }
    }
}
