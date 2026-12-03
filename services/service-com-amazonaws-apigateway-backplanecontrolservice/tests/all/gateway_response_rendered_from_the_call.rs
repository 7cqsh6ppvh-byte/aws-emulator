// SPDX-License-Identifier: CC0-1.0

//! What a customized GATEWAY RESPONSE renders for a refusal of a call the stage RESOLVED, end
//! to end over the wire.
//!
//! RULE: a gateway response's `responseTemplates` are "a map of Velocity templates" exactly as
//! an integration's are, and its `responseParameters` take the same mapping expressions every
//! other parameter mapping of the api takes — so both are rendered against THE CALL that earned
//! the refusal: the template resolves every `$context` member the call carries and every
//! `$stageVariables` entry in force for it beside the `$context.error.*` of the refusal itself,
//! and a mapped header resolves the documented static literal, one parameter of the request, one
//! variable of the stage or one value of the call's context. That is what lets a customized
//! error body name the api, the stage and the path a client asked for, and what lets a
//! customized gateway response carry the CORS header back to the browser whose request tripped
//! it. A source the call carries no value under maps NO header, rather than one carrying the
//! empty string.
//!
//! The rows vary what the rule generalises over: WHICH source a mapped header reads (a literal,
//! a header of the request, a query-string parameter, a stage variable, a context value, and a
//! source the request did not send), and the body asserts each kind of reference a template can
//! name at once. The refusal driven is the API-KEY gate, which is taken after the request has
//! resolved to an api, a stage and a method — a call with a `$context` to render — and the same
//! customization is asserted to reach a refusal of a call that resolved to NO method, where
//! only the refusal's own values are there to name.

use bytes::Bytes;
use serde_json::{json, Value};

use crate::api_key_lifecycle::create_key;
use crate::execute_api_data_plane::{
    integration_response, method_response, put_integration, put_method,
};
use crate::rest_api_lifecycle::{create_api, resource_under, string_member, Gateway};
use crate::stage_edge_admission::invoke_bytes;

/// The stage the api is deployed to, and the variables it carries so a template and a mapping
/// naming one resolve.
const STAGE: &str = "live";
const TIER: &str = "gold";

/// The media type the method declares and the customization's template is keyed by.
const JSON: &str = "application/json";

/// The path the key-required method sits on.
const ROUTE: &str = "keyed";

/// The query-string parameter and the header the request sends, which the customization's
/// `responseParameters` map onto the response. The header is one of the request's OWN rather
/// than `Origin`, so the row drives the api-key gate rather than the front door's own
/// cross-site refusal, which is taken before any api record is read.
const SENT_QUERY: &str = "abc";
const CALLER_HEADER: &str = "x-caller";
const SENT_CALLER: &str = "app.example.com";

/// The customization's `responseParameters`: one per source a mapping expression may name,
/// including one the request sends nothing under.
fn response_parameters() -> Value {
    json!({
        "gatewayresponse.header.X-Caller": format!("method.request.header.{CALLER_HEADER}"),
        "gatewayresponse.header.X-Query": "method.request.querystring.q",
        "gatewayresponse.header.X-Tier": "stageVariables.tier",
        "gatewayresponse.header.X-Stage": "context.stage",
        "gatewayresponse.header.X-Static": "'fixed'",
        "gatewayresponse.header.X-Absent": "method.request.querystring.missing",
    })
}

/// The customization's `responseTemplates` entry: the stage, the api, the path and the stage
/// variable of the CALL, beside the response type of the refusal itself.
const RESPONSE_TEMPLATE: &str = "{\"stage\":\"$context.stage\",\
                                 \"tier\":\"$stageVariables.tier\",\
                                 \"path\":\"$context.path\",\
                                 \"api\":\"$context.apiId\",\
                                 \"type\":\"$context.error.responseType\"}";

/// `PutGatewayResponse` for `response_type` carrying the template and the mappings above.
async fn customize(gateway: &Gateway, api: &str, response_type: &str) {
    let answer = gateway
        .call(
            "PUT",
            &format!("/restapis/{api}/gatewayresponses/{response_type}"),
            Some(json!({
                "responseTemplates": { JSON: RESPONSE_TEMPLATE },
                "responseParameters": response_parameters(),
            })),
        )
        .await;
    assert_eq!(
        answer.status, 201,
        "setup PutGatewayResponse({response_type}): expected 201, got {} with {:?}",
        answer.status, answer.body
    );
}

