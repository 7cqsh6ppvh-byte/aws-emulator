// SPDX-License-Identifier: CC0-1.0

//! The wire answer every `@idempotencyToken` surface of this service gives a
//! `clientToken` presented again with DIFFERENT parameters, driven end to end through
//! the router the production emulator uses.
//!
//! The rule under test is one rule over a set of operations rather than one recorded
//! request: a reused `clientToken` carrying parameters other than the ones it was
//! first presented with is refused with the error code that member's own
//! documentation names for exactly that retry — `IdempotentParameterMismatch`, on the
//! `x-amzn-errortype` header and the body's `__type` alike — at HTTP 400, and that
//! code is NOT the modelled `ValidationException` the same operation answers a request
//! value outside a modelled constraint with, so a client dispatching on the code can
//! tell a retry bug from an ordinary input refusal. Where a member's documentation
//! names another error for that retry, the refusal carries the one IT names.
//!
//! The table spans what the rule generalises over: both places a record of the first
//! call is kept (the store's own client-token map, for a create that mints an id, and
//! the ledger on the resource that took the change, for a call that mints none), a
//! `clientToken` the model makes required and one it makes optional, every HTTP method
//! these surfaces are bound to, and the parameter a retry differs in varying by kind
//! (a description, a port, a public endpoint, a log-sampling rate, a priority, a
//! routing condition, a certificate ARN, a timeout, a module list). One surface
//! documents a DIFFERENT error for that retry — `PutLinkFlows`'s own `clientToken`
//! says the call fails with `ValidationException` — and is covered here too, as the
//! exception the same rule produces. The operations and the constraints their rows
//! lean on are the model's own
//! (`smithy_query(query="doc", shape="CreateRequesterGatewayRequest", member="clientToken")`,
//! `smithy_query(query="doc", shape="PutLinkFlowsRequest", member="clientToken")`
//! and `smithy_query(query="operation", operation="CreateLinkRoutingRule,UpdateLink,UpdateLinkRoutingRule,AssociateCertificate")`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_rtbfabric_rtbfabric::state::{
    listed_modules, GATEWAY_STATUS_ACTIVE, LINK_STATUS_ACTIVE, RULE_STATUS_ACTIVE,
};
use service_com_amazonaws_rtbfabric_rtbfabric::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the test signs for.
const REGION: &str = "us-west-2";

/// The wire error code a reused `clientToken` carrying other parameters is refused
/// with, as the member's own documentation names it: "If you retry the operation with
/// the same `clientToken`, but with different parameters, the retry fails with an
/// `IdempotentParameterMismatch` error."
const MISMATCH_CODE: &str = "IdempotentParameterMismatch";

/// The modelled client-input error every operation of this service declares, which a
/// request value outside a modelled constraint is refused with. Named here so the
/// assertions can state that the two failure modes do not share a code.
const VALIDATION_CODE: &str = "ValidationException";

/// How long a wait for a clock-owed transition is given before the test gives up.
/// Generous on purpose: the test waits for the CONDITION, and only a host that never
/// settles the record at all reaches this.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll loop pauses between two reads of the same record.
const POLL_PAUSE: Duration = Duration::from_millis(20);

/// One certificate ARN satisfying the modelled `AcmCertificateArn` pattern.
const CERTIFICATE_ARN: &str =
    "arn:aws:acm:us-west-2:123456789012:certificate/0123abcd-4567-89ef-0123-456789abcdef";

/// A second one, so a retry can present a certificate the first call did not.
const OTHER_CERTIFICATE_ARN: &str =
    "arn:aws:acm:us-west-2:123456789012:certificate/fedcba98-7654-3210-fedc-ba9876543210";

fn text(body: &Value, member: &str) -> String {
    body[member].as_str().unwrap_or_default().to_string()
}

/// `LinkLogSettings` with its one required member, as
/// `smithy_query(query="shape", shape="LinkLogSettings")` declares it.
fn log_settings(error_log: f64) -> Value {
    json!({ "applicationLogs": { "sampling": { "errorLog": error_log, "filterLog": 0.0 } } })
}

