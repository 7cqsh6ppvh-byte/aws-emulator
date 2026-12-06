// SPDX-License-Identifier: CC0-1.0

//! The usage envelope a served Converse-API turn answers with, end to end over the
//! router, on both conversation surfaces.
//!
//! The rule under test: **a served turn reports the SERVER-SIDE tool work it performed
//! beside its token counts, on every turn.** The envelope carries the counts the modelled
//! `TokenUsage` declares and, beside them, the member the live wire reports that work in —
//! present on every success, as the empty object where no server-side tool ran, so a
//! client that meters or audits it reads the member unconditionally instead of telling an
//! absent member from an empty report. The unary `Converse` answers it in its JSON body
//! and `ConverseStream` in its `metadata` event, with the SAME envelope for the same
//! request: one turn, one accounting.
//!
//! The rows span what the rule generalises over — what the turn DOES: a one-turn
//! conversation, a longer one, a turn with a system prompt, a turn the generation cap cuts
//! off, a turn obliged to request a tool, and turns of three model families — since the
//! envelope's membership is a property of a served turn and not of what the turn did.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::bedrock_runtime_inference::{emulator, post_json};
use crate::bedrock_runtime_streaming::decode_frames;

/// The member the wire reports the turn's server-side tool work in, and what it holds
/// where no server-side tool ran. Both read from the one module that states the rule, so
/// this suite cannot pin a member the service does not write.
use service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::server_tool_usage::{
    NO_SERVER_TOOL_WORK, SERVER_TOOL_USAGE_MEMBER,
};

/// The counts `TokenUsage` declares as `@required`
/// (`smithy_query(query="shape",shape="TokenUsage")`).
const REQUIRED_COUNTS: [&str; 3] = ["inputTokens", "outputTokens", "totalTokens"];

/// One tool definition, as `ToolSpecification` models it.
fn tool_spec(name: &str) -> Value {
    json!({"toolSpec": {
        "name": name,
        "description": format!("Look up {name}."),
        "inputSchema": {"json": {
            "type": "object",
            "properties": {"symbol": {"type": "string"}},
            "required": ["symbol"],
        }},
    }})
}

/// The requests the rule is asserted over: (case, the model, the request body).
fn rows() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "one short user turn",
            "amazon.nova-lite-v1:0",
            json!({ "messages": [{ "role": "user", "content": [{ "text": "Name one planet." }] }] }),
        ),
        (
            "a three-turn conversation",
            "amazon.nova-lite-v1:0",
            json!({ "messages": [
                { "role": "user", "content": [{ "text": "Plan the week." }] },
                { "role": "assistant", "content": [{ "text": "Monday: the review." }] },
                { "role": "user", "content": [{ "text": "And Tuesday? Keep it short." }] },
            ] }),
        ),
        (
            "a turn with a system prompt",
            "anthropic.claude-3-haiku-20240307-v1:0",
            json!({
                "system": [{ "text": "Answer in one word." }],
                "messages": [{ "role": "user", "content": [{ "text": "What colour is the sky?" }] }],
            }),
        ),
        (
            "a turn the generation cap cuts off",
            "anthropic.claude-3-haiku-20240307-v1:0",
            json!({
                "messages": [{ "role": "user", "content": [{ "text": "Describe the sea." }] }],
                "inferenceConfig": { "maxTokens": 1 },
            }),
        ),
        (
            "a turn obliged to request a tool",
            "amazon.nova-lite-v1:0",
            json!({
                "messages": [{ "role": "user", "content": [{ "text": "What is ACME worth?" }] }],
                "toolConfig": {
                    "tools": [tool_spec("get_stock_price")],
                    "toolChoice": { "any": {} },
                },
            }),
        ),
        (
            "a turn of a third family",
            "meta.llama3-8b-instruct-v1:0",
            json!({ "messages": [{ "role": "user", "content": [{ "text": "Name one river." }] }] }),
        ),
    ]
}

/// The usage envelope of a served answer, asserted to report the three counts, their sum
/// rule and the server-side tool work of the turn.
fn assert_reports_the_turns_usage(case: &str, surface: &str, usage: &Value) {
    for count in REQUIRED_COUNTS {
        assert!(
            usage.get(count).and_then(Value::as_i64).is_some(),
            "case {case:?} on {surface}: expected {count} reported as a count, got {usage}"
        );
    }
    let counted = |member: &str| usage[member].as_i64().unwrap_or_default();
    assert_eq!(
        counted("totalTokens"),
        counted("inputTokens") + counted("outputTokens"),
        "case {case:?} on {surface}: the total is the sum of the two sides, got {usage}"
    );
    let none: Value = serde_json::from_str(NO_SERVER_TOOL_WORK)
        .expect("the no-server-tool report is a JSON value");
    assert_eq!(
        &usage[SERVER_TOOL_USAGE_MEMBER],
        &none,
        "case {case:?} on {surface}: expected {SERVER_TOOL_USAGE_MEMBER} reported as \
         {none} for a turn no server-side tool ran for, got {usage}"
    );
}

