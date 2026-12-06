// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for what a PRIVATE integration's `IntegrationUri` may NAME.
//!
//! The rule, from `Integration$IntegrationUri`: "For an HTTP API private integration,
//! specify the ARN of an Application Load Balancer listener, Network Load Balancer
//! listener, or AWS Cloud Map service … For private integrations, all resources must be
//! owned by the same AWS account." So an integration whose `ConnectionType` is `VPC_LINK`
//! is written only when its URI names one of those three endpoints of THIS account; every
//! other value — the load balancer's own ARN, a neighbouring resource of either service,
//! an address, another account's listener — names nothing such a delivery could reach and
//! is refused 400 `BadRequestException` with the one fixed sentence
//! ([`PRIVATE_URI_MESSAGE`]), leaving the api's integrations exactly as they were.
//!
//! Asserted at all three writers of an integration record, which share one statement of
//! the rule: `CreateIntegration`, `UpdateIntegration` (on the MERGED record, so a patch
//! cannot walk an integration into a configuration a create would have refused) and the
//! IMPORT of an OpenAPI definition (where a per-path problem is a warning rather than a
//! refusal).
//!
//! The rows span what the rule generalises over: the two load-balancer families a listener
//! ARN is minted for, a Cloud Map service, the neighbouring resources of each service, the
//! region the ARN carries, the addresses a public integration carries, text that is no ARN
//! at all, and the owning account. The recorded case that filed the issue — an Application
//! Load Balancer's own ARN over a VPC link — is ONE refused row.

use serde_json::{json, Value};
use service_com_amazonaws_apigatewayv2_apigatewayv2::state::private_integration_uri::PRIVATE_URI_MESSAGE;
use smithy_server_runtime::MultiServiceRouter;

use crate::api_import::{import, stored_integrations, stored_routes};
use crate::api_import_integration_warnings::unable_to_create;
use crate::api_lifecycle::{as_str, call, emulator, REGION};
use crate::vpc_link_name_refusal_wording::assert_bad_request;

/// The collection `CreateVpcLink` writes to and `GetVpcLinks` reads back.
const VPC_LINKS: &str = "/v2/vpclinks";

/// An account OTHER than the one this emulator presents, for the rows that check who a
/// private endpoint has to belong to. Any well-formed account id that is not
/// `engine::emulator_account_id()` does: what the rule turns on is that it is not this one.
const ANOTHER_ACCOUNT: &str = "111122223333";

/// One row of the private-endpoint table: a value for `IntegrationUri`, and whether a
/// `VPC_LINK` connection to it is written or refused.
struct Row {
    case: &'static str,
    uri: String,
    /// `true` when a private integration naming this URI must be refused.
    refused: bool,
}

/// The URIs a `VPC_LINK` connection is written for, and the ones it is refused for.
///
/// The three admitted forms are the ones `Integration$IntegrationUri` names for a private
/// integration; the refused ones are the neighbouring resources those two services mint, the
/// addresses a PUBLIC integration carries, and the same forms under another account.
fn rows() -> Vec<Row> {
    let elb = |region: &str, resource: &str| ::engine::emulator_arn("elasticloadbalancing", region, resource);
    let cloud_map =
        |region: &str, resource: &str| ::engine::emulator_arn("servicediscovery", region, resource);
    vec![
        Row {
            case: "an Application Load Balancer listener",
            uri: elb(REGION, "listener/app/web/0123456789abcdef/0123456789abcdef"),
            refused: false,
        },
        Row {
            case: "a Network Load Balancer listener, in another region",
            uri: elb("us-west-2", "listener/net/edge/abcdef0123456789/abcdef0123456789"),
            refused: false,
        },
        Row {
            case: "a Cloud Map service",
            uri: cloud_map(REGION, "service/srv-0123456789abcdef"),
            refused: false,
        },
        Row {
            // The recorded case: the load balancer itself addresses no listener, so no port
            // and no rules go with it.
            case: "the Application Load Balancer itself",
            uri: elb(REGION, "loadbalancer/app/web/0123456789abcdef"),
            refused: true,
        },
        Row {
            case: "the Network Load Balancer itself",
            uri: elb("us-west-2", "loadbalancer/net/edge/abcdef0123456789"),
            refused: true,
        },
        Row {
            case: "a target group of the load balancer",
            uri: elb(REGION, "targetgroup/web/0123456789abcdef"),
            refused: true,
        },
        Row {
            case: "a Cloud Map namespace rather than a service",
            uri: cloud_map(REGION, "namespace/ns-0123456789abcdef"),
            refused: true,
        },
        Row {
            case: "a fully qualified URL, which a public integration carries",
            uri: "https://upstream.example.com/orders".to_string(),
            refused: true,
        },
        Row {
            case: "a Lambda function, which no VPC link delivers to",
            uri: ::engine::emulator_arn("lambda", REGION, "function:orders"),
            refused: true,
        },
        Row {
            case: "text that is no ARN at all",
            uri: "listener/app/web".to_string(),
            refused: true,
        },
        Row {
            case: "a listener of another account",
            uri: format!(
                "arn:aws:elasticloadbalancing:{REGION}:{ANOTHER_ACCOUNT}:listener/app/web/\
                 0123456789abcdef/0123456789abcdef"
            ),
            refused: true,
        },
        Row {
            case: "a Cloud Map service of another account",
            uri: format!(
                "arn:aws:servicediscovery:{REGION}:{ANOTHER_ACCOUNT}:service/srv-0123456789abcdef"
            ),
            refused: true,
        },
    ]
}

