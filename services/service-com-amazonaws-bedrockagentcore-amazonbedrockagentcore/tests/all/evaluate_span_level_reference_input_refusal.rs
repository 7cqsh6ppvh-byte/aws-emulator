// SPDX-License-Identifier: CC0-1.0

//! `Evaluate` and ground truth scoped to a single SPAN.
//!
//! THE RULE: ground truth is supplied for a whole conversation or for one request-response
//! interaction — "Session-level reference inputs apply to the entire conversation, while
//! trace-level reference inputs target specific request-response interactions identified by
//! trace ID" (source: smithy_query query="doc" shape="EvaluateInput"
//! member="evaluationReferenceInputs") — so an `evaluationReferenceInputs` entry whose
//! `context.spanContext` names a `spanId` addresses no level ground truth is supplied at.
//! The whole call is refused with the modelled 400 `ValidationException` whose message names
//! the zero-based index of the FIRST such entry in the request and tells the caller to drop
//! the `spanId` from the CONTEXT that carries it, and nothing is evaluated.
//!
//! The rows span what the rule generalises over: where the offending entry sits in the list
//! (first, middle, last), how long the list is, how many entries offend, which members the
//! offending context carries beside the `spanId`, and the level the evaluator is registered
//! at — the refusal is about the reference input, so the level does not change it.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// The session the submitted spans belong to, under the `session.id` attribute the
/// OpenTelemetry semantic conventions define.
const SESSION: &str = "session-span-level-reference-input";

/// The two traces among the submitted spans, and their spans: `TraceId` is 32 hexadecimal
/// characters and `SpanId` 16.
const TRACE_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa01";
/// See [`TRACE_A`].
const TRACE_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbb02";
/// See [`TRACE_A`].
const SPAN_A_TOOL: &str = "aaaaaaaaaaaa0001";
/// See [`TRACE_A`].
const SPAN_A_ANSWER: &str = "aaaaaaaaaaaa0002";
/// See [`TRACE_A`].
const SPAN_B_TOOL: &str = "bbbbbbbbbbbb0001";

type Control =
    service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService<
        engine::InMemoryEngine,
    >;
type Data = service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore::EmulatedService<
    engine::InMemoryEngine,
>;

/// Both AgentCore planes over ONE shared engine, as the router mounts them: the evaluator
/// an evaluation names exists only in the control plane.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: each call carries a credential scope so
    // the router can name the service, without a computed signature.
    router.set_request_authentication(false);
    router.register_service(Control::new(Arc::clone(&engine)));
    router.register_service(Data::new(engine));
    router
}

