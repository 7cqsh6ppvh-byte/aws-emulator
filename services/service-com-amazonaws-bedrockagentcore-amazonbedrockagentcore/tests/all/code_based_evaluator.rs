// SPDX-License-Identifier: CC0-1.0

//! The CODE-BASED evaluator: the evaluator the AgentCore CONTROL plane holds, the function
//! AWS Lambda runs for it, and what this plane's `Evaluate` makes of the two.
//!
//! THE RULE: an `evaluatorId` of the customer-evaluator family names the evaluator the
//! control plane holds under that id, so `Evaluate` with it evaluates with that evaluator's
//! own configuration — a code-based one by INVOKING its function, once per unit of the level
//! the evaluator is registered at, with the versioned evaluation payload — and only an id no
//! evaluator of the account holds is reported missing. The verdict the function returns
//! (`label`, `value`, `explanation`) IS the unit's result; an error it reports for the unit is
//! carried as the function stated it; and an answer that is neither is reported as the invalid
//! response it is, never as a rating nothing produced.
//!
//! The control plane and Lambda are mounted beside this one here, because neither half can be
//! seen without them: the evaluator exists only in the control plane, and the verdict exists
//! only if the function really runs.
//!
//! The rows span what the rule generalises over: the three `EvaluatorLevel` values (and so
//! the three unit granularities and the three payload targets), the number of traces among
//! the submitted spans, which ground truth reaches the function at each level, and the three
//! kinds of answer a function can give.

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// A role ARN inside `RoleArn`'s pattern, for every service here.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/service-role/evaluator-exec";

/// How long the setup waits for a created function to reach the state an invocation needs,
/// and how long it waits between two looks. Generous: it waits for the CONDITION, so it
/// finishes as soon as the transition the clock owes is due.
const ACTIVE_DEADLINE: Duration = Duration::from_secs(60);
/// See [`ACTIVE_DEADLINE`].
const ACTIVE_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The session the submitted spans belong to.
const SESSION: &str = "session-code-based-evaluator";

/// The two traces the submitted spans belong to, and the spans of each: `TraceId` is 32
/// hexadecimal characters and `SpanId` 16.
const TRACE_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa01";
/// See [`TRACE_A`].
const TRACE_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbb02";
/// See [`TRACE_A`].
const SPAN_A_TOOL: &str = "aaaaaaaaaaaa0001";
/// See [`TRACE_A`].
const SPAN_A_ANSWER: &str = "aaaaaaaaaaaa0002";
/// See [`TRACE_A`].
const SPAN_B_TOOL: &str = "bbbbbbbbbbbb0001";

/// The ground truth every request below supplies: one entry for the whole conversation and
/// one for trace A alone, each marked so the function can report which ones reached it.
const SESSION_MARK: &str = "truth-session";
/// See [`SESSION_MARK`].
const TRACE_A_MARK: &str = "truth-trace-a";

/// The handler every evaluator of this suite runs. It reads the payload it was handed —
/// raising if the payload declares no `schemaVersion`, which is what makes an unversioned
/// payload a visible failure rather than a silently scored one — and answers the verdict,
/// the error or the unusable answer its own `ANSWER` names.
///
/// The verdict's `explanation` is the payload's own contract fields joined, so a result
/// carrying it could not have been produced by anything that did not receive them.
const EVALUATOR_HANDLER: &str = r#"
import json
import os


def _marks(event):
    marks = []
    for entry in event.get("evaluationReferenceInputs") or []:
        for assertion in entry.get("assertions") or []:
            marks.append(assertion.get("text"))
    return sorted(m for m in marks if m)


def handler(event, context):
    answer = os.environ.get("ANSWER", "verdict")
    if answer == "reported-error":
        return {"errorCode": "NO_COMPLETION", "errorMessage": "nothing to score"}
    if answer == "unusable":
        return {"score": 1}
    version = event["schemaVersion"]
    level = event.get("evaluationLevel")
    target = event.get("evaluationTarget")
    spans = (event.get("evaluationInput") or {}).get("sessionSpans") or []
    return {
        "label": str(level),
        "value": float(len(spans)),
        "explanation": "|".join([
            version,
            str(level),
            json.dumps(target, sort_keys=True),
            ",".join(_marks(event)),
        ]),
    }
"#;

type Control =
    service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService<
        engine::InMemoryEngine,
    >;
type Data = service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore::EmulatedService<
    engine::InMemoryEngine,
