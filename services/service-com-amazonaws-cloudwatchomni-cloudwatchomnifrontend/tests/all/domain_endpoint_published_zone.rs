// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the ZONE every CloudWatchOmni domain endpoint is published in.
//!
//! `Domain.domainEndpointUrl` is "The HTTPS endpoint URL for accessing the domain" (required)
//! and each `Domain.customEndpointUrls` entry is "Additional endpoint URLs derived from the
//! domain name" (`smithy_query(query="shape",shape="Domain")`): both are addresses a caller
//! OPENS, and the model fixes no hostname.
//!
//! The RULE this suite asserts: every operation that answers a `Domain` publishes each of
//! those members as `https://<identity>.<published zone>` — the identity as the LEFTMOST host
//! label (the domain's id for `domainEndpointUrl`, the domain's name for each
//! `customEndpointUrls` entry) over the ONE zone this service publishes its domain endpoints
//! in, which is global: no Region, no port, no path, and the same suffix for every domain,
//! every member, every operation and every request. And the published address is one this
//! emulator ANSWERS the domain at: a fetch carrying that host is served the stored domain's
//! page, while a host of the same shape naming a domain this emulator does not hold is not.
//!
//! The rows span what the rule generalises over: the identity shapes the two members carry
//! (the shortest and one of the longest `name` the model admits at 3-63 characters, plus the
//! minted `domainId`), the address and form the request reached this emulator at, the three
//! operations that report a domain, and the ways a client writes the announced host when it
//! dials it back. Every assertion names its case and the actual value.

use crate::domain_endpoint_addressing::{
    reached_addresses, signed_parts, Omni, DOMAIN_ENDPOINT_ZONE, MODELLED_TARGET, REGION,
};

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::types::Domain;

/// The two members a `Domain` publishes, as (member name, the URL, the identity whose label it
/// must carry).
fn published_endpoints(case: &str, domain: &Domain) -> Vec<(&'static str, String, String)> {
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
    vec![
        (
            "domainEndpointUrl",
            domain.domain_endpoint_url.clone(),
            domain.domain_id.clone(),
        ),
        (
            "customEndpointUrls[0]",
            custom.into_iter().next().unwrap_or_default(),
            name,
        ),
    ]
}

/// Assert the published form of both members of `domain`: the identity's label over the
/// published zone, and nothing else — no port, no path, no Region.
fn assert_published_form(case: &str, domain: &Domain) {
    for (member, url, identity) in published_endpoints(case, domain) {
        let expected = format!("https://{identity}.{DOMAIN_ENDPOINT_ZONE}");
        assert_eq!(
            url, expected,
            "case {case:?}: expected {member} {expected:?}, got {url:?}"
        );
        let dialled = url
            .strip_prefix("https://")
            .unwrap_or_else(|| panic!("case {case:?}: {member} is not an https URL, got {url:?}"));
        assert!(
            !dialled.contains(':') && !dialled.contains('/') && !dialled.contains(REGION),
            "case {case:?}: {member} is a global address dialled on the scheme's own port, so \
             it carries no port, no path and no Region, got {url:?}"
        );
    }
}

/// RULE: the create, the read and the patch publish both members in the one zone, for every
/// name shape a domain carries and whatever address the request reached this emulator at.
#[tokio::test]
async fn every_domain_answer_publishes_its_endpoints_in_the_one_zone() {
    // The model admits a `name` of 3 to 63 characters matching `^[a-z0-9]+(-[a-z0-9]+)*$`
    // (`smithy_query(query="shape",shape="Domain")`), so the rows carry the shortest, a
    // multi-segment one and one of the longest; each is paired with an address this emulator
    // was reached at (every form `reached_addresses` lists), which the published zone is
    // independent of.
    let names = [
        "omn".to_string(),
        "omni-published-zone".to_string(),
        format!("omni-{}", "q".repeat(58)),
    ];
    for (index, (case, host, uri, suffix)) in reached_addresses().into_iter().enumerate() {
        let name = names[index % names.len()].clone();
        assert_eq!(
            suffix, DOMAIN_ENDPOINT_ZONE,
            "case {case:?}: the published suffix is one zone, got {suffix:?}"
        );
        // One emulator per row: an account holds at most one domain.
        let omni = Omni::new();
        let parts = signed_parts(host, uri);

        let created = omni.create_domain(&parts, &name).await;
        assert_published_form(&format!("{case} as {name:?} (CreateDomain)"), &created);

        let read = omni.get_domain(&parts, &created.domain_id).await;
        assert_published_form(&format!("{case} as {name:?} (GetDomain)"), &read);

        let renamed_to = format!("{}-moved", &name[..name.len().min(40)]);
        let renamed = omni
            .rename_domain(&parts, &created.domain_id, &renamed_to)
            .await;
        assert_published_form(&format!("{case} renamed to {renamed_to:?} (UpdateDomain)"), &renamed);
        assert_eq!(
            renamed.domain_endpoint_url, created.domain_endpoint_url,
            "case {case:?}: a rename must leave the id-labelled endpoint where it was, got {:?}",
            renamed.domain_endpoint_url
        );
    }
}

