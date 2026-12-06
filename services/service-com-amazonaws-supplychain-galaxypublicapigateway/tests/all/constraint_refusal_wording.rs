// SPDX-License-Identifier: CC0-1.0

//! How this service words a request its own modelled constraints refuse — driven end to
//! end over the real wire path (a restJson1 request through the multi-service router into
//! the mounted service), so every assertion is about what a client observes.
//!
//! RULE under test: a value outside a modelled constraint, and a required member the
//! request left out, are refused `ValidationException` (HTTP 400) whose message states the
//! offending MEMBER PATH and the CONSTRAINT that member violated — the bound taken from
//! the model — and NOTHING of the value the caller sent. An absent member is the one
//! exception, reported as the `null` it was, which is a fact of the request's shape rather
//! than a value. The clauses are carried in AWS's envelope, which counts them. A `@pattern`
//! requirement quotes the expression the service PUBLISHES: the model's text without the
//! whole-value anchors the model writes around it.
//!
//! And the rule that decides WHETHER a request's other members are judged at all: a call
//! addressed to a resource inside an instance is authorized against that INSTANCE first, so
//! a well-formed `instanceId` naming no instance of this account is `AccessDeniedException`
//! (403) with the gateway's sentence, whatever else the request breaks.
//!
//! And the same one-sentence-per-refusal rule for the one request value no modelled
//! constraint can judge: a `nextToken` is refused by the listing that would have issued it,
//! so every paginated listing of this service answers a token it did not issue with ONE
//! `ValidationException` (400) sentence, identical whichever listing was asked.
//!
//! The rows below span the constraint classes this service's own model declares — a
//! `@range` bound, a `@length` bound on a string and on a payload, a `@pattern`, an
//! enumerated value set, and an absent `@required` member — across more than one operation,
//! because the wording belongs to the service's validation layer rather than to any
//! handler. That is also why a row may address an operation whose handler is still a
//! scaffold: the refusal happens at the boundary, before any handler runs.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_supplychain_galaxypublicapigateway::ops::types::DATA_INTEGRATION_EVENT_TYPE_VALUES;
use service_com_amazonaws_supplychain_galaxypublicapigateway::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header whose credential scope names this service (`scn`), which
/// is how the router picks the service that claims the request. Signature verification is
/// switched off for the test router, so the signature itself is never read.
const SCN_CREDENTIAL: &str = "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/scn/aws4_request, SignedHeaders=host, Signature=00";

/// The published bounds of the members these rows violate, as the model declares them
/// (`smithy_query(query="operation", operation="ListInstances,SendDataIntegrationEvent")`):
/// `ListInstances$maxResults` targets `InstanceMaxResults` with `@range(min: 0, max: 20)`,
/// `SendDataIntegrationEvent$data` targets `DataIntegrationEventData` with
/// `@length(min: 1, max: 1048576)`, and `$eventGroupId` targets
/// `DataIntegrationEventGroupId` with `@length(min: 1, max: 255)`.
const MAX_RESULTS_MIN: i64 = 0;
const MAX_RESULTS_MAX: i64 = 20;
const DATA_MAX_LENGTH: usize = 1_048_576;
const EVENT_GROUP_ID_MIN_LENGTH: usize = 1;

/// The smallest `maxResults` `ListInstances` serves a page for.
///
/// RECORDED behaviour, not modelled: the model's `@range` lower bound on
/// `InstanceMaxResults` is [`MAX_RESULTS_MIN`], but the service refuses a listing asking
/// for fewer than this — its published minimum page size — with the same constraint
/// wording as a bound the model does express.
const PUBLISHED_MIN_MAX_RESULTS: i64 = 1;

/// The `@pattern` of the modelled `UUID` shape every `instanceId` and `executionId`
/// targets, exactly as the model declares it
/// (`smithy_query(query="shape", shape="UUID", model_path="services/service-com-amazonaws-supplychain-galaxypublicapigateway/smithy-model/com-amazonaws-supplychain-galaxypublicapigateway.json")`).
const UUID_PATTERN: &str = "^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$";

/// The `@pattern` of `DataIntegrationFlowName`, the shape the flow-execution URI's
/// `flowName` label targets
/// (`smithy_query(query="operation", operation="GetDataIntegrationFlowExecution")`).
const FLOW_NAME_PATTERN: &str = "^[A-Za-z0-9-]+$";

/// The published maximum length of `DataIntegrationFlowName`, from the same source.
const FLOW_NAME_MAX_LENGTH: usize = 256;

/// The `@pattern` of `DataLakeNamespaceName`, the shape the namespace URI's `name` label
/// targets (`smithy_query(query="operation", operation="CreateDataLakeNamespace")`).
const NAMESPACE_NAME_PATTERN: &str = "^[a-z0-9_]+$";

/// `pattern` as this service PUBLISHES it, through the tree's one statement of that
/// rendering (`service_common::validation::unanchored`) — the same reading the service
/// renders with, so a row cannot pass by agreeing with a second copy of the rule written
/// here.
fn published(pattern: &str) -> String {
    ::service_common::validation::unanchored(pattern)
}

/// The value set of `DataIntegrationEventType`, in the order the MODEL declares its
/// members
/// (`smithy_query(query="shape", shape="DataIntegrationEventType", model_path="services/service-com-amazonaws-supplychain-galaxypublicapigateway/smithy-model/com-amazonaws-supplychain-galaxypublicapigateway.json")`)
/// — which is the order a refusal lists the admitted values in, and not the sorted order
/// the crate's own `DATA_INTEGRATION_EVENT_TYPE_VALUES` holds them in.
const EVENT_TYPE_VALUES_IN_MODEL_ORDER: [&str; 16] = [
    "scn.data.forecast",
    "scn.data.inventorylevel",
    "scn.data.inboundorder",
    "scn.data.inboundorderline",
    "scn.data.inboundorderlineschedule",
    "scn.data.outboundorderline",
    "scn.data.outboundshipment",
    "scn.data.processheader",
    "scn.data.processoperation",
    "scn.data.processproduct",
    "scn.data.reservation",
    "scn.data.shipment",
    "scn.data.shipmentstop",
    "scn.data.shipmentstoporder",
    "scn.data.supplyplan",
    "scn.data.dataset",
];