>;
type Lambda =
    service_com_amazonaws_lambda_awsgirapiservice::EmulatedService<engine::InMemoryEngine>;

/// The three services over ONE shared engine, as the router mounts them, so this plane's
/// in-process callback reaches this very Lambda and this very control plane.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: each call carries a credential scope so
    // the router can name the service, without a computed signature.
    router.set_request_authentication(false);
    router.register_service(Control::new(Arc::clone(&engine)));
    router.register_service(Data::new(Arc::clone(&engine)));
    router.register_service(Lambda::new(engine));
    router
}

/// One call to the service whose signing name is `signing_name`. The two AgentCore planes
/// share a signing name and are told apart by the route each model binds.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=abc"
            ),
        )
        .body(payload)
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The `restJson1` error code (`__type`) of an answer, or the empty string.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `message` of an answer, or the empty string.
fn message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A .zip deployment package holding `source` as the handler module, written in memory the
/// way a caller uploads one and base64-encoded as `FunctionCode$ZipFile` carries it.
fn package(source: &str) -> String {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("index.py", options)
            .expect("the entry starts");
        writer
            .write_all(source.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    ::aws_smithy_types::base64::encode(buffer.into_inner())
}

/// Create a function running [`EVALUATOR_HANDLER`] with `answer` in its environment, and
/// answer the ARN Lambda minted once it reports the function invocable.
async fn create_function(router: &MultiServiceRouter, name: &str, answer: &str) -> String {
    let (status, created) = call(
        router,
        "lambda",
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": name,
            "Role": ROLE_ARN,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Environment": {"Variables": {"ANSWER": answer}},
            "Code": {"ZipFile": package(EVALUATOR_HANDLER)},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {name:?}: expected HTTP 201 from Lambda CreateFunction, got {status} ({created})"
    );
    let arn = created["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup {name:?}: the create reports a FunctionArn: {created}"))
        .to_string();
    // A created function is `Pending` until the transition the clock owes it comes due, so
    // an evaluation before then would reach nothing. This waits for the CONDITION.
    let deadline = Instant::now() + ACTIVE_DEADLINE;
    loop {
        let (_, read) = call(
            router,
            "lambda",
            "GET",
            &format!("/2015-03-31/functions/{name}/configuration"),
            None,
        )
        .await;
        if read["State"].as_str() == Some("Active") {
            return arn;
        }
        assert!(
            Instant::now() < deadline,
            "setup {name:?}: Lambda must report the function Active, last read {read}"
        );
        tokio::time::sleep(ACTIVE_POLL_INTERVAL).await;
    }
}

/// Create a code-based evaluator at `level` naming `lambda_arn`, and answer its
/// `evaluatorId`.
async fn create_evaluator(
    router: &MultiServiceRouter,
    name: &str,
    level: &str,
    lambda_arn: &str,
) -> String {
    let (status, created) = call(
        router,
        "bedrock-agentcore",
        "POST",
        "/evaluators/create",
        Some(json!({
            "evaluatorName": name,
            "level": level,
            "evaluatorConfig": {"codeBased": {"lambdaConfig": {
                "lambdaArn": lambda_arn,
                "lambdaTimeoutInSeconds": 30,
            }}},
        })),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "setup: CreateEvaluator({name:?}) must be accepted, got {status} with {created}"
    );
    created["evaluatorId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: the create must mint an evaluatorId: {created}"))
        .to_string()
}

/// One submitted span in the OTLP/JSON encoding `evaluationInput.sessionSpans` carries.
fn span(span_id: &str, trace_id: &str, start: u64, attributes: &[(&str, &str)]) -> Value {
    json!({
        "spanId": span_id,
        "traceId": trace_id,
        "name": format!("span-{span_id}"),
        "startTimeUnixNano": start.to_string(),
        "attributes": attributes
            .iter()
            .map(|(key, value)| json!({"key": key, "value": {"stringValue": value}}))
            .collect::<Vec<Value>>(),
    })
}

/// The spans every request below submits: two traces of one session, each with a tool call,
/// and an answer in trace A.
fn session_spans() -> Vec<Value> {
    vec![
        span(
            SPAN_A_TOOL,
            TRACE_A,
            1,
            &[("session.id", SESSION), ("gen_ai.tool.name", "search")],
        ),
        span(
            SPAN_A_ANSWER,
            TRACE_A,
            2,
            &[("session.id", SESSION), ("gen_ai.completion", "the answer")],
        ),
        span(
            SPAN_B_TOOL,
            TRACE_B,
            3,
            &[("session.id", SESSION), ("gen_ai.tool.name", "lookup")],
        ),
    ]
}

