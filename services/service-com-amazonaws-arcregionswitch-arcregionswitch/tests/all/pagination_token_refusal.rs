// SPDX-License-Identifier: CC0-1.0

//! How every paginated operation of this service refuses a `nextToken` it did not issue.
//!
//! The rule under test, asserted over a SET of refused values and over EVERY operation
//! that pages rather than one recorded call: a pagination token of this service is an
//! opaque value the service itself serialises and protects, so a `nextToken` the service
//! cannot recover a page position from — a value of another form, or a position no page
//! of this list ever handed out — is refused as a client error whose message is the fixed
//! text `Failed to decrypt or deserialize the token: ` followed by the rejected
//! `nextToken` exactly as the request carried it, while each operation keeps the error
//! shape its own model binds. A token the service DID issue is still honoured and resumes
//! the walk.
//!
//! Every case drives the emulator through the same `MultiServiceRouter::dispatch` the
//! router serves on a socket, so what these tests observe is what an SDK observes:
//! `awsJson1_0`, `POST /`, `X-Amz-Target: ArcRegionSwitch.<Operation>`.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_arcregionswitch_arcregionswitch::state;
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

/// The canonical account id every ARN a generated emulator mints carries
/// (`engine::emulator_account_id`).
const ACCOUNT: &str = "000000000000";

/// The fixed text of the refusal, written here as a literal so the test pins the wording
/// rather than reading it from the code under test.
const REFUSAL_PREFIX: &str = "Failed to decrypt or deserialize the token: ";

/// This one service on a fresh shared engine, plus the engine itself — so a case can ask
/// the store to apply what the clock will owe instead of waiting for it.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // This suite exercises operation behaviour, not request signing.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_arcregionswitch_arcregionswitch::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        Self { router, engine }
    }

    /// Call one operation, signed for a Region the fixture's plan covers, and return its
    /// HTTP status and parsed body.
    async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("ArcRegionSwitch.{operation}"))
            // The router keys on the signing name in the SigV4 credential scope.
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDTEST/20260101/us-east-1/arc-region-switch/aws4_request, \
                 SignedHeaders=host, Signature=00",
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Apply the transition the clock owes a started execution, the same `settle` every
    /// handler runs first but at an instant past the span it is owed in — so a case that
    /// needs a finished execution does not wait for the test machine.
    fn settle_past_the_clock(&self) {
        let ahead = state::EXECUTION_START_SPAN + Duration::from_secs(1);
        state::service_state(&*self.engine)
            .expect("the shared engine holds this service's store")
            .lock()
            .settle(SystemTime::now() + ahead);
    }
}

/// The wire error code of an error response: the `__type` member's shape name.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// One step carrying an ARC routing control execution block: it flips a routing control
/// in Route 53 ARC, which this emulator does not run, so the clock fails the execution
/// that reaches it — which is what frees the plan for the next execution.
fn routing_control_step(name: &str) -> Value {
    json!({
        "name": name,
        "executionBlockType": "ARCRoutingControl",
        "executionBlockConfiguration": {
            "arcRoutingControlConfig": {
                "timeoutMinutes": 60,
                "regionAndRoutingControls": {
                    "us-west-2": [{
                        "routingControlArn": format!(
                            "arn:aws:route53-recovery-control::{ACCOUNT}:controlpanel/abc/routingcontrol/def"
                        ),
                        "state": "On",
                    }],
                },
            }
        }
    })
}

/// One step carrying a `Route53HealthCheck` execution block over both of the plan's
/// Regions, so the plan reports two health checks and a one-item page of them issues a
/// token.
fn health_check_step(name: &str) -> Value {
    json!({
        "name": name,
        "executionBlockType": "Route53HealthCheck",
        "executionBlockConfiguration": {
            "route53HealthCheckConfig": {
                "timeoutMinutes": 60,
                "hostedZoneId": "Zalpha",
                "recordName": "example.com",
                "recordSets": [
                    {"recordSetIdentifier": "set-us-east-1", "region": "us-east-1"},
                    {"recordSetIdentifier": "set-us-west-2", "region": "us-west-2"},
                ],
            }
        }
    })
}

/// What every paginated read of this service needs to reach its token check: a plan whose
/// workflows configure two health checks, and two finished executions of it.
struct Fixture {
    plan_arn: String,
    execution_ids: Vec<String>,
}

