// SPDX-License-Identifier: CC0-1.0

//! The default domain a portal publishes is a host THIS emulator claims for that portal.
//!
//! The rule, one level above the recorded case (one `CreatePortal` carrying an included
//! portal product, whose announced domain no listener of this emulator answered for):
//!
//! > `EndpointConfigurationResponse$PortalDefaultDomainName` is "the portal default domain
//! > name. This domain name is generated and managed by API Gateway"
//! > (`smithy_query(query="shape", shape="EndpointConfigurationResponse")`), so the service
//! > both GENERATES the value and MANAGES what answers there: the portal's own website is
//! > served on it. A client reads the member to address the portal's consumers at it, so the
//! > name this emulator announces is one it CLAIMS for that portal — a request addressed
//! > there is decided by THIS service, with the refusal a portal that has nothing live earns
//! > before a publish and that portal's own page once a publish has settled, and never with
//! > the front door's answer for a request no service claimed. A name in a zone no resolver
//! > of this machine answers would announce a host that answers nothing, so the name is
//! > minted in the zone this emulator answers in.
//!
//! The rows span what the rule generalises over: how many portal products the portal includes
//! (none, the one the recorded case carried, and two), the `EndpointConfiguration` the create
//! names (API Gateway's default domain and a domain the account brought with its
//! certificate), the Region the calls are signed for, and the endpoint the create was
//! addressed at (a loopback address with a port, a loopback name with a port, this service's
//! own AWS host).
//!
//! The second case is the one an emulator that can open NO socket for the portal takes —
//! what a host driving this emulator in process hands it: the member is the portal's own
//! generated name there too, because a NAME is what this member carries whether or not a
//! socket could be opened for the site, and that name is claimed for the portal just the
//! same.
//!
//! The sibling suites assert what the name answers (`portal_data_plane`), that the address is
//! dialable over a real connection (`portal_published_address`,
//! `announced_addresses_are_dialable`) and that every reader reports one value
//! (`portal_default_domain_name`). What is asserted HERE is the CLAIM: whatever form the
//! announcement takes, the announced value is a host this emulator decides requests for.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_apigatewayv2_apigatewayv2::state::{
    LOCAL_ENDPOINT_PREFIX, PORTAL_ENDPOINT_LABEL,
};

use crate::api_lifecycle::{as_str, call_at_host, emulator};
use crate::portal_data_plane::{
    fetch, fetch_path_until_served, refused, served, FORBIDDEN, FORBIDDEN_MESSAGE,
};
use crate::portal_lifecycle::{
    assert_published_domain_name, custom_colors, portal_content, ANNOUNCED_LOOPBACK_NAME,
    PORTAL_DOMAIN_ID_PREFIX, PORTAL_DOMAIN_LABEL,
};

/// One row: the endpoint the row's calls are addressed at, the Region they are signed for,
/// the `EndpointConfiguration` the create names and how many portal products the portal
/// includes.
struct Row {
    case: &'static str,
    host: &'static str,
    region: &'static str,
    endpoint_configuration: fn(&str) -> Value,
    products: usize,
}

/// API Gateway's own default domain: the alternative that names no domain of the account's.
fn default_domain(_region: &str) -> Value {
    json!({ "none": {} })
}

/// A domain the account brought with the certificate that covers it — the other alternative
/// of the union, which changes nothing about the address the portal's site is served at.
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
            case: "the recorded case: a portal including one product, created through the \
                   emulator's own endpoint",
            host: "127.0.0.1:9297",
            region: "us-west-2",
            endpoint_configuration: default_domain,
            products: 1,
        },
        Row {
            case: "a portal including no product at all, in another Region",
            host: "127.0.0.1:41923",
            region: "eu-west-1",
            endpoint_configuration: default_domain,
            products: 0,
        },
        Row {
            case: "a portal including two products, created through a loopback name",
            host: "localhost:9297",
            region: "ap-southeast-2",
            endpoint_configuration: default_domain,
            products: 2,
        },
        Row {
            case: "a portal on a domain the account brought, created through this service's \
                   own AWS host",
            host: "apigateway.eu-north-1.amazonaws.com",
            region: "eu-north-1",
            endpoint_configuration: brought_domain,
            products: 1,
        },
    ]
}