/// The emulator under test: one engine, one service, driven through the router.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Send one request and return its HTTP status, its `x-amzn-errortype` header (the one a
    /// restJson1 client resolves an error shape from) and its JSON body.
    async fn send_detailed(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, String, Value) {
        let body_bytes = match &body {
            Some(value) => Bytes::from(serde_json::to_vec(value).expect("serialize request body")),
            None => Bytes::new(),
        };
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://scn.us-east-1.amazonaws.com{path}"))
            .header("host", "scn.us-east-1.amazonaws.com")
            .header("authorization", SCN_CREDENTIAL)
            .header("content-type", "application/json")
            .body(body_bytes)
            .expect("build the request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let bytes = response.into_body();
        let parsed = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                panic!(
                    "{method} {path}: body is not JSON ({error}): {}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        (status, error_type, parsed)
    }

    /// Send one request and return its HTTP status and JSON body.
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let (status, _, parsed) = self.send_detailed(method, path, body).await;
        (status, parsed)
    }

    /// A live instance of this account, returning its `instanceId`.
    async fn given_instance(&self) -> String {
        let (status, body) = self.send("POST", "/api/instance", Some(json!({}))).await;
        assert_eq!(
            status, 200,
            "CreateInstance expected 200, got {status} with {body}"
        );
        body["instance"]["instanceId"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateInstance carried no instanceId: {body}"))
            .to_string()
    }
}

/// The error code a refusal envelope carries.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The sentence a refusal envelope carries.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// AWS's envelope over ONE clause.
fn one_error(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The clause a violation of `requirement` at `path` states: the member and the
/// requirement, and no value.
fn clause(path: &str, requirement: &str) -> String {
    format!("Value at '{path}' failed to satisfy constraint: {requirement}")
}

/// The URI `SendDataIntegrationEvent` is addressed at, as the model's `http` trait spells
/// it.
fn send_event_path(instance_id: &str) -> String {
    format!("/api-data/data-integration/instance/{instance_id}/data-integration-events")
}

/// The URI `GetDataIntegrationFlowExecution` is addressed at.
fn flow_execution_path(instance_id: &str, flow_name: &str, execution_id: &str) -> String {
    format!(
        "/api-data/data-integration/instance/{instance_id}/data-integration-flows/{flow_name}\
         /executions/{execution_id}"
    )
}

/// The URI `ListDataIntegrationFlows` is addressed at.
fn list_flows_path(instance_id: &str) -> String {
    format!("/api/data-integration/instance/{instance_id}/data-integration-flows")
}

/// The URI the namespace operations are addressed at.
fn namespace_path(instance_id: &str, name: &str) -> String {
    format!("/api/datalake/instance/{instance_id}/namespaces/{name}")
}

/// An `executionId` of the modelled `UUID` form.
const VALID_EXECUTION_ID: &str = "00000001-0000-4000-8000-000000000001";

/// A well-formed `instanceId` — the modelled `UUID` shape admits it — that names no
/// instance of this account.
const UNKNOWN_INSTANCE: &str = "00000000-0000-4000-8000-000000000000";

/// The canonical account id this emulator serves (`engine::emulator_account_id`).
const ACCOUNT: &str = "000000000000";

/// The sentence the gateway refuses a call addressed to an instance this account does not
/// hold with — fixed except for the `instanceId` the request's URI carried and the account
/// the request was served for.
fn expected_authorization_failure(instance_id: &str) -> String {
    format!(
        "Authorization Failed (Public). The instanceId {instance_id} does not exist, or does not \
         belong to the account {ACCOUNT}"
    )
}

/// RULE: the clause names the member and the constraint, never the value — across every
/// constraint class this service's model declares, and across operations.
#[tokio::test]
async fn a_constraint_refusal_names_the_member_and_the_requirement_only() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    // A payload one byte past the modelled maximum: the smallest value the bound refuses.
    let oversized = "x".repeat(DATA_MAX_LENGTH + 1);
    let valid_event = json!({
        "eventType": DATA_INTEGRATION_EVENT_TYPE_VALUES[0],
        "eventGroupId": "group-one",
        "data": "{}",
    });

    // Rows: (case, the call, the clause the refusal must carry, the value the caller sent
    // and the message must not quote).
    let rows: Vec<(&str, (u16, Value), String, String)> = vec![
        (
            "a @range maximum, one past the bound",
            emulator
                .send("GET", &format!("/api/instance?maxResults={}", MAX_RESULTS_MAX + 1), None)
                .await,
            clause(
                "maxResults",
                &format!("Member must have value less than or equal to {MAX_RESULTS_MAX}"),
            ),
            (MAX_RESULTS_MAX + 1).to_string(),
        ),
        (
            "a @range maximum, far past the bound",
            emulator
                .send("GET", "/api/instance?maxResults=4096", None)
                .await,
            clause(
                "maxResults",
                &format!("Member must have value less than or equal to {MAX_RESULTS_MAX}"),
            ),
            "4096".to_string(),
        ),
        (
            // The published minimum page size is higher than the modelled lower bound, so
            // a value below it is refused naming the PUBLISHED bound — whether the modelled
            // bound caught it (below zero) or only the published one does (zero itself).
            "a @range minimum, one below the modelled bound",
            emulator
                .send("GET", &format!("/api/instance?maxResults={}", MAX_RESULTS_MIN - 1), None)
                .await,
            clause(
                "maxResults",
                &format!(
                    "Member must have value greater than or equal to {PUBLISHED_MIN_MAX_RESULTS}"
                ),
            ),
            (MAX_RESULTS_MIN - 1).to_string(),
        ),
        (
            "a page size below the published minimum",
            emulator
                .send("GET", &format!("/api/instance?maxResults={MAX_RESULTS_MIN}"), None)
                .await,
            clause(
                "maxResults",
                &format!(
                    "Member must have value greater than or equal to {PUBLISHED_MIN_MAX_RESULTS}"
                ),
            ),
            String::new(),
        ),
        (
            "a @length maximum on a @sensitive payload",
            emulator
                .send(
                    "POST",
                    &send_event_path(&instance_id),
                    Some(json!({
                        "eventType": DATA_INTEGRATION_EVENT_TYPE_VALUES[0],
                        "eventGroupId": "group-one",
                        "data": oversized,
                    })),
                )
                .await,
            clause(
                "data",
                &format!("Member must have length less than or equal to {DATA_MAX_LENGTH}"),
            ),
            oversized[..64].to_string(),
        ),
        (
            "a @length minimum on a string",
            emulator
                .send(
                    "POST",
                    &send_event_path(&instance_id),
                    Some(json!({
                        "eventType": DATA_INTEGRATION_EVENT_TYPE_VALUES[0],
                        "eventGroupId": "",
                        "data": "{}",
                    })),
                )
                .await,
            clause(
                "eventGroupId",
                &format!(
                    "Member must have length greater than or equal to {EVENT_GROUP_ID_MIN_LENGTH}"
                ),
            ),
            String::new(),
        ),
        (
            "a @pattern, on a value of the right length",
            emulator
                .send(
                    "POST",
                    &send_event_path("gggggggg-gggg-gggg-gggg-gggggggggggg"),
                    Some(valid_event.clone()),
                )
                .await,
            clause(
                "instanceId",
                &format!(
                    "Member must satisfy regular expression pattern: {}",
                    published(UUID_PATTERN)
                ),
            ),
            "gggggggg-gggg-gggg-gggg-gggggggggggg".to_string(),
        ),
        (
            "a value outside an enumerated set",
            emulator
                .send(
                    "POST",
                    &send_event_path(&instance_id),
                    Some(json!({
                        "eventType": "scn.data.nothing",
                        "eventGroupId": "group-one",
                        "data": "{}",
                    })),
                )
                .await,
            clause(
                "eventType",
                &format!(
                    "Member must satisfy enum value set: [{}]",
                    EVENT_TYPE_VALUES_IN_MODEL_ORDER.join(", ")
                ),
            ),
            "scn.data.nothing".to_string(),
        ),
    ];

    for (case, (status, body), clause, sent) in rows {
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            one_error(&clause),
            "case {case:?}: expected the member-and-requirement wording, got {message:?}"
        );
        if !sent.is_empty() {
            assert!(
                !message.contains(&sent),
                "case {case:?}: the message must not quote the value the caller sent, got \
                 {message:?}"
            );
        }
        // A payload is never summarised either: no byte count stands in for it.
        assert!(
            !message.contains("bytes"),
            "case {case:?}: the message must not describe the value at all, got {message:?}"
        );
    }
}

