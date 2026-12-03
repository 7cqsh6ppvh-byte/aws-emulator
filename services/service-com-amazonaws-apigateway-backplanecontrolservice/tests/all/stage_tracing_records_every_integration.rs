// SPDX-License-Identifier: CC0-1.0

//! What a REST API stage with ACTIVE TRACING records for the requests it serves, read back
//! where a client reads it — AWS X-Ray's own `BatchGetTraces`.
//!
//! The rule under test: **a deployed stage whose `tracingEnabled` is true records exactly ONE
//! X-Ray segment per request it serves, of `origin` `AWS::ApiGateway::Stage` and named
//! `{api name}/{stage name}`, filed under the chain the request named and describing the
//! request the stage answered (its verb, its invoke URL and the status it was answered with) —
//! whatever integration answered it — and a stage whose `tracingEnabled` is false records
//! nothing at all.**
//!
//! `Stage$tracingEnabled` "specifies whether active tracing with X-ray is enabled for the
//! Stage" (`smithy_query(query="doc", shape="Stage", member="tracingEnabled")`), and that is
//! the whole of what decides it: the record is the STAGE's own account of a request it served,
//! so it does not depend on what served the request. A stage answering from the api's own
//! records (`MOCK`) records the same one segment as a stage that called a backend, and a
//! request its integration could not be performed at all is recorded too — as the fault it was
//! answered as.
//!
//! The rows differ along what the rule generalises over: the INTEGRATION TYPE that answers
//! (`MOCK` answered from the api's own records, and `HTTP_PROXY` naming an endpoint nothing
//! serves) crossed with the STATUS CLASS the request is answered with (a served `200`, a
//! client error, a server fault) — and each row is sent twice, once to a tracing stage and once
//! to its untraced twin of the same deployment, because the ABSENCE on the untraced twin is
//! half the rule. A second test drives the third leg: a stage patched from untraced to tracing
//! starts recording, which is what makes the switch observable to a client at all.
//!
//! The X-Ray reader and the control-plane harness are the sibling suites'
//! ([`crate::stage_trace_context::documents_of`], [`crate::proxy_binary_media_types`]) rather
//! than stood up a second way; what this suite adds is an engine mounting API Gateway and
//! X-Ray alone — no deployment package runs here, because no integration of these rows needs
//! one.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::proxy_binary_media_types::{apigw, dispatch, member, Answer, REGION};
use crate::stage_trace_context::documents_of;

/// `RestApi$name` of the api every row reaches. X-Ray names an API Gateway stage by the api
/// and the stage, so this is the first half of every segment name asserted below.
const API_NAME: &str = "stage-tracing-integration-types";

/// The two stages the one deployment is served through: one tracing, one not.
const TRACED_STAGE: &str = "lit";
const UNTRACED_STAGE: &str = "dark";

/// The `origin` of the segment a REST API stage records, as X-Ray names an API Gateway stage.
const STAGE_ORIGIN: &str = "AWS::ApiGateway::Stage";

/// `Integration$type` of the one type answered from the api's OWN records: `MOCK`, "for
/// integrating the API method request with API Gateway as a 'loopback' endpoint without
/// invoking any backend" (`smithy_query(query="shape", shape="IntegrationType")`).
const MOCK: &str = "MOCK";

/// `Integration$type` of a type that names an HTTP endpoint instead: `HTTP_PROXY`, "for
/// integrating the API method request with an HTTP endpoint, including a third party API, with
/// the client request passed through as-is" (same source).
const HTTP_PROXY: &str = "HTTP_PROXY";

/// The endpoint the `HTTP_PROXY` row's integration names: one no service of this emulator
/// claims, so the integration reaches no backend and the stage answers its own
/// `API_CONFIGURATION_ERROR` — a request the stage still SERVED and still records.
const UNCLAIMED_ENDPOINT: &str = "https://unclaimed-backend.example.com/probe";

