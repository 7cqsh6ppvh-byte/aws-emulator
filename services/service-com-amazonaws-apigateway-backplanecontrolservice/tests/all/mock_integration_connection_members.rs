// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the CONNECTION members of an `Integration` — `connectionType` and
//! `connectionId` — against the integration TYPE that decides whether the record carries
//! them at all.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The emulator, the request builder and the
//! `CreateRestApi`/`CreateResource`/`PutMethod`/`PutIntegration` helpers are this crate's
//! existing harness, reused from `rest_api_lifecycle`, `method_integration` and
//! `patch_updates`.
//!
//! The RULE under test: `connectionType` is "the type of the network connection to the
//! integration endpoint" and `connectionId` "the ID of the VpcLink used for the
//! integration", so both describe a hop to a backend endpoint — an integration of the type
//! that invokes no backend (`MOCK`, "for testing without actually invoking the backend",
//! which needs neither a `uri` nor an integration method) carries NEITHER member: the
//! service does not fill one in, reports none in any reading of the record, and holds such
//! a record to none of the rules that couple the two, so a write that names a connection
//! member on it is accepted and leaves the rest of the view as it was. An integration of
//! every other type does carry them: it reports the documented default `INTERNET` when the
//! call named none, and the coupling rules still refuse the records that break them.
//!
//! The tables span what the rule generalises over: every value of the modelled
//! `IntegrationType`, every value of the modelled `ConnectionType` plus one outside that
//! set, which connection member the write names, and the operation that carries it
//! (`PutIntegration`, `UpdateIntegration`), read back through `GetIntegration` and the
//! `GetMethod` that owns the integration.

use serde_json::{json, Value};
use service_com_amazonaws_apigateway_backplanecontrolservice::ops::put_integration::{
    DEFAULT_CONNECTION_TYPE, DEFAULT_PASSTHROUGH_BEHAVIOR, DEFAULT_RESPONSE_TRANSFER_MODE,
    DEFAULT_TIMEOUT_IN_MILLIS, VPC_LINK_CONNECTION_TYPE,
};
use service_com_amazonaws_apigateway_backplanecontrolservice::ops::types::{
    CONNECTION_TYPE_VALUES, INTEGRATION_TYPE_VALUES,
};

use crate::method_integration::{
    aws_integration_uri, get_integration, get_method, put_integration, resource_with_a_method,
};
use crate::patch_updates::{op, replace};
use crate::rest_api_lifecycle::{assert_failure, create_api, Gateway};
use crate::update_integration::update_integration;

/// The integration type that invokes no backend, as `IntegrationType` spells it.
const MOCK: &str = "MOCK";

/// The mapping template a mock integration answers from in these cases.
const MOCK_TEMPLATE: &str = "{\"statusCode\": 200}";

/// The smallest well-formed `PutIntegration` request for each value of the modelled
/// `IntegrationType`: the members that type requires and nothing else, so a row's
/// expectation rests on the TYPE rather than on what else the request carried.
fn request_of(integration_type: &str) -> Value {
    match integration_type {
        "MOCK" => json!({
            "type": "MOCK",
            "requestTemplates": { "application/json": MOCK_TEMPLATE }
        }),
        "HTTP" | "HTTP_PROXY" => json!({
            "type": integration_type,
            "httpMethod": "GET",
            "uri": "https://example.com/pets"
        }),
        _ => json!({
            "type": integration_type,
            "httpMethod": "POST",
            "uri": aws_integration_uri("dynamodb:action/PutItem")
        }),
    }
}

/// Whether `integration` reports the member `name` at all, which is what distinguishes an
/// absent member from one reported with a value.
fn reports(integration: &Value, name: &str) -> bool {
    integration
        .as_object()
        .is_some_and(|members| members.contains_key(name))
}