/// RULE: a required member the request left out is reported as the `null` it was, at its
/// own member path — the one case where the clause names anything about the value.
#[tokio::test]
async fn an_absent_required_member_is_reported_as_null() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;

    // Rows differ along WHICH required member of one operation the request omits.
    let rows = [
        (
            "no eventType",
            json!({ "eventGroupId": "group-one", "data": "{}" }),
            "eventType",
        ),
        (
            "no eventGroupId",
            json!({ "eventType": DATA_INTEGRATION_EVENT_TYPE_VALUES[0], "data": "{}" }),
            "eventGroupId",
        ),
        (
            "no data",
            json!({
                "eventType": DATA_INTEGRATION_EVENT_TYPE_VALUES[0],
                "eventGroupId": "group-one",
            }),
            "data",
        ),
    ];

    for (case, request, member) in rows {
        let (status, body) = emulator
            .send("POST", &send_event_path(&instance_id), Some(request))
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            one_error(&format!(
                "Value null at '{member}' failed to satisfy constraint: Member must not be null"
            )),
            "case {case:?}: expected the absent-member wording, got {body}"
        );
    }
}

/// RULE: a `@pattern` requirement quotes the expression the service PUBLISHES — the
/// model's text without the whole-value anchors the model writes around it — so a client
/// that lifts the expression out of the message and re-validates locally is held to the
/// expression the service advertises.
///
/// The rows span the `@pattern`-carrying label shapes of this service's model and more than
/// one operation, because the rendering belongs to the service's validation layer rather
/// than to any handler: `UUID` (the shape `instanceId` and `executionId` target),
/// `DataIntegrationFlowName` and `DataLakeNamespaceName`. Each row addresses a LIVE
/// instance except the one whose offending member IS the `instanceId`.
#[tokio::test]
async fn a_pattern_requirement_quotes_the_expression_without_the_models_anchors() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    let valid_event = json!({
        "eventType": DATA_INTEGRATION_EVENT_TYPE_VALUES[0],
        "eventGroupId": "group-one",
        "data": "{}",
    });

    // Rows: (case, the call, the member the clause names, the pattern the model declares
    // for it).
    let rows: Vec<(&str, (u16, Value), &str, &str)> = vec![
        (
            "the instanceId of a data-plane send",
            emulator
                .send(
                    "POST",
                    &send_event_path("gggggggg-gggg-gggg-gggg-gggggggggggg"),
                    Some(valid_event.clone()),
                )
                .await,
            "instanceId",
            UUID_PATTERN,
        ),
        (
            "an executionId of the right length and the wrong alphabet",
            emulator
                .send(
                    "GET",
                    &flow_execution_path(
                        &instance_id,
                        "orders-flow",
                        "GGGGGGGG-GGGG-GGGG-GGGG-GGGGGGGGGGGG",
                    ),
                    None,
                )
                .await,
            "executionId",
            UUID_PATTERN,
        ),
        (
            "a flowName carrying a character its shape does not admit",
            emulator
                .send(
                    "GET",
                    &flow_execution_path(&instance_id, "orders_flow", VALID_EXECUTION_ID),
                    None,
                )
                .await,
            "flowName",
            FLOW_NAME_PATTERN,
        ),
        (
            "a namespace name carrying uppercase",
            emulator
                .send("PUT", &namespace_path(&instance_id, "Orders"), Some(json!({})))
                .await,
            "name",
            NAMESPACE_NAME_PATTERN,
        ),
    ];

    for (case, (status, body), member, pattern) in rows {
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            one_error(&clause(
                member,
                &format!(
                    "Member must satisfy regular expression pattern: {}",
                    published(pattern)
                )
            )),
            "case {case:?}: expected the published expression {:?}, got {message:?}",
            published(pattern)
        );
        // The anchored spelling is the model's own, and the service publishes neither it
        // nor a bare anchor.
        assert!(
            !message.contains(pattern) && !message.contains('^') && !message.contains('$'),
            "case {case:?}: the message must not carry the model's anchors, got {message:?}"
        );
    }
}

/// RULE: a resource NAME inside an instance is held to its modelled constraint only once
/// the addressed INSTANCE is authorized, so a well-formed `instanceId` naming no instance
/// of this account is refused `AccessDeniedException` (403) with the gateway's sentence and
/// the flow name is never judged — whatever that name says.
///
/// The rows span the ways a name breaks its shape (`DataIntegrationFlowName`: `@length
/// 1..256`, `@pattern ^[A-Za-z0-9-]+$`) as well as names the shape admits, so the answer
/// does not depend on the name at all.
#[tokio::test]
async fn an_unknown_instance_is_authorized_before_the_flow_name_is_judged() {
    let emulator = Emulator::new();

    // Rows differ along HOW the flow name the request carries breaks its modelled
    // constraint — the expression's alphabet, a percent-escaped character outside it, and
    // the published length bound — plus one name the shape admits, so the answer is the
    // same whatever the name says.
    let rows: [(&str, String); 5] = [
        (
            "a name carrying a character the expression does not admit",
            "orders_flow".to_string(),
        ),
        (
            "a name whose escaped character is outside the expression",
            "orders%20flow".to_string(),
        ),
        (
            "a name one character past the published maximum length",
            "f".repeat(FLOW_NAME_MAX_LENGTH + 1),
        ),
        (
            "a name of digits and hyphens, inside the expression",
            "2026-orders".to_string(),
        ),
        (
            "a name the shape admits that no flow was ever created under",
            "orders-flow".to_string(),
        ),
    ];

    for (case, flow_name) in rows {
        let (status, error_type, body) = emulator
            .send_detailed(
                "GET",
                &flow_execution_path(UNKNOWN_INSTANCE, &flow_name, VALID_EXECUTION_ID),
                None,
            )
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (403, "AccessDeniedException"),
            "case {case:?}: expected 403 AccessDeniedException, got {status} with {body}"
        );
        // The header a restJson1 client resolves the error SHAPE from must name it too.
        assert!(
            error_type.contains("AccessDeniedException"),
            "case {case:?}: expected an x-amzn-errortype naming AccessDeniedException, got \
             {error_type:?}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            expected_authorization_failure(UNKNOWN_INSTANCE),
            "case {case:?}: expected the gateway's authorization sentence, got {message:?}"
        );
        assert!(
            !message.contains("validation error") && !message.contains("flowName"),
            "case {case:?}: the flow name must not be judged at all, got {message:?}"
        );
    }
}