/// One row: the method the request reaches, the integration that answers it, and the status
/// and the outcome flags that answer earns.
struct Row {
    case: &'static str,
    /// The path part within the api the row's method sits on, which is also the path the
    /// request is addressed at within the stage.
    path_part: &'static str,
    /// `Integration$type` the method is served through.
    integration_type: &'static str,
    /// The status the stage answers a GET of it with.
    status: u16,
    /// "`error` — boolean indicating that a client error occurred (response status code was
    /// 4XX Client Error)", as X-Ray derives it from that status.
    error: bool,
    /// "`fault` — boolean indicating that a server error occurred (response status code was
    /// 5XX Server Error)", likewise.
    fault: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a MOCK integration answering from the api's own records",
        path_part: "mocked",
        integration_type: MOCK,
        status: 200,
        error: false,
        fault: false,
    },
    Row {
        case: "a MOCK integration whose request template names a client error",
        path_part: "missing",
        integration_type: MOCK,
        status: 404,
        error: true,
        fault: false,
    },
    Row {
        case: "an HTTP_PROXY integration naming an endpoint nothing serves",
        path_part: "unreachable",
        integration_type: HTTP_PROXY,
        status: 500,
        error: false,
        fault: true,
    },
];

/// API Gateway and AWS X-Ray over ONE engine, as `core/router/src/lib.rs` mounts them: the
/// segments the stage records are served by the very X-Ray this suite reads them back from.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: a control-plane call carries a credential
    // scope so the router can name the target service, and the invoke of the published stage
    // URL carries none, as a client of a public method sends none.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_xray_awsxray::EmulatedService::new(
        engine,
    ));
    router
}

/// A chain of X-Ray's own form (`1-{8 hex}-{24 hex}`), one per request this suite makes, so
/// no two requests share a chain and every read is about exactly one request.
fn chain(nth: usize) -> String {
    format!("1-5759e988-bd862e3fe1be46a9942{nth:05x}")
}

/// One request to the api's own invoke host — `{rest-api-id}.execute-api.{region}
/// .amazonaws.com` — carrying an UPSTREAM-SAMPLED trace context, as a caller that is already
/// tracing sends.
async fn invoke(
    router: &MultiServiceRouter,
    api: &str,
    stage: &str,
    path_part: &str,
    chain: &str,
) -> Answer {
    dispatch(
        router,
        "GET",
        &format!("{api}.execute-api.{REGION}.amazonaws.com"),
        &format!("/{stage}/{path_part}"),
        &[("x-amzn-trace-id", &format!("Root={chain};Sampled=1"))],
        Bytes::new(),
    )
    .await
}

/// The invoke URL such a request was made to, which the segment reports as
/// `http.request.url`: the host it was addressed on, the stage's own prefix and the path
/// within it.
fn invoke_url(api: &str, stage: &str, path_part: &str) -> String {
    format!("https://{api}.execute-api.{REGION}.amazonaws.com/{stage}/{path_part}")
}

/// The method the row's request reaches, put on a resource of its own under the api's root.
async fn given_method(router: &MultiServiceRouter, api: &str, root: &str, row: &Row) {
    let resource = apigw(
        router,
        "CreateResource",
        "POST",
        &format!("/restapis/{api}/resources/{root}"),
        Some(json!({ "pathPart": row.path_part })),
        201,
    )
    .await;
    let resource_id = member("CreateResource", &resource, "id");
    let method = format!("/restapis/{api}/resources/{resource_id}/methods/GET");
    apigw(
        router,
        "PutMethod",
        "PUT",
        &method,
        Some(json!({ "authorizationType": "NONE" })),
        201,
    )
    .await;
    let code = row.status.to_string();
    let integration = if row.integration_type == MOCK {
        // A `MOCK` integration's request template is where the call's result comes from: the
        // documented form is a literal object carrying the status to return.
        json!({
            "type": MOCK,
            "requestTemplates": { "application/json": format!("{{\"statusCode\": {code}}}") },
        })
    } else {
        json!({
            "type": row.integration_type,
            // `integrationHttpMethod` travels under its `jsonName`, which is what
            // `smithy_query(query="operation", operation="PutIntegration")` reports.
            "httpMethod": "GET",
            "uri": UNCLAIMED_ENDPOINT,
        })
    };
    apigw(
        router,
        "PutIntegration",
        "PUT",
        &format!("{method}/integration"),
        Some(integration),
        201,
    )
    .await;
    if row.integration_type != MOCK {
        // Every answer of a proxy integration IS the method response, mapped by nothing, so
        // there is no method response and no integration response to declare for it.
        return;
    }
    apigw(
        router,
        "PutMethodResponse",
        "PUT",
        &format!("{method}/responses/{code}"),
        Some(json!({})),
        201,
    )
    .await;
    apigw(
        router,
        "PutIntegrationResponse",
        "PUT",
        &format!("{method}/integration/responses/{code}"),
        Some(json!({
            "responseTemplates": {
                "application/json": format!("{{\"reply\": \"{}\"}}", row.path_part),
            },
        })),
        201,
    )
    .await;
}