/// The ground truth every request below supplies: a session-level entry and a trace-level
/// one, each marked.
fn reference_inputs() -> Vec<Value> {
    vec![
        json!({
            "context": {"spanContext": {"sessionId": SESSION}},
            "assertions": [{"text": SESSION_MARK}],
        }),
        json!({
            "context": {"spanContext": {"sessionId": SESSION, "traceId": TRACE_A}},
            "assertions": [{"text": TRACE_A_MARK}],
        }),
    ]
}

/// One `Evaluate` call on `evaluator_id`.
async fn evaluate(
    router: &MultiServiceRouter,
    evaluator_id: &str,
    target: Option<Value>,
    references: Vec<Value>,
) -> (u16, Value) {
    let mut body = json!({"evaluationInput": {"sessionSpans": session_spans()}});
    if let Some(target) = target {
        body["evaluationTarget"] = target;
    }
    if !references.is_empty() {
        body["evaluationReferenceInputs"] = json!(references);
    }
    call(
        router,
        "bedrock-agentcore",
        "POST",
        &format!("/evaluations/evaluate/{evaluator_id}"),
        Some(body),
    )
    .await
}

/// The rating, the reason and the context of one result, as a row asserts them.
fn reported(result: &Value) -> Value {
    json!({
        "label": result.get("label").cloned().unwrap_or(Value::Null),
        "value": result.get("value").cloned().unwrap_or(Value::Null),
        "explanation": result.get("explanation").cloned().unwrap_or(Value::Null),
        "errorCode": result.get("errorCode").cloned().unwrap_or(Value::Null),
        "traceId": result
            .pointer("/context/spanContext/traceId")
            .cloned()
            .unwrap_or(Value::Null),
        "spanId": result
            .pointer("/context/spanContext/spanId")
            .cloned()
            .unwrap_or(Value::Null),
    })
}

