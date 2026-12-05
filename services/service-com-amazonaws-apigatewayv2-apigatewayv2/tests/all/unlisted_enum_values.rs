// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for ONE rule of this control plane's request reading, across the
//! resources whose writes carry an enumerated member.
//!
//! The rule these cases assert: **a value an enumerated member's own value set does not list
//! states NO value for that member**, so the request is served as one that left the member
//! unstated — a create takes the value the service supplies for an unstated member, a patch
//! leaves the stored value exactly as it was and applies every other member it carries, and a
//! member the model makes `@required` is refused with the sentence an ABSENT one is refused
//! with, because to this API the two requests state the same thing. A value the set DOES list
//! is stored exactly as sent, so the reading can only ever drop a value that names nothing.
//!
//! The rows span what the rule generalises over: WHICH member carries the value
//! (`Api$IpAddressType`, `Integration$ConnectionType`, `Integration$PassthroughBehavior`,
//! `Integration$IntegrationType`, `Route$AuthorizationType`, `RouteSettings$LoggingLevel`),
//! WHERE it sits (the top of a body, a nested settings structure, an entry of a map of them),
//! WHICH writer carries it (a create or a patch), the api's `ProtocolType`, whether the member
//! is `@required`, and the FORM of the unlisted value (a listed word in the wrong case, a
//! newer value, a value of a neighbouring enum, the empty string, a value with punctuation or
//! surrounding space). The recorded cases that filed the issue — an `ipAddressType` outside
//! `[ipv4, dualstack]` on `CreateApi`, a `passthroughBehavior` outside its set on
//! `CreateIntegration`, a route-settings `loggingLevel` outside its set on `CreateStage`, an
//! `authorizationType` outside its set on `CreateRoute` and an `integrationType` outside its
//! set on `UpdateIntegration` — are one row each.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call, carries_nothing, emulator, error_code, REGION};
use service_com_amazonaws_apigatewayv2_apigatewayv2::ops::types::{
    AUTHORIZATION_TYPE_VALUES, CONNECTION_TYPE_VALUES, IP_ADDRESS_TYPE_VALUES,
    LOGGING_LEVEL_VALUES, PASSTHROUGH_BEHAVIOR_VALUES,
};

/// Values no enum of this model lists, in the forms a client sends one: a listed word in the
/// wrong case, a word from a later model, a value of a neighbouring enum, the empty string, a
/// value carrying punctuation, and one carrying surrounding space. Every enumerated member
/// below is driven through each of them, so the rule is asserted over the FORM of the value
/// and not over one spelling.
const UNLISTED_FORMS: &[(&str, &str)] = &[
    ("a listed word in the wrong case", "Ipv4"),
    ("a value from a later model", "ipv6"),
    ("a value of a neighbouring enum", "INTERNET"),
    ("the empty string", ""),
    ("a value carrying punctuation", "dual-stack!"),
    ("a value carrying surrounding space", " ipv4 "),
];

/// The `IpAddressType` an api whose request named none carries: "AWS documents IPv4-only as
/// the default" (`crate::state::DEFAULT_IP_ADDRESS_TYPE`), the first value of the catalog
/// below that is not `dualstack`.
const DEFAULT_IP_ADDRESS_TYPE: &str = "ipv4";

/// The `ConnectionType` an integration whose request named none carries: "The default value is
/// INTERNET" (`Integration$ConnectionType`).
const DEFAULT_CONNECTION_TYPE: &str = "INTERNET";

/// The `PassthroughBehavior` a WebSocket api's integration whose request named none carries:
/// "WHEN_NO_MATCH passes the request body for unmapped content types through to the
/// integration backend without transformation" (`Integration$PassthroughBehavior`).
const DEFAULT_PASSTHROUGH_BEHAVIOR: &str = "WHEN_NO_MATCH";

/// The `AuthorizationType` a route whose request named none carries: "NONE for open access"
/// (`Route$AuthorizationType`).
const DEFAULT_AUTHORIZATION_TYPE: &str = "NONE";

/// The `LoggingLevel` a WebSocket stage's route settings carry when the request named none:
/// the level that pushes no entries (`RouteSettings$LoggingLevel`).
const DEFAULT_LOGGING_LEVEL: &str = "OFF";

/// A `CreateApi` request for an HTTP api.
fn http_api(name: &str) -> Value {
    json!({ "name": name, "protocolType": "HTTP" })
}