/// One flow named `name`, whose pipeline holds the one module a `SequentialPipeline`
/// requires at least one of. The version it names is read out of the catalog the
/// module reads answer from, so the flow states a version that really exists.
fn one_flow(name: &str) -> Value {
    let modules = listed_modules();
    let module = modules[0];
    let version = module
        .listed_versions()
        .into_iter()
        .next()
        .expect("a catalog module has a listed version");
    json!({
        "name": name,
        "pipeline": { "sequential": { "modules": [{
            "name": "Observe",
            "moduleVersionArn": format!(
                "arn:aws:rtbfabric:{REGION}::modules/{}/versions/{}",
                module.module_id, version.version,
            ),
            "selectedActions": ["OBSERVE"],
            "failureMode": "OPEN",
        }] } },
    })
}

/// A `CreateRequesterGateway` body whose members satisfy the modelled patterns.
fn requester_gateway_body() -> Value {
    json!({
        "vpcId": "vpc-0123456789abcdef0",
        "subnetIds": ["subnet-0123456789abcdef0"],
        "securityGroupIds": ["sg-0123456789abcdef0"],
    })
}

/// A `CreateResponderGateway` body whose members satisfy the modelled patterns, of
/// `gateway_type` when one is named.
fn responder_gateway_body(gateway_type: Option<&str>) -> Value {
    let mut body = json!({
        "vpcId": "vpc-0123456789abcdef0",
        "subnetIds": ["subnet-0123456789abcdef0"],
        "securityGroupIds": ["sg-0123456789abcdef0"],
        "port": 443,
        "protocol": "HTTPS",
        "listenerConfig": { "protocols": ["HTTPS"] },
        "domainName": "responder.example.com",
    });
    if let Some(gateway_type) = gateway_type {
        body["gatewayType"] = json!(gateway_type);
    }
    body
}

/// One answered call: the HTTP status, the wire error code (absent on a success) and
/// the parsed body.
struct Answer {
    status: u16,
    code: String,
    body: Value,
}

/// One row of the table: a surface taking an `@idempotencyToken`, the parameters its
/// first call presents, and the same call with one parameter of its own changed.
struct Row {
    case: &'static str,
    /// The operation name the refusal names, as the model spells it.
    operation: &'static str,
    method: &'static str,
    path: String,
    /// The parameters the first call presents, without the `clientToken`.
    first: Value,
    /// The same call with one parameter of its own changed.
    varied: Value,
}

impl Row {
    /// `parameters` as a request body presenting `client_token`.
    fn body(parameters: &Value, client_token: &str) -> Value {
        let mut body = parameters.clone();
        body["clientToken"] = json!(client_token);
        body
    }
}

/// The one emulated service, behind the same `MultiServiceRouter` the production
/// router assembles, so these calls take the real deserialize -> validate -> handle
/// -> serialize path.
struct Fabric {
    router: MultiServiceRouter,
}

impl Fabric {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Send one restJson1 request and return what came back.
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> Answer {
        let bytes = match body {
            Some(body) => Bytes::from(serde_json::to_vec(&body).expect("serialize the body")),
            None => Bytes::new(),
        };
        let request = ::http::Request::builder()
            .method(method)
            .uri(format!("https://rtbfabric.{REGION}.amazonaws.com{path}"))
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/rtbfabric/aws4_request, \
                     SignedHeaders=host, Signature=00"
                ),
            )
            .body(bytes)
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let body = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        Answer { status, code, body }
    }

    /// Send one call and assert it was served.
    async fn served(&self, case: &str, method: &str, path: &str, body: Value) -> Answer {
        let answered = self.send(method, path, Some(body)).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected {method} {path} to answer 200, got {} {:?}",
            answered.status, answered.body
        );
        answered
    }

    /// Read `path` until the record it reports holds `expected`, or a generous
    /// deadline passes: the transition is one the clock owes, so the test waits for
    /// the CONDITION rather than for a span of time.
    async fn settled(&self, case: &str, path: &str, expected: &str) {
        let give_up_at = Instant::now() + SETTLE_DEADLINE;
        loop {
            let answered = self.served(case, "GET", path, Value::Null).await;
            if text(&answered.body, "status") == expected {
                return;
            }
            assert!(
                Instant::now() < give_up_at,
                "case {case:?}: expected GET {path} to report {expected:?}, got {:?}",
                answered.body
            );
            tokio::time::sleep(POLL_PAUSE).await;
        }
    }
}