/// RULE: the published address is the SERVED address — a credentialed fetch of either member,
/// written as a client dials it, renders the stored domain's page, and a host of the same
/// shape naming a domain this emulator does not hold renders none.
#[tokio::test]
async fn a_fetch_at_a_published_endpoint_is_served_the_stored_domain() {
    let omni = Omni::new();
    let parts = signed_parts(Some("127.0.0.1:9297"), MODELLED_TARGET);
    let created = omni.create_domain(&parts, "omni-zone-served").await;

    for (member, url, identity) in published_endpoints("the created domain", &created) {
        // The URL exactly as it was handed out.
        let (status, media_type, body) = omni.fetch("GET", &url).await;
        assert_eq!(
            status, 200,
            "case {member:?}: fetching {url:?} answered {status}: {body:?}"
        );
        assert!(
            media_type.starts_with("text/html"),
            "case {member:?}: expected a web page, got content-type {media_type:?}"
        );
        assert!(
            body.contains(&created.domain_id) && body.contains(REGION),
            "case {member:?}: expected the stored domain's page, got {body:?}"
        );

        // And the forms a client that RESOLVED that name sends: the host in a `Host` header,
        // on the port the emulator is listening on, with a trailing root dot, and in another
        // case — one name, however it is written.
        let announced = format!("{identity}.{DOMAIN_ENDPOINT_ZONE}");
        for (case, sent) in [
            ("the announced host", announced.clone()),
            ("the announced host on a dialled port", format!("{announced}:9297")),
            ("the announced host rooted", format!("{announced}.")),
            ("the announced host in upper case", announced.to_uppercase()),
        ] {
            let (status, _media_type, body) = omni.fetch_at_host("GET", &sent, "/").await;
            assert_eq!(
                status, 200,
                "case {member:?} at {case:?}: a fetch at {sent:?} answered {status}: {body:?}"
            );
            assert!(
                body.contains(&created.domain_id),
                "case {member:?} at {case:?}: expected the stored domain's page, got {body:?}"
            );
        }
    }

    // Rows differ along why the address names none of this emulator's domains: a label naming
    // another id, a label naming another name, the published zone with no label in front of
    // it, and a path below a published endpoint (which is one page at the root of its host).
    let id_host = format!("{}.{DOMAIN_ENDPOINT_ZONE}", created.domain_id);
    for (case, host, path) in [
        (
            "an id this emulator holds no domain under",
            format!("d-nothinghere.{DOMAIN_ENDPOINT_ZONE}"),
            "/",
        ),
        (
            "a name this emulator holds no domain under",
            format!("omni-nothing-here.{DOMAIN_ENDPOINT_ZONE}"),
            "/",
        ),
        (
            "the published zone with no identity label",
            DOMAIN_ENDPOINT_ZONE.to_string(),
            "/",
        ),
        ("a path below a published endpoint", id_host, "/auth/code"),
    ] {
        let (status, _media_type, body) = omni.fetch_at_host("GET", &host, path).await;
        assert_ne!(
            status, 200,
            "case {case:?}: a fetch at {host:?}{path} answered {status}: {body:?}"
        );
        assert!(
            !body.contains(REGION),
            "case {case:?}: expected no domain page at {host:?}{path}, got {body:?}"
        );
    }
}