/// A `CreateApi` request for a WebSocket api, which requires a route selection expression.
fn websocket_api(name: &str) -> Value {
    json!({
        "name": name,
        "protocolType": "WEBSOCKET",
        "routeSelectionExpression": "$request.body.action"
    })
}

/// Create one api and answer its `ApiId`.
async fn create_api(emulator: &MultiServiceRouter, case: &str, request: &Value) -> String {
    let (status, created) = call(emulator, "POST", "/v2/apis", Some(request.clone())).await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateApi, got {status} {created}"
    );
    as_str(&created, "apiId")
}

/// The member `member` of `body`, or `Value::Null` when the body carries none.
fn member(body: &Value, member: &str) -> Value {
    body.get(member).cloned().unwrap_or(Value::Null)
}

/// RULE: a `CreateApi` carrying an `IpAddressType` the enum does not list is served as one
/// that named no type at all, so the api is created with the default; a listed value is stored
/// as sent.
#[tokio::test]
async fn an_unlisted_ip_address_type_leaves_the_api_on_the_default() {
    let emulator = emulator();

    for (index, (case, unlisted)) in UNLISTED_FORMS.iter().enumerate() {
        let mut request = http_api(&format!("unlisted-ip-{index}"));
        request["ipAddressType"] = json!(unlisted);
        let (status, created) = call(&emulator, "POST", "/v2/apis", Some(request)).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateApi for {unlisted:?}, got {status} {created}"
        );
        assert_eq!(
            as_str(&created, "ipAddressType"),
            DEFAULT_IP_ADDRESS_TYPE,
            "case {case:?}: expected the default IpAddressType, got {created}"
        );
        // The create's answer is the stored record, so the read reports the same type.
        let api_id = as_str(&created, "apiId");
        let (status, fetched) = call(&emulator, "GET", &format!("/v2/apis/{api_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetApi, got {status} {fetched}"
        );
        assert_eq!(
            as_str(&fetched, "ipAddressType"),
            DEFAULT_IP_ADDRESS_TYPE,
            "case {case:?}: expected GetApi to report the default IpAddressType, got {fetched}"
        );
    }

    // Every value the catalog DOES list is stored as sent, so the reading drops only a value
    // that names nothing.
    for listed in IP_ADDRESS_TYPE_VALUES {
        let mut request = http_api(&format!("listed-ip-{listed}"));
        request["ipAddressType"] = json!(listed);
        let (status, created) = call(&emulator, "POST", "/v2/apis", Some(request)).await;
        assert_eq!(
            status, 201,
            "case {listed:?}: expected 201 from CreateApi, got {status} {created}"
        );
        assert_eq!(
            as_str(&created, "ipAddressType"),
            *listed,
            "case {listed:?}: expected the listed IpAddressType to be stored as sent, got \
             {created}"
        );
    }
}

