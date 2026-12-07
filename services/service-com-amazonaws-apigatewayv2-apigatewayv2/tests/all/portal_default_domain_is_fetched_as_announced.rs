// SPDX-License-Identifier: CC0-1.0

//! A consumer holding `endpointConfiguration.portalDefaultDomainName` reaches the
//! portal's site by writing it as the host of its request.
//!
//! The rule, one level above the recorded cases (a publish/disable probe and an end-to-end
//! portal-product publish flow, each of which read the member out of the emulator's own
//! `CreatePortal`/`GetPortal` body and fetched the site as `https://{value}/`):
//!
//! > `EndpointConfigurationResponse$PortalDefaultDomainName` is "the portal default domain
//! > name. This domain name is generated and managed by API Gateway", `@required` and typed
//! > `__stringMin3Max256`
//! > (`smithy_query(query="shape",shape="EndpointConfigurationResponse")`). It is a domain
//! > NAME, so it carries no port of its own: what the consumer builds `https://{value}/` from
//! > is a name this service's portal plane ANSWERS for, while the `host:port` a client of this
//! > machine opens a connection to is the one the portal's URL-typed members carry
//! > (`Preview$PreviewUrl`). Reaching the site with the announced name as its host, the
//! > consumer is
//! > served the build of the portal's last settled publish and nothing else: refused while the
//! > portal has published nothing, served `200` once `PublishPortal` has driven `PublishStatus`
//! > to `PUBLISHED`, and refused again on every later probe once `DisablePortal` has driven it
//! > to `DISABLED`.
//!
//! Every probe here is a REAL connection, opened to the address this emulator serves the
//! portal's site at and carrying the announced name as its `Host` — the emulator's own endpoint
//! is used for the control plane alone — because a value that passes every in-process check and
//! is answered for by nothing is exactly the defect this pins.
//!
//! The rows span what the rule generalises over: the endpoint the control-plane client reached
//! this emulator at (a loopback literal with a port, the loopback NAME with a port, an address
//! with no port, one of AWS's own hosts), the Region the calls are signed for, the
//! `EndpointConfiguration` alternative the create names (API Gateway's default domain and a
//! domain the account brought with its certificate), the `Authorization` alternative (`None`
//! and a `CognitoConfig`) and how many portal products the portal includes. The recorded cases
//! are the first two rows.
//!
//! Nothing here is timed: a publish and a disable each only START the build the service then
//! carries out, so every wait is for the CONDITION the probe observes, bounded only so a case
//! that will never hold cannot hang the suite.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call_at_host, emulator};
use crate::portal_lifecycle::{assert_announced_default_domain, custom_colors, portal_content};
use crate::published_invoke_socket_front_door::{request, Answered};

/// The statuses the announced address answers with: the portal's page, and the refusal a site
/// with nothing live earns.
const SERVED: u16 = 200;
const FORBIDDEN: u16 = 403;

/// The sentence this service's data planes word that refusal with.
const FORBIDDEN_MESSAGE: &str = "Forbidden";

/// The terminal `PublishStatus` values a row waits for
/// (`smithy_query(query="shape",shape="PublishStatus")`).
const PUBLISHED: &str = "PUBLISHED";
const DISABLED: &str = "DISABLED";

/// How long a wait for a condition may run before a case gives up. Generous on purpose: what
/// is asserted is that the condition HOLDS, so a loaded host only takes longer to show it.
const CONDITION_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before asking again. It bounds nothing a case asserts —
/// [`CONDITION_DEADLINE`] is the only bound.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How many times a row probes the announced address after the portal reports `DISABLED`: a
/// revocation of public access holds, so every probe after it is refused, not just the first.
const PROBES_AFTER_DISABLE: usize = 3;

/// The `PreviewStatus` a settled preview reports, and the path segment `PreviewPortal` is asked
/// for at (`smithy_query(query="shape",shape="PreviewStatus")`).
const PREVIEW_READY: &str = "PREVIEW_READY";
const PREVIEW_SEGMENT: &str = "preview";

/// One row: the endpoint the row's control-plane calls are addressed at, the Region they are
/// signed for, the request `CreatePortal` is given, and how many portal products the portal
/// includes.
struct Row {
    case: &'static str,
    host: &'static str,
    region: &'static str,
    request: fn(&str) -> Value,
    products: usize,
}

