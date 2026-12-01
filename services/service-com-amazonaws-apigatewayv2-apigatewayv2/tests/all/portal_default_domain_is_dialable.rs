// SPDX-License-Identifier: CC0-1.0

//! The default domain a portal announces is a NAME a consumer ADDRESSES the site by, and the
//! portal's site answers for that name only while it is published.
//!
//! (The file's name predates the rule below, and the tooling a fix is made with cannot rename
//! a file.)
//!
//! The rule, one level above the recorded cases (a `CreatePortal` whose
//! `endpointConfiguration.portalDefaultDomainName` was asserted by shape rather than by
//! value):
//!
//! > `EndpointConfigurationResponse$PortalDefaultDomainName` is "the portal default domain
//! > name. This domain name is generated and managed by API Gateway", typed
//! > `__stringMin3Max256`
//! > (`smithy_query(query="shape",shape="EndpointConfigurationResponse")`): a DOMAIN NAME, so
//! > the member carries a name — a host with no scheme, no path and no PORT, which is what a
//! > consumer writes in a `Host` header and points a DNS alias at (the
//! > `PortalDomainHostedZoneId` beside it is for exactly that). This emulator mints it from the
//! > portal's own id and the Region it lives in, in the zone it may announce a name of its own
//! > in, and never in AWS's own zone, which leads away from this process. The ADDRESS this
//! > emulator serves the site at — the `host:port` of the listener the core opened for that
//! > portal — is what the URL-typed members that send a client to the site carry
//! > (`Preview$PreviewUrl`), because a client fetches those. So a consumer that dials the
//! > address the site is served at, addressing the announced name, reaches the portal's own
//! > site: refused while nothing is live, served once `PublishPortal` has settled in
//! > `PUBLISHED`, and refused again, on every later probe, once `DisablePortal` has driven the
//! > portal to `DISABLED`.
//!
//! The rows span what the rule generalises over: the endpoint the create was addressed at (a
//! loopback literal with a port, the loopback name with a port, one of AWS's own hosts), the
//! Region the calls are signed for, the `EndpointConfiguration` alternative the create names
//! (API Gateway's default domain and a domain the account brought with its certificate), the
//! `Authorization` alternative (`None` and a `CognitoConfig`) and how many portal products the
//! portal includes. The recorded cases are the first row.
//!
//! Every probe here is a REAL connection to the address the response published the site at —
//! nothing is addressed through this emulator's front door — because a value that passes every
//! in-process check and is still not served on this machine is exactly the defect this pins.
//! Nothing is timed: a wait is for the CONDITION the control plane reports, bounded only so a
//! case that will never hold cannot hang the suite.

use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::net::TcpStream;

use crate::api_lifecycle::{as_str, call_at_host, emulator};
use crate::custom_domain_mapping_invoke::{request_as, Answer};
use crate::portal_lifecycle::{
    assert_dialable_domain, assert_generated_domain_name, assert_published_domain_name,
    custom_colors, portal_content,
};

/// The statuses the published site answers with: the portal's page, and the refusal a site
/// with nothing live earns.
const SERVED: u16 = 200;
const FORBIDDEN: u16 = 403;

/// The sentence this service's data planes word that refusal with.
const FORBIDDEN_MESSAGE: &str = "Forbidden";

/// The terminal `PublishStatus` values a row waits for
/// (`smithy_query(query="shape",shape="PublishStatus")`).
const PUBLISHED: &str = "PUBLISHED";
const DISABLED: &str = "DISABLED";

/// How long a wait for a condition the control plane reports may run before a case gives up,
/// and how long a dial of the published address may take to be accepted. Generous on purpose:
/// what is asserted is that the condition HOLDS, so a loaded host only takes longer to show it.
const CONDITION_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before asking again. It bounds nothing a case asserts —
/// [`CONDITION_DEADLINE`] is the only bound.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How many times a row re-probes the address after the portal reports `DISABLED`: a
/// revocation holds, so every probe after it answers non-200, not just the first.
const PROBES_AFTER_DISABLE: usize = 3;

