// SPDX-License-Identifier: CC0-1.0

//! Whose endpoint decides the default domain a portal READER reports.
//!
//! The rule, one level above the recorded cases that filed the issue (a `GetPortal` and an
//! `UpdatePortal` whose `endpointConfiguration.portalDefaultDomainName` was asserted by shape
//! rather than by value):
//!
//! > `EndpointConfigurationResponse$PortalDefaultDomainName` is "the portal default domain
//! > name. This domain name is generated and managed by API Gateway", typed
//! > `__stringMin3Max256`
//! > (`smithy_query(query="shape",shape="EndpointConfigurationResponse")`): the one address
//! > the portal's readers hand a consumer, which the service MINTS for the portal and settles
//! > ONCE, when the portal is created. It is a fact of the portal, so no later call moves it:
//! > every reader answers that one value, whichever endpoint the READING client happens to
//! > reach this emulator at. That the value is the address this emulator answers the portal's
//! > site at is `portal_read_and_update_publish_a_domain_name`'s subject.
//!
//! What the sibling suite `portal_default_domain_name_is_generated` spans is the operations
//! that report the member and the endpoint the CREATE was addressed at. What is spanned HERE is
//! the dimension this issue's `GetPortal` key turns on and that suite holds fixed: the endpoint
//! the LATER READER is addressed at, which differs from the create's in every row — a loopback
//! address on another port, a bracketed IPv6 literal, the loopback name, and one of AWS's own
//! hosts in another Region — beside the `EndpointConfigurationRequest` alternative the portal
//! was created with.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call_at_host, emulator};
use crate::portal_lifecycle::{assert_announced_default_domain, portal_content};

/// The endpoint and Region the CREATE of every row is addressed at and signed for: one client,
/// so every row's portal is minted the same way and only the reader below varies.
const CREATE_HOST: &str = "127.0.0.1:40103";
const CREATE_REGION: &str = "us-west-2";

/// One row: the endpoint a later reader reaches this emulator at, the Region that reader signs
/// for, and the domain configuration the portal was created with.
struct Row {
    case: &'static str,
    reader_host: &'static str,
    reader_region: &'static str,
    endpoint_configuration: fn() -> Value,
}

/// API Gateway's own default domain: the alternative that brings no domain of the account's.
fn default_domain() -> Value {
    json!({ "none": {} })
}

/// A domain the account brought with the certificate that covers it: the other alternative of
/// `EndpointConfigurationRequest`, which is reported beside the announced default domain.
fn brought_domain() -> Value {
    json!({
        "acmManaged": {
            "domainName": "developers.example.com",
            "certificateArn": format!(
                "arn:aws:acm:{CREATE_REGION}:000000000000:certificate/\
                 11111111-2222-3333-4444-555555555555"
            )
        }
    })
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a reader on another port of the emulator's loopback endpoint",
            reader_host: "127.0.0.1:34257",
            reader_region: CREATE_REGION,
            endpoint_configuration: default_domain,
        },
        Row {
            case: "a reader addressing the emulator as a bracketed IPv6 literal",
            reader_host: "[::1]:9297",
            reader_region: CREATE_REGION,
            endpoint_configuration: brought_domain,
        },
        Row {
            case: "a reader addressing the emulator by its loopback name",
            reader_host: "localhost:9297",
            reader_region: CREATE_REGION,
            endpoint_configuration: default_domain,
        },
        Row {
            case: "a reader that resolves AWS's own hosts, signed for another Region",
            reader_host: "apigateway.eu-west-1.amazonaws.com",
            reader_region: "eu-west-1",
            endpoint_configuration: brought_domain,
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

/// Create one portal of `row` through the one create endpoint, and answer `(its id, the
/// default domain it announces)`.
async fn portal_of_row(emulator: &MultiServiceRouter, row: &Row) -> (String, String) {
    let case = row.case;
    let (status, created) = call_at_host(
        emulator,
        CREATE_HOST,
        CREATE_REGION,
        "POST",
        "/v2/portals",
        Some(json!({
            "authorization": { "none": {} },
            "endpointConfiguration": (row.endpoint_configuration)(),
            "portalContent": portal_content("Read Elsewhere Portal")
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreatePortal, got {status} {created}"
    );
    let portal_id = as_str(&created, "portalId");
    let generated = reported_name(case, "CreatePortal", &created);
    assert_announced_default_domain(&format!("{case}: CreatePortal"), &generated, &portal_id);
    (portal_id, generated)
}

/// RULE: the reader answers the default domain the create settled, however that reader is
/// addressed — and the value is still the address this emulator answers that portal's site
/// at, never the authority the reader was reached at.
#[tokio::test]
async fn the_reading_clients_endpoint_never_moves_the_announced_default_domain() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let (portal_id, generated) = portal_of_row(&emulator, &row).await;

        let (status, read) = call_at_host(
            &emulator,
            row.reader_host,
            row.reader_region,
            "GET",
            &format!("/v2/portals/{portal_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetPortal, got {status} {read}"
        );
        let reported = reported_name(case, "GetPortal", &read);
        assert_announced_default_domain(&format!("{case}: GetPortal"), &reported, &portal_id);
        assert_eq!(
            reported, generated,
            "case {case:?}: expected the default domain the create settled, got {read}"
        );
        assert_ne!(
            reported, row.reader_host,
            "case {case:?}: the endpoint this reader reached the emulator at is not the \
             portal's own address, got {reported:?}"
        );

        // The same holds for the collection a reader addressed there pages through, and for
        // the answer a patch it sends reports.
        let (status, listed) = call_at_host(
            &emulator,
            row.reader_host,
            row.reader_region,
            "GET",
            "/v2/portals",
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListPortals, got {status} {listed}"
        );
        let summary = listed
            .get("items")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| as_str(item, "portalId") == portal_id)
                    .cloned()
            })
            .unwrap_or_else(|| {
                panic!("case {case:?}: ListPortals must report the portal, got {listed}")
            });
        assert_eq!(
            reported_name(case, "ListPortals", &summary),
            generated,
            "case {case:?}: expected the announced default domain in the portal's summary, got \
             {listed}"
        );

        let (status, patched) = call_at_host(
            &emulator,
            row.reader_host,
            row.reader_region,
            "PATCH",
            &format!("/v2/portals/{portal_id}"),
            Some(json!({ "portalContent": portal_content("Patched Elsewhere Portal") })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdatePortal, got {status} {patched}"
        );
        let answered = reported_name(case, "UpdatePortal", &patched);
        assert_announced_default_domain(&format!("{case}: UpdatePortal"), &answered, &portal_id);
        assert_eq!(
            answered, generated,
            "case {case:?}: expected UpdatePortal to carry the announced default domain over, \
             got {patched}"
        );
    }
}