/// The `usage` the `metadata` event of a streamed turn reports.
async fn streamed_usage(
    router: &MultiServiceRouter,
    case: &str,
    model_id: &str,
    request: &Value,
) -> Value {
    let stream = post_json(router, &format!("/model/{model_id}/converse-stream"), request).await;
    assert_eq!(
        stream.status,
        200,
        "case {case:?}: expected the stream to be served, got {} / {}",
        stream.status,
        String::from_utf8_lossy(&stream.body)
    );
    let frames = decode_frames(case, &stream.body);
    frames
        .iter()
        .find(|(name, _)| name == "metadata")
        .map(|(_, payload)| payload["usage"].clone())
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the stream carried no metadata event: {:?}",
                frames.iter().map(|(name, _)| name).collect::<Vec<_>>()
            )
        })
}

/// RULE: every served turn's usage envelope reports the server-side tool work the turn
/// performed — the empty report where none ran — beside the counts the modelled shape
/// declares, and the streaming surface reports the SAME envelope as the unary one for the
/// same request.
#[tokio::test]
async fn a_served_turn_reports_the_server_side_tool_work_of_the_turn() {
    let router = emulator();

    for (case, model_id, request) in rows() {
        let call = post_json(&router, &format!("/model/{model_id}/converse"), &request).await;
        assert_eq!(
            call.status,
            200,
            "case {case:?}: expected the turn to be served, got {} / {}",
            call.status,
            String::from_utf8_lossy(&call.body)
        );
        let answered = call.json();
        let usage = answered["usage"].clone();
        assert_reports_the_turns_usage(case, "Converse", &usage);

        let streamed = streamed_usage(&router, case, model_id, &request).await;
        assert_reports_the_turns_usage(case, "ConverseStream", &streamed);
        assert_eq!(
            streamed, usage,
            "case {case:?}: both surfaces report one turn's accounting; Converse answered \
             {usage}, the stream {streamed}"
        );
    }
}

/// RULE, the other half: the member is the only thing added to the envelope. Every other
/// member of a served answer is the one its renderer wrote — the counts above all, which
/// are read back as the numbers they were — and a REFUSAL, which reports no usage, carries
/// no such member at all.
#[tokio::test]
async fn the_reported_work_is_the_only_member_added_to_a_served_answer() {
    let router = emulator();
    let model_id = "amazon.nova-lite-v1:0";

    // The envelope's membership: the shape's own members plus the one the wire adds, and
    // nothing else.
    let declared = [
        "inputTokens",
        "outputTokens",
        "totalTokens",
        "cacheReadInputTokens",
        "cacheWriteInputTokens",
        "cacheDetails",
        SERVER_TOOL_USAGE_MEMBER,
    ];
    for (case, row_model, request) in rows() {
        let call = post_json(&router, &format!("/model/{row_model}/converse"), &request).await;
        assert_eq!(
            call.status,
            200,
            "case {case:?}: expected the turn to be served, got {} / {}",
            call.status,
            String::from_utf8_lossy(&call.body)
        );
        let answered = call.json();
        // The answer's own members are untouched: the turn it served still reports its
        // content, its stop reason and the latency it measured.
        for member in ["output", "stopReason", "usage", "metrics"] {
            assert!(
                !answered[member].is_null(),
                "case {case:?}: expected the answer to still carry {member}, got {answered}"
            );
        }
        let reported: Vec<String> = answered["usage"]
            .as_object()
            .unwrap_or_else(|| panic!("case {case:?}: the usage envelope must be an object"))
            .keys()
            .cloned()
            .collect();
        let outside: Vec<&String> = reported
            .iter()
            .filter(|member| !declared.contains(&member.as_str()))
            .collect();
        assert!(
            outside.is_empty(),
            "case {case:?}: the envelope carries no member outside the set its wire \
             carries, got {outside:?} in {}",
            answered["usage"]
        );
    }

    // A REFUSAL reports no usage, so the rule writes nothing into it: the body stays the
    // refusal its stage worded.
    let refused = post_json(
        &router,
        &format!("/model/{model_id}/converse"),
        &json!({ "messages": [{ "role": "assistant", "content": [{ "text": "I opened." }] }] }),
    )
    .await;
    assert_eq!(
        refused.status,
        400,
        "a conversation that does not open on a user turn is refused, got {} / {}",
        refused.status,
        String::from_utf8_lossy(&refused.body)
    );
    let body = refused.json();
    assert!(
        body["usage"].is_null() && body[SERVER_TOOL_USAGE_MEMBER].is_null(),
        "a refusal reports no usage and no server-side tool work, got {body}"
    );
    assert!(
        body["message"].as_str().is_some_and(|text| !text.is_empty()),
        "a refusal still carries the sentence its stage worded, got {body}"
    );
}
