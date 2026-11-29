// SPDX-License-Identifier: CC0-1.0

//! What `endpointConfiguration.portalDefaultDomainName` carries, on EVERY operation that
//! reports a portal: `CreatePortal`, `GetPortal`, `UpdatePortal` and `ListPortals`.
//!
//! The rule, one level above the recorded cases that filed the issue (a `CreatePortal` and the
//! `GetPortal`/`UpdatePortal`/`ListPortals` readers whose member was asserted by shape rather
//! than by value):
//!
//! > `EndpointConfigurationResponse$PortalDefaultDomainName` is "the portal default domain
//! > name. This domain name is generated and managed by API Gateway", `@required` and typed
//! > `__stringMin3Max256`
//! > (`smithy_query(query="shape",shape="EndpointConfigurationResponse")`). What a client does
//! > with it is RESOLVE it, write it in a `Host` header and point a CNAME or a Route 53 alias
//! > record at it, so the value is a DOMAIN NAME: dot-separated host labels, with no scheme,
//! > no userinfo, no `:port` and no path. The service GENERATES it from the portal's own id
//! > and the Region the portal lives in, in a zone this emulator may announce a name of its
//! > own in rather than in AWS's; it is settled ONCE, by the create, so every later reader
//! > reports that one name; and the service MANAGES what answers there, so the name is a host
//! > this emulator claims for that portal.
//!
//! The rows span what the rule generalises over: the Region the calls are signed for, the
//! endpoint the calls reach this emulator at (a loopback address with a port, the loopback
//! name with a port, an address with no port, one of AWS's own hosts), the
//! `EndpointConfigurationRequest` alternative the create names (API Gateway's default domain
//! and a domain the account brought with its certificate) and HOW MANY portals the account
//! holds when the collection is read — so a `ListPortals` page carries one row per portal and
//! each row carries its own name.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call_at_host, emulator};
use crate::portal_data_plane::{fetch, refused, FORBIDDEN, FORBIDDEN_MESSAGE};
use crate::portal_lifecycle::{
    assert_published_domain_name, portal_content, ANNOUNCED_LOOPBACK_NAME,
    PORTAL_DOMAIN_ID_PREFIX, PORTAL_DOMAIN_LABEL,
};

/// The status and sentence a portal's domain answers for a path the portal serves no page at
/// — the class the sibling data-plane suite (`portal_data_plane`) pins for a portal's own
/// `404`.
const NO_PAGE: u16 = 404;
const NO_PAGE_MESSAGE: &str = "Not Found";

/// One row: where the calls are addressed, the Region they are signed for, the domain
/// configuration the create names, and how many portals the row creates.
struct Row {
    case: &'static str,
    host: &'static str,
    region: &'static str,
    endpoint_configuration: fn(&str) -> Value,
    portals: usize,
}

/// API Gateway's own default domain: the alternative that brings no domain of the account's.
fn default_domain(_region: &str) -> Value {
    json!({ "none": {} })
}

/// A domain the account brought with the certificate that covers it: the other alternative,
/// which is reported beside the generated name and displaces nothing.
fn brought_domain(region: &str) -> Value {
    json!({
        "acmManaged": {
            "domainName": "developers.example.com",
            "certificateArn": format!(
                "arn:aws:acm:{region}:000000000000:certificate/\
                 11111111-2222-3333-4444-555555555555"
            )
        }
    })
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the recorded case: one portal on API Gateway's default domain, created \
                   through the emulator's loopback endpoint",
            host: "127.0.0.1:41887",
            region: "us-west-2",
            endpoint_configuration: default_domain,
            portals: 1,
        },
        Row {
            case: "two portals in another Region, read back as a collection",
            host: "localhost:9297",
            region: "eu-west-1",
            endpoint_configuration: default_domain,
            portals: 2,
        },
        Row {
            case: "a portal that brought a domain of its own, through an address with no port",
            host: "127.0.0.1",
            region: "ap-southeast-2",
            endpoint_configuration: brought_domain,
            portals: 1,
        },
        Row {
            case: "three portals created through one of AWS's own hosts",
            host: "apigateway.eu-north-1.amazonaws.com",
            region: "eu-north-1",
            endpoint_configuration: brought_domain,
            portals: 3,
        },
    ]
}

/// The `portalDefaultDomainName` a body reporting a portal carries, asserted to be reported at
/// all: the member is `@required` on `EndpointConfigurationResponse`.
fn reported_name(case: &str, source: &str, body: &Value) -> String {
    let endpoint = body
        .get("endpointConfiguration")
        .cloned()
        .unwrap_or(Value::Null);
    let name = as_str(&endpoint, "portalDefaultDomainName");
    assert!(
        !name.is_empty(),
        "case {case:?}: {source} must report a portalDefaultDomainName, got {body}"
    );
    name
}