/// Create the fixture plan and record two executions against it.
async fn fixture(emulator: &Emulator) -> Fixture {
    let request = json!({
        "name": "token-refusal",
        "regions": ["us-east-1", "us-west-2"],
        "recoveryApproach": "activePassive",
        "executionRole": format!("arn:aws:iam::{ACCOUNT}:role/ArcRegionSwitchRole"),
        "workflows": [
            {
                "workflowTargetAction": "activate",
                "steps": [routing_control_step("shift"), routing_control_step("confirm")],
            },
            {
                "workflowTargetAction": "deactivate",
                "steps": [health_check_step("health")],
            },
        ],
    });
    let (status, created) = emulator.call("CreatePlan", &request).await;
    assert_eq!(
        status, 200,
        "fixture: CreatePlan expected 200, got {status} with {created}"
    );
    let plan_arn = created["plan"]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let mut execution_ids = Vec::new();
    for round in ["the first execution", "the second execution"] {
        let (status, started) = emulator
            .call(
                "StartPlanExecution",
                &json!({
                    "planArn": plan_arn,
                    "targetRegion": "us-west-2",
                    "action": "activate",
                    "comment": round,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "fixture {round:?}: StartPlanExecution expected 200, got {status} with {started}"
        );
        execution_ids.push(
            started["executionId"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
        // The routing control block is not performed here, so the clock ends this
        // execution and releases the plan for the next one.
        emulator.settle_past_the_clock();
    }

    Fixture {
        plan_arn,
        execution_ids,
    }
}

/// The values a `nextToken` can take that this service could not have issued, differing
/// along the form and size of the rejected value — not a position at all (a word, a
/// base64-looking blob of another service's making, a decimal, a signed number, a padded
/// number, a long value, a non-ASCII value) and a position past the end of every list the
/// fixture holds.
fn unissued_tokens() -> Vec<(&'static str, String)> {
    vec![
        (
            "a word no page handed out",
            "forged-page-token-never-issued".to_string(),
        ),
        (
            "an opaque blob of another service's making",
            "eyJvZmZzZXQiOjF9".to_string(),
        ),
        ("a negative position", "-1".to_string()),
        ("a decimal position", "1.5".to_string()),
        ("a position padded with a space", " 1".to_string()),
        ("a hexadecimal position", "0x1".to_string()),
        ("a value that is not ASCII", "jeton-contrôlé".to_string()),
        ("a value 2048 bytes long", "z".repeat(2048)),
        (
            "a position past the end of every list the plan has",
            "99999".to_string(),
        ),
    ]
}

/// Every paginated operation of this service refuses a `nextToken` it did not issue with
/// the same message — the fixed text and the rejected value, verbatim — and with the
/// error shape its own model binds.
#[tokio::test]
async fn an_unissued_next_token_is_refused_with_the_services_token_wording() {
    let emulator = Emulator::new();
    let fixture = fixture(&emulator).await;
    let plan_arn = &fixture.plan_arn;
    let execution_id = &fixture.execution_ids[0];

    // One row per operation the model marks `@paginated` and this emulator serves, with
    // the client error its own model binds for a refused argument: the operations whose
    // model binds none answer the service-common `ValidationException`, and the Route 53
    // health check reads bind `IllegalArgumentException` (both HTTP 400).
    let operations: Vec<(&str, Value, &str)> = vec![
        (
            "ListPlanExecutions",
            json!({"planArn": plan_arn}),
            "ValidationException",
        ),
        (
            "ListPlanExecutionEvents",
            json!({"planArn": plan_arn, "executionId": execution_id}),
            "ValidationException",
        ),
        (
            "GetPlanExecution",
            json!({"planArn": plan_arn, "executionId": execution_id}),
            "ValidationException",
        ),
        (
            "GetPlanEvaluationStatus",
            json!({"planArn": plan_arn}),
            "ValidationException",
        ),
        (
            "ListRoute53HealthChecks",
            json!({"arn": plan_arn}),
            "IllegalArgumentException",
        ),
        (
            "ListRoute53HealthChecksInRegion",
            json!({"arn": plan_arn}),
            "IllegalArgumentException",
        ),
    ];

    for (operation, base, expected_code) in operations {
        for (token_case, token) in unissued_tokens() {
            let case = format!("{operation} with {token_case}");
            let mut request = base.clone();
            request["nextToken"] = json!(token);
            let (status, body) = emulator.call(operation, &request).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status} with {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, expected_code,
                "case {case:?}: expected error code {expected_code:?}, got {code:?} in {body}"
            );
            let expected_message = format!("{REFUSAL_PREFIX}{token}");
            let message = body["message"].as_str().unwrap_or_default();
            assert_eq!(
                message, expected_message,
                "case {case:?}: expected the message {expected_message:?}, got {message:?}"
            );
        }
    }
}

/// The refusal does not reach a token the service DID issue: a one-item page's `nextToken`
/// still resumes the walk, for a list of executions and for a list of health checks alike.
#[tokio::test]
async fn an_issued_next_token_still_resumes_the_walk() {
    let emulator = Emulator::new();
    let fixture = fixture(&emulator).await;
    let plan_arn = &fixture.plan_arn;

    // Each row walks one paginated list of two items a page at a time: the reported
    // member, the request the walk starts from, and the two values expected over the
    // walk, in the order the list reports them.
    let walks: Vec<(&str, &str, Value, usize)> = vec![
        (
            "ListPlanExecutions",
            "items",
            json!({"planArn": plan_arn, "maxResults": 1}),
            fixture.execution_ids.len(),
        ),
        (
            "ListRoute53HealthChecks",
            "healthChecks",
            json!({"arn": plan_arn, "maxResults": 1}),
            2,
        ),
    ];

    for (operation, member, base, expected_total) in walks {
        let mut seen: Vec<Value> = Vec::new();
        let mut token: Option<String> = None;
        // One extra round guards against a token that never clears: the walk has to end
        // on its own within one page per item.
        for round in 0..=expected_total {
            let mut request = base.clone();
            if let Some(ref token) = token {
                request["nextToken"] = json!(token);
            }
            let case = format!("{operation} page {round}");
            let (status, body) = emulator.call(operation, &request).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status} with {body}"
            );
            let page = body[member].as_array().cloned().unwrap_or_default();
            assert_eq!(
                page.len(),
                1,
                "case {case:?}: expected a one-item page, got {body}"
            );
            seen.extend(page);
            token = body["nextToken"].as_str().map(str::to_string);
            if token.is_none() {
                break;
            }
        }
        assert!(
            token.is_none(),
            "case {operation:?}: expected the walk to end, got a further token {token:?}"
        );
        assert_eq!(
            seen.len(),
            expected_total,
            "case {operation:?}: expected {expected_total} items over the walk, got {seen:?}"
        );
        let distinct: std::collections::BTreeSet<String> =
            seen.iter().map(ToString::to_string).collect();
        assert_eq!(
            distinct.len(),
            expected_total,
            "case {operation:?}: expected every page to report a different item, got {seen:?}"
        );
    }
}