/// Create one HTTP api and answer its `ApiId`.
async fn http_api(emulator: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": name, "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateApi, got {status} {created}"
    );
    as_str(&created, "apiId")
}

/// Create one VPC link and answer the `VpcLinkId` the service minted, which is what a
/// private integration's `ConnectionId` has to name.
async fn vpc_link(emulator: &MultiServiceRouter, case: &str) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        VPC_LINKS,
        Some(json!({ "name": "private-endpoints", "subnetIds": ["subnet-0a1b2c3d"] })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateVpcLink, got {status} {created}"
    );
    as_str(&created, "vpcLinkId")
}

/// One `CreateIntegration` request for a private `HTTP_PROXY` integration over `link` to
/// `uri`.
fn private_integration(link: &str, uri: &str) -> Value {
    json!({
        "integrationType": "HTTP_PROXY",
        "integrationMethod": "GET",
        "connectionType": "VPC_LINK",
        "connectionId": link,
        "integrationUri": uri,
        "payloadFormatVersion": "1.0"
    })
}

/// Send one `CreateIntegration` and answer `(status, body)`.
async fn create_integration(
    emulator: &MultiServiceRouter,
    api_id: &str,
    request: &Value,
) -> (u16, Value) {
    call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/integrations"),
        Some(request.clone()),
    )
    .await
}

/// Send one `UpdateIntegration` patch and answer `(status, body)`.
async fn update_integration(
    emulator: &MultiServiceRouter,
    api_id: &str,
    integration_id: &str,
    patch: &Value,
) -> (u16, Value) {
    call(
        emulator,
        "PATCH",
        &format!("/v2/apis/{api_id}/integrations/{integration_id}"),
        Some(patch.clone()),
    )
    .await
}