/// RULE, the other side of the one above: the IDENTIFIER labels and the body members are
/// held to their modelled constraints BEFORE the instance is authorized — a value that is
/// not of the form the service mints names nothing it could authorize — and a resource name
/// outside its own constraint under an instance this account DOES hold is still refused as
/// the bad request it is, with the clause the boundary states.
#[tokio::test]
async fn an_identifier_or_body_member_is_judged_before_the_instance_is_authorized() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;

    // Rows: (case, the call, the message the refusal must carry). The rows naming
    // UNKNOWN_INSTANCE are the ones that pin the order: the member is refused even though
    // the instance would not have been authorized.
    let rows: Vec<(&str, (u16, Value), String)> = vec![
        (
            "a malformed executionId under an instance this account does not hold",
            emulator
                .send(
                    "GET",
                    &flow_execution_path(
                        UNKNOWN_INSTANCE,
                        "orders-flow",
                        "GGGGGGGG-GGGG-GGGG-GGGG-GGGGGGGGGGGG",
                    ),
                    None,
                )
                .await,
            one_error(&clause(
                "executionId",
                &format!(
                    "Member must satisfy regular expression pattern: {}",
                    published(UUID_PATTERN)
                ),
            )),
        ),
        (
            "a body member below its modelled length under an instance this account does \
             not hold",
            emulator
                .send(
                    "POST",
                    &send_event_path(UNKNOWN_INSTANCE),
                    Some(json!({
                        "eventType": DATA_INTEGRATION_EVENT_TYPE_VALUES[0],
                        "eventGroupId": "",
                        "data": "{}",
                    })),
                )
                .await,
            one_error(&clause(
                "eventGroupId",
                &format!(
                    "Member must have length greater than or equal to \
                     {EVENT_GROUP_ID_MIN_LENGTH}"
                ),
            )),
        ),
        (
            "an instanceId of the right length and the wrong alphabet",
            emulator
                .send(
                    "GET",
                    &flow_execution_path(
                        "gggggggg-gggg-gggg-gggg-gggggggggggg",
                        "orders-flow",
                        VALID_EXECUTION_ID,
                    ),
                    None,
                )
                .await,
            one_error(&clause(
                "instanceId",
                &format!(
                    "Member must satisfy regular expression pattern: {}",
                    published(UUID_PATTERN)
                ),
            )),
        ),
        (
            // Shorter than the modelled length as well, so the envelope carries both
            // clauses the walk found, in the order it found them.
            "an instanceId shorter than the modelled length",
            emulator
                .send(
                    "GET",
                    &flow_execution_path("not-a-uuid", "orders-flow", VALID_EXECUTION_ID),
                    None,
                )
                .await,
            format!(
                "2 validation errors detected: {}; {}",
                clause(
                    "instanceId",
                    "Member must have length greater than or equal to 36"
                ),
                clause(
                    "instanceId",
                    &format!(
                        "Member must satisfy regular expression pattern: {}",
                        published(UUID_PATTERN)
                    )
                ),
            ),
        ),
        (
            "a flowName outside its pattern under a live instance",
            emulator
                .send(
                    "GET",
                    &flow_execution_path(&instance_id, "orders_flow", VALID_EXECUTION_ID),
                    None,
                )
                .await,
            one_error(&clause(
                "flowName",
                &format!(
                    "Member must satisfy regular expression pattern: {}",
                    published(FLOW_NAME_PATTERN)
                ),
            )),
        ),
        (
            "a page size past the modelled maximum under a live instance",
            emulator
                .send(
                    "GET",
                    &format!(
                        "{}?maxResults={}",
                        list_flows_path(&instance_id),
                        MAX_RESULTS_MAX + 1
                    ),
                    None,
                )
                .await,
            one_error(&clause(
                "maxResults",
                &format!("Member must have value less than or equal to {MAX_RESULTS_MAX}"),
            )),
        ),
    ];

    for (case, (status, body), expected) in rows {
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message, expected,
            "case {case:?}: expected the member-and-requirement wording, got {message:?}"
        );
    }
}

/// A second well-formed `instanceId` naming no instance of this account, so the one
/// variable part of the gateway's sentence is seen taking more than one value.
const OTHER_UNKNOWN_INSTANCE: &str = "ffffffff-ffff-4fff-bfff-ffffffffffff";

/// An `eventId` of the modelled `UUID` form.
const VALID_EVENT_ID: &str = "00000002-0000-4000-8000-000000000002";

/// A `DataIntegrationFlowName` the shape admits.
const FLOW_NAME: &str = "orders-flow";

/// A `DataLakeNamespaceName` the shape admits and the service does not reserve.
const NAMESPACE_NAME: &str = "orders";

/// A `DataLakeDatasetName` the shape admits.
const DATASET_NAME: &str = "shipment_lines";

/// The smallest `DataLakeDatasetSchema` the model admits (`fields` is `@length` 1..500), so
/// a dataset write reaches its handler rather than being refused at the boundary.
fn minimal_dataset_schema() -> Value {
    json!({
        "name": "MinimalSchema",
        "fields": [{ "name": "id", "type": "STRING", "isRequired": true }],
    })
}

/// The smallest flow payload the model admits: one S3 source, no transformation, an S3
/// target — so a flow write reaches its handler rather than being refused at the boundary
/// for an absent `@required` member.
fn minimal_flow_body() -> Value {
    json!({
        "sources": [{
            "sourceType": "S3",
            "sourceName": "orders",
            "s3Source": { "bucketName": "supply-landing", "prefix": "orders/" },
        }],
        "transformation": { "transformationType": "NONE" },
        "target": {
            "targetType": "S3",
            "s3Target": { "bucketName": "supply-exports", "prefix": "orders/" },
        },
    })
}