/// The resources the rows of the table are addressed to: a requester gateway, an
/// INTERNAL responder gateway and the link between them, an EXTERNAL responder
/// gateway (the one kind of gateway the certificate and inbound-link surfaces admit),
/// and a routing rule on the link.
struct Fixtures {
    requester_id: String,
    responder_id: String,
    external_responder_id: String,
    link_id: String,
    rule_id: String,
}

/// The priority the fixture's rule holds, so a create in the table can ask for one of
/// its own: a link holds one rule per priority.
const FIXTURE_RULE_PRIORITY: i64 = 7;

/// Create the resources the table's rows hang off, each under a token of its own, and
/// wait until every one of them is in a status its own update admits.
async fn fixtures(fabric: &Fabric) -> Fixtures {
    let case = "the fixtures";
    let requester = fabric
        .served(
            case,
            "POST",
            "/requester-gateway",
            Row::body(&requester_gateway_body(), "fixture-requester"),
        )
        .await;
    let responder = fabric
        .served(
            case,
            "POST",
            "/responder-gateway",
            Row::body(&responder_gateway_body(Some("INTERNAL")), "fixture-responder"),
        )
        .await;
    let external_responder = fabric
        .served(
            case,
            "POST",
            "/responder-gateway",
            Row::body(
                &responder_gateway_body(Some("EXTERNAL")),
                "fixture-external-responder",
            ),
        )
        .await;
    let requester_id = text(&requester.body, "gatewayId");
    let responder_id = text(&responder.body, "gatewayId");
    let link = fabric
        .served(
            case,
            "POST",
            &format!("/gateway/{requester_id}/create-link"),
            json!({ "peerGatewayId": responder_id, "logSettings": log_settings(100.0) }),
        )
        .await;
    let link_id = text(&link.body, "linkId");
    let rule = fabric
        .served(
            case,
            "POST",
            &format!("/responder-gateway/{responder_id}/link/{link_id}/routing-rule"),
            json!({
                "clientToken": "fixture-rule",
                "priority": FIXTURE_RULE_PRIORITY,
                "conditions": { "pathPrefix": "/bid" },
            }),
        )
        .await;
    let rule_id = text(&rule.body, "ruleId");

    // Each of these is a transition the clock owes, and an update is admitted only
    // once the resource it addresses has taken it.
    fabric
        .settled(
            case,
            &format!("/requester-gateway/{requester_id}"),
            GATEWAY_STATUS_ACTIVE,
        )
        .await;
    fabric
        .settled(
            case,
            &format!("/responder-gateway/{responder_id}"),
            GATEWAY_STATUS_ACTIVE,
        )
        .await;
    fabric
        .settled(
            case,
            &format!("/responder-gateway/{responder_id}/link/{link_id}/routing-rule/{rule_id}"),
            RULE_STATUS_ACTIVE,
        )
        .await;

    Fixtures {
        requester_id,
        responder_id,
        external_responder_id: text(&external_responder.body, "gatewayId"),
        link_id,
        rule_id,
    }
}