/// Read one integration back through `GetIntegration`, asserting the read succeeded.
async fn get_integration(
    emulator: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    integration_id: &str,
) -> Value {
    let (status, body) = call(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/integrations/{integration_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetIntegration, got {status} {body}"
    );
    body
}

/// RULE: a `VPC_LINK` integration is created only when its `IntegrationUri` names an ELB
/// listener or a Cloud Map service of this account; every other value is refused 400
/// `BadRequestException` with the one fixed sentence and nothing is stored for it.
#[tokio::test]
async fn create_integration_admits_only_a_listener_or_a_cloud_map_service_over_a_vpc_link() {
    let emulator = emulator();
    let api_id = http_api(&emulator, "private endpoints", "private-endpoints").await;
    let link = vpc_link(&emulator, "private endpoints").await;

    // What the api holds after each row, so a refused create can be shown to have stored
    // nothing and an accepted one exactly one record.
    let mut written: Vec<String> = Vec::new();
    for row in rows() {
        let case = row.case;
        let (status, body) =
            create_integration(&emulator, &api_id, &private_integration(&link, &row.uri)).await;
        if row.refused {
            assert_bad_request(case, status, &body, PRIVATE_URI_MESSAGE);
        } else {
            assert_eq!(
                status, 201,
                "case {case:?}: expected 201 from CreateIntegration, got {status} {body}"
            );
            let integration_id = as_str(&body, "integrationId");
            // The record the api CARRIES, read back through the reader that reports it.
            let read = get_integration(&emulator, case, &api_id, &integration_id).await;
            assert_eq!(
                as_str(&read, "integrationUri"),
                row.uri,
                "case {case:?}: expected GetIntegration to report the URI the create named, \
                 got {read}"
            );
            assert_eq!(
                as_str(&read, "connectionType"),
                "VPC_LINK",
                "case {case:?}: expected ConnectionType VPC_LINK, got {read}"
            );
            assert_eq!(
                as_str(&read, "connectionId"),
                link,
                "case {case:?}: expected the VPC link the create named, got {read}"
            );
            written.push(integration_id);
        }
        let listed = stored_integrations(&emulator, &api_id).await;
        let mut held: Vec<String> = listed.keys().cloned().collect();
        held.sort();
        let mut expected = written.clone();
        expected.sort();
        assert_eq!(
            held, expected,
            "case {case:?}: expected the api to hold {expected:?}, got {held:?}"
        );
    }
    assert!(
        !written.is_empty(),
        "case \"the admitted forms\": expected the table to create at least one integration, \
         got {written:?}"
    );
}

/// RULE: the gate holds a PRIVATE connection and no other — an integration over the public
/// internet names "a fully qualified URL" of its own, and the ARN of a load balancer is a
/// value that member's own reading admits.
#[tokio::test]
async fn a_public_integration_is_not_held_to_the_private_endpoint_rule() {
    let emulator = emulator();
    let api_id = http_api(&emulator, "public endpoints", "public-endpoints").await;
    let balancer = ::engine::emulator_arn(
        "elasticloadbalancing",
        REGION,
        "loadbalancer/app/web/0123456789abcdef",
    );
    let rows: &[(&str, Value)] = &[
        (
            "the public internet to a URL",
            json!({
                "integrationType": "HTTP_PROXY",
                "integrationMethod": "GET",
                "connectionType": "INTERNET",
                "integrationUri": "https://upstream.example.com/orders",
                "payloadFormatVersion": "1.0"
            }),
        ),
        (
            "the public internet to a load balancer ARN",
            json!({
                "integrationType": "HTTP_PROXY",
                "integrationMethod": "GET",
                "connectionType": "INTERNET",
                "integrationUri": balancer.clone(),
                "payloadFormatVersion": "1.0"
            }),
        ),
        (
            "no connection type at all, which defaults to the public internet",
            json!({
                "integrationType": "HTTP_PROXY",
                "integrationMethod": "GET",
                "integrationUri": balancer.clone(),
                "payloadFormatVersion": "1.0"
            }),
        ),
    ];
    for (case, request) in rows {
        let (status, body) = create_integration(&emulator, &api_id, request).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateIntegration, got {status} {body}"
        );
        let integration_id = as_str(&body, "integrationId");
        let read = get_integration(&emulator, case, &api_id, &integration_id).await;
        assert_eq!(
            as_str(&read, "connectionType"),
            "INTERNET",
            "case {case:?}: expected ConnectionType INTERNET, got {read}"
        );
    }
}