/// The api every row reaches: one method per row, one deployment, and two stages of that one
/// deployment — [`TRACED_STAGE`] tracing and [`UNTRACED_STAGE`] not. Answers its id.
async fn given_api(router: &MultiServiceRouter) -> String {
    let created = apigw(
        router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": API_NAME, "endpointConfiguration": { "types": ["REGIONAL"] } })),
        201,
    )
    .await;
    let api = member("CreateRestApi", &created, "id");
    let root = member("CreateRestApi", &created, "rootResourceId");
    for row in ROWS {
        given_method(router, &api, &root, row).await;
    }
    let deployed = apigw(
        router,
        "CreateDeployment",
        "POST",
        &format!("/restapis/{api}/deployments"),
        Some(json!({})),
        201,
    )
    .await;
    let deployment = member("CreateDeployment", &deployed, "id");
    for (stage, tracing) in [(TRACED_STAGE, true), (UNTRACED_STAGE, false)] {
        apigw(
            router,
            "CreateStage",
            "POST",
            &format!("/restapis/{api}/stages"),
            Some(json!({
                "stageName": stage,
                "deploymentId": deployment,
                "tracingEnabled": tracing,
            })),
            201,
        )
        .await;
        assert_eq!(
            reported_tracing(router, &api, stage).await,
            Some(tracing),
            "setup CreateStage: expected {stage:?} to report tracingEnabled={tracing}"
        );
    }
    api
}

/// What `GetStage` reports as the stage's own `tracingEnabled`.
async fn reported_tracing(router: &MultiServiceRouter, api: &str, stage: &str) -> Option<bool> {
    apigw(
        router,
        "GetStage",
        "GET",
        &format!("/restapis/{api}/stages/{stage}"),
        None,
        200,
    )
    .await
    .get("tracingEnabled")
    .and_then(Value::as_bool)
}

/// Every segment of `origin` [`STAGE_ORIGIN`] X-Ray holds for `chain`.
async fn stage_segments(router: &MultiServiceRouter, chain: &str) -> Vec<Value> {
    documents_of(router, chain)
        .await
        .into_iter()
        .filter(|document| document.get("origin").and_then(Value::as_str) == Some(STAGE_ORIGIN))
        .collect()
}

/// The one stage segment held for `chain`, asserted to be exactly one and named for the api
/// and the stage, describing the request that was answered with `status`.
fn assert_stage_segment(
    case: &str,
    held: &[Value],
    stage: &str,
    url: &str,
    status: u16,
    error: bool,
    fault: bool,
) {
    assert_eq!(
        held.len(),
        1,
        "case {case:?}: expected exactly one {STAGE_ORIGIN} segment for the request, got \
         {held:?}"
    );
    let segment = &held[0];
    assert_eq!(
        segment.get("name").and_then(Value::as_str),
        Some(format!("{API_NAME}/{stage}").as_str()),
        "case {case:?}: expected the api and stage as the segment's name, got {segment:?}"
    );
    assert_eq!(
        segment.pointer("/http/request/method").and_then(Value::as_str),
        Some("GET"),
        "case {case:?}: expected the request's own verb on the segment, got {segment:?}"
    );
    assert_eq!(
        segment.pointer("/http/request/url").and_then(Value::as_str),
        Some(url),
        "case {case:?}: expected the invoke url {url:?} on the segment, got {segment:?}"
    );
    assert_eq!(
        segment
            .pointer("/http/response/status")
            .and_then(Value::as_u64),
        Some(u64::from(status)),
        "case {case:?}: expected the status {status} the request was answered with on the \
         segment, got {segment:?}"
    );
    for (member, expected) in [("error", error), ("fault", fault), ("throttle", false)] {
        assert_eq!(
            segment.get(member).and_then(Value::as_bool),
            Some(expected),
            "case {case:?}: expected {member}={expected} for a {status}, got {segment:?}"
        );
    }
}