#[tokio::test]
async fn only_an_integration_type_that_reaches_a_backend_reports_the_connection_members() {
    // Rows: every value of the modelled `IntegrationType`
    // (`smithy_query(query="shape", shape="IntegrationType")`, as
    // `INTEGRATION_TYPE_VALUES` holds it), each set up by a call that names no connection
    // member at all. The type that invokes no backend reports none; every other type
    // reports the member's documented default.
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "connection-members-by-type").await;

    for (index, integration_type) in INTEGRATION_TYPE_VALUES.iter().enumerate() {
        let case = format!("PutIntegration(type={integration_type})");
        let verb = "GET";
        let resource = resource_with_a_method(
            &gateway,
            &api,
            &root,
            &format!("type{index}"),
            verb,
            json!({}),
        )
        .await;
        let created =
            put_integration(&gateway, &api, &resource, verb, request_of(integration_type)).await;
        assert_eq!(
            created.status, 201,
            "case {case}: expected 201, got {} with {:?}",
            created.status, created.body
        );

        let expected = (*integration_type != MOCK).then_some(DEFAULT_CONNECTION_TYPE);
        for (reading, integration) in [
            ("PutIntegration", created.body.clone()),
            (
                "GetIntegration",
                get_integration(&gateway, &api, &resource, verb).await.body,
            ),
            (
                "GetMethod.methodIntegration",
                get_method(&gateway, &api, &resource, verb).await.body["methodIntegration"].clone(),
            ),
        ] {
            assert_eq!(
                integration["connectionType"].as_str(),
                expected,
                "case {case} ({reading}): expected connectionType {expected:?}, got {integration:?}"
            );
            assert!(
                !reports(&integration, "connectionId"),
                "case {case} ({reading}): expected no connectionId member, got {integration:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_connection_member_a_create_names_on_a_mock_integration_is_accepted_and_reported_nowhere()
{
    // Rows: each connection member a `PutIntegration` can carry, and each value of the
    // modelled `ConnectionType` — including the private one, whose `connectionId` rule
    // refuses a backend-reaching integration that names no VPC link. On the type that
    // reaches no backend none of that constrains the record, and none of it is reported.
    let mut rows: Vec<(String, Value)> = vec![(
        "a connectionId with no connection type".to_string(),
        json!({ "connectionId": "vpce01234" }),
    )];
    for connection in CONNECTION_TYPE_VALUES {
        rows.push((
            format!("the connection type {connection} alone"),
            json!({ "connectionType": connection }),
        ));
        rows.push((
            format!("the connection type {connection} with a connectionId"),
            json!({ "connectionType": connection, "connectionId": "vpce01234" }),
        ));
    }

    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "connection-members-mock-create").await;

    for (index, (case, extra)) in rows.iter().enumerate() {
        let verb = "POST";
        let resource = resource_with_a_method(
            &gateway,
            &api,
            &root,
            &format!("mock{index}"),
            verb,
            json!({}),
        )
        .await;
        let mut request = request_of(MOCK);
        for (member, value) in extra.as_object().expect("the row's extra members") {
            request[member.as_str()] = value.clone();
        }
        let created = put_integration(&gateway, &api, &resource, verb, request).await;
        assert_eq!(
            created.status, 201,
            "case {case}: expected 201 on a mock integration, got {} with {:?}",
            created.status, created.body
        );
        assert_eq!(
            created.body,
            mock_view(&resource),
            "case {case}: expected the mock integration's own view, got {:?}",
            created.body
        );
        let read = get_integration(&gateway, &api, &resource, verb).await;
        assert_eq!(
            read.body,
            created.body,
            "case {case}: GetIntegration must report the stored integration, got {:?}",
            read.body
        );
    }
}

/// The view a mock integration created by [`request_of`] has on `resource`: the members the
/// request set plus the ones the service fills in — and no connection member.
fn mock_view(resource: &str) -> Value {
    json!({
        "type": MOCK,
        "requestTemplates": { "application/json": MOCK_TEMPLATE },
        "passthroughBehavior": DEFAULT_PASSTHROUGH_BEHAVIOR,
        "responseTransferMode": DEFAULT_RESPONSE_TRANSFER_MODE,
        "timeoutInMillis": DEFAULT_TIMEOUT_IN_MILLIS,
        "cacheNamespace": resource,
        "cacheKeyParameters": []
    })
}

#[tokio::test]
async fn a_patch_of_a_connection_member_on_a_mock_integration_is_applied_to_nothing() {
    // Rows: a patch of each connection member, over every value of the modelled
    // `ConnectionType`, one outside that set, both `add` and `replace`, a `remove`, and
    // the two members in one request. Each must be answered with the integration view —
    // the one the create reported, connection members included: there are none.
    let mut rows: Vec<(String, Vec<Value>)> = Vec::new();
    for connection in CONNECTION_TYPE_VALUES {
        rows.push((
            format!("replace the connection type with {connection}"),
            vec![replace("/connectionType", connection)],
        ));
        rows.push((
            format!("add the connection type {connection}"),
            vec![op("add", "/connectionType", Some(connection))],
        ));
    }
    rows.push((
        "replace the connection type with a value outside the modelled set".to_string(),
        vec![replace("/connectionType", "SATELLITE")],
    ));
    rows.push((
        "remove the connection type".to_string(),
        vec![op("remove", "/connectionType", None)],
    ));
    rows.push((
        "add a connection id".to_string(),
        vec![op("add", "/connectionId", Some("vpce01234"))],
    ));
    rows.push((
        "remove the connection id".to_string(),
        vec![op("remove", "/connectionId", None)],
    ));
    rows.push((
        "turn the integration private in one request".to_string(),
        vec![
            replace("/connectionType", VPC_LINK_CONNECTION_TYPE),
            op("add", "/connectionId", Some("vpce56789")),
        ],
    ));

    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "connection-members-mock-patch").await;
    let verb = "GET";
    let resource =
        resource_with_a_method(&gateway, &api, &root, "pets", verb, json!({})).await;
    let created = put_integration(&gateway, &api, &resource, verb, request_of(MOCK)).await;
    assert_eq!(
        created.status, 201,
        "case the seeded mock integration: expected 201, got {} with {:?}",
        created.status, created.body
    );
    let expected = mock_view(&resource);
    assert_eq!(
        created.body, expected,
        "case the seeded mock integration: expected {expected:?}, got {:?}",
        created.body
    );

    for (case, operations) in &rows {
        let patched =
            update_integration(&gateway, &api, &resource, verb, operations.clone()).await;
        assert_eq!(
            patched.status, 200,
            "case {case}: expected the modelled 200 on a mock integration, got {} with {:?}",
            patched.status, patched.body
        );
        assert_eq!(
            patched.body, expected,
            "case {case}: expected the mock integration's unchanged view {expected:?}, got {:?}",
            patched.body
        );
        // The patch left the stored record alone too: a read after it reports the same.
        let read = get_integration(&gateway, &api, &resource, verb).await;
        assert_eq!(
            read.body, expected,
            "case {case} / GetIntegration: expected {expected:?}, got {:?}",
            read.body
        );
    }
}

#[tokio::test]
async fn a_backend_reaching_integration_is_still_held_to_the_connection_rules() {
    // The contrast that keeps the rule from being "anything goes": on a type that DOES
    // reach a backend the connection members are part of the record, so a value outside
    // the modelled set, a private connection with no VPC link and a connection id on a
    // public one are each refused and change nothing.
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "connection-members-http-patch").await;
    let verb = "GET";
    let resource =
        resource_with_a_method(&gateway, &api, &root, "pets", verb, json!({})).await;
    let created = put_integration(&gateway, &api, &resource, verb, request_of("HTTP")).await;
    assert_eq!(
        created.status, 201,
        "case the seeded http integration: expected 201, got {} with {:?}",
        created.status, created.body
    );

    let rows: Vec<(&str, Vec<Value>)> = vec![
        (
            "a connection type outside the modelled set",
            vec![replace("/connectionType", "SATELLITE")],
        ),
        (
            "a private connection with no connection id",
            vec![replace("/connectionType", VPC_LINK_CONNECTION_TYPE)],
        ),
        (
            "a connection id on a public connection",
            vec![op("add", "/connectionId", Some("vpce01234"))],
        ),
    ];
    for (case, operations) in &rows {
        let refused =
            update_integration(&gateway, &api, &resource, verb, operations.clone()).await;
        assert_failure(&refused, 400, "BadRequestException", case);
        let read = get_integration(&gateway, &api, &resource, verb).await;
        assert_eq!(
            read.body, created.body,
            "case {case}: a refused patch changed the record to {:?}",
            read.body
        );
    }

    // And the private form the rules DO admit is stored and reported, which is what the
    // mock integration above reports nothing of.
    let private = update_integration(
        &gateway,
        &api,
        &resource,
        verb,
        vec![
            replace("/connectionType", VPC_LINK_CONNECTION_TYPE),
            op("add", "/connectionId", Some("vpce01234")),
        ],
    )
    .await;
    assert_eq!(
        private.status, 200,
        "case turn the http integration private: expected 200, got {} with {:?}",
        private.status, private.body
    );
    for (member, expected) in [
        ("connectionType", VPC_LINK_CONNECTION_TYPE),
        ("connectionId", "vpce01234"),
    ] {
        assert_eq!(
            private.body[member].as_str(),
            Some(expected),
            "case turn the http integration private: expected {member} {expected:?}, got {:?}",
            private.body
        );
    }
}