/// The path a preview is served under, which is what the announced preview URL ends with.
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
        "portalContent": portal_content("Dialable Domain Portal")
    })
}

/// A Cognito-authorized portal that brought a domain of its own with the certificate that
/// covers it: the other alternative of both unions, neither of which changes the address this
/// emulator serves the portal's site at.
fn brought_domain_portal(region: &str) -> Value {
    json!({
        "authorization": {
            "cognitoConfig": {
                "appClientId": "7bd0s2k9rr1cv9m0lq3ucaf9bk",
                "userPoolArn": format!(
                    "arn:aws:cognito-idp:{region}:000000000000:userpool/{region}_pooL1"
                ),
                "userPoolDomain": "https://portal-users.auth.ap-southeast-2.amazoncognito.com"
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
            "displayName": "Brought Domain Dialable Portal",
            "description": "A portal whose consumers address the name it publishes",
            "theme": { "customColors": custom_colors() }
        }
    })
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the recorded cases: a portal on API Gateway's default domain, created \
                   through the emulator's loopback endpoint",
            host: "127.0.0.1:9297",
            region: "us-west-2",
            request: default_domain_portal,
            products: 0,
        },
        Row {
            case: "a portal including a product, created through the loopback NAME in another \
                   Region",
            host: "localhost:41887",
            region: "eu-west-1",
            request: default_domain_portal,
            products: 1,
        },
        Row {
            case: "a Cognito-authorized portal that brought its own domain, created through \
                   one of AWS's own hosts",
            host: "apigateway.ap-southeast-2.amazonaws.com",
            region: "ap-southeast-2",
            request: brought_domain_portal,
            products: 2,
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
            Some(json!({ "displayName": format!("Dialable Domain Product {index}") })),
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

/// The `PublishStatus` a portal reports now, read through `GetPortal` — the reader a consumer
/// of the portal has.
async fn publish_status(
    emulator: &MultiServiceRouter,
    row: &Row,
    portal_id: &str,
) -> (String, Value) {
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
///
/// The wait is for the CONDITION the control plane reports — a publish and a disable each only
/// START the build the service then carries out — so neither a fast nor a loaded host changes
/// what the case observes.
async fn until_publish_status(
    emulator: &MultiServiceRouter,
    row: &Row,
    portal_id: &str,
    wanted: &str,
) -> Value {
    let case = row.case;
    let deadline = std::time::Instant::now() + CONDITION_DEADLINE;
    loop {
        let (status, read) = publish_status(emulator, row, portal_id).await;
        if status == wanted {
            return read;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: {portal_id} never reported {wanted}, last read {read}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `PreviewStatus` a settled preview reports
/// (`smithy_query(query="shape",shape="PreviewStatus")`).
const PREVIEW_READY: &str = "PREVIEW_READY";

/// The `host:port` this emulator SERVES the portal's site at, read off the URL-typed member
/// that sends a client there: `Preview$PreviewUrl`, which a `PreviewPortal` starts.
///
/// Asserted to be an address a client of this machine dials, which is what a URL a client
/// FETCHES has to carry, and answered as that address so the probes below can open a real
/// connection to it. The wait is for the CONDITION the control plane reports — a preview only
/// STARTS a build, and a portal with one in flight publishes nothing until it settles — so the
/// publish below is not racing this one.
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
        .and_then(|rest| rest.strip_suffix(&format!("/{PREVIEW_SEGMENT}")))
        .unwrap_or_default()
        .to_string();
    assert_dialable_domain(
        &format!("{case}: the address the preview URL carries"),
        &authority,
    );
    authority
}

/// Open a connection to the address the portal's site is served at, so the case fails on the
/// address rather than on the answer when nothing is listening there.
async fn assert_accepts_a_connection(case: &str, served_at: &str, port: u16) {
    let dialled = tokio::time::timeout(
        CONDITION_DEADLINE,
        TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
    )
    .await;
    assert!(
        dialled.is_ok_and(|connected| connected.is_ok()),
        "case {case:?}: expected the served address {served_at:?} to accept a connection"
    );
}

/// Assert one answer is the refusal a site with nothing live earns, and never the front door's
/// answer for a request no service claimed.
fn assert_refused(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, FORBIDDEN,
        "case {case:?}: expected {FORBIDDEN} from the announced domain, got {answer:?}"
    );
    assert_eq!(
        answer.message(),
        FORBIDDEN_MESSAGE,
        "case {case:?}: expected the sentence this service refuses an unserved site with, got \
         {answer:?}"
    );
}

/// RULE: the announced default domain is the NAME generated for the portal, and a consumer
/// that dials the address this emulator serves the site at, addressing that name, reaches the
/// portal's own site — refused while nothing is live, served once the publish has settled, and
/// refused again, on every later probe, once `DisablePortal` has driven the portal to
/// `DISABLED`.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_addresses_the_announced_default_domain_reaches_the_portals_site() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let mut request = (row.request)(row.region);
        let products = included_products(&emulator, &row).await;
        if !products.is_empty() {
            request["includedPortalProductArns"] = Value::Array(products);
        }

        let (status, created) = control(&emulator, &row, "POST", "/v2/portals", Some(request)).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreatePortal, got {status} {created}"
        );
        let portal_id = as_str(&created, "portalId");
        let published = announced(case, "CreatePortal", &created);
        assert_published_domain_name(case, &published, &portal_id);
        // The member is a NAME: the portal's own id and Region, in the zone this emulator
        // announces its own names in, with no port of any listener in it.
        assert_generated_domain_name(case, &published, &portal_id, row.region);

        // And the address the site is SERVED at is an address on this machine, with the port
        // the core assigned the portal's own listener, which accepts a connection.
        let served_at = served_address(&emulator, &row, &portal_id).await;
        let port = assert_dialable_domain(case, &served_at);
        assert_accepts_a_connection(case, &served_at, port).await;

        // The reader a consumer that did not make the create uses announces the same name, and
        // the portal starts out publishing nothing: a request addressing that name answers the
        // refusal a site with nothing live earns, which is an answer OF this service.
        let (reported, read) = publish_status(&emulator, &row, &portal_id).await;
        assert_eq!(
            announced(case, "GetPortal", &read),
            published,
            "case {case:?}: expected GetPortal to announce the created portal's domain, got \
             {read}"
        );
        assert_eq!(
            reported, DISABLED,
            "case {case:?}: expected a portal nothing has published to report {DISABLED}, got \
             {read}"
        );
        assert_refused(
            &format!("{case}: before the first publish"),
            &request_as(case, &served_at, "/", &published).await,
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

        // Once the portal REPORTS itself published, the announced name serves its page: the
        // two are the same fact of the record, so a consumer that polled the control plane and
        // then addressed the published name is served the site.
        until_publish_status(&emulator, &row, &portal_id, PUBLISHED).await;
        let answer = request_as(case, &served_at, "/", &published).await;
        assert_eq!(
            answer.status, SERVED,
            "case {case:?}: expected the portal's page on the announced domain once it reports \
             {PUBLISHED}, got {answer:?}"
        );
        assert!(
            answer
                .body
                .contains(&format!("data-portal-id=\"{portal_id}\"")),
            "case {case:?}: the page served must name the portal it was built for, got \
             {answer:?}"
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
            &request_as(case, &served_at, "/", &published).await,
        );
        until_publish_status(&emulator, &row, &portal_id, DISABLED).await;
        for probe in 0..PROBES_AFTER_DISABLE {
            assert_refused(
                &format!("{case}: probe {probe} after the portal reported {DISABLED}"),
                &request_as(case, &served_at, "/", &published).await,
            );
        }
    }
}