/// One call to the AgentCore signing name the two planes share; the route tells them apart.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(bytes::Bytes::new, |value| {
        bytes::Bytes::from(value.to_string())
    });
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("bedrock-agentcore.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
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

/// An LLM-as-a-Judge evaluator registered at `level`, and the `evaluatorId` the control
/// plane minted for it. Its instructions reference an allowed placeholder, which is what
/// the create requires of them.
async fn create_evaluator(router: &MultiServiceRouter, name: &str, level: &str) -> String {
    let (status, created) = call(
        router,
        "POST",
        "/evaluators/create",
        Some(json!({
            "evaluatorName": name,
            "level": level,
            "evaluatorConfig": {"llmAsAJudge": {
                "instructions": "Rate the agent against the assertions.",
                "ratingScale": {"numerical": [
                    {"definition": "the agent failed", "value": 1.0, "label": "poor"},
                    {"definition": "the agent succeeded", "value": 5.0, "label": "good"},
                ]},
                "modelConfig": {"bedrockEvaluatorModelConfig": {
                    "modelId": "anthropic.claude-3-sonnet",
                }},
            }},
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

/// The spans every request here submits: two traces of one session, each with a tool call,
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

/// One `evaluationReferenceInputs` entry: the context it addresses, and one assertion so the
/// entry carries ground truth of its own.
fn reference(trace_id: Option<&str>, span_id: Option<&str>, mark: &str) -> Value {
    let mut context = json!({"sessionId": SESSION});
    if let Some(trace_id) = trace_id {
        context["traceId"] = json!(trace_id);
    }
    if let Some(span_id) = span_id {
        context["spanId"] = json!(span_id);
    }
    json!({
        "context": {"spanContext": context},
        "assertions": [{"text": mark}],
    })
}

/// One `Evaluate` call on `evaluator_id`, with the ground truth `references` supplies.
async fn evaluate(
    router: &MultiServiceRouter,
    evaluator_id: &str,
    references: Vec<Value>,
) -> (u16, Value) {
    call(
        router,
        "POST",
        &format!("/evaluations/evaluate/{evaluator_id}"),
        Some(json!({
            "evaluationInput": {"sessionSpans": session_spans()},
            "evaluationReferenceInputs": references,
        })),
    )
    .await
}

/// The message AWS refuses a span-scoped reference input with: fixed text around the
/// zero-based index of the offending entry in the request's own list.
fn span_level_refusal(at: usize) -> String {
    format!(
        "Invalid evaluation reference input at index {at}. Span-level reference inputs are not \
         currently supported. Remove the spanId from the context, or use a session-level or \
         trace-level context."
    )
}

/// RULE: an `evaluationReferenceInputs` entry whose context names a `spanId` is ground truth
/// at a level no reference input is supplied at, so the whole call is refused with a 400
/// `ValidationException` naming the request's own index of the first such entry and pointing
/// at the context that carries the `spanId`; ground truth scoped to the session or to a trace
/// is evaluated.
#[tokio::test]
async fn a_span_scoped_reference_input_is_refused_by_the_index_the_request_gives_it() {
    let router = router();
    // The refusal is about the reference input, so each level the evaluator can be
    // registered at answers the same way.
    let session_evaluator = create_evaluator(&router, "spanrefsession", "SESSION").await;
    let trace_evaluator = create_evaluator(&router, "spanreftrace", "TRACE").await;
    let tool_evaluator = create_evaluator(&router, "spanreftool", "TOOL_CALL").await;

    // (case, the evaluator called, the reference inputs sent, the index the refusal names)
    let rows: Vec<(&str, &String, Vec<Value>, usize)> = vec![
        (
            "the only entry, carrying a span id beside the session id",
            &session_evaluator,
            vec![reference(None, Some(SPAN_A_TOOL), "truth-0")],
            0,
        ),
        (
            "the first of two entries, carrying the whole session, trace and span triple",
            &trace_evaluator,
            vec![
                reference(Some(TRACE_A), Some(SPAN_A_TOOL), "truth-0"),
                reference(None, None, "truth-1"),
            ],
            0,
        ),
        (
            "the second of two entries",
            &tool_evaluator,
            vec![
                reference(None, None, "truth-0"),
                reference(Some(TRACE_A), Some(SPAN_A_TOOL), "truth-1"),
            ],
            1,
        ),
        (
            "the last of three entries",
            &session_evaluator,
            vec![
                reference(None, None, "truth-0"),
                reference(Some(TRACE_A), None, "truth-1"),
                reference(Some(TRACE_B), Some(SPAN_B_TOOL), "truth-2"),
            ],
            2,
        ),
        (
            "the first of several offending entries in a longer list",
            &trace_evaluator,
            vec![
                reference(None, None, "truth-0"),
                reference(Some(TRACE_A), None, "truth-1"),
                reference(Some(TRACE_A), Some(SPAN_A_TOOL), "truth-2"),
                reference(Some(TRACE_B), None, "truth-3"),
                reference(Some(TRACE_B), Some(SPAN_B_TOOL), "truth-4"),
            ],
            2,
        ),
    ];

    for (case, evaluator_id, references, at) in rows {
        let want = span_level_refusal(at);
        let (status, answered) = evaluate(&router, evaluator_id, references).await;
        assert_eq!(
            (status, error_code(&answered), message(&answered)),
            (400, "ValidationException".to_string(), want.clone()),
            "case {case:?}: expected (400, \"ValidationException\", {want:?}), got {status} \
             with {answered}"
        );
        // The refusal names the member it is about programmatically too, so a client need
        // not parse the sentence.
        assert_eq!(
            answered["fieldList"][0]["name"].as_str(),
            Some("evaluationReferenceInputs"),
            "case {case:?}: the refusal must name the member at fault, got {answered}"
        );
    }

    // The control: the same requests with the span ids dropped from the contexts are
    // evaluated, so only the span-scoped entry is what the refusals above are about.
    let served: Vec<(&str, &String, Vec<Value>)> = vec![
        (
            "one session-scoped entry",
            &session_evaluator,
            vec![reference(None, None, "truth-0")],
        ),
        (
            "a session-scoped and two trace-scoped entries",
            &trace_evaluator,
            vec![
                reference(None, None, "truth-0"),
                reference(Some(TRACE_A), None, "truth-1"),
                reference(Some(TRACE_B), None, "truth-2"),
            ],
        ),
    ];
    for (case, evaluator_id, references) in served {
        let (status, answered) = evaluate(&router, evaluator_id, references).await;
        assert_eq!(
            status, 200,
            "case {case:?}: ground truth at the session and trace levels must be evaluated, \
             got {status} with {answered}"
        );
        assert!(
            answered["evaluationResults"]
                .as_array()
                .is_some_and(|results| !results.is_empty()),
            "case {case:?}: the evaluation must answer a result per evaluated unit, got \
             {answered}"
        );
    }
}
