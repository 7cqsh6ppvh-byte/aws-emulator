// SPDX-License-Identifier: CC0-1.0

//! How `Evaluate` decides WHICH reason a result carries for carrying no rating.
//!
//! No result of this surface carries a rating — a rating is an evaluator's output and no
//! judge model runs in this emulator — so what every result states instead is the
//! `errorCode` and the sentence saying why, and that choice is what these rules are about.
//!
//! THE RULES under test:
//!
//! 1. A submitted span carries its corresponding log event when it records what happened
//!    inside it — the input it was given, the output it answered with, or the tool it
//!    called — whether that content arrives as a span attribute (in the OpenTelemetry GenAI
//!    or the OpenInference convention) or as a log record attached to the span. A span that
//!    records none of them is the one whose log event is missing, and a request holding one
//!    is reported `LogEventMissingException`; a request whose span data is complete reports
//!    that nothing judged it instead.
//! 2. The spans a request submits are the SESSION's span data, so ONE span that arrived
//!    without its log event leaves that data incomplete for the whole request: every result
//!    reports that one span — with the fixed sentence, its own id and its own name —
//!    whichever trace the result itself is about, and each result still reports its own
//!    context.
//!
//! Every case drives real HTTP through the same `MultiServiceRouter` the emulator serves
//! with, so what is asserted is the body a client parses.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use service_com_amazonaws_bedrockagentcore_amazonbedrockagentcore as agentcore;

/// The session every span here belongs to, under the `session.id` attribute the
/// OpenTelemetry semantic conventions define.
const SESSION: &str = "support-session-01";

/// Two trace ids, each the 32 characters `TraceId` models (source: smithy_query
/// query="shape" shape="TraceId").
const TRACE_A: &str = "4bf92f3577b34da6a3ce929d0e0e4736";
const TRACE_B: &str = "0af7651916cd43dd8448eb211c80319c";

/// Span ids, each the 16 characters `SpanId` models.
const SPAN_A1: &str = "00f067aa0ba902b7";
const SPAN_A2: &str = "b7ad6b7169203331";
const SPAN_B1: &str = "a2fb4a1d1a96d312";

/// A built-in evaluator, named the way `EvaluatorId`'s first pattern alternative spells
/// one.
const EVALUATOR: &str = "Builtin.Helpfulness";

/// The `errorCode` a result carries when the submitted span data is incomplete.
const LOG_EVENTS_MISSING: &str = "LogEventMissingException";

/// The `errorCode` a result carries when that data is complete and nothing judged it.
const NO_JUDGE_MODEL: &str = "NoJudgeModelAvailable";

/// What the span of the incomplete trace is called, which the sentence names.
const SPAN_NAME: &str = "invoke_agent SupportDesk";

/// The answer the complete trace recorded.
const RECORDED_ANSWER: &str = "The replacement part ships on Tuesday";

/// The emulator, with request authentication off so a test signs nothing.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(agentcore::EmulatedService::new(engine));
    router
}

/// `Evaluate`: `POST /evaluations/evaluate/{evaluatorId}`.
async fn evaluate(router: &MultiServiceRouter, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://bedrock-agentcore.us-east-1.amazonaws.com/evaluations/evaluate/{EVALUATOR}"
        ))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-east-1/bedrock-agentcore/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_string()))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

fn member<'a>(body: &'a Value, name: &str) -> &'a Value {
    body.get(name).unwrap_or(&Value::Null)
}

fn text<'a>(body: &'a Value, name: &str) -> &'a str {
    member(body, name).as_str().unwrap_or("")
}