/// Every surface of this service that takes an `@idempotencyToken`, with the one
/// parameter of its own a retry differs in.
fn rows(fixtures: &Fixtures) -> Vec<Row> {
    let Fixtures {
        requester_id,
        responder_id,
        external_responder_id,
        link_id,
        rule_id,
    } = fixtures;
    vec![
        // Creates that mint an id: the record of the first call lives in the store's
        // own client-token map.
        Row {
            case: "a requester gateway create, varying the description",
            operation: "CreateRequesterGateway",
            method: "POST",
            path: "/requester-gateway".to_string(),
            first: requester_gateway_body(),
            varied: {
                let mut body = requester_gateway_body();
                body["description"] = json!("a description the first call did not carry");
                body
            },
        },
        Row {
            case: "a responder gateway create, varying the port",
            operation: "CreateResponderGateway",
            method: "POST",
            path: "/responder-gateway".to_string(),
            first: responder_gateway_body(None),
            varied: {
                let mut body = responder_gateway_body(None);
                body["port"] = json!(8443);
                body
            },
        },
        Row {
            case: "an outbound external link create, varying the public endpoint",
            operation: "CreateOutboundExternalLink",
            method: "POST",
            path: format!("/requester-gateway/{requester_id}/outbound-external-link"),
            first: json!({
                "publicEndpoint": "https://bidder.example.com/rtb",
                "logSettings": log_settings(100.0),
            }),
            varied: json!({
                "publicEndpoint": "https://other-bidder.example.com/rtb",
                "logSettings": log_settings(100.0),
            }),
        },
        Row {
            case: "an inbound external link create, varying the log sampling",
            operation: "CreateInboundExternalLink",
            method: "POST",
            path: format!("/responder-gateway/{external_responder_id}/inbound-external-link"),
            first: json!({ "logSettings": log_settings(100.0) }),
            varied: json!({ "logSettings": log_settings(25.0) }),
        },
        Row {
            case: "a routing rule create, varying the priority",
            operation: "CreateLinkRoutingRule",
            method: "POST",
            path: format!("/responder-gateway/{responder_id}/link/{link_id}/routing-rule"),
            first: json!({ "priority": 21, "conditions": { "pathPrefix": "/bid" } }),
            varied: json!({ "priority": 22, "conditions": { "pathPrefix": "/bid" } }),
        },
        // Calls that mint no id: the record of the first call lives on the resource
        // that took the change.
        Row {
            case: "a requester gateway update, varying the description",
            operation: "UpdateRequesterGateway",
            method: "POST",
            path: format!("/requester-gateway/{requester_id}/update"),
            first: json!({ "description": "First description" }),
            varied: json!({ "description": "Second description" }),
        },
        Row {
            case: "a responder gateway update, varying the protocol",
            operation: "UpdateResponderGateway",
            method: "POST",
            path: format!("/responder-gateway/{responder_id}/update"),
            first: json!({ "port": 443, "protocol": "HTTPS" }),
            varied: json!({ "port": 443, "protocol": "HTTP" }),
        },
        Row {
            case: "a certificate association, varying the certificate",
            operation: "AssociateCertificate",
            method: "POST",
            path: format!("/responder-gateway/{external_responder_id}/certificate"),
            first: json!({ "acmCertificateArn": CERTIFICATE_ARN }),
            varied: json!({ "acmCertificateArn": OTHER_CERTIFICATE_ARN }),
        },
        // The surfaces whose `clientToken` the model makes OPTIONAL, and the ones
        // bound to a method other than POST: the rule is the same either way.
        Row {
            case: "a routing rule update, varying the condition",
            operation: "UpdateLinkRoutingRule",
            method: "PUT",
            path: format!(
                "/responder-gateway/{responder_id}/link/{link_id}/routing-rule/{rule_id}"
            ),
            first: json!({
                "priority": FIXTURE_RULE_PRIORITY,
                "conditions": { "pathPrefix": "/bid" },
            }),
            varied: json!({
                "priority": FIXTURE_RULE_PRIORITY,
                "conditions": { "pathPrefix": "/other" },
            }),
        },
        Row {
            case: "a link update, varying the timeout",
            operation: "UpdateLink",
            method: "PATCH",
            path: format!("/gateway/{requester_id}/link/{link_id}"),
            // Both inside the modelled `range 100..5000`.
            first: json!({ "timeoutInMillis": 500 }),
            varied: json!({ "timeoutInMillis": 1500 }),
        },
        Row {
            case: "a link module flow, varying the modules",
            operation: "UpdateLinkModuleFlow",
            method: "POST",
            path: format!("/gateway/{requester_id}/link/{link_id}/module-flow"),
            first: json!({ "modules": [{ "name": "Ingest" }] }),
            varied: json!({
                "modules": [{ "name": "Ingest" }, { "name": "Filter", "dependsOn": ["Ingest"] }],
            }),
        },
    ]
}

