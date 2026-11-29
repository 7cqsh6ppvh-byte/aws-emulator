// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of WHICH half of a `@pattern` constraint clause states the
//! rejected value when ONE expression is carried by members this service words differently.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `iot` signing name — so what is asserted is what an AWS SDK client
//! would see rather than an internal function's return value.
//!
//! The rule under test: whether a constraint clause quotes the value that broke the
//! requirement is reference data about the MEMBER as well as about its expression — the id a
//! plane of this service addresses one RUN by (a mitigation-action task's `taskId`, an audit
//! task's `taskId`, a command execution's `executionId`) is stated WITH the id that missed
//! the expression, while the members that name the DEFINITION a run is made from (a
//! `commandId`, a `scheduledAuditName`) are stated with the expression alone — and
//! `com.amazonaws.iot#MitigationActionsTaskId`, `com.amazonaws.iot#CommandExecutionId`,
//! `com.amazonaws.iot#CommandId` and `com.amazonaws.iot#ScheduledAuditName` all declare the
//! SAME expression (`smithy_query(query="shape",shape="MitigationActionsTaskId,CommandExecutionId,CommandId,ScheduledAuditName")`),
//! so the expression alone cannot decide it.
//!
//! The rows differ along what the rule generalises over: which member carries the value,
//! which operation carries that member and on which plane (so which error shape the refusal
//! names — the classic surface's legacy `InvalidRequestException` and the commands plane's
//! `ValidationException`), where in the request the value travelled (a URI label and a query
//! parameter), which expression the member's own type declares (the shared one and
//! `AuditTaskId`'s), and the FORM the rejected value takes (a dot, a space, a colon, a plus,
//! an exclamation mark and an underscore). The last test is the other side of the same
//! decision: an id each expression ADMITS draws no constraint clause at all, so every clause
//! above is about the value the request sent and not about the operation.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::describe_endpoint::percent_encode;

/// The region every request in this suite is signed for. No refusal here is regional, so no
/// assertion depends on it.
const REGION: &str = "us-east-2";

/// The account id every emulated ARN carries (`emulator_server::EMULATOR_ACCOUNT_ID`): a
/// `targetArn` of THIS account names a device, which is what lets the commands plane's own
/// members be reached at all.
const ACCOUNT_ID: &str = "000000000000";

/// `InvalidRequestException` as AWS IoT names it in `x-amzn-errortype` on the classic
/// surface: the shape name, a `:`, and the service's API doc namespace.
const QUALIFIED_INVALID_REQUEST: &str =
    "InvalidRequestException:http://iot.amazonaws.com/doc/2015-10-02/";

/// `ValidationException` as the commands plane names it: declared in this service's own
/// namespace, so it travels bare.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The expression `MitigationActionsTaskId`, `CommandExecutionId`, `CommandId` and
/// `ScheduledAuditName` all declare, as this service publishes it: the model's
/// `^[a-zA-Z0-9_-]+$` without the whole-value anchors wrapped around it.
const SHARED_ID_EXPRESSION: &str = "[a-zA-Z0-9_-]+";

/// The expression `com.amazonaws.iot#AuditTaskId` declares, as this service publishes it: the
/// model's `^[a-zA-Z0-9\-]+$` (`smithy_query(query="shape",shape="AuditTaskId")`) without
/// those anchors — a SECOND expression on the same member name, which is why a row here is
/// about the member and not about one expression.
const AUDIT_TASK_ID_EXPRESSION: &str = r"[a-zA-Z0-9\-]+";

/// A SigV4 `Authorization` header whose credential scope names the `iot` signing name: the
/// scope is how the router picks the claiming service. The signature itself is never checked
/// here — the harness turns request authentication off, exactly as an unauthenticated
/// emulator runs.
fn signed_for_iot() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// The device every row of the commands plane addresses, held by the registry of the
/// emulator each of those rows runs against.
const PROBE_DEVICE: &str = "laser-probe";

/// The ARN of a device of this account, as a `targetArn` names one.
fn target_arn(thing_name: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:thing/{thing_name}")
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    /// The `x-amzn-errortype` header, verbatim — including any namespace the shape name is
    /// qualified with.
    error_type: Option<String>,
    body: Value,
}