/// The results a 200 answered with.
fn results(body: &Value) -> Vec<Value> {
    member(body, "evaluationResults")
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// One span in the OTLP/JSON encoding, with whatever members a row adds to it.
fn span(span_id: &str, trace_id: &str, start: u64, name: &str, extra: Value) -> Value {
    let mut document = json!({
        "name": name,
        "spanId": span_id,
        "traceId": trace_id,
        "startTimeUnixNano": start.to_string(),
    });
    for (key, value) in extra.as_object().cloned().unwrap_or_default() {
        document[key] = value;
    }
    document
}

/// Attributes as the OTLP/JSON encoding writes them: a list of typed `{key, value}`
/// entries.
fn otlp_attributes(attributes: &[(&str, &str)]) -> Value {
    json!(attributes
        .iter()
        .map(|(key, value)| json!({"key": key, "value": {"stringValue": value}}))
        .collect::<Vec<Value>>())
}

/// One log record attached to a span, with its content in its `body`.
fn record_with_body(name: &str, body: &str) -> Value {
    json!({"name": name, "body": body})
}

/// One log record attached to a span, with its content in its own attributes.
fn record_with_attributes(name: &str, attributes: &[(&str, &str)]) -> Value {
    json!({"name": name, "attributes": otlp_attributes(attributes)})
}

/// A request body: the spans to evaluate, what to target, and the ground truth.
fn request(spans: Vec<Value>, target: Option<Value>, references: Vec<Value>) -> Value {
    let mut body = json!({"evaluationInput": {"sessionSpans": spans}});
    if let Some(target) = target {
        body["evaluationTarget"] = target;
    }
    if !references.is_empty() {
        body["evaluationReferenceInputs"] = json!(references);
    }
    body
}

/// A session-level reference input carrying one expected response as its ground truth.
fn reference(expected_response: &str) -> Value {
    json!({
        "context": {"spanContext": {"sessionId": SESSION}},
        "expectedResponse": {"text": expected_response},
    })
}

/// The sentence a result carries for the span whose log event is missing: fixed text with
/// that span's own id and name substituted into it.
fn incomplete_span_message(span_id: &str, span_name: &str) -> String {
    format!(
        "Session span data is incomplete. Span with ID: {span_id} and name: {span_name} is \
         missing a corresponding log event. Please retry the request with the complete span data"
    )
}

/// Assert that a result carries no rating of any kind, whichever reason it states: a rating
/// is an evaluator's output and no judge model runs here.
fn assert_unrated(case: &str, result: &Value) {
    for absent in ["value", "label", "explanation", "tokenUsage"] {
        assert!(
            member(result, absent).is_null(),
            "case {case:?}: a result must carry no {absent}, got {result:?}"
        );
    }
}

/// Rule 1: a span carries its log event whichever FORM its content arrived in, and a span
/// that records nothing of what happened inside it does not.
#[tokio::test]
async fn a_span_carries_its_log_event_in_every_form_its_content_arrives_in() {
    let router = emulator();

    // Rows differ along where the content sits (an attribute of either convention family,
    // a log record's body, a log record's own attributes, under `events` and under `logs`)
    // and along which half it is (what reached the span, what it answered, the tool it
    // called, a record of another kind). The last element says whether the span data is
    // complete.
    let rows: Vec<(&str, Value, bool)> = vec![
        (
            "gen-ai-completion-attribute",
            json!({"attributes": otlp_attributes(&[
                ("session.id", SESSION),
                ("gen_ai.completion", RECORDED_ANSWER),
            ])}),
            true,
        ),
        (
            "gen-ai-prompt-attribute-alone",
            json!({"attributes": otlp_attributes(&[
                ("session.id", SESSION),
                ("gen_ai.prompt", "when does the replacement part ship"),
            ])}),
            true,
        ),
        (
            "open-inference-input-value",
            json!({"attributes": {"session.id": SESSION, "input.value": "when does it ship"}}),
            true,
        ),
        (
            "open-inference-output-value",
            json!({"attributes": {"session.id": SESSION, "output.value": RECORDED_ANSWER}}),
            true,
        ),
        (
            "llm-input-messages",
            json!({"attributes": {
                "session.id": SESSION,
                "llm.input_messages": ["when does it ship"],
            }}),
            true,
        ),
        (
            "tool-name-attribute",
            json!({"attributes": otlp_attributes(&[
                ("session.id", SESSION),
                ("gen_ai.tool.name", "order_lookup"),
            ])}),
            true,
        ),
        (
            "log-record-carrying-the-answer-in-its-body",
            json!({
                "attributes": otlp_attributes(&[("session.id", SESSION)]),
                "events": [record_with_body("gen_ai.choice", RECORDED_ANSWER)],
            }),
            true,
        ),
        (
            "log-record-carrying-the-request-in-its-attributes",
            json!({
                "attributes": otlp_attributes(&[("session.id", SESSION)]),
                "events": [record_with_attributes(
                    "gen_ai.user.message",
                    &[("content", "when does the replacement part ship")],
                )],
            }),
            true,
        ),
        (
            "log-record-of-another-kind",
            json!({
                "attributes": otlp_attributes(&[("session.id", SESSION)]),
                "events": [record_with_attributes("exception", &[("exception.message", "retry")])],
            }),
            true,
        ),
        (
            "log-records-under-the-logs-member",
            json!({
                "attributes": otlp_attributes(&[("session.id", SESSION)]),
                "logs": [record_with_body("gen_ai.choice", RECORDED_ANSWER)],
            }),
            true,
        ),
        (
            "no-content-at-all",
            json!({"attributes": otlp_attributes(&[("session.id", SESSION)])}),
            false,
        ),
        (
            "an-empty-log-record-list",
            json!({
                "attributes": otlp_attributes(&[("session.id", SESSION)]),
                "events": [],
            }),
            false,
        ),
        (
            "a-log-record-carrying-no-content",
            json!({
                "attributes": otlp_attributes(&[("session.id", SESSION)]),
                "events": [json!({"name": "gen_ai.choice"})],
            }),
            false,
        ),
    ];

    for (case, extra, complete) in rows {
        let submitted = span(SPAN_A1, TRACE_A, 1, SPAN_NAME, extra);
        let body = request(vec![submitted], None, vec![reference(RECORDED_ANSWER)]);
        let (status, answered) = evaluate(&router, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {answered:?}"
        );
        let answered_results = results(&answered);
        assert_eq!(
            answered_results.len(),
            1,
            "case {case:?}: expected one result, got {answered:?}"
        );
        let result = &answered_results[0];
        assert_unrated(case, result);
        if complete {
            assert_eq!(
                text(result, "errorCode"),
                NO_JUDGE_MODEL,
                "case {case:?}: a span that records its own content leaves the session's span \
                 data complete, got {result:?}"
            );
            assert!(
                !text(result, "errorMessage").contains("missing a corresponding log event"),
                "case {case:?}: no span of this request is missing its log event, got {result:?}"
            );
            continue;
        }
        assert_eq!(
            text(result, "errorCode"),
            LOG_EVENTS_MISSING,
            "case {case:?}: expected the incomplete span data to be reported, got {result:?}"
        );
        assert_eq!(
            text(result, "errorMessage"),
            incomplete_span_message(SPAN_A1, SPAN_NAME),
            "case {case:?}: expected the sentence naming the span that is missing its log \
             event, got {result:?}"
        );
    }
}

/// Rule 2: one span without its log event leaves EVERY result of the request reporting that
/// one span, whichever trace each result is about — and each result still reports its own
/// context.
#[tokio::test]
async fn one_span_without_its_log_event_is_named_by_every_result() {
    let router = emulator();

    // The session holds two traces: one whose spans each record what happened inside them,
    // and one whose single span records nothing. Both are targeted, so one result is
    // answered per trace.
    let complete_trace = vec![
        span(
            SPAN_A1,
            TRACE_A,
            1,
            "execute_tool order_lookup",
            json!({"attributes": otlp_attributes(&[
                ("session.id", SESSION),
                ("gen_ai.tool.name", "order_lookup"),
            ])}),
        ),
        span(
            SPAN_A2,
            TRACE_A,
            2,
            SPAN_NAME,
            json!({"attributes": otlp_attributes(&[
                ("session.id", SESSION),
                ("gen_ai.completion", RECORDED_ANSWER),
            ])}),
        ),
    ];
    let incomplete = span(
        SPAN_B1,
        TRACE_B,
        3,
        "invoke_agent ReturnsDesk",
        json!({"attributes": otlp_attributes(&[("session.id", SESSION)])}),
    );

    let mut spans = complete_trace.clone();
    spans.push(incomplete);
    let (status, answered) = evaluate(
        &router,
        request(
            spans,
            Some(json!({"traceIds": [TRACE_A, TRACE_B]})),
            vec![reference(RECORDED_ANSWER)],
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200, got {status} with {answered:?}"
    );
    let answered_results = results(&answered);
    assert_eq!(
        answered_results.len(),
        2,
        "expected one result per targeted trace, got {answered:?}"
    );
    for (at, trace_id) in [TRACE_A, TRACE_B].iter().enumerate() {
        let result = &answered_results[at];
        let context = member(result, "context")
            .get("spanContext")
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            text(&context, "traceId"),
            *trace_id,
            "result {at} must report the trace it is about, got {result:?}"
        );
        assert_eq!(
            text(result, "errorCode"),
            LOG_EVENTS_MISSING,
            "result {at}: incomplete session span data is reported for every result, got \
             {result:?}"
        );
        assert_eq!(
            text(result, "errorMessage"),
            incomplete_span_message(SPAN_B1, "invoke_agent ReturnsDesk"),
            "result {at} must name the span that is missing its log event, got {result:?}"
        );
    }

    // The control: with every submitted span recording its own content, no result reports a
    // missing log event at all.
    let mut spans = complete_trace;
    spans.push(span(
        SPAN_B1,
        TRACE_B,
        3,
        "invoke_agent ReturnsDesk",
        json!({
            "attributes": otlp_attributes(&[("session.id", SESSION)]),
            "events": [record_with_body("gen_ai.choice", RECORDED_ANSWER)],
        }),
    ));
    let (status, answered) = evaluate(
        &router,
        request(
            spans,
            Some(json!({"traceIds": [TRACE_A, TRACE_B]})),
            vec![reference(RECORDED_ANSWER)],
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from the control, got {status} with {answered:?}"
    );
    for (at, result) in results(&answered).iter().enumerate() {
        let case = format!("complete-span-data-result-{at}");
        assert_unrated(&case, result);
        assert_eq!(
            text(result, "errorCode"),
            NO_JUDGE_MODEL,
            "case {case:?}: complete span data leaves nothing to report as missing, got \
             {result:?}"
        );
    }
}

/// Evaluating is a computation over the request alone, so the same request answers the same
/// results however often it is sent — including which span the incomplete-data sentence
/// names.
#[tokio::test]
async fn the_same_request_is_answered_the_same_way_every_time() {
    let router = emulator();

    let body = request(
        vec![
            span(
                SPAN_A1,
                TRACE_A,
                1,
                SPAN_NAME,
                json!({"attributes": otlp_attributes(&[
                    ("session.id", SESSION),
                    ("gen_ai.prompt", "when does the replacement part ship"),
                    ("gen_ai.completion", RECORDED_ANSWER),
                ])}),
            ),
            span(
                SPAN_A2,
                TRACE_A,
                2,
                "execute_tool order_lookup",
                json!({"attributes": otlp_attributes(&[("session.id", SESSION)])}),
            ),
        ],
        None,
        vec![reference(RECORDED_ANSWER)],
    );

    let (status, first) = evaluate(&router, body.clone()).await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from the first call, got {status} with {first:?}"
    );
    assert_eq!(
        text(&results(&first)[0], "errorMessage"),
        incomplete_span_message(SPAN_A2, "execute_tool order_lookup"),
        "the span with no content of its own is the one named, got {first:?}"
    );
    for round in 1..=2 {
        let (status, again) = evaluate(&router, body.clone()).await;
        assert_eq!(
            (status, &again),
            (200, &first),
            "round {round}: expected the same request to be answered the same way, got \
             {status} with {again:?}"
        );
    }
}