/// EVERY instance-scoped route of this service, addressed at `instance_id`: the operation,
/// its method, its URI as the model's `http` trait spells it, and a body the model's
/// `@required` members admit, so each request reaches its handler's authorization step
/// rather than stopping at the boundary walk.
///
/// SOURCE of the list: the operations whose `instanceId` names the instance a resource lives
/// INSIDE
/// (`smithy_query(query="digest", model_path="services/service-com-amazonaws-supplychain-galaxypublicapigateway/smithy-model/com-amazonaws-supplychain-galaxypublicapigateway.json")`)
/// and that model `AccessDeniedException` for it — the data-integration flows, their
/// executions, the data-integration events and the data-lake namespaces and datasets, reads
/// and writes alike. The instance operations themselves are not here (the instance IS their
/// resource, so an unknown one is their own not-found), nor are the tagging operations,
/// which address a resource by ARN, nor the withdrawn bill-of-materials import API, which
/// refuses every caller whatever it addresses.
fn instance_scoped_routes(instance_id: &str) -> Vec<(&'static str, &'static str, String, Option<Value>)> {
    let flow_path =
        format!("/api/data-integration/instance/{instance_id}/data-integration-flows/{FLOW_NAME}");
    let namespace = namespace_path(instance_id, NAMESPACE_NAME);
    let dataset = format!(
        "/api/datalake/instance/{instance_id}/namespaces/{NAMESPACE_NAME}/datasets/{DATASET_NAME}"
    );
    let event = json!({
        "eventType": DATA_INTEGRATION_EVENT_TYPE_VALUES[0],
        "eventGroupId": "group-one",
        "data": "{}",
    });
    vec![
        (
            "CreateDataIntegrationFlow",
            "PUT",
            flow_path.clone(),
            Some(minimal_flow_body()),
        ),
        ("GetDataIntegrationFlow", "GET", flow_path.clone(), None),
        (
            "UpdateDataIntegrationFlow",
            "PATCH",
            flow_path.clone(),
            Some(minimal_flow_body()),
        ),
        ("DeleteDataIntegrationFlow", "DELETE", flow_path, None),
        (
            "ListDataIntegrationFlows",
            "GET",
            list_flows_path(instance_id),
            None,
        ),
        (
            "GetDataIntegrationFlowExecution",
            "GET",
            flow_execution_path(instance_id, FLOW_NAME, VALID_EXECUTION_ID),
            None,
        ),
        (
            "ListDataIntegrationFlowExecutions",
            "GET",
            format!(
                "/api-data/data-integration/instance/{instance_id}/data-integration-flows\
                 /{FLOW_NAME}/executions"
            ),
            None,
        ),
        (
            "GetDataIntegrationEvent",
            "GET",
            format!(
                "/api-data/data-integration/instance/{instance_id}/data-integration-events\
                 /{VALID_EVENT_ID}"
            ),
            None,
        ),
        (
            "ListDataIntegrationEvents",
            "GET",
            send_event_path(instance_id),
            None,
        ),
        (
            "SendDataIntegrationEvent",
            "POST",
            send_event_path(instance_id),
            Some(event),
        ),
        (
            "CreateDataLakeNamespace",
            "PUT",
            namespace.clone(),
            Some(json!({})),
        ),
        ("GetDataLakeNamespace", "GET", namespace.clone(), None),
        (
            "UpdateDataLakeNamespace",
            "PATCH",
            namespace.clone(),
            Some(json!({ "description": "the orders namespace" })),
        ),
        ("DeleteDataLakeNamespace", "DELETE", namespace, None),
        (
            "ListDataLakeNamespaces",
            "GET",
            format!("/api/datalake/instance/{instance_id}/namespaces"),
            None,
        ),
        (
            "ListDataLakeDatasets",
            "GET",
            format!("/api/datalake/instance/{instance_id}/namespaces/{NAMESPACE_NAME}/datasets"),
            None,
        ),
        (
            "CreateDataLakeDataset",
            "PUT",
            dataset.clone(),
            Some(json!({ "schema": minimal_dataset_schema() })),
        ),
        ("GetDataLakeDataset", "GET", dataset.clone(), None),
        (
            "UpdateDataLakeDataset",
            "PATCH",
            dataset.clone(),
            Some(json!({ "description": "the orders dataset" })),
        ),
        ("DeleteDataLakeDataset", "DELETE", dataset, None),
    ]
}

/// RULE: an instance-scoped call whose `instanceId` names no instance of the calling account
/// is refused `AccessDeniedException` (HTTP 403) carrying the one sentence this service
/// states for that refusal — the same status, the same error shape and the same sentence on
/// every such route, reads and writes alike, because the decision belongs to the gateway's
/// authorization step rather than to any one operation.
///
/// The rows span EVERY instance-scoped route of this service
/// ([`instance_scoped_routes`]) — four HTTP methods, bodied and bodiless requests, single
/// reads, listings, creates, updates, deletes and a data-plane send — crossed with two
/// well-formed `instanceId`s that name no instance, which is the sentence's one variable
/// part.
#[tokio::test]
async fn every_instance_scoped_route_refuses_an_unknown_instance_with_the_gateway_sentence() {
    let emulator = Emulator::new();

    for unknown in [UNKNOWN_INSTANCE, OTHER_UNKNOWN_INSTANCE] {
        for (route, method, path, request) in instance_scoped_routes(unknown) {
            let case = format!("{route} addressed at {unknown}");
            let (status, error_type, body) = emulator.send_detailed(method, &path, request).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (403, "AccessDeniedException"),
                "case {case:?}: expected 403 AccessDeniedException, got {status} with {body}"
            );
            // The header a restJson1 client resolves the error SHAPE from must name it too.
            assert!(
                error_type.contains("AccessDeniedException"),
                "case {case:?}: expected an x-amzn-errortype naming AccessDeniedException, got \
                 {error_type:?}"
            );
            let message = error_message(&body);
            assert_eq!(
                message,
                expected_authorization_failure(unknown),
                "case {case:?}: expected the gateway's authorization sentence, got {message:?}"
            );
        }
    }
}

/// RULE, the other side of the one above: an instance this account DOES hold passes the
/// gateway's authorization step on every instance-scoped route, so no such call is answered
/// that refusal — whatever the route then makes of the resource it addresses.
///
/// Driven over the same every-route table, so the shared decision is exercised for both of
/// its answers rather than only for the refusal.
#[tokio::test]
async fn every_instance_scoped_route_authorizes_an_instance_this_account_holds() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    let refusal = expected_authorization_failure(&instance_id);

    for (route, method, path, request) in instance_scoped_routes(&instance_id) {
        let case = format!("{route} addressed at a live instance");
        let (status, _, body) = emulator.send_detailed(method, &path, request).await;
        assert_ne!(
            status, 403,
            "case {case:?}: an instance this account holds must pass the authorization step, \
             got {status} with {body}"
        );
        let message = error_message(&body);
        assert_ne!(
            message, refusal,
            "case {case:?}: an instance this account holds must not be refused the gateway's \
             authorization sentence, got {message:?}"
        );
    }
}