/// Create one portal of `row` and answer `(its id, the created body)`.
async fn portal_of_row(emulator: &MultiServiceRouter, row: &Row, index: usize) -> (String, Value) {
    let case = row.case;
    let (status, created) = call_at_host(
        emulator,
        row.host,
        row.region,
        "POST",
        "/v2/portals",
        Some(json!({
            "authorization": { "none": {} },
            "endpointConfiguration": (row.endpoint_configuration)(row.region),
            "portalContent": portal_content(&format!("Generated Domain Portal {index}"))
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreatePortal, got {status} {created}"
    );
    (as_str(&created, "portalId"), created)
}

/// RULE: every operation that reports a portal reports the one name the service generated for
/// it — the portal's own id, the generated endpoint label, the portal's Region and the zone
/// this emulator announces in — and nothing of the address the site is dialled at.
#[tokio::test]
async fn every_reader_reports_the_generated_domain_name_of_the_portal() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let mut created_names: Vec<(String, String)> = Vec::new();

        for index in 0..row.portals {
            let (portal_id, created) = portal_of_row(&emulator, &row, index).await;
            let name = reported_name(case, "CreatePortal", &created);
            assert_published_domain_name(&format!("{case}: CreatePortal"), &name, &portal_id);
            // Generated from the portal's own id AND the Region the portal lives in: the whole
            // name follows from the resource, so a row signed for another Region cannot
            // report this one's name.
            assert_eq!(
                name,
                format!(
                    "{PORTAL_DOMAIN_ID_PREFIX}{portal_id}.{PORTAL_DOMAIN_LABEL}.{}.\
                     {ANNOUNCED_LOOPBACK_NAME}",
                    row.region
                ),
                "case {case:?}: expected the name generated from the portal's id and Region, \
                 got {created}"
            );
            // A domain the account brought is reported beside it and displaces nothing.
            let brought = created
                .get("endpointConfiguration")
                .and_then(|endpoint| endpoint.get("domainName"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let expected_brought = (row.endpoint_configuration)(row.region)
                .get("acmManaged")
                .and_then(|managed| managed.get("domainName"))
                .and_then(Value::as_str)
                .map(str::to_string);
            assert_eq!(
                brought, expected_brought,
                "case {case:?}: expected the domain the request brought, got {created}"
            );
            created_names.push((portal_id, name));
        }

        // Each portal has a name of its OWN: the id in the first label is what makes the
        // names of two portals of one account differ.
        for (portal_id, name) in &created_names {
            assert_eq!(
                created_names
                    .iter()
                    .filter(|(_, held)| held == name)
                    .count(),
                1,
                "case {case:?}: expected one portal per generated name, got {name:?} for \
                 {portal_id} among {created_names:?}"
            );
        }

        for (portal_id, name) in &created_names {
            // The reader a client that did not make the create uses.
            let (status, read) = call_at_host(
                &emulator,
                row.host,
                row.region,
                "GET",
                &format!("/v2/portals/{portal_id}"),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetPortal, got {status} {read}"
            );
            assert_eq!(
                &reported_name(case, "GetPortal", &read),
                name,
                "case {case:?}: expected GetPortal to report the generated name, got {read}"
            );

            // And the mutation answer of a patch, which is what a client that updates and
            // re-reads in one round trip stores. The member is the SERVICE's, so a patch that
            // rewrites the endpoint configuration around it carries it over.
            let (status, patched) = call_at_host(
                &emulator,
                row.host,
                row.region,
                "PATCH",
                &format!("/v2/portals/{portal_id}"),
                Some(json!({
                    "endpointConfiguration": { "none": {} },
                    "portalContent": portal_content("Patched Generated Domain Portal")
                })),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from UpdatePortal, got {status} {patched}"
            );
            assert_eq!(
                &reported_name(case, "UpdatePortal", &patched),
                name,
                "case {case:?}: expected UpdatePortal to carry the generated name over, got \
                 {patched}"
            );
        }

        // The collection reports one row per portal, each carrying that portal's own name.
        let (status, listed) =
            call_at_host(&emulator, row.host, row.region, "GET", "/v2/portals", None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListPortals, got {status} {listed}"
        );
        let items = listed
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            items.len(),
            row.portals,
            "case {case:?}: expected one summary per portal, got {listed}"
        );
        for (portal_id, name) in &created_names {
            let summary = items
                .iter()
                .find(|item| &as_str(item, "portalId") == portal_id)
                .cloned()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: ListPortals must report {portal_id}, got {listed}")
                });
            assert_eq!(
                &reported_name(case, "ListPortals", &summary),
                name,
                "case {case:?}: expected the generated name in the summary of {portal_id}, got \
                 {listed}"
            );
            assert_published_domain_name(&format!("{case}: ListPortals"), name, portal_id);
        }
    }
}

/// RULE's other half: the name the service generated is a host it MANAGES — a request
/// addressed to it reaches that portal's own site, which answers the refusal a portal with
/// nothing published earns rather than the front door's answer for a request no service
/// claimed.
#[tokio::test]
async fn the_generated_domain_name_is_a_host_this_service_claims() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let (portal_id, created) = portal_of_row(&emulator, &row, 0).await;
        let name = reported_name(case, "CreatePortal", &created);
        let page = fetch(&emulator, &name, "/").await;
        refused(
            &format!("{case}: {name} before any publish"),
            &page,
            FORBIDDEN,
            FORBIDDEN_MESSAGE,
        );
        // The same host with a path under it is that portal's too: a path the portal has no
        // page at is the portal data plane's own `404`, the answer the sibling data-plane
        // suite pins for that class, and never the front door's answer for a request no
        // service claimed (which `refused` rules out on every probe).
        let page = fetch(&emulator, &name, &format!("/{portal_id}/index.html")).await;
        refused(
            &format!("{case}: {name} under a path the portal has no page at"),
            &page,
            NO_PAGE,
            NO_PAGE_MESSAGE,
        );
    }
}