/// Create `count` portal products through the row's own endpoint and Region — the client that
/// creates the portal is the client that created the products — and answer the ARNs
/// `CreatePortalProduct` MINTED, which is what a portal may include.
async fn included_products(
    emulator: &MultiServiceRouter,
    row: &Row,
    count: usize,
) -> Vec<Value> {
    let case = row.case;
    let mut held = Vec::with_capacity(count);
    for index in 0..count {
        let (status, created) = call_at_host(
            emulator,
            row.host,
            row.region,
            "POST",
            "/v2/portalproducts",
            Some(json!({ "displayName": format!("Claimed Domain Product {index}") })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreatePortalProduct, got {status} {created}"
        );
        held.push(Value::String(as_str(&created, "portalProductArn")));
    }
    held
}

/// The `portalDefaultDomainName` one portal body reports, asserted to be reported at all.
fn announced(case: &str, body: &Value) -> String {
    let endpoint = body
        .get("endpointConfiguration")
        .cloned()
        .unwrap_or(Value::Null);
    let name = as_str(&endpoint, "portalDefaultDomainName");
    assert!(
        !name.is_empty(),
        "case {case:?}: every portal announces a default domain, got {body}"
    );
    name
}

/// How a client ADDRESSES the announced value: the host it writes, and the path within that
/// host the portal's site is served at.
///
/// Both forms of the announcement split through this one reading: an address of the portal's
/// own socket carries no path, so the site is its root, while this emulator's own endpoint
/// carries the portal's reserved site path, which is where the site is served there.
fn addressing(value: &str) -> (String, String) {
    match value.split_once('/') {
        Some((authority, path)) => (authority.to_string(), format!("/{path}/")),
        None => (value.to_string(), "/".to_string()),
    }
}

/// RULE: whatever the create was given and wherever it was addressed, the announced default
/// domain is a host THIS emulator claims for that portal — refused there while the portal has
/// nothing live, serving that portal's page once a publish has settled, and reported
/// unchanged by the reader.
#[tokio::test]
async fn the_announced_default_domain_is_a_host_this_emulator_claims() {
    let mut seen: Vec<(String, String)> = Vec::new();
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let products = included_products(&emulator, &row, row.products).await;
        let (status, created) = call_at_host(
            &emulator,
            row.host,
            row.region,
            "POST",
            "/v2/portals",
            Some(json!({
                "authorization": { "none": {} },
                "endpointConfiguration": (row.endpoint_configuration)(row.region),
                "includedPortalProductArns": Value::Array(products.clone()),
                "portalContent": {
                    "displayName": "Claimed Domain Portal",
                    "theme": { "customColors": custom_colors() }
                }
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreatePortal, got {status} {created}"
        );
        let portal_id = as_str(&created, "portalId");
        let value = announced(case, &created);
        assert_published_domain_name(case, &value, &portal_id);

        // Nothing has published this portal, so the announced value answers the refusal a
        // site with nothing live earns — an answer OF this service, which is what makes the
        // host one this emulator claims rather than one nothing decides.
        let (host, path) = addressing(&value);
        let page = fetch(&emulator, &host, &path).await;
        refused(
            &format!("{case}: before the publish"),
            &page,
            FORBIDDEN,
            FORBIDDEN_MESSAGE,
        );

        let (status, body) = call_at_host(
            &emulator,
            row.host,
            row.region,
            "POST",
            &format!("/v2/portals/{portal_id}/publish"),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected 202 from PublishPortal, got {status} {body}"
        );

        // A publish only STARTS the build, so the wait is for the CONDITION: that same
        // announced value serving this portal's own page.
        let page = fetch_path_until_served(&emulator, case, &host, &path).await;
        served(case, &page, &portal_id);

        // And the reader announces the value the create did, so a consumer that was handed
        // the portal through `GetPortal` addresses the host just asserted to be claimed.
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
            announced(case, &read),
            value,
            "case {case:?}: expected the reader to announce the created portal's domain, got \
             {read}"
        );

        assert!(
            !seen.iter().any(|(_, held)| held == &value),
            "case {case:?}: the announced domain {value:?} is already held, by {seen:?}"
        );
        seen.push((portal_id, value));
    }
    assert_eq!(
        seen.len(),
        rows().len(),
        "expected one announced domain per portal, got {seen:?}"
    );
}

/// RULE, on an emulator that can open NO socket for the portal: the announced default domain
/// is the portal's own generated NAME there too — the member carries a name whatever address
/// the site itself is served at — and it is a host this emulator claims for that portal.
///
/// The runtime this drives the create on has no IO driver, which is what a host that embeds
/// this emulator may hand a request: no socket can be bound at all on it, so the portal gets
/// none. Nothing here is timed — the runtime only decides whether a socket can exist.
#[test]
fn an_emulator_that_opens_no_socket_announces_the_generated_name_for_the_portal() {
    let case = "a portal created on a runtime where no socket can be opened";
    let endpoint = "127.0.0.1:9297";
    let region = "us-west-2";
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a runtime with no IO driver");
    runtime.block_on(async move {
        let emulator = emulator();
        let (status, created) = call_at_host(
            &emulator,
            endpoint,
            region,
            "POST",
            "/v2/portals",
            Some(json!({
                "authorization": { "none": {} },
                "endpointConfiguration": { "none": {} },
                "portalContent": portal_content("Socketless Portal")
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreatePortal, got {status} {created}"
        );
        let portal_id = as_str(&created, "portalId");
        let value = announced(case, &created);
        assert_published_domain_name(case, &value, &portal_id);
        assert_eq!(
            value,
            format!(
                "{PORTAL_DOMAIN_ID_PREFIX}{portal_id}.{PORTAL_DOMAIN_LABEL}.{region}.\
                 {ANNOUNCED_LOOPBACK_NAME}"
            ),
            "case {case:?}: expected the name generated from the portal's own id and Region, \
             got {value:?}"
        );

        // Claimed just as it is on a socket of the portal's own: the refusal before a
        // publish, and the portal's own page once the publish has settled.
        let (host, path) = addressing(&value);
        let page = fetch(&emulator, &host, &path).await;
        refused(
            &format!("{case}: before the publish"),
            &page,
            FORBIDDEN,
            FORBIDDEN_MESSAGE,
        );

        let (status, body) = call_at_host(
            &emulator,
            endpoint,
            region,
            "POST",
            &format!("/v2/portals/{portal_id}/publish"),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected 202 from PublishPortal, got {status} {body}"
        );
        let page = fetch_path_until_served(&emulator, case, &host, &path).await;
        served(case, &page, &portal_id);

        // And the site this emulator could open no socket for is served on its OWN endpoint,
        // behind the portal's reserved site path — the address the portal's URL-typed members
        // carry when the portal got no socket.
        let page = fetch_path_until_served(
            &emulator,
            &format!("{case}: this emulator's own endpoint"),
            endpoint,
            &format!("/{LOCAL_ENDPOINT_PREFIX}/{PORTAL_ENDPOINT_LABEL}/{portal_id}/"),
        )
        .await;
        served(case, &page, &portal_id);
    });
}