#[tokio::test]
async fn a_tracing_stage_records_one_stage_segment_per_request_whatever_the_integration() {
    let router = emulator();
    let api = given_api(&router).await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;

        // The TRACING stage: the request is served, and the chain the caller named holds the
        // one segment the stage recorded for it.
        let traced_chain = chain(index * 2);
        let served = invoke(&router, &api, TRACED_STAGE, row.path_part, &traced_chain).await;
        assert_eq!(
            served.status, row.status,
            "case {case:?}: expected HTTP {} from the tracing stage, got {} with {:?}",
            row.status,
            served.status,
            served.text()
        );
        let held = stage_segments(&router, &traced_chain).await;
        assert_stage_segment(
            case,
            &held,
            TRACED_STAGE,
            &invoke_url(&api, TRACED_STAGE, row.path_part),
            row.status,
            row.error,
            row.fault,
        );
        assert_eq!(
            held[0].get("trace_id").and_then(Value::as_str),
            Some(traced_chain.as_str()),
            "case {case:?}: expected the segment filed under the caller's own chain, got {:?}",
            held[0]
        );

        // The UNTRACED twin of the same deployment: the same request, served the same way,
        // and NOTHING recorded for its chain — which is what makes the contrast observable.
        let untraced_chain = chain(index * 2 + 1);
        let served = invoke(&router, &api, UNTRACED_STAGE, row.path_part, &untraced_chain).await;
        assert_eq!(
            served.status, row.status,
            "case {case:?}: expected HTTP {} from the untraced stage too, got {} with {:?}",
            row.status,
            served.status,
            served.text()
        );
        let held = documents_of(&router, &untraced_chain).await;
        assert!(
            held.is_empty(),
            "case {case:?}: expected a stage that is not tracing to record nothing, got {held:?}"
        );
    }
}

#[tokio::test]
async fn turning_tracing_on_for_a_stage_starts_recording_its_requests() {
    let router = emulator();
    let api = given_api(&router).await;
    let row = &ROWS[0];

    // Before: the stage is not tracing and records nothing for a request it serves.
    let before = chain(0x1000);
    let served = invoke(&router, &api, UNTRACED_STAGE, row.path_part, &before).await;
    assert_eq!(
        served.status, row.status,
        "expected HTTP {} before tracing is turned on, got {} with {:?}",
        row.status,
        served.status,
        served.text()
    );
    let held = documents_of(&router, &before).await;
    assert!(
        held.is_empty(),
        "expected nothing recorded before tracing is turned on, got {held:?}"
    );

    // `UpdateStage` with one `replace` of `/tracingEnabled`, the one record that decides it.
    apigw(
        &router,
        "UpdateStage",
        "PATCH",
        &format!("/restapis/{api}/stages/{UNTRACED_STAGE}"),
        Some(json!({
            "patchOperations": [
                { "op": "replace", "path": "/tracingEnabled", "value": "true" }
            ]
        })),
        200,
    )
    .await;
    assert_eq!(
        reported_tracing(&router, &api, UNTRACED_STAGE).await,
        Some(true),
        "expected the patched stage to report tracingEnabled=true"
    );

    // After: the very same request records the stage's own segment, named for that stage.
    let after = chain(0x1001);
    let served = invoke(&router, &api, UNTRACED_STAGE, row.path_part, &after).await;
    assert_eq!(
        served.status, row.status,
        "expected HTTP {} after tracing is turned on, got {} with {:?}",
        row.status,
        served.status,
        served.text()
    );
    let held = stage_segments(&router, &after).await;
    assert_stage_segment(
        "a stage patched from untraced to tracing",
        &held,
        UNTRACED_STAGE,
        &invoke_url(&api, UNTRACED_STAGE, row.path_part),
        row.status,
        row.error,
        row.fault,
    );
}