/// Every `@idempotencyToken` surface refuses a token reused with other parameters
/// with the code that member's documentation names, at HTTP 400, on the header and in
/// the body alike.
#[tokio::test]
async fn a_reused_client_token_carrying_other_parameters_is_refused_with_the_documented_code() {
    let fabric = Fabric::new();
    let fixtures = fixtures(&fabric).await;

    for row in rows(&fixtures) {
        let case = row.case;
        // A token of this row's own, so what the refusal reports is read from the
        // call that was refused rather than from a token another row spent.
        let token = format!("a-token-presented-to-{}", row.operation);

        fabric
            .served(case, row.method, &row.path, Row::body(&row.first, &token))
            .await;

        let refused = fabric
            .send(row.method, &row.path, Some(Row::body(&row.varied, &token)))
            .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected the reused token to be refused with 400, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.code, MISMATCH_CODE,
            "case {case:?}: expected x-amzn-errortype {MISMATCH_CODE:?}, got {:?}",
            refused.code
        );
        assert_eq!(
            text(&refused.body, "__type"),
            MISMATCH_CODE,
            "case {case:?}: expected the body to carry __type {MISMATCH_CODE:?}, got {:?}",
            refused.body
        );
        let expected = format!(
            "clientToken {token} was already used for a {} request with different parameters",
            row.operation
        );
        assert_eq!(
            text(&refused.body, "message"),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            refused.body["message"]
        );
    }
}

/// The one surface of this service whose own `clientToken` documentation names a
/// DIFFERENT error for that retry answers the error IT names: `PutLinkFlows`'s
/// member says the call fails with `ValidationException`
/// (`smithy_query(query="doc", shape="PutLinkFlowsRequest", member="clientToken")`),
/// so the refusal there is the modelled one and carries no unmodelled code — only
/// the wording is shared with its siblings.
#[tokio::test]
async fn the_surface_documenting_another_error_answers_the_error_it_names() {
    let case = "a link flow configuration, varying the flow";
    let token = "a-token-presented-to-PutLinkFlows";
    let fabric = Fabric::new();

    // `PutLinkFlows` presents the concurrency precondition a link read hands out,
    // so the link is brought up and the token read off it first.
    let requester = fabric
        .served(
            case,
            "POST",
            "/requester-gateway",
            Row::body(&requester_gateway_body(), "flows-requester"),
        )
        .await;
    let responder = fabric
        .served(
            case,
            "POST",
            "/responder-gateway",
            Row::body(&responder_gateway_body(Some("INTERNAL")), "flows-responder"),
        )
        .await;
    let requester_id = text(&requester.body, "gatewayId");
    let responder_id = text(&responder.body, "gatewayId");
    let link = fabric
        .served(
            case,
            "POST",
            &format!("/gateway/{requester_id}/create-link"),
            json!({ "peerGatewayId": responder_id, "logSettings": log_settings(100.0) }),
        )
        .await;
    let link_id = text(&link.body, "linkId");
    fabric
        .served(
            case,
            "POST",
            &format!("/gateway/{responder_id}/link/{link_id}/accept"),
            json!({ "logSettings": log_settings(100.0) }),
        )
        .await;
    let link_path = format!("/gateway/{requester_id}/link/{link_id}");
    fabric.settled(case, &link_path, LINK_STATUS_ACTIVE).await;
    let lock_token = text(
        &fabric.served(case, "GET", &link_path, Value::Null).await.body,
        "lockToken",
    );

    let flows_path = format!("/gateway/{requester_id}/link/{link_id}/flows");
    fabric
        .served(
            case,
            "PUT",
            &flows_path,
            json!({
                "clientToken": token,
                "lockToken": lock_token,
                "flows": [one_flow("First")],
            }),
        )
        .await;

    // The same token stating another flow. The precondition this call presents is
    // the one the first call made stale, which is immaterial here: the token is
    // read before it, exactly as the member's documentation states.
    let refused = fabric
        .send(
            "PUT",
            &flows_path,
            Some(json!({
                "clientToken": token,
                "lockToken": lock_token,
                "flows": [one_flow("Second")],
            })),
        )
        .await;
    assert_eq!(
        refused.status, 400,
        "case {case:?}: expected the reused token to be refused with 400, got {} {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.code, VALIDATION_CODE,
        "case {case:?}: expected the error this member's own documentation names, {VALIDATION_CODE:?}, got {:?}",
        refused.code
    );
    assert_ne!(
        refused.code, MISMATCH_CODE,
        "case {case:?}: expected the documented exception to keep a code other than {MISMATCH_CODE:?}, got {:?}",
        refused.code
    );
    let expected = format!(
        "clientToken {token} was already used for a PutLinkFlows request with different parameters"
    );
    assert_eq!(
        text(&refused.body, "message"),
        expected,
        "case {case:?}: expected {expected:?}, got {:?}",
        refused.body["message"]
    );
}