/// RULE: a code-based evaluator's function is invoked once per unit of the level the
/// evaluator is REGISTERED at, with the versioned payload carrying that unit's target and
/// the ground truth that applies to it, and the verdict it answers is the unit's result.
#[tokio::test]
async fn the_registered_level_decides_the_units_the_function_scores_and_what_it_is_handed() {
    let router = router();
    let function = create_function(&router, "evaluator-verdict", "verdict").await;

    // (case, level, target sent, the rating, reason and context of each result, in order)
    let rows: Vec<(&str, &str, Option<Value>, Vec<Value>)> = vec![
        (
            // The whole conversation is one unit, so the payload names no target and every
            // piece of ground truth supplied for the conversation reaches the function.
            "a session-level evaluator with nothing targeted",
            "SESSION",
            None,
            vec![json!({
                "label": "SESSION",
                "value": 3.0,
                "explanation": format!("1.0|SESSION|null|{SESSION_MARK},{TRACE_A_MARK}"),
                "errorCode": Value::Null,
                "traceId": Value::Null,
                "spanId": Value::Null,
            })],
        ),
        (
            // Each request-response interaction is a unit: one result per trace among the
            // submitted spans, each payload naming its own trace, and the trace-level
            // ground truth reaching only its own trace.
            "a trace-level evaluator with nothing targeted",
            "TRACE",
            None,
            vec![
                json!({
                    "label": "TRACE",
                    "value": 3.0,
                    "explanation": format!(
                        "1.0|TRACE|{{\"traceIds\": [\"{TRACE_A}\"]}}|{SESSION_MARK},{TRACE_A_MARK}"
                    ),
                    "errorCode": Value::Null,
                    "traceId": TRACE_A,
                    "spanId": Value::Null,
                }),
                json!({
                    "label": "TRACE",
                    "value": 3.0,
                    "explanation": format!(
                        "1.0|TRACE|{{\"traceIds\": [\"{TRACE_B}\"]}}|{SESSION_MARK}"
                    ),
                    "errorCode": Value::Null,
                    "traceId": TRACE_B,
                    "spanId": Value::Null,
                }),
            ],
        ),
        (
            // One tool call is a unit: the payload names the span, and only the ground
            // truth supplied for the whole conversation applies to it.
            "a tool-call-level evaluator targeting one span",
            "TOOL_CALL",
            Some(json!({"spanIds": [SPAN_A_TOOL]})),
            vec![json!({
                "label": "TOOL_CALL",
                "value": 3.0,
                "explanation": format!(
                    "1.0|TOOL_CALL|{{\"spanIds\": [\"{SPAN_A_TOOL}\"]}}|{SESSION_MARK}"
                ),
                "errorCode": Value::Null,
                "traceId": TRACE_A,
                "spanId": SPAN_A_TOOL,
            })],
        ),
        (
            // Nothing targeted at the tool-call level: every tool call among the submitted
            // spans is a unit.
            "a tool-call-level evaluator with nothing targeted",
            "TOOL_CALL",
            None,
            vec![
                json!({
                    "label": "TOOL_CALL",
                    "value": 3.0,
                    "explanation": format!(
                        "1.0|TOOL_CALL|{{\"spanIds\": [\"{SPAN_A_TOOL}\"]}}|{SESSION_MARK}"
                    ),
                    "errorCode": Value::Null,
                    "traceId": TRACE_A,
                    "spanId": SPAN_A_TOOL,
                }),
                json!({
                    "label": "TOOL_CALL",
                    "value": 3.0,
                    "explanation": format!(
                        "1.0|TOOL_CALL|{{\"spanIds\": [\"{SPAN_B_TOOL}\"]}}|{SESSION_MARK}"
                    ),
                    "errorCode": Value::Null,
                    "traceId": TRACE_B,
                    "spanId": SPAN_B_TOOL,
                }),
            ],
        ),
    ];

    for (index, (case, level, target, expected)) in rows.into_iter().enumerate() {
        let evaluator_id =
            create_evaluator(&router, &format!("leveleval{index}"), level, &function).await;
        let (status, answered) = evaluate(&router, &evaluator_id, target, reference_inputs()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: Evaluate must be served, got {status} with {answered}"
        );
        let results = answered["evaluationResults"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let actual: Vec<Value> = results.iter().map(reported).collect();
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
        // Every result names the evaluator that produced it, which is the one the control
        // plane holds under the id the request named.
        for result in &results {
            assert_eq!(
                result["evaluatorId"].as_str(),
                Some(evaluator_id.as_str()),
                "case {case:?}: a result must name the evaluator it was asked for, got {result}"
            );
        }
    }
}

/// RULE: the function IS the evaluator, so the error it reports for a unit is the unit's
/// reported error, and an answer that is neither a verdict nor such an error is reported as
/// the invalid response it is — never as a rating nothing produced.
#[tokio::test]
async fn an_answer_that_is_no_verdict_is_reported_as_what_it_is() {
    let router = router();

    // (case, what the function answers, the errorCode and errorMessage the result carries)
    let rows: Vec<(&str, &str, &str, String)> = vec![
        (
            "the function reports an error for the unit",
            "reported-error",
            "NO_COMPLETION",
            "nothing to score".to_string(),
        ),
        (
            "the function answers something that is no response of the contract",
            "unusable",
            "InvalidLambdaResponse",
            "Invalid Lambda response: 'LambdaEvaluationErrorResponse.errorCode': Field \
             required, 'LambdaEvaluationErrorResponse.errorMessage': Field required, \
             'LambdaEvaluationSuccessResponse.label': Field required"
                .to_string(),
        ),
    ];

    for (index, (case, answer, code, detail)) in rows.into_iter().enumerate() {
        let function = create_function(&router, &format!("answerfn{index}"), answer).await;
        let evaluator_id =
            create_evaluator(&router, &format!("answereval{index}"), "SESSION", &function).await;
        let (status, answered) = evaluate(&router, &evaluator_id, None, Vec::new()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: Evaluate must be served, got {status} with {answered}"
        );
        let result = answered["evaluationResults"][0].clone();
        assert_eq!(
            (
                result["errorCode"].as_str().unwrap_or_default(),
                result["errorMessage"].as_str().unwrap_or_default(),
            ),
            (code, detail.as_str()),
            "case {case:?}: expected the error ({code:?}, {detail:?}), got {result}"
        );
        assert!(
            result["label"].is_null() && result["value"].is_null(),
            "case {case:?}: a unit the function did not rate carries no rating, got {result}"
        );
    }
}

/// RULE: what a request asks to have evaluated has to address the level the evaluator is
/// defined at, and ground truth is supplied at the session and trace levels only; an
/// `evaluatorId` no evaluator of the account holds is the modelled 404; and a code-based
/// evaluator naming a function Lambda does not hold is refused when it is CREATED.
#[tokio::test]
async fn a_request_outside_the_evaluators_level_and_an_id_naming_no_evaluator_are_refused() {
    let router = router();
    let function = create_function(&router, "evaluator-refusals", "verdict").await;
    let session_evaluator = create_evaluator(&router, "refusesession", "SESSION", &function).await;
    let trace_evaluator = create_evaluator(&router, "refusetrace", "TRACE", &function).await;

    // One refused evaluation: what a failing assertion calls it, the evaluator called, the
    // `evaluationTarget` sent, the reference inputs sent, and the error code and the
    // message it must be refused with.
    type Refusal = (
        &'static str,
        String,
        Option<Value>,
        Vec<Value>,
        &'static str,
        String,
    );
    let rows: Vec<Refusal> = vec![
        (
            "a session-level evaluator given trace ids",
            session_evaluator.clone(),
            Some(json!({"traceIds": [TRACE_A]})),
            Vec::new(),
            "ValidationException",
            "evaluationTarget.traceIds does not name units of the SESSION level the \
             evaluator is defined at. Target the evaluation at that level and retry."
                .to_string(),
        ),
        (
            "a trace-level evaluator given span ids",
            trace_evaluator.clone(),
            Some(json!({"spanIds": [SPAN_A_TOOL]})),
            Vec::new(),
            "ValidationException",
            "evaluationTarget.spanIds does not name units of the TRACE level the evaluator \
             is defined at. Target the evaluation at that level and retry."
                .to_string(),
        ),
        (
            "a reference input addressing one span",
            trace_evaluator.clone(),
            None,
            vec![
                json!({
                    "context": {"spanContext": {"sessionId": SESSION}},
                    "assertions": [{"text": SESSION_MARK}],
                }),
                json!({
                    "context": {"spanContext": {
                        "sessionId": SESSION,
                        "traceId": TRACE_A,
                        "spanId": SPAN_A_TOOL,
                    }},
                    "assertions": [{"text": TRACE_A_MARK}],
                }),
            ],
            "ValidationException",
            "Invalid evaluation reference input at index 1. Span-level reference inputs are \
             not currently supported. Remove the spanId from the context, or use a \
             session-level or trace-level reference input."
                .to_string(),
        ),
        (
            "an id no evaluator of this account holds",
            "neverCreated-0123456789".to_string(),
            None,
            Vec::new(),
            "ResourceNotFoundException",
            "Custom evaluator not found: neverCreated-0123456789".to_string(),
        ),
    ];

    for (case, evaluator_id, target, references, code, detail) in rows {
        let (status, answered) = evaluate(&router, &evaluator_id, target, references).await;
        assert_eq!(
            (error_code(&answered), message(&answered)),
            (code.to_string(), detail.clone()),
            "case {case:?}: expected ({code:?}, {detail:?}), got {status} with {answered}"
        );
    }

    // The function a code-based evaluator names is resolved when the evaluator is written:
    // one naming a function Lambda does not hold could never evaluate anything.
    let absent = "arn:aws:lambda:us-west-2:000000000000:function:no-such-evaluator";
    let (status, refused) = call(
        &router,
        "bedrock-agentcore",
        "POST",
        "/evaluators/create",
        Some(json!({
            "evaluatorName": "absentfunction",
            "level": "SESSION",
            "evaluatorConfig": {"codeBased": {"lambdaConfig": {"lambdaArn": absent}}},
        })),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused), message(&refused)),
        (
            400,
            "ValidationException".to_string(),
            format!(
                "Lambda function not found: {absent}. Verify the function ARN is correct and \
                 retry."
            )
        ),
        "a code-based evaluator naming a function Lambda does not hold must be refused, got \
         {status} with {refused}"
    );
    // Nothing was created for it: the name it asked for is still free, which a create of
    // the same name naming a function Lambda DOES hold proves.
    let (retried, created) = call(
        &router,
        "bedrock-agentcore",
        "POST",
        "/evaluators/create",
        Some(json!({
            "evaluatorName": "absentfunction",
            "level": "SESSION",
            "evaluatorConfig": {"codeBased": {"lambdaConfig": {"lambdaArn": function}}},
        })),
    )
    .await;
    assert!(
        (200..300).contains(&retried),
        "the refused create must leave the name free, got {retried} with {created}"
    );
}