impl Reply {
    /// The `message` the body carries, or `""` when it carries none.
    fn message(&self) -> String {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it, reached the
/// way the production router reaches it.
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

    /// An emulator whose registry holds [`PROBE_DEVICE`]. The commands plane decides whether
    /// a `targetArn` names a device of this account BEFORE it reads the request's own
    /// members, so a row about `executionId` has to name a device the account holds to reach
    /// that member at all; the rows of the other planes are unaffected by it.
    async fn with_the_probe_device() -> Self {
        let emulator = Self::new();
        let created = emulator
            .call_with(
                "POST",
                &format!("/things/{PROBE_DEVICE}"),
                Some(&json!({})),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "setup: expected CreateThing to answer 200, got {} {:?}",
            created.status, created.body
        );
        emulator
    }

    async fn call(&self, method: &str, path: &str) -> Reply {
        self.call_with(method, path, None).await
    }

    async fn call_with(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let host = format!("iot.{REGION}.amazonaws.com");
        let payload = body.map_or_else(bytes::Bytes::new, |value| {
            bytes::Bytes::from(serde_json::to_vec(value).expect("a request body serializes"))
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host)
            .header("authorization", signed_for_iot())
            .header("content-type", "application/json")
            .body(payload)
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_type,
            body,
        }
    }
}

/// How one operation of this service is addressed for a given id, and what its refusal of an
/// id outside the member's expression must say.
struct Carrier {
    operation: &'static str,
    method: &'static str,
    /// The request line for `id`, with the id encoded as any client sends it.
    request_line: fn(&str) -> String,
    /// The input member the id sat at, as the wire spells it.
    member: &'static str,
    /// The expression the member's own type declares, as this service publishes it.
    expression: &'static str,
    /// The error shape the operation's plane models for an invalid request, as
    /// `x-amzn-errortype` names it.
    error_type: &'static str,
    /// Whether the clause quotes the id that missed the expression.
    quotes_the_value: bool,
}

/// The operations whose member carries the id of a RUN: the mitigation-action plane's task id
/// in a URI label and in a query parameter, the Device Defender audit plane's task id under
/// its own expression, and the commands plane's execution id through both readers of one.
fn run_id_carriers() -> Vec<Carrier> {
    vec![
        Carrier {
            operation: "CancelAuditMitigationActionsTask",
            method: "PUT",
            request_line: |id| {
                format!(
                    "/audit/mitigationactions/tasks/{}/cancel",
                    percent_encode(id)
                )
            },
            member: "taskId",
            expression: SHARED_ID_EXPRESSION,
            error_type: QUALIFIED_INVALID_REQUEST,
            quotes_the_value: true,
        },
        Carrier {
            operation: "DescribeAuditMitigationActionsTask",
            method: "GET",
            request_line: |id| format!("/audit/mitigationactions/tasks/{}", percent_encode(id)),
            member: "taskId",
            expression: SHARED_ID_EXPRESSION,
            error_type: QUALIFIED_INVALID_REQUEST,
            quotes_the_value: true,
        },
        Carrier {
            // The same member in the QUERY STRING rather than in a label. `findingId` is
            // required too and is well formed here, so the only clause is about the task id.
            operation: "ListAuditMitigationActionsExecutions",
            method: "GET",
            request_line: |id| {
                format!(
                    "/audit/mitigationactions/executions?taskId={}&findingId=finding-1",
                    percent_encode(id)
                )
            },
            member: "taskId",
            expression: SHARED_ID_EXPRESSION,
            error_type: QUALIFIED_INVALID_REQUEST,
            quotes_the_value: true,
        },
        Carrier {
            // The same member name against ANOTHER expression: `AuditTaskId` admits no
            // underscore, so the clause quotes its own type's expression.
            operation: "DescribeAuditTask",
            method: "GET",
            request_line: |id| format!("/audit/tasks/{}", percent_encode(id)),
            member: "taskId",
            expression: AUDIT_TASK_ID_EXPRESSION,
            error_type: QUALIFIED_INVALID_REQUEST,
            quotes_the_value: true,
        },
        Carrier {
            operation: "GetCommandExecution",
            method: "GET",
            request_line: |id| {
                format!(
                    "/command-executions/{}?targetArn={}",
                    percent_encode(id),
                    percent_encode(&target_arn(PROBE_DEVICE))
                )
            },
            member: "executionId",
            expression: SHARED_ID_EXPRESSION,
            error_type: VALIDATION_EXCEPTION,
            quotes_the_value: true,
        },
        Carrier {
            operation: "DeleteCommandExecution",
            method: "DELETE",
            request_line: |id| {
                format!(
                    "/command-executions/{}?targetArn={}",
                    percent_encode(id),
                    percent_encode(&target_arn(PROBE_DEVICE))
                )
            },
            member: "executionId",
            expression: SHARED_ID_EXPRESSION,
            error_type: VALIDATION_EXCEPTION,
            quotes_the_value: true,
        },
    ]
}

/// The operations whose member names the DEFINITION a run is made from, each carrying the
/// very expression the run ids above carry: the commands plane's command id and the audit
/// plane's schedule name.
fn definition_name_carriers() -> Vec<Carrier> {
    vec![
        Carrier {
            operation: "GetCommand",
            method: "GET",
            request_line: |id| format!("/commands/{}", percent_encode(id)),
            member: "commandId",
            expression: SHARED_ID_EXPRESSION,
            error_type: VALIDATION_EXCEPTION,
            quotes_the_value: false,
        },
        Carrier {
            operation: "DescribeScheduledAudit",
            method: "GET",
            request_line: |id| format!("/audit/scheduledaudits/{}", percent_encode(id)),
            member: "scheduledAuditName",
            expression: SHARED_ID_EXPRESSION,
            error_type: QUALIFIED_INVALID_REQUEST,
            quotes_the_value: false,
        },
    ]
}

/// The forms an id outside the shared expression takes. Each is short enough to satisfy every
/// `@length` bound the types above declare (the tightest is 1..40), so the only constraint a
/// row breaks is the expression.
const REJECTED_BY_THE_SHARED_EXPRESSION: [&str; 5] = [
    "probe-run.v2",
    "probe run",
    "probe:run",
    "probe+run",
    "probe!run",
];

/// The forms an id outside `AuditTaskId`'s expression takes: the five above plus the
/// underscore that expression alone refuses.
fn rejected_by_the_audit_expression() -> Vec<&'static str> {
    let mut rows = REJECTED_BY_THE_SHARED_EXPRESSION.to_vec();
    rows.push("probe_run");
    rows
}

