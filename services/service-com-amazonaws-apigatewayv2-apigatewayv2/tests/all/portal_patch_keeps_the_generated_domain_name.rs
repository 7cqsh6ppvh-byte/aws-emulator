// SPDX-License-Identifier: CC0-1.0

//! What `UpdatePortal` answers for `endpointConfiguration.portalDefaultDomainName`, for every
//! patch that rebuilds the member around it, and what `GetPortal` reports afterwards.
//!
//! The rule, one level above the recorded cases that filed the issue (a `GetPortal` and an
//! `UpdatePortal` whose member was asserted by shape rather than by value):
//!
//! > `EndpointConfigurationResponse$PortalDefaultDomainName` is "the portal default domain
//! > name. This domain name is generated and managed by API Gateway", typed
//! > `__stringMin3Max256`
//! > (`smithy_query(query="shape",shape="EndpointConfigurationResponse")`), and what a client
//! > does with it is RESOLVE it and write it in a `Host` header — so the value is a DOMAIN
//! > NAME: dot-separated host labels, with no scheme, no userinfo, no `:port` and no path. The
//! > service generates it from the portal's own id and Region and settles it ONCE, by the
//! > create, so a patch is not a caller's way to move it: whatever an `UpdatePortal` rewrites,
//! > its answer and every later read carry that one name.
//!
//! What the sibling suite `portal_default_domain_name_is_generated` spans is the OPERATIONS
//! that report the member (create, read, patch, collection) and how many portals the account
//! holds. What is spanned HERE is the dimension this issue's `UpdatePortal` key turns on and
//! that suite holds fixed: WHICH patch the request carries — one that touches only the
//! portal's content, one that rewrites the endpoint configuration to API Gateway's default
//! domain, one that brings a domain of the account's own (the member's own input), and one
//! that moves a member of neither — applied in turn to one portal, beside the endpoint the
//! calls are addressed at (a loopback address with a port, a bracketed IPv6 literal with a
//! port, one of AWS's own hosts) and the Region they are signed for.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call_at_host, emulator};
use crate::portal_lifecycle::{assert_published_domain_name, portal_content};

/// One row: where the calls are addressed, the Region they are signed for, and the domain
/// configuration the portal is created with.
struct Row {
    case: &'static str,
    /// The `Host` every call of the row carries — the endpoint this client reached the
    /// emulator at.
    host: &'static str,
    region: &'static str,
    /// The create's `endpointConfiguration`.
    endpoint_configuration: fn(&str) -> Value,
}

/// API Gateway's own default domain: the alternative that brings no domain of the account's.
fn default_domain(_region: &str) -> Value {
    json!({ "none": {} })
}

/// A domain the account brought with the certificate that covers it: the other alternative of
/// `EndpointConfigurationRequest`, whose two `AcmManaged` members are both required.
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
            case: "the recorded case: patches through the emulator's loopback endpoint",
            host: "127.0.0.1:40103",
            region: "us-west-2",
            endpoint_configuration: default_domain,
        },
        Row {
            case: "patches through a bracketed IPv6 literal, on a portal that brought a \
                   domain of its own",
            host: "[::1]:9297",
            region: "eu-west-1",
            endpoint_configuration: brought_domain,
        },
        Row {
            case: "patches through one of AWS's own hosts, in a third Region",
            host: "apigateway.ap-southeast-2.amazonaws.com",
            region: "ap-southeast-2",
            endpoint_configuration: default_domain,
        },
    ]
}

/// The patches one row applies in turn, each named for the failure message: the member is the
/// service's, so none of them moves it — including the one whose own input it is.
fn patches(region: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "a patch that touches only the portal's content",
            json!({ "portalContent": portal_content("Patched Portal") }),
        ),
        (
            "a patch that rewrites the endpoint configuration to the default domain",
            json!({ "endpointConfiguration": { "none": {} } }),
        ),
        (
            "a patch that brings a domain of the account's own",
            json!({ "endpointConfiguration": brought_domain(region) }),
        ),
        (
            "a patch that moves a member of neither",
            json!({ "rumAppMonitorName": "patched-monitor" }),
        ),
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

/// One call of the row, addressed at the endpoint the row names and signed for its Region.
async fn call_of_row(
    emulator: &MultiServiceRouter,
    row: &Row,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    call_at_host(emulator, row.host, row.region, method, uri, body).await
}

/// RULE: whatever an `UpdatePortal` carries, its answer and the `GetPortal` after it report the
/// one domain-name-shaped value the create generated for the portal.
#[tokio::test]
async fn no_patch_moves_the_generated_domain_name_a_portal_reports() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let (status, created) = call_of_row(
            &emulator,
            &row,
            "POST",
            "/v2/portals",
            Some(json!({
                "authorization": { "none": {} },
                "endpointConfiguration": (row.endpoint_configuration)(row.region),
                "portalContent": portal_content("Patched Domain Portal")
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreatePortal, got {status} {created}"
        );
        let portal_id = as_str(&created, "portalId");
        let generated = reported_name(case, "CreatePortal", &created);
        assert_published_domain_name(&format!("{case}: CreatePortal"), &generated, &portal_id);

        for (what, patch) in patches(row.region) {
            let (status, patched) = call_of_row(
                &emulator,
                &row,
                "PATCH",
                &format!("/v2/portals/{portal_id}"),
                Some(patch),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from UpdatePortal with {what}, got {status} \
                 {patched}"
            );
            let answered = reported_name(case, "UpdatePortal", &patched);
            assert_published_domain_name(
                &format!("{case}: UpdatePortal with {what}"),
                &answered,
                &portal_id,
            );
            assert_eq!(
                answered, generated,
                "case {case:?}: {what} must carry the generated name over, got {patched}"
            );

            // And the store holds that one name, so the client that reads the portal after
            // the patch is answered what the patch answered.
            let (status, read) = call_of_row(
                &emulator,
                &row,
                "GET",
                &format!("/v2/portals/{portal_id}"),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetPortal after {what}, got {status} {read}"
            );
            let reported = reported_name(case, "GetPortal", &read);
            assert_published_domain_name(
                &format!("{case}: GetPortal after {what}"),
                &reported,
                &portal_id,
            );
            assert_eq!(
                reported, generated,
                "case {case:?}: expected GetPortal after {what} to report the generated name, \
                 got {read}"
            );

            // The domain the ACCOUNT brought is the patch's to move, which is what makes the
            // member above the SERVICE's: a patch that names one reports it beside the
            // generated name, and a patch that names the default domain reports none.
            let brought = read
                .get("endpointConfiguration")
                .and_then(|endpoint| endpoint.get("domainName"))
                .and_then(Value::as_str)
                .map(str::to_string);
            if what == "a patch that brings a domain of the account's own" {
                assert_eq!(
                    brought.as_deref(),
                    Some("developers.example.com"),
                    "case {case:?}: expected the domain {what} brought, got {read}"
                );
            }
            if what == "a patch that rewrites the endpoint configuration to the default domain" {
                assert_eq!(
                    brought, None,
                    "case {case:?}: expected no brought domain after {what}, got {read}"
                );
            }
        }
    }
}