/// The same operations still answer a request value outside a modelled constraint
/// with their modelled `ValidationException`, so the two failure modes a caller has
/// to tell apart do not share a code.
#[tokio::test]
async fn an_input_constraint_refusal_keeps_the_modelled_validation_code() {
    let fabric = Fabric::new();
    let fixtures = fixtures(&fabric).await;
    let Fixtures {
        requester_id,
        responder_id,
        external_responder_id,
        link_id,
        rule_id,
    } = &fixtures;

    // Each row breaks ONE constraint the model states, under a token no call has
    // presented: what is wrong is the value, not the retry.
    let rows = [
        (
            "a vpcId outside the modelled pattern",
            "POST",
            "/requester-gateway".to_string(),
            json!({
                "clientToken": "a-token-no-call-has-presented",
                "vpcId": "vpc-not-hexadecimal",
                "subnetIds": ["subnet-0123456789abcdef0"],
                "securityGroupIds": ["sg-0123456789abcdef0"],
            }),
        ),
        (
            "a rule priority past the modelled range of 1..1000",
            "POST",
            format!("/responder-gateway/{responder_id}/link/{link_id}/routing-rule"),
            json!({
                "clientToken": "a-token-no-call-has-presented",
                "priority": 1001,
                "conditions": { "pathPrefix": "/bid" },
            }),
        ),
        (
            "a description outside the modelled pattern",
            "POST",
            format!("/requester-gateway/{requester_id}/update"),
            json!({
                "clientToken": "a-token-no-call-has-presented",
                "description": "not-allowed!",
            }),
        ),
        (
            "a rule condition stating nothing at all",
            "PUT",
            format!("/responder-gateway/{responder_id}/link/{link_id}/routing-rule/{rule_id}"),
            json!({
                "clientToken": "a-token-no-call-has-presented",
                "priority": FIXTURE_RULE_PRIORITY,
                "conditions": {},
            }),
        ),
        (
            "a certificate ARN outside the modelled pattern",
            "POST",
            format!("/responder-gateway/{external_responder_id}/certificate"),
            json!({
                "clientToken": "a-token-no-call-has-presented",
                "acmCertificateArn": "arn:aws:acm:us-west-2:123456789012:certificate/not-a-uuid",
            }),
        ),
    ];

    for (case, method, path, body) in rows {
        let refused = fabric.send(method, &path, Some(body)).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected a modelled-constraint refusal with 400, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.code, VALIDATION_CODE,
            "case {case:?}: expected the modelled {VALIDATION_CODE:?}, got {:?}",
            refused.code
        );
        assert_ne!(
            refused.code, MISMATCH_CODE,
            "case {case:?}: expected an input refusal to carry a code other than {MISMATCH_CODE:?}, got {:?}",
            refused.code
        );
    }
}