/// The api, its key-required `MOCK` method and the stage carrying the variables, as the api id.
async fn deployed(gateway: &Gateway) -> String {
    let (api, root) = create_api(gateway, "gateway-response-from-the-call").await;
    let resource = resource_under(gateway, &api, &root, ROUTE).await;
    put_method(
        gateway,
        &api,
        &resource,
        "GET",
        json!({ "authorizationType": "NONE", "apiKeyRequired": true }),
    )
    .await;
    put_integration(
        gateway,
        &api,
        &resource,
        "GET",
        json!({
            "type": "MOCK",
            "requestTemplates": { JSON: r#"{"statusCode": 200}"# },
        }),
    )
    .await;
    method_response(gateway, &api, &resource, "GET", "200", json!({})).await;
    integration_response(
        gateway,
        &api,
        &resource,
        "GET",
        "200",
        json!({ "responseTemplates": { JSON: r#"{"served":true}"# } }),
    )
    .await;
    // The two refusals the rows drive: the API-KEY gate of a RESOLVED call, and the refusal a
    // call that matched no method earns.
    customize(gateway, &api, "INVALID_API_KEY").await;
    customize(gateway, &api, "MISSING_AUTHENTICATION_TOKEN").await;
    // A key EXISTS on the account, so the refusal is the method's gate rather than an account
    // with no keys at all.
    let key = create_key(
        gateway,
        "CreateApiKey",
        json!({ "name": "tiered", "value": "k".repeat(40), "enabled": true }),
    )
    .await;
    let _ = string_member(&key, "id", "CreateApiKey");

    let deployment = gateway
        .call(
            "POST",
            &format!("/restapis/{api}/deployments"),
            Some(json!({ "description": "the snapshot the stage serves" })),
        )
        .await;
    assert_eq!(
        deployment.status, 201,
        "setup CreateDeployment: expected 201, got {} with {:?}",
        deployment.status, deployment.body
    );
    let deployment = string_member(&deployment.body, "id", "CreateDeployment");
    let stage = gateway
        .call(
            "POST",
            &format!("/restapis/{api}/stages"),
            Some(json!({
                "stageName": STAGE,
                "deploymentId": deployment,
                "variables": { "tier": TIER },
            })),
        )
        .await;
    assert_eq!(
        stage.status, 201,
        "setup CreateStage: expected 201, got {} with {:?}",
        stage.status, stage.body
    );
    api
}

/// RULE: a gateway response's template and its mapped headers are rendered against the call
/// that earned the refusal.
#[tokio::test]
async fn a_gateway_response_is_rendered_against_the_call_that_earned_it() {
    let gateway = Gateway::new();
    let api = deployed(&gateway).await;

    // The API-KEY gate: the request resolved to this api, this stage and this method, and
    // presented no key — so the refusal carries a `$context` for the customization to name.
    let answered = invoke_bytes(
        &gateway,
        &api,
        "GET",
        &format!("/{STAGE}/{ROUTE}?q={SENT_QUERY}"),
        &[(CALLER_HEADER, SENT_CALLER)],
        Bytes::new(),
    )
    .await;
    assert_eq!(
        answered.status, 403,
        "case \"the api-key gate\": expected 403, got {} with {:?}",
        answered.status,
        answered.text()
    );
    assert_eq!(
        answered.text(),
        format!(
            "{{\"stage\":\"{STAGE}\",\"tier\":\"{TIER}\",\"path\":\"/{STAGE}/{ROUTE}\",\
             \"api\":\"{api}\",\"type\":\"INVALID_API_KEY\"}}"
        ),
        "case \"the api-key gate\": expected the template rendered from the call, got {:?}",
        answered.text()
    );
    // One header per source the mappings name, each resolved off the same call.
    for (name, expected) in [
        ("x-caller", Some(SENT_CALLER)),
        ("x-query", Some(SENT_QUERY)),
        ("x-tier", Some(TIER)),
        ("x-stage", Some(STAGE)),
        ("x-static", Some("fixed")),
        // A source the request sent nothing under maps no header at all.
        ("x-absent", None),
    ] {
        assert_eq!(
            answered.header(name),
            expected,
            "case \"the api-key gate\": expected the header {name}: {expected:?}, got {:?}",
            answered.header(name)
        );
    }

    // The same customization on a refusal of a call that resolved to NO method: there is no
    // `$context` of a served method to name, so a reference to one travels on as the template
    // wrote it and a mapping that reads the request resolves nothing — while the refusal's own
    // values and the static literal still render.
    let unrouted = invoke_bytes(
        &gateway,
        &api,
        "GET",
        &format!("/{STAGE}/nowhere?q={SENT_QUERY}"),
        &[(CALLER_HEADER, SENT_CALLER)],
        Bytes::new(),
    )
    .await;
    assert_eq!(
        unrouted.status, 403,
        "case \"a path no method serves\": expected 403, got {} with {:?}",
        unrouted.status,
        unrouted.text()
    );
    assert!(
        unrouted
            .text()
            .contains("\"type\":\"MISSING_AUTHENTICATION_TOKEN\""),
        "case \"a path no method serves\": expected the refusal's own response type, got {:?}",
        unrouted.text()
    );
    assert!(
        unrouted.text().contains("\"stage\":\"$context.stage\""),
        "case \"a path no method serves\": expected the unresolved reference to travel on as \
         written, got {:?}",
        unrouted.text()
    );
    assert_eq!(
        unrouted.header("x-static"),
        Some("fixed"),
        "case \"a path no method serves\": expected the static mapping, got {:?}",
        unrouted.header("x-static")
    );
    assert_eq!(
        unrouted.header("x-query"),
        None,
        "case \"a path no method serves\": expected no header off the request, got {:?}",
        unrouted.header("x-query")
    );
}