/// A portal on API Gateway's own default domain, with no authorization.
fn default_domain_portal(_region: &str) -> Value {
    json!({
        "authorization": { "none": {} },
        "endpointConfiguration": { "none": {} },
        "portalContent": portal_content("Announced Domain Portal")
    })
}

/// A Cognito-authorized portal that brought a domain of its own with the certificate that
/// covers it: the other alternative of both unions, neither of which changes the address this
/// emulator answers the portal's site at.
fn brought_domain_portal(region: &str) -> Value {
    json!({
        "authorization": {
            "cognitoConfig": {
                "appClientId": "7bd0s2k9rr1cv9m0lq3ucaf9bk",
                "userPoolArn": format!(
                    "arn:aws:cognito-idp:{region}:000000000000:userpool/{region}_pooL1"
                ),
                "userPoolDomain": "https://portal-users.auth.eu-west-1.amazoncognito.com"
            }
        },
        "endpointConfiguration": {
            "acmManaged": {
                "domainName": "developers.example.com",
                "certificateArn": format!(
                    "arn:aws:acm:{region}:000000000000:certificate/\
                     11111111-2222-3333-4444-555555555555"
                )
            }
        },
        "portalContent": {
            "displayName": "Brought Domain Announced Portal",
            "description": "A portal a consumer reaches at the address it announces",
            "theme": { "customColors": custom_colors() }
        }
    })
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the recorded publish/disable probe: a portal on API Gateway's default \
                   domain, created through the emulator's loopback endpoint",
            host: "127.0.0.1:46109",
            region: "us-west-2",
            request: default_domain_portal,
            products: 0,
        },
        Row {
            case: "the recorded publish flow: a portal including a portal product",
            host: "127.0.0.1:43345",
            region: "us-west-2",
            request: default_domain_portal,
            products: 1,
        },
        Row {
            case: "a portal including two products, created through the loopback NAME in \
                   another Region",
            host: "localhost:9297",
            region: "eu-west-1",
            request: default_domain_portal,
            products: 2,
        },
        Row {
            case: "a Cognito-authorized portal that brought its own domain, created through an \
                   address with no port",
            host: "127.0.0.1",
            region: "ap-southeast-2",
            request: brought_domain_portal,
            products: 1,
        },
        Row {
            case: "a portal created through one of AWS's own hosts",
            host: "apigateway.eu-north-1.amazonaws.com",
            region: "eu-north-1",
            request: brought_domain_portal,
            products: 0,
        },
    ]
}

/// One control-plane call of `row`, addressed at the endpoint that row's client reached.
async fn control(
    emulator: &MultiServiceRouter,
    row: &Row,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    call_at_host(emulator, row.host, row.region, method, path, body).await
}