/// The ids the rows of `carrier` are built from.
fn rejected_ids_for(carrier: &Carrier) -> Vec<&'static str> {
    if carrier.expression == AUDIT_TASK_ID_EXPRESSION {
        rejected_by_the_audit_expression()
    } else {
        REJECTED_BY_THE_SHARED_EXPRESSION.to_vec()
    }
}

/// The whole message a refusal of `carrier` for `rejected` must carry: AWS's counted envelope
/// over the one clause the request earned.
fn expected_message(carrier: &Carrier, rejected: &str) -> String {
    let requirement = format!(
        "failed to satisfy constraint: Member must satisfy regular expression pattern: {}",
        carrier.expression
    );
    if carrier.quotes_the_value {
        format!(
            "1 validation error detected: Value '{rejected}' at '{}' {requirement}",
            carrier.member
        )
    } else {
        format!(
            "1 validation error detected: Value at '{}' {requirement}",
            carrier.member
        )
    }
}

/// Drive every row of `carriers` and assert the clause each refusal states.
async fn assert_pattern_clauses(carriers: Vec<Carrier>) {
    for carrier in carriers {
        for rejected in rejected_ids_for(&carrier) {
            let case = format!("{} on the id {rejected:?}", carrier.operation);
            // A fresh emulator per row: a constraint refusal is decided by the REQUEST, so
            // it must not depend on what another row left behind.
            let emulator = Emulator::with_the_probe_device().await;
            let reply = emulator
                .call(carrier.method, &(carrier.request_line)(rejected))
                .await;
            assert_eq!(
                reply.status, 400,
                "case {case:?}: expected status 400, got {} {:?}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.error_type.as_deref(),
                Some(carrier.error_type),
                "case {case:?}: expected x-amzn-errortype {:?}, got {:?}",
                carrier.error_type,
                reply.error_type
            );
            let expected = expected_message(&carrier, rejected);
            assert_eq!(
                reply.message(),
                expected,
                "case {case:?}: expected message {expected:?}, got {:?}",
                reply.message()
            );
            // The value half again, read as a client reads it.
            let quoted_value = format!("Value '{rejected}'");
            assert_eq!(
                reply.message().contains(&quoted_value),
                carrier.quotes_the_value,
                "case {case:?}: expected the clause to quote the rejected id: {}, got {:?}",
                carrier.quotes_the_value,
                reply.message()
            );
        }
    }
}

/// RULE: the id a plane of this service addresses one RUN by — a mitigation-action task id,
/// an audit task id, a command execution id — is refused outside its `@pattern` with the
/// rejected id quoted beside the expression its own type declares, on every operation that
/// carries such a member and in every binding.
#[tokio::test]
async fn a_run_ids_pattern_clause_quotes_the_rejected_id() {
    assert_pattern_clauses(run_id_carriers()).await;
}

/// RULE: a member that names the DEFINITION a run is made from keeps the valueless clause,
/// even though its type declares the very expression the run ids above declare — so the value
/// half is read off the member and not off the expression.
#[tokio::test]
async fn a_definition_names_pattern_clause_quotes_no_value() {
    assert_pattern_clauses(definition_name_carriers()).await;
}

/// The other side of the same decision: an id each expression ADMITS draws no constraint
/// clause at all, whatever the operation then answers about the resource it names — so every
/// clause above is about the value the request sent.
#[tokio::test]
async fn an_id_the_expression_admits_draws_no_constraint_clause() {
    let admitted = ["probe-run", "probe-RUN-2"];
    let mut carriers = run_id_carriers();
    carriers.extend(definition_name_carriers());
    for carrier in carriers {
        for id in admitted {
            let case = format!("{} on the id {id:?}", carrier.operation);
            let emulator = Emulator::with_the_probe_device().await;
            let reply = emulator
                .call(carrier.method, &(carrier.request_line)(id))
                .await;
            assert!(
                !reply.message().contains(" validation error"),
                "case {case:?}: expected no constraint clause, got {} {:?}",
                reply.status,
                reply.body
            );
        }
    }
}