/// RULE: the same reading on a PATCH — an unlisted value states nothing, so the stored value
/// is left exactly as it was while every other member of the patch is applied.
#[tokio::test]
async fn an_unlisted_ip_address_type_on_a_patch_leaves_the_stored_type_alone() {
    let emulator = emulator();

    // A type the catalog lists that is NOT the default, so a patch that left the stored value
    // alone is told apart from one that reset it.
    let stored = IP_ADDRESS_TYPE_VALUES
        .iter()
        .find(|value| **value != DEFAULT_IP_ADDRESS_TYPE)
        .expect("the IpAddressType catalog lists a value other than the default");

    for (index, (case, unlisted)) in UNLISTED_FORMS.iter().enumerate() {
        let mut request = http_api(&format!("patched-ip-{index}"));
        request["ipAddressType"] = json!(stored);
        let api_id = create_api(&emulator, case, &request).await;

        let (status, patched) = call(
            &emulator,
            "PATCH",
            &format!("/v2/apis/{api_id}"),
            Some(json!({ "ipAddressType": unlisted, "description": "patched beside it" })),
        )
        .await;
        assert!(
            (200..300).contains(&status),
            "case {case:?}: expected the patch to be served, got {status} {patched}"
        );
        assert_eq!(
            as_str(&patched, "ipAddressType"),
            **stored,
            "case {case:?}: expected the stored IpAddressType to be left alone, got {patched}"
        );
        // The patch's other members are applied: the unlisted value costs the call nothing.
        assert_eq!(
            as_str(&patched, "description"),
            "patched beside it",
            "case {case:?}: expected the rest of the patch to be applied, got {patched}"
        );
        let (status, fetched) = call(&emulator, "GET", &format!("/v2/apis/{api_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetApi, got {status} {fetched}"
        );
        assert_eq!(
            as_str(&fetched, "ipAddressType"),
            **stored,
            "case {case:?}: expected GetApi to report the stored IpAddressType, got {fetched}"
        );
    }
}

/// RULE: an integration's optional enumerated members — `ConnectionType` and
/// `PassthroughBehavior` — carrying an unlisted value are read as unstated, so the integration
/// is created with the values the service supplies for them.
#[tokio::test]
async fn an_unlisted_connection_type_or_passthrough_behavior_takes_the_supplied_value() {
    let emulator = emulator();
    let api_id = create_api(&emulator, "a WebSocket api", &websocket_api("unlisted-mock")).await;
    let collection = format!("/v2/apis/{api_id}/integrations");

    for (case, unlisted) in UNLISTED_FORMS {
        // Both members unlisted at once, so neither reading depends on the other.
        let request = json!({
            "integrationType": "MOCK",
            "connectionType": unlisted,
            "passthroughBehavior": unlisted
        });
        let (status, created) = call(&emulator, "POST", &collection, Some(request)).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateIntegration for {unlisted:?}, got {status} \
             {created}"
        );
        assert_eq!(
            as_str(&created, "connectionType"),
            DEFAULT_CONNECTION_TYPE,
            "case {case:?}: expected the supplied ConnectionType, got {created}"
        );
        assert_eq!(
            as_str(&created, "passthroughBehavior"),
            DEFAULT_PASSTHROUGH_BEHAVIOR,
            "case {case:?}: expected the supplied PassthroughBehavior, got {created}"
        );
        // The integration type the request DID name is stored: nothing else was dropped.
        assert_eq!(
            as_str(&created, "integrationType"),
            "MOCK",
            "case {case:?}: expected the IntegrationType the request named, got {created}"
        );

        // And the listing reports the same record, with no member for a mapping map this
        // integration never configured.
        let integration_id = as_str(&created, "integrationId");
        let (status, listed) = call(&emulator, "GET", &collection, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetIntegrations, got {status} {listed}"
        );
        let reported = listed["items"]
            .as_array()
            .expect("GetIntegrations reports a list of items")
            .iter()
            .find(|item| as_str(item, "integrationId") == integration_id)
            .unwrap_or_else(|| panic!("case {case:?}: the listing must carry the integration"))
            .clone();
        assert_eq!(
            as_str(&reported, "passthroughBehavior"),
            DEFAULT_PASSTHROUGH_BEHAVIOR,
            "case {case:?}: expected the listing to report the supplied PassthroughBehavior, got \
             {reported}"
        );
        for unset in ["requestParameters", "requestTemplates", "responseParameters"] {
            assert!(
                carries_nothing(&reported, unset),
                "case {case:?}: an integration that configured no {unset} must report no such \
                 member, got {reported}"
            );
        }
    }

    // Every listed value of each member is stored as sent.
    for behavior in PASSTHROUGH_BEHAVIOR_VALUES {
        let (status, created) = call(
            &emulator,
            "POST",
            &collection,
            Some(json!({ "integrationType": "MOCK", "passthroughBehavior": behavior })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {behavior:?}: expected 201 from CreateIntegration, got {status} {created}"
        );
        assert_eq!(
            as_str(&created, "passthroughBehavior"),
            *behavior,
            "case {behavior:?}: expected the listed PassthroughBehavior to be stored as sent, got \
             {created}"
        );
    }

    // And every listed `ConnectionType`, on the protocol that supports it: a private
    // connection is made over a VPC link, which is "Supported only for HTTP APIs"
    // (`CreateIntegration$ConnectionId`). A PRIVATE connection resolves what it names — the
    // link has to be one the account holds and the URI has to name the endpoint it reaches
    // (`crate::state::private_integration_uri`) — so the row that names one creates the link
    // here and addresses a listener, while the public one carries the URL such an integration
    // takes.
    let http_id = create_api(&emulator, "an HTTP api", &http_api("listed-connection")).await;
    let (status, link) = call(
        &emulator,
        "POST",
        "/v2/vpclinks",
        Some(json!({ "name": "listed-connection-link",
                     "subnetIds": ["subnet-0123456789abcdef0"] })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case \"the private connection's link\": expected 201 from CreateVpcLink, got {status} \
         {link}"
    );
    let vpc_link_id = as_str(&link, "vpcLinkId");
    let listener = format!(
        "arn:aws:elasticloadbalancing:{REGION}:{}:listener/app/private/\
         0123456789abcdef/0123456789abcdef",
        engine::emulator_account_id()
    );
    for connection_type in CONNECTION_TYPE_VALUES {
        let private = *connection_type != DEFAULT_CONNECTION_TYPE;
        let upstream = match private {
            true => listener.clone(),
            false => "https://example.com/upstream".to_string(),
        };
        let mut request = json!({
            "integrationType": "HTTP_PROXY",
            "integrationUri": upstream,
            "payloadFormatVersion": "1.0",
            "connectionType": connection_type
        });
        if private {
            request["connectionId"] = json!(vpc_link_id);
        }
        let (status, created) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{http_id}/integrations"),
            Some(request),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {connection_type:?}: expected 201 from CreateIntegration, got {status} {created}"
        );
        assert_eq!(
            as_str(&created, "connectionType"),
            *connection_type,
            "case {connection_type:?}: expected the listed ConnectionType to be stored as sent, \
             got {created}"
        );
    }
}

/// RULE: an `UpdateIntegration` carrying an unlisted `IntegrationType` states no type, so the
/// stored type is retained and every other member of the patch is applied — on an api of
/// either protocol.
#[tokio::test]
async fn an_unlisted_integration_type_on_a_patch_retains_the_stored_type() {
    let emulator = emulator();

    // (case, the api to create, the integration created on it, the type it must keep)
    let rows: Vec<(&str, Value, Value, &str)> = vec![
        (
            "an HTTP api's proxy integration",
            http_api("patched-http-integration"),
            json!({
                "integrationType": "HTTP_PROXY",
                "integrationUri": "https://example.com/upstream",
                "payloadFormatVersion": "1.0"
            }),
            "HTTP_PROXY",
        ),
        (
            "a WebSocket api's mock integration",
            websocket_api("patched-socket-integration"),
            json!({ "integrationType": "MOCK" }),
            "MOCK",
        ),
    ];

    for (case, api, integration, kept) in rows {
        let api_id = create_api(&emulator, case, &api).await;
        let (status, created) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(integration),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateIntegration, got {status} {created}"
        );
        let integration_id = as_str(&created, "integrationId");
        let uri = format!("/v2/apis/{api_id}/integrations/{integration_id}");

        for (form, unlisted) in UNLISTED_FORMS {
            let (status, patched) = call(
                &emulator,
                "PATCH",
                &uri,
                Some(json!({ "integrationType": unlisted, "timeoutInMillis": 5_000 })),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}/{form:?}: expected 200 from UpdateIntegration, got {status} \
                 {patched}"
            );
            assert_eq!(
                as_str(&patched, "integrationType"),
                kept,
                "case {case:?}/{form:?}: expected the stored IntegrationType to be retained, got \
                 {patched}"
            );
            assert_eq!(
                patched["timeoutInMillis"].as_i64(),
                Some(5_000),
                "case {case:?}/{form:?}: expected the rest of the patch to be applied, got \
                 {patched}"
            );
            let (status, fetched) = call(&emulator, "GET", &uri, None).await;
            assert_eq!(
                status, 200,
                "case {case:?}/{form:?}: expected 200 from GetIntegration, got {status} {fetched}"
            );
            assert_eq!(
                as_str(&fetched, "integrationType"),
                kept,
                "case {case:?}/{form:?}: expected the read-back type to be the stored one, got \
                 {fetched}"
            );
        }
    }
}