/// Create the `products` portal products of `row` through the same client, and answer the ARNs
/// `CreatePortalProduct` MINTED — the only products a portal may include.
async fn included_products(emulator: &MultiServiceRouter, row: &Row) -> Vec<Value> {
    let case = row.case;
    let mut held = Vec::with_capacity(row.products);
    for index in 0..row.products {
        let (status, created) = control(
            emulator,
            row,
            "POST",
            "/v2/portalproducts",
            Some(json!({ "displayName": format!("Announced Domain Product {index}") })),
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

/// The `portalDefaultDomainName` one portal body announces, asserted to be announced at all:
/// the member is `@required` on `EndpointConfigurationResponse`.
fn announced(case: &str, source: &str, body: &Value) -> String {
    let endpoint = body
        .get("endpointConfiguration")
        .cloned()
        .unwrap_or(Value::Null);
    let value = as_str(&endpoint, "portalDefaultDomainName");
    assert!(
        !value.is_empty(),
        "case {case:?}: {source} must announce a portalDefaultDomainName, got {body}"
    );
    value
}

/// The authority a consumer OPENS A CONNECTION to for the portal `portal_id`: the `host:port`
/// of the socket this emulator serves that portal's site on, read off the URL-typed member that
/// sends a client to the site (`Preview$PreviewUrl`, which a `PreviewPortal` settles).
///
/// The announced default domain is a NAME, which carries no port: it is what the consumer
/// writes as the HOST of the request opened here, and this service's portal plane answers for
/// it. The wait is for the CONDITION the control plane reports — a preview only STARTS a build —
/// so the probes below are not racing it.
async fn served_address(emulator: &MultiServiceRouter, row: &Row, portal_id: &str) -> String {
    let case = row.case;
    let (status, body) = control(
        emulator,
        row,
        "POST",
        &format!("/v2/portals/{portal_id}/{PREVIEW_SEGMENT}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected 202 from PreviewPortal, got {status} {body}"
    );
    let deadline = std::time::Instant::now() + CONDITION_DEADLINE;
    let url = loop {
        let (_, read) = publish_status(emulator, row, portal_id).await;
        let preview = read.get("preview").cloned().unwrap_or(Value::Null);
        let reported = preview
            .get("previewStatus")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if reported == PREVIEW_READY {
            break preview
                .get("previewUrl")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: {portal_id} never reported {PREVIEW_READY}, last read {read}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    let authority = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split_once('/'))
        .map(|(authority, _path)| authority.to_string())
        .unwrap_or_else(|| panic!("case {case:?}: expected an authority in {url:?}"));
    assert!(
        ::service_common::data_plane_addressing::addressed_port(Some(&authority)).is_some(),
        "case {case:?}: expected the host:port this emulator serves the site at, got \
         {authority:?}"
    );
    authority
}

/// The `PublishStatus` a portal reports now, read through `GetPortal` — the reader a consumer
/// of the portal has.
async fn publish_status(emulator: &MultiServiceRouter, row: &Row, portal_id: &str) -> (String, Value) {
    let case = row.case;
    let (status, read) =
        control(emulator, row, "GET", &format!("/v2/portals/{portal_id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetPortal, got {status} {read}"
    );
    (as_str(&read, "publishStatus"), read)
}

/// Wait until `GetPortal` reports `wanted` as the portal's `PublishStatus`, and answer the body
/// that reported it.
async fn until_publish_status(
    emulator: &MultiServiceRouter,
    row: &Row,
    portal_id: &str,
    wanted: &str,
) -> Value {
    let case = row.case;
    let deadline = std::time::Instant::now() + CONDITION_DEADLINE;
    loop {
        let (reported, read) = publish_status(emulator, row, portal_id).await;
        if reported == wanted {
            return read;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: {portal_id} never reported {wanted}, last read {read}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `GET /` at the address this emulator serves the site at, over a real connection opened to
/// it, carrying the announced default domain as the request's `Host`.
async fn probe(case: &str, served_at: &str, announced_host: &str) -> Answered {
    request(case, served_at, "GET", "/", announced_host, &[]).await
}

/// Probe the announced address until the answer satisfies `holds`, and answer what it then
/// answered.
///
/// The wait is for the CONDITION — a publish only starts the build the service carries out —
/// so a fast host and a loaded one observe the same outcome.
async fn probe_until(
    case: &str,
    served_at: &str,
    announced_host: &str,
    wanted: &str,
    holds: impl Fn(&Answered) -> bool,
) -> Answered {
    let deadline = std::time::Instant::now() + CONDITION_DEADLINE;
    loop {
        let answered = probe(case, served_at, announced_host).await;
        if holds(&answered) {
            return answered;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: {announced_host} never answered {wanted}, last answer {} {}",
            answered.status,
            answered.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert one answer is the refusal a site with nothing live earns, and never the front door's
/// answer for a request no service claimed.
fn assert_refused(case: &str, answered: &Answered) {
    assert_eq!(
        answered.status, FORBIDDEN,
        "case {case:?}: expected {FORBIDDEN} from the announced address, got {} {}",
        answered.status, answered.body
    );
    assert_eq!(
        answered.message(),
        FORBIDDEN_MESSAGE,
        "case {case:?}: expected the sentence this service refuses an unserved site with, got \
         {}",
        answered.body
    );
}

/// RULE: a consumer that was handed nothing but the announced default domain dials it as
/// announced and is served that portal's own site — refused while the portal has published
/// nothing, served once the publish has settled, and refused on every probe once the disable
/// has revoked it.
#[tokio::test(flavor = "multi_thread")]
async fn a_consumer_holding_only_the_announced_default_domain_reaches_the_portals_site() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let mut request_body = (row.request)(row.region);
        let products = included_products(&emulator, &row).await;
        if !products.is_empty() {
            request_body["includedPortalProductArns"] = Value::Array(products);
        }

        let (status, created) =
            control(&emulator, &row, "POST", "/v2/portals", Some(request_body)).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreatePortal, got {status} {created}"
        );
        let portal_id = as_str(&created, "portalId");
        let published = announced(case, "CreatePortal", &created);
        assert_announced_default_domain(case, &published, &portal_id);

        // The reader a consumer that did not make the create uses announces the same value, so
        // the address asserted below is the one every client of the portal is handed.
        let (reported, read) = publish_status(&emulator, &row, &portal_id).await;
        assert_eq!(
            announced(case, "GetPortal", &read),
            published,
            "case {case:?}: expected GetPortal to announce the created portal's address, got \
             {read}"
        );
        assert_eq!(
            reported, DISABLED,
            "case {case:?}: expected a portal nothing has published to report {DISABLED}, got \
             {read}"
        );

        // Nothing is live yet: the name the consumer writes as its host answers the refusal a
        // site with nothing published earns, which is already an answer OF this service.
        let served_at = served_address(&emulator, &row, &portal_id).await;
        assert_refused(
            &format!("{case}: before the first publish"),
            &probe(case, &served_at, &published).await,
        );

        let (status, body) = control(
            &emulator,
            &row,
            "POST",
            &format!("/v2/portals/{portal_id}/publish"),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected 202 from PublishPortal, got {status} {body}"
        );

        // Once the publish has settled, that same name serves the portal's page — and the
        // page is the one built for THIS portal.
        until_publish_status(&emulator, &row, &portal_id, PUBLISHED).await;
        let answered = probe_until(case, &served_at, &published, "the portal's page", |answered| {
            answered.status == SERVED
        })
        .await;
        assert!(
            answered
                .body
                .contains(&format!("data-portal-id=\"{portal_id}\"")),
            "case {case:?}: the page served for {published} must name the portal it was built \
             for, got {}",
            answered.body
        );

        let (status, body) = control(
            &emulator,
            &row,
            "DELETE",
            &format!("/v2/portals/{portal_id}/publish"),
            None,
        )
        .await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected 204 from DisablePortal, got {status} {body}"
        );

        // A revocation of public access holds from the instant it is accepted, and keeps
        // holding: the probe straight after the disable, and every probe after the portal
        // reports DISABLED, is refused rather than served.
        assert_refused(
            &format!("{case}: straight after the disable"),
            &probe(case, &served_at, &published).await,
        );
        until_publish_status(&emulator, &row, &portal_id, DISABLED).await;
        for attempt in 0..PROBES_AFTER_DISABLE {
            assert_refused(
                &format!("{case}: probe {attempt} after the portal reported {DISABLED}"),
                &probe(case, &served_at, &published).await,
            );
        }
    }
}

/// RULE's other half: two portals of one account announce two names, and each serves its
/// OWN site — so a consumer handed one portal's name never reaches another's.
#[tokio::test(flavor = "multi_thread")]
async fn each_portal_announces_an_address_that_serves_only_its_own_site() {
    let case = "two portals of one account, both published";
    let row = &rows()[0];
    let emulator = emulator();

    let mut held: Vec<(String, String, String)> = Vec::new();
    for index in 0..2 {
        let (status, created) = control(
            &emulator,
            row,
            "POST",
            "/v2/portals",
            Some(json!({
                "authorization": { "none": {} },
                "endpointConfiguration": { "none": {} },
                "portalContent": portal_content(&format!("Announced Portal {index}"))
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreatePortal, got {status} {created}"
        );
        let portal_id = as_str(&created, "portalId");
        let published = announced(case, "CreatePortal", &created);
        assert_announced_default_domain(case, &published, &portal_id);
        let served_at = served_address(&emulator, row, &portal_id).await;
        let (status, body) = control(
            &emulator,
            row,
            "POST",
            &format!("/v2/portals/{portal_id}/publish"),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected 202 from PublishPortal, got {status} {body}"
        );
        held.push((portal_id, published, served_at));
    }

    assert_ne!(
        held[0].1, held[1].1,
        "case {case:?}: expected each portal to announce a name of its own, got {held:?}"
    );

    for (portal_id, published, served_at) in &held {
        let answered = probe_until(case, served_at, published, "the portal's page", |answered| {
            answered.status == SERVED
        })
        .await;
        assert!(
            answered
                .body
                .contains(&format!("data-portal-id=\"{portal_id}\"")),
            "case {case:?}: expected {published} to serve the site of {portal_id}, got {}",
            answered.body
        );
        for (other_id, _, _) in held.iter().filter(|(other, _, _)| other != portal_id) {
            assert!(
                !answered
                    .body
                    .contains(&format!("data-portal-id=\"{other_id}\"")),
                "case {case:?}: expected {published} to serve no other portal's site, got {}",
                answered.body
            );
        }
    }
}