/// RULE: the MERGED record a patch would leave is held to the same rule, so an integration
/// cannot be walked into a private configuration a create would have refused — and a
/// refused patch leaves the stored record exactly as it was.
#[tokio::test]
async fn update_integration_holds_the_merged_private_integration_to_the_same_rule() {
    let emulator = emulator();
    let api_id = http_api(&emulator, "patched endpoints", "patched-endpoints").await;
    let link = vpc_link(&emulator, "patched endpoints").await;
    let listener = ::engine::emulator_arn(
        "elasticloadbalancing",
        REGION,
        "listener/app/web/0123456789abcdef/0123456789abcdef",
    );

    let (status, created) =
        create_integration(&emulator, &api_id, &private_integration(&link, &listener)).await;
    assert_eq!(
        status, 201,
        "case \"the listener the patches start from\": expected 201, got {status} {created}"
    );
    let integration_id = as_str(&created, "integrationId");

    // Every URI the create refuses, sent as a PATCH of the one member.
    for row in rows().into_iter().filter(|row| row.refused) {
        let case = row.case;
        let before = get_integration(&emulator, case, &api_id, &integration_id).await;
        let (status, body) = update_integration(
            &emulator,
            &api_id,
            &integration_id,
            &json!({ "integrationUri": row.uri }),
        )
        .await;
        assert_bad_request(case, status, &body, PRIVATE_URI_MESSAGE);
        let after = get_integration(&emulator, case, &api_id, &integration_id).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused UpdateIntegration must leave the record as it was, \
             got {after}"
        );
    }

    // And the move that makes a PUBLIC integration private: the URI it already carries is
    // an address, which no VPC link resolves, so the merged record is refused too.
    let (status, public) = create_integration(
        &emulator,
        &api_id,
        &json!({
            "integrationType": "HTTP_PROXY",
            "integrationMethod": "GET",
            "integrationUri": "https://upstream.example.com/orders",
            "payloadFormatVersion": "1.0"
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "case \"the public integration the patch moves\": expected 201, got {status} {public}"
    );
    let public_id = as_str(&public, "integrationId");
    let case = "a public integration patched onto a VPC link, keeping its URL";
    let before = get_integration(&emulator, case, &api_id, &public_id).await;
    let (status, body) = update_integration(
        &emulator,
        &api_id,
        &public_id,
        &json!({ "connectionType": "VPC_LINK", "connectionId": link }),
    )
    .await;
    assert_bad_request(case, status, &body, PRIVATE_URI_MESSAGE);
    let after = get_integration(&emulator, case, &api_id, &public_id).await;
    assert_eq!(
        after, before,
        "case {case:?}: a refused UpdateIntegration must leave the record as it was, got {after}"
    );

    // And a patch whose merged record DOES name a private endpoint is applied, and the
    // reader reports it.
    for (case, uri) in [
        (
            "patched onto a Network Load Balancer listener",
            ::engine::emulator_arn(
                "elasticloadbalancing",
                "us-west-2",
                "listener/net/edge/abcdef0123456789/abcdef0123456789",
            ),
        ),
        (
            "patched onto a Cloud Map service",
            ::engine::emulator_arn("servicediscovery", REGION, "service/srv-0123456789abcdef"),
        ),
    ] {
        let (status, updated) = update_integration(
            &emulator,
            &api_id,
            &integration_id,
            &json!({ "integrationUri": uri }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from UpdateIntegration, got {status} {updated}"
        );
        let read = get_integration(&emulator, case, &api_id, &integration_id).await;
        assert_eq!(
            as_str(&read, "integrationUri"),
            uri,
            "case {case:?}: expected GetIntegration to report the patched URI, got {read}"
        );
    }
}

/// The definition one import sends: ONE `GET` operation at `path`, whose integration is a
/// private `HTTP_PROXY` over `link` to `uri`.
fn private_definition(name: &str, path: &str, link: &str, uri: &str) -> String {
    json!({
        "openapi": "3.0.1",
        "info": { "title": name, "version": "1.0" },
        "paths": {
            path: {
                "get": {
                    "x-amazon-apigateway-integration": {
                        "type": "http_proxy",
                        "httpMethod": "GET",
                        "connectionType": "VPC_LINK",
                        "connectionId": link,
                        "uri": uri
                    }
                }
            }
        }
    })
    .to_string()
}

/// RULE: an IMPORT writes an integration record only when the same rule holds for it, and a
/// definition it does not hold for is imported with that one integration SKIPPED and the
/// reason reported as a warning — the per-path leniency the import has, over the same gate.
#[tokio::test]
async fn an_imported_private_integration_is_written_only_for_a_listener_or_a_cloud_map_service() {
    let emulator = emulator();
    let link = vpc_link(&emulator, "imported endpoints").await;
    let path = "/orders";
    for row in rows() {
        let case = row.case;
        let definition = private_definition(case, path, &link, &row.uri);
        let (status, answer) = import(&emulator, "", &definition).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ImportApi, got {status} {answer}"
        );
        let api_id = as_str(&answer, "apiId");
        let warnings: Vec<String> = answer["warnings"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| entry.as_str().map(ToString::to_string))
            .collect();
        let integrations = stored_integrations(&emulator, &api_id).await;
        let routes = stored_routes(&emulator, &api_id).await;
        let route_key = format!("GET {path}");
        if row.refused {
            assert_eq!(
                warnings,
                vec![unable_to_create("GET", path, PRIVATE_URI_MESSAGE)],
                "case {case:?}: expected the one skipped-integration warning, got {warnings:?}"
            );
            assert!(
                integrations.is_empty(),
                "case {case:?}: expected the import to write no integration, got {integrations:?}"
            );
            assert_eq!(
                routes.get(&route_key),
                Some(&None),
                "case {case:?}: expected the route to be imported with no Target, got {routes:?}"
            );
        } else {
            assert!(
                warnings.is_empty(),
                "case {case:?}: expected no warning, got {warnings:?}"
            );
            let uris: Vec<String> = integrations
                .values()
                .map(|integration| as_str(integration, "integrationUri"))
                .collect();
            assert_eq!(
                uris,
                vec![row.uri.clone()],
                "case {case:?}: expected the imported integration to name the URI the \
                 definition declared, got {integrations:?}"
            );
            assert!(
                routes
                    .get(&route_key)
                    .is_some_and(::std::option::Option::is_some),
                "case {case:?}: expected the route to name the imported integration, \
                 got {routes:?}"
            );
        }
    }
}