/// The sentence EVERY paginated listing of this service refuses a `nextToken` it did not
/// issue with: fixed, carrying nothing of the request, and naming neither the listing that
/// was asked nor the resource it pages over.
///
/// Written out HERE rather than read from the crate: the wording is the requirement, so a
/// drift in the constant the handlers answer from fails this suite instead of travelling
/// with it.
const UNISSUED_TOKEN_SENTENCE: &str = "nextToken is not a pagination token this service issued";

/// EVERY paginated listing of this service, addressed at `instance_id` and carrying `token`
/// in the `nextToken` `@httpQuery` each of them binds: the operation, and its URI as the
/// model's `http` trait spells it.
///
/// SOURCE of the list: the operations the model marks `paginated` with `inputToken:
/// nextToken`
/// (`smithy_query(query="operation", operation="ListInstances,ListDataLakeNamespaces,ListDataLakeDatasets,ListDataIntegrationFlows,ListDataIntegrationFlowExecutions,ListDataIntegrationEvents", model_path="services/service-com-amazonaws-supplychain-galaxypublicapigateway/smithy-model/com-amazonaws-supplychain-galaxypublicapigateway.json")`).
/// `ListTagsForResource` is NOT among them: it models no `nextToken` and pages over nothing.
fn paginated_listings(instance_id: &str, token: &str) -> Vec<(&'static str, String)> {
    vec![
        ("ListInstances", format!("/api/instance?nextToken={token}")),
        (
            "ListDataLakeNamespaces",
            format!("/api/datalake/instance/{instance_id}/namespaces?nextToken={token}"),
        ),
        (
            "ListDataLakeDatasets",
            format!(
                "/api/datalake/instance/{instance_id}/namespaces/{NAMESPACE_NAME}/datasets\
                 ?nextToken={token}"
            ),
        ),
        (
            "ListDataIntegrationFlows",
            format!("{}?nextToken={token}", list_flows_path(instance_id)),
        ),
        (
            "ListDataIntegrationFlowExecutions",
            format!(
                "/api-data/data-integration/instance/{instance_id}/data-integration-flows\
                 /{FLOW_NAME}/executions?nextToken={token}"
            ),
        ),
        (
            "ListDataIntegrationEvents",
            format!("{}?nextToken={token}", send_event_path(instance_id)),
        ),
    ]
}

/// The ways a value a caller sends fails to be a `nextToken` any of these listings issued,
/// each one a form a client could actually put in the query string: a value that is not the
/// hex encoding the listings issue, hex over bytes that are no text at all, hex over text
/// carrying no boundary stamp, hex over a stamp no listing of this service writes, hex over
/// an earlier format version of one that does, and hex over a stamp with a field too many
/// behind it.
///
/// Every row is foreign to ALL six listings, so one table drives every one of them.
fn unissued_token_forms() -> Vec<(&'static str, String)> {
    vec![
        (
            "not the hex encoding a listing issues",
            "zz-not-hex".to_string(),
        ),
        ("hex over bytes that are no text", "deadbeef".to_string()),
        (
            "hex over text carrying no stamp",
            ::hex::encode("the next page of orders, please"),
        ),
        (
            "hex over a stamp no listing writes",
            ::hex::encode("scn:1:supply-plan:3"),
        ),
        (
            "hex over an earlier format version of a stamp",
            ::hex::encode("scn:1:instance:3"),
        ),
        (
            "hex over a stamp with a field too many behind it",
            ::hex::encode("scn:1:namespace:3:4:5:6"),
        ),
    ]
}

/// An instance of this account every paginated listing can be asked about: it holds the
/// data-lake namespace `ListDataLakeDatasets` pages the datasets of and the flow
/// `ListDataIntegrationFlowExecutions` pages the runs of, because each of those two reports
/// its own not-found for a resource the instance does not hold before it ever reads a
/// `nextToken`.
async fn given_pageable_instance(emulator: &Emulator) -> String {
    let instance_id = emulator.given_instance().await;
    let flow = format!(
        "/api/data-integration/instance/{instance_id}/data-integration-flows/{FLOW_NAME}"
    );
    let (status, body) = emulator
        .send("PUT", &flow, Some(minimal_flow_body()))
        .await;
    assert_eq!(
        status, 200,
        "CreateDataIntegrationFlow expected 200, got {status} with {body}"
    );
    let (status, body) = emulator
        .send(
            "PUT",
            &namespace_path(&instance_id, NAMESPACE_NAME),
            Some(json!({})),
        )
        .await;
    assert_eq!(
        status, 200,
        "CreateDataLakeNamespace expected 200, got {status} with {body}"
    );
    instance_id
}

/// Assert one listing refused `path` with the one unissued-token refusal.
async fn assert_unissued_token_refusal(emulator: &Emulator, case: &str, path: &str) {
    let (status, error_type, body) = emulator.send_detailed("GET", path, None).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected 400 ValidationException, got {status} with {body}"
    );
    // The header a restJson1 client resolves the error SHAPE from must name it too.
    assert!(
        error_type.contains("ValidationException"),
        "case {case:?}: expected an x-amzn-errortype naming ValidationException, got \
         {error_type:?}"
    );
    let message = error_message(&body);
    assert_eq!(
        message, UNISSUED_TOKEN_SENTENCE,
        "case {case:?}: expected the one unissued-page-token sentence, got {message:?}"
    );
}

/// RULE: a `nextToken` a listing did not issue is refused `ValidationException` (HTTP 400)
/// carrying the ONE sentence this service states for that refusal — the same status, the
/// same error shape and the same sentence on every paginated listing, because the refusal
/// belongs to the pagination contract the listings share rather than to any one of them.
///
/// The rows span EVERY paginated listing of this service ([`paginated_listings`]) — one
/// unscoped listing and five scoped to an instance, a namespace or a flow, over three URI
/// prefixes — crossed with every way a value fails to be a token one of them issued
/// ([`unissued_token_forms`]), which is what the rule generalises over.
#[tokio::test]
async fn every_paginated_listing_refuses_an_unissued_page_token_with_one_sentence() {
    let emulator = Emulator::new();
    let instance_id = given_pageable_instance(&emulator).await;

    for (form, token) in unissued_token_forms() {
        for (listing, path) in paginated_listings(&instance_id, &token) {
            let case = format!("{listing} asked with {form}");
            assert_unissued_token_refusal(&emulator, &case, &path).await;
        }
    }
}