/// RULE: a `CreateRoute` carrying an unlisted `AuthorizationType` states no type, so the route
/// is created with the type the service supplies for an unstated member.
#[tokio::test]
async fn an_unlisted_authorization_type_leaves_the_route_on_the_supplied_type() {
    let emulator = emulator();
    let api_id = create_api(&emulator, "an HTTP api", &http_api("unlisted-auth")).await;
    let collection = format!("/v2/apis/{api_id}/routes");

    for (index, (case, unlisted)) in UNLISTED_FORMS.iter().enumerate() {
        let (status, created) = call(
            &emulator,
            "POST",
            &collection,
            Some(json!({
                "routeKey": format!("GET /unlisted-{index}"),
                "authorizationType": unlisted
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateRoute for {unlisted:?}, got {status} {created}"
        );
        assert_eq!(
            as_str(&created, "authorizationType"),
            DEFAULT_AUTHORIZATION_TYPE,
            "case {case:?}: expected the supplied AuthorizationType, got {created}"
        );
        assert_eq!(
            created["apiKeyRequired"].as_bool(),
            Some(false),
            "case {case:?}: expected the route to require no api key, got {created}"
        );
        let route_id = as_str(&created, "routeId");
        let (status, fetched) = call(
            &emulator,
            "GET",
            &format!("/v2/apis/{api_id}/routes/{route_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetRoute, got {status} {fetched}"
        );
        assert_eq!(
            as_str(&fetched, "authorizationType"),
            DEFAULT_AUTHORIZATION_TYPE,
            "case {case:?}: expected GetRoute to report the supplied type, got {fetched}"
        );
    }

    // The listed types that need no authorizer of their own are stored as sent.
    for listed in AUTHORIZATION_TYPE_VALUES
        .iter()
        .filter(|value| matches!(**value, "NONE" | "AWS_IAM"))
    {
        let (status, created) = call(
            &emulator,
            "POST",
            &collection,
            Some(json!({
                "routeKey": format!("GET /listed-{listed}"),
                "authorizationType": listed
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {listed:?}: expected 201 from CreateRoute, got {status} {created}"
        );
        assert_eq!(
            as_str(&created, "authorizationType"),
            *listed,
            "case {listed:?}: expected the listed AuthorizationType to be stored as sent, got \
             {created}"
        );
    }
}

/// RULE: the reading reaches a member nested in a structure and one nested in an entry of a
/// map of them — a stage's `DefaultRouteSettings` and its `RouteSettings` — so a stage whose
/// route settings name an unlisted `LoggingLevel` is created with the level the service
/// supplies, and every other member of those settings is applied.
#[tokio::test]
async fn an_unlisted_logging_level_leaves_a_stage_on_the_supplied_level() {
    let emulator = emulator();
    let api_id = create_api(&emulator, "a WebSocket api", &websocket_api("unlisted-level")).await;
    let collection = format!("/v2/apis/{api_id}/stages");

    for (index, (case, unlisted)) in UNLISTED_FORMS.iter().enumerate() {
        let stage_name = format!("unlisted{index}");
        let (status, created) = call(
            &emulator,
            "POST",
            &collection,
            Some(json!({
                "stageName": stage_name,
                "defaultRouteSettings": {
                    "loggingLevel": unlisted,
                    "detailedMetricsEnabled": false,
                    "dataTraceEnabled": false
                },
                "routeSettings": {
                    "$default": { "loggingLevel": unlisted, "throttlingBurstLimit": 7 }
                }
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateStage for {unlisted:?}, got {status} {created}"
        );
        // The structure's own member: the level the service supplies for a WebSocket stage,
        // beside the two switches the request did name.
        assert_eq!(
            member(&created, "defaultRouteSettings"),
            json!({
                "detailedMetricsEnabled": false,
                "loggingLevel": DEFAULT_LOGGING_LEVEL,
                "dataTraceEnabled": false
            }),
            "case {case:?}: expected the supplied LoggingLevel in the default route settings, got \
             {created}"
        );
        // The same member inside a MAP entry: the entry keeps what it did configure and
        // carries no level at all, because nothing named one.
        let entry = member(&created, "routeSettings")
            .get("$default")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the stage must report its route settings"));
        assert_eq!(
            entry["throttlingBurstLimit"].as_i64(),
            Some(7),
            "case {case:?}: expected the route settings entry to keep its limit, got {entry}"
        );
        assert!(
            carries_nothing(&entry, "loggingLevel"),
            "case {case:?}: expected the entry to carry no LoggingLevel, got {entry}"
        );

        // And the stage is there to be read: the create stored it.
        let (status, fetched) = call(
            &emulator,
            "GET",
            &format!("{collection}/{stage_name}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetStage, got {status} {fetched}"
        );
        assert_eq!(
            member(&fetched, "defaultRouteSettings"),
            member(&created, "defaultRouteSettings"),
            "case {case:?}: expected GetStage to report what CreateStage stored, got {fetched}"
        );
    }

    // Every level the catalog lists is stored as sent on a stage that supports the member.
    for (index, listed) in LOGGING_LEVEL_VALUES.iter().enumerate() {
        let stage_name = format!("listed{index}");
        let (status, created) = call(
            &emulator,
            "POST",
            &collection,
            Some(json!({
                "stageName": stage_name,
                "defaultRouteSettings": { "loggingLevel": listed }
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {listed:?}: expected 201 from CreateStage, got {status} {created}"
        );
        assert_eq!(
            member(&created, "defaultRouteSettings")["loggingLevel"],
            json!(listed),
            "case {listed:?}: expected the listed LoggingLevel to be stored as sent, got {created}"
        );
    }
}

/// RULE: the reading is what decides whether a protocol-restricted member was STATED at all,
/// so on an HTTP api — whose stages support no logging level ("Supported only for WebSocket
/// APIs", `RouteSettings$LoggingLevel`) — a LISTED level is refused while an unlisted one
/// states no level and the stage is created without one.
#[tokio::test]
async fn an_unlisted_logging_level_states_no_level_on_an_http_stage() {
    let emulator = emulator();
    let api_id = create_api(&emulator, "an HTTP api", &http_api("http-level")).await;
    let collection = format!("/v2/apis/{api_id}/stages");

    for listed in LOGGING_LEVEL_VALUES {
        let (status, refused) = call(
            &emulator,
            "POST",
            &collection,
            Some(json!({
                "stageName": format!("listed{}", listed.to_lowercase()),
                "defaultRouteSettings": { "loggingLevel": listed }
            })),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {listed:?}: a logging level is supported only for WebSocket APIs, so an HTTP \
             stage naming one must be refused, got {status} {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "BadRequestException",
            "case {listed:?}: expected BadRequestException, got {refused}"
        );
    }

    for (index, (case, unlisted)) in UNLISTED_FORMS.iter().enumerate() {
        let stage_name = format!("unlisted{index}");
        let (status, created) = call(
            &emulator,
            "POST",
            &collection,
            Some(json!({
                "stageName": stage_name,
                "defaultRouteSettings": { "loggingLevel": unlisted }
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: an unlisted level states no level, so the stage must be created, got \
             {status} {created}"
        );
        assert!(
            carries_nothing(&member(&created, "defaultRouteSettings"), "loggingLevel"),
            "case {case:?}: expected an HTTP stage to carry no LoggingLevel, got {created}"
        );
    }
}

/// RULE: a `@required` enumerated member carrying an unlisted value states no value, and a
/// request stating nothing for a required member is refused — with the SAME status, error code
/// and sentence as the request that left the member out, because the two state the same thing.
#[tokio::test]
async fn an_unlisted_value_for_a_required_member_is_refused_as_an_absent_one() {
    let emulator = emulator();
    let api_id = create_api(&emulator, "an HTTP api", &http_api("required-host")).await;

    // (case, the URI, the body with the member absent, the member the unlisted value goes in,
    //  the members the body must carry beside it)
    let rows: Vec<(&str, String, Value, &str)> = vec![
        (
            "CreateApi$ProtocolType",
            "/v2/apis".to_string(),
            json!({ "name": "required-protocol" }),
            "protocolType",
        ),
        (
            "CreateIntegration$IntegrationType",
            format!("/v2/apis/{api_id}/integrations"),
            json!({
                "integrationUri": "https://example.com/upstream",
                "payloadFormatVersion": "1.0"
            }),
            "integrationType",
        ),
    ];

    for (case, uri, absent, required) in rows {
        let (status, refused_absent) = call(&emulator, "POST", &uri, Some(absent.clone())).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 with the member absent, got {status} {refused_absent}"
        );

        for (form, unlisted) in UNLISTED_FORMS {
            let mut body = absent.clone();
            body[required] = json!(unlisted);
            let (status, refused) = call(&emulator, "POST", &uri, Some(body)).await;
            assert_eq!(
                status, 400,
                "case {case:?}/{form:?}: expected 400 for {unlisted:?}, got {status} {refused}"
            );
            assert_eq!(
                error_code(&refused),
                error_code(&refused_absent),
                "case {case:?}/{form:?}: expected the error code an absent member is refused \
                 with, got {refused}"
            );
            assert_eq!(
                as_str(&refused, "message"),
                as_str(&refused_absent, "message"),
                "case {case:?}/{form:?}: expected the sentence an absent member is refused with, \
                 got {refused}"
            );
        }
    }
}