/// RULE, the sharpest case of the one above: a token is a boundary of ONE listing's own
/// query, so a token this service really issued is still not one ANOTHER listing issued, and
/// is refused with the same single sentence — while the listing that issued it resumes on it
/// with a page.
#[tokio::test]
async fn a_token_one_listing_issued_is_unissued_to_every_other_listing() {
    let emulator = Emulator::new();
    let instance_id = given_pageable_instance(&emulator).await;
    // A second instance, so the smallest page `ListInstances` serves leaves a record behind
    // and the listing issues a token for it.
    let _second = emulator.given_instance().await;

    let (status, body) = emulator
        .send(
            "GET",
            &format!("/api/instance?maxResults={PUBLISHED_MIN_MAX_RESULTS}"),
            None,
        )
        .await;
    assert_eq!(
        status, 200,
        "the first page of ListInstances expected 200, got {status} with {body}"
    );
    let issued = body["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("the first page of ListInstances carried no nextToken: {body}"))
        .to_string();

    for (listing, path) in paginated_listings(&instance_id, &issued) {
        // The listing that issued the token is the one listing it IS a boundary of.
        if listing == "ListInstances" {
            continue;
        }
        let case = format!("{listing} asked with a token ListInstances issued");
        assert_unissued_token_refusal(&emulator, &case, &path).await;
    }

    // The control: the listing that issued the token resumes on it rather than refusing it,
    // so the rule above is about the token's origin and not a blanket refusal.
    let (status, body) = emulator
        .send(
            "GET",
            &format!("/api/instance?maxResults={PUBLISHED_MIN_MAX_RESULTS}&nextToken={issued}"),
            None,
        )
        .await;
    assert_eq!(
        status, 200,
        "case the issued token: resuming ListInstances expected 200, got {status} with {body}"
    );
    assert_eq!(
        body["instances"].as_array().map(Vec::len),
        Some(1),
        "case the issued token: resuming must report the one instance the first page left \
         behind, got {body}"
    );
}

/// The published maximum length of `DataLakeNamespaceName`
/// (`smithy_query(query="operation", operation="CreateDataLakeNamespace")`, the same source
/// as [`NAMESPACE_NAME_PATTERN`]).
const NAMESPACE_NAME_MAX_LENGTH: usize = 50;

/// One route that carries a resource NAME label: the operation, its HTTP method, its URI as
/// the model's `http` trait spells it, a body its `@required` members admit, and the member
/// path the REQUEST spells that label at.
type NameRoute = (
    &'static str,
    &'static str,
    String,
    Option<Value>,
    &'static str,
);

/// The URI the four data-integration flow operations are addressed at.
fn flow_path(instance_id: &str, name: &str) -> String {
    format!("/api/data-integration/instance/{instance_id}/data-integration-flows/{name}")
}

/// The URI `ListDataIntegrationFlowExecutions` is addressed at.
fn flow_executions_path(instance_id: &str, flow_name: &str) -> String {
    format!(
        "/api-data/data-integration/instance/{instance_id}/data-integration-flows/{flow_name}\
         /executions"
    )
}

/// Every route whose URI carries a label of `DataIntegrationFlowName`, addressed at
/// `instance_id` with `name` as that label.
///
/// SOURCE of the list: the operations whose `http` URI carries a flow name
/// (`smithy_query(query="digest", model_path="services/service-com-amazonaws-supplychain-galaxypublicapigateway/smithy-model/com-amazonaws-supplychain-galaxypublicapigateway.json")`)
/// — the four flow routes, which spell the label `name`, and the two flow-execution routes,
/// which spell it `flowName`.
fn flow_name_routes(instance_id: &str, name: &str) -> Vec<NameRoute> {
    let path = flow_path(instance_id, name);
    vec![
        (
            "CreateDataIntegrationFlow",
            "PUT",
            path.clone(),
            Some(minimal_flow_body()),
            "name",
        ),
        ("GetDataIntegrationFlow", "GET", path.clone(), None, "name"),
        (
            "UpdateDataIntegrationFlow",
            "PATCH",
            path.clone(),
            Some(minimal_flow_body()),
            "name",
        ),
        ("DeleteDataIntegrationFlow", "DELETE", path, None, "name"),
        (
            "GetDataIntegrationFlowExecution",
            "GET",
            flow_execution_path(instance_id, name, VALID_EXECUTION_ID),
            None,
            "flowName",
        ),
        (
            "ListDataIntegrationFlowExecutions",
            "GET",
            flow_executions_path(instance_id, name),
            None,
            "flowName",
        ),
    ]
}

/// Every route whose URI carries a label of `DataLakeNamespaceName`, addressed at
/// `instance_id` with `name` as that label — the four data-lake namespace routes, from the
/// same digest, each spelling the label `name`.
///
/// The data-lake DATASET routes are NOT here: they answer an `instanceId` this account does
/// not hold with their own not-found rather than the gateway's authorization refusal, so
/// that refusal is not what precedes their labels.
fn namespace_name_routes(instance_id: &str, name: &str) -> Vec<NameRoute> {
    let path = namespace_path(instance_id, name);
    vec![
        (
            "CreateDataLakeNamespace",
            "PUT",
            path.clone(),
            Some(json!({})),
            "name",
        ),
        ("GetDataLakeNamespace", "GET", path.clone(), None, "name"),
        (
            "UpdateDataLakeNamespace",
            "PATCH",
            path.clone(),
            Some(json!({ "description": "the orders namespace" })),
            "name",
        ),
        ("DeleteDataLakeNamespace", "DELETE", path, None, "name"),
    ]
}

/// The forms a resource name a caller spells in a URI takes, each one a client could really
/// send: a name both label shapes admit, one each shape admits and the other does not, an
/// alphabet neither admits, a percent-escaped character outside both, and a value past each
/// shape's published maximum length.
///
/// The same table drives every name-bearing route, because the rule under test does not
/// depend on what the name says.
fn resource_name_forms() -> Vec<(&'static str, String)> {
    vec![
        ("a name both label shapes admit", "orders".to_string()),
        (
            "a name only the flow shape admits",
            "orders-flow".to_string(),
        ),
        (
            "a name only the namespace shape admits",
            "orders_flow".to_string(),
        ),
        ("a name carrying uppercase", "Orders".to_string()),
        ("a name carrying a dot", "orders.flow".to_string()),
        (
            "a name whose escaped character is outside both shapes",
            "orders%20flow".to_string(),
        ),
        (
            "a name past the longest a flow name may be",
            "f".repeat(FLOW_NAME_MAX_LENGTH + 1),
        ),
        (
            "a name past the longest a namespace name may be",
            "z".repeat(NAMESPACE_NAME_MAX_LENGTH + 1),
        ),
    ]
}

/// RULE: a resource NAME addresses a resource INSIDE an instance, so an instance-scoped
/// call is authorized against that instance before its name label is judged — a well-formed
/// `instanceId` naming no instance of this account is `AccessDeniedException` (HTTP 403)
/// with the gateway's one sentence, whatever the name says and whether or not the name's own
/// shape admits it.
///
/// The rows span EVERY route of this service that carries a resource-name label
/// ([`flow_name_routes`], [`namespace_name_routes`]: two resources, four HTTP methods,
/// reads, a listing, creates, updates and deletes, over two URI prefixes and two label
/// spellings) crossed with every form such a name takes ([`resource_name_forms`]) and with
/// two `instanceId`s that name no instance — so neither the route, nor the name, nor the
/// instance decides the answer.
#[tokio::test]
async fn every_name_bearing_route_authorizes_the_instance_before_it_judges_the_name() {
    let emulator = Emulator::new();

    for unknown in [UNKNOWN_INSTANCE, OTHER_UNKNOWN_INSTANCE] {
        for (form, name) in resource_name_forms() {
            let routes = flow_name_routes(unknown, &name)
                .into_iter()
                .chain(namespace_name_routes(unknown, &name));
            for (operation, method, path, request, member) in routes {
                let case = format!("{operation} at {unknown} with {form}");
                let (status, error_type, body) =
                    emulator.send_detailed(method, &path, request).await;
                assert_eq!(
                    (status, error_code(&body).as_str()),
                    (403, "AccessDeniedException"),
                    "case {case:?}: expected 403 AccessDeniedException, got {status} with {body}"
                );
                // The header a restJson1 client resolves the error SHAPE from must name it too.
                assert!(
                    error_type.contains("AccessDeniedException"),
                    "case {case:?}: expected an x-amzn-errortype naming AccessDeniedException, \
                     got {error_type:?}"
                );
                let message = error_message(&body);
                assert_eq!(
                    message,
                    expected_authorization_failure(unknown),
                    "case {case:?}: expected the gateway's authorization sentence, got \
                     {message:?}"
                );
                // And it does not send the caller to correct the name instead: neither the
                // label nor a constraint clause is mentioned at all.
                assert!(
                    !message.contains(&format!("'{member}'"))
                        && !message.contains("failed to satisfy constraint"),
                    "case {case:?}: the refusal must not be about the name label, got \
                     {message:?}"
                );
            }
        }
    }
}

/// RULE, the other half: authorizing the instance first moves WHEN a name label is judged,
/// not whether it is — inside an instance this account holds, a name outside the shape its
/// label targets is still `ValidationException` (HTTP 400) stating that member and the
/// requirement it broke, and a refused write persists nothing.
///
/// The rows cross the two label shapes of this surface — `DataIntegrationFlowName`
/// (`@length 1..256`, `@pattern` [`FLOW_NAME_PATTERN`]) and `DataLakeNamespaceName`
/// (`@length 1..50`, `@pattern` [`NAMESPACE_NAME_PATTERN`]) — with the constraint classes a
/// name can break, over every route that carries a label of each.
#[tokio::test]
async fn inside_a_live_instance_a_name_outside_its_shape_is_refused_at_its_own_member() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    let outside = |pattern: &str| {
        format!(
            "Member must satisfy regular expression pattern: {}",
            published(pattern)
        )
    };
    let too_long = |max: usize| format!("Member must have length less than or equal to {max}");

    // Rows: (case, the name sent, the routes carrying a label of its shape, the requirement
    // the clause must state).
    type Routes = fn(&str, &str) -> Vec<NameRoute>;
    let rows: Vec<(&str, String, Routes, String)> = vec![
        (
            "a flow name carrying an underscore",
            "orders_flow".to_string(),
            flow_name_routes,
            outside(FLOW_NAME_PATTERN),
        ),
        (
            "a flow name carrying a dot",
            "orders.flow".to_string(),
            flow_name_routes,
            outside(FLOW_NAME_PATTERN),
        ),
        (
            "a flow name one character past the published maximum length",
            "f".repeat(FLOW_NAME_MAX_LENGTH + 1),
            flow_name_routes,
            too_long(FLOW_NAME_MAX_LENGTH),
        ),
        (
            "a namespace name carrying uppercase",
            "Orders".to_string(),
            namespace_name_routes,
            outside(NAMESPACE_NAME_PATTERN),
        ),
        (
            // A hyphen is inside the flow shape and outside this one, which is what makes
            // each label's own shape the one it is held to.
            "a namespace name carrying a hyphen",
            "orders-2026".to_string(),
            namespace_name_routes,
            outside(NAMESPACE_NAME_PATTERN),
        ),
        (
            "a namespace name one character past the published maximum length",
            "z".repeat(NAMESPACE_NAME_MAX_LENGTH + 1),
            namespace_name_routes,
            too_long(NAMESPACE_NAME_MAX_LENGTH),
        ),
    ];

    let mut refused_names: Vec<String> = Vec::new();
    for (form, name, routes, requirement) in rows {
        refused_names.push(name.clone());
        for (operation, method, path, request, member) in routes(&instance_id, &name) {
            let case = format!("{operation} with {form}");
            let (status, error_type, body) = emulator.send_detailed(method, &path, request).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected 400 ValidationException, got {status} with {body}"
            );
            // The header a restJson1 client resolves the error SHAPE from must name it too.
            assert!(
                error_type.contains("ValidationException"),
                "case {case:?}: expected an x-amzn-errortype naming ValidationException, got \
                 {error_type:?}"
            );
            let message = error_message(&body);
            assert_eq!(
                message,
                one_error(&clause(member, &requirement)),
                "case {case:?}: expected the member-and-requirement wording, got {message:?}"
            );
        }
    }

    // A refused write created nothing: neither listing of the instance reports a resource
    // under any of the names above.
    for (listing, path) in [
        ("ListDataIntegrationFlows", list_flows_path(&instance_id)),
        (
            "ListDataLakeNamespaces",
            format!("/api/datalake/instance/{instance_id}/namespaces"),
        ),
    ] {
        let (status, body) = emulator.send("GET", &path, None).await;
        assert_eq!(
            status, 200,
            "case {listing:?}: expected 200, got {status} with {body}"
        );
        let reported = body.to_string();
        for name in &refused_names {
            assert!(
                !reported.contains(name.as_str()),
                "case {listing:?}: a refused write must persist nothing, but {name:?} is in \
                 {reported}"
            );
        }
    }
}

/// RULE, the control for the two above: a name the shape its label targets ADMITS is not
/// refused about that label at all, so the check holds back only the names the model refuses
/// — on every route that carries one.
#[tokio::test]
async fn inside_a_live_instance_a_name_each_shape_admits_is_never_refused_about_the_label() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;

    let routes = flow_name_routes(&instance_id, FLOW_NAME)
        .into_iter()
        .chain(namespace_name_routes(&instance_id, NAMESPACE_NAME));
    for (operation, method, path, request, member) in routes {
        let (status, _, body) = emulator.send_detailed(method, &path, request).await;
        let message = error_message(&body);
        assert!(
            !message.contains(&format!("'{member}'")),
            "case {operation:?}: a name the shape admits must not be refused about the label, \
             got {status} with {body}"
        );
    }
}
