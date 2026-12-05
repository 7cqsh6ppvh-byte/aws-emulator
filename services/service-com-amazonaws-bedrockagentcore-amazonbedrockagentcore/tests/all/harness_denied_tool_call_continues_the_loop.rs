// SPDX-License-Identifier: CC0-1.0

//! What the agent loop owes the model for a tool request a `before_tool_call` hook DENIED,
//! driven end to end over the three components one harness invocation spans: Lambda owns
//! the hook functions, the AgentCore control plane owns the harness, its tools and its
//! hooks, and this plane's `InvokeHarness` runs the loop and frames it.
//!
//! THE RULE: a denied tool request is not dropped. For every tool request a turn makes, the
//! loop owes the model exactly one result for it: a request a hook of the call denies is
//! answered by the loop itself with a tool result carried under the very `toolUseId` the
//! request was issued with and the status the call ended in, fed back to the model on the
//! `user` side of the conversation and ended on the `tool_result` stop reason, after which
//! the loop CONTINUES and the model answers having seen it. So over one turn the stream
//! carries one `tool_use` stop reason per request the turn made and one `tool_result` stop
//! reason per request that was denied, with `end_turn` only after the model has been given
//! them (`smithy_query(query="shape", shape="HarnessStopReason,HarnessContentBlockStart,\
//! HarnessContentBlockDelta,HarnessToolResultBlockStart,HarnessToolUseStatus,\
//! HarnessConversationRole")`).
//!
//! Why it is a rule rather than one recorded stream: a deny hook is where a client puts its
//! authorization policy for tools, and a denial the model is never told about truncates the
//! agent's reasoning — a client that denies one tool silently loses every turn in which the
//! model proposes it, instead of getting an answer produced without that tool.
//!
//! A request NOTHING denies is the other half of the same rule: it STANDS, so the loop owes
//! no result for it at all — the caller answers it with a `toolResult` in the conversation
//! of the next invocation — and the stream carries no tool result of its own.
//!
//! The rows span what the rule generalises over: how many hooks the point carries and where
//! the deny sits among them, how many of them deny, the kind of tool the harness registered
//! the proposed tool as, and whether anything denied at all.

use serde_json::{json, Value};

use crate::harness_lambda_hooks::{
    conversation, create_function, create_harness, event_kinds, hook, invoke_harness,
    lambda_target, registered_tool_of, router, stop_reasons, Frame, STOP_END_TURN,
    STOP_TOOL_RESULT, STOP_TOOL_USE,
};

/// A hook function stating `decision` and nothing else: what the hook decides is all this
/// suite reads of it, since the pairing the rule is about does not depend on the reason a
/// target states.
fn deciding_hook_source(decision: &str) -> String {
    format!("def handler(event, context):\n    return {{\"decision\": \"{decision}\"}}\n")
}

/// The `toolUseId` of every tool REQUEST the stream carried, in order.
fn requested_tool_use_ids(frames: &[Frame]) -> Vec<String> {
    tool_block_ids(frames, "toolUse")
}

/// The `toolUseId` of every tool RESULT the stream carried, in order.
fn result_tool_use_ids(frames: &[Frame]) -> Vec<String> {
    tool_block_ids(frames, "toolResult")
}

/// The `toolUseId` of every content block the stream opened as `member`.
fn tool_block_ids(frames: &[Frame], member: &str) -> Vec<String> {
    frames
        .iter()
        .filter(|(event_type, payload)| {
            event_type == "contentBlockStart" && !payload["start"][member].is_null()
        })
        .map(|(_, payload)| {
            payload["start"][member]["toolUseId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The `status` every tool-result block the stream opened reported, in order.
fn result_statuses(frames: &[Frame]) -> Vec<String> {
    frames
        .iter()
        .filter(|(event_type, payload)| {
            event_type == "contentBlockStart" && !payload["start"]["toolResult"].is_null()
        })
        .map(|(_, payload)| {
            payload["start"]["toolResult"]["status"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The text of every tool-result delta the stream carried, in order.
fn result_texts(frames: &[Frame]) -> Vec<String> {
    frames
        .iter()
        .filter(|(event_type, payload)| {
            event_type == "contentBlockDelta" && !payload["delta"]["toolResult"].is_null()
        })
        .flat_map(|(_, payload)| {
            payload["delta"]["toolResult"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .map(|delta| delta["text"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The `role` of every message the stream started, in order.
fn message_roles(frames: &[Frame]) -> Vec<String> {
    frames
        .iter()
        .filter(|(event_type, _)| event_type == "messageStart")
        .map(|(_, payload)| payload["role"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Whether the stream carried assistant TEXT, which is what the model answering after the
/// loop continued looks like.
fn carries_text(frames: &[Frame]) -> bool {
    frames.iter().any(|(event_type, payload)| {
        event_type == "contentBlockDelta" && payload["delta"]["text"].is_string()
    })
}

/// `HarnessToolUseStatus` for a call that produced no result of the tool's own.
const STATUS_ERROR: &str = "error";

/// One row: the case, the hooks the harness is created with, the kind of tool it registers,
/// the name that tool is registered under, the names of the hooks expected to deny, and the
/// stop reasons the invocation serves.
type Row = (
    &'static str,
    Value,
    &'static str,
    &'static str,
    Vec<&'static str>,
    Vec<&'static str>,
);

/// THE RULE: each denied tool request is paired with one skipped tool result fed back to the
/// model, and the loop continues; a request nothing denied stands and is answered by nobody
/// here.
#[tokio::test]
async fn every_denied_tool_request_is_paired_with_a_result_fed_back_to_the_model() {
    let router = router();
    let allowing = create_function(&router, "pairing-allow", &deciding_hook_source("allow")).await;
    let denying = create_function(&router, "pairing-deny", &deciding_hook_source("deny")).await;

    let rows: Vec<Row> = vec![
        (
            "one hook denying the call",
            json!([hook("beforeToolCall", "guard", lambda_target(&denying, None))]),
            "inline_function",
            "lookup_code",
            vec!["guard"],
            vec![STOP_TOOL_USE, STOP_TOOL_RESULT, STOP_END_TURN],
        ),
        (
            "a deny after an allow",
            json!([
                hook("beforeToolCall", "first", lambda_target(&allowing, None)),
                hook("beforeToolCall", "second", lambda_target(&denying, None)),
            ]),
            "inline_function",
            "lookup_code",
            vec!["second"],
            vec![STOP_TOOL_USE, STOP_TOOL_RESULT, STOP_END_TURN],
        ),
        (
            "a deny before an allow",
            json!([
                hook("beforeToolCall", "first", lambda_target(&denying, None)),
                hook("beforeToolCall", "second", lambda_target(&allowing, None)),
            ]),
            "inline_function",
            "lookup_code",
            vec!["first"],
            vec![STOP_TOOL_USE, STOP_TOOL_RESULT, STOP_END_TURN],
        ),
        (
            "two hooks both denying the one call",
            json!([
                hook("beforeToolCall", "first", lambda_target(&denying, None)),
                hook("beforeToolCall", "second", lambda_target(&denying, None)),
            ]),
            "inline_function",
            "lookup_code",
            vec!["first", "second"],
            vec![STOP_TOOL_USE, STOP_TOOL_RESULT, STOP_END_TURN],
        ),
        (
            "a denied call to a tool served by an AgentCore gateway",
            json!([hook("beforeToolCall", "guard", lambda_target(&denying, None))]),
            "agentcore_gateway",
            "charge-card",
            vec!["guard"],
            vec![STOP_TOOL_USE, STOP_TOOL_RESULT, STOP_END_TURN],
        ),
        (
            "a denied call to a tool served by a remote MCP server",
            json!([hook("beforeToolCall", "guard", lambda_target(&denying, None))]),
            "remote_mcp",
            "open_page",
            vec!["guard"],
            vec![STOP_TOOL_USE, STOP_TOOL_RESULT, STOP_END_TURN],
        ),
        (
            "nothing denying the call",
            json!([hook("beforeToolCall", "guard", lambda_target(&allowing, None))]),
            "inline_function",
            "lookup_code",
            Vec::new(),
            vec![STOP_TOOL_USE],
        ),
        (
            "no hook of a tool call at all",
            json!([hook(
                "beforeInvocation",
                "screen",
                lambda_target(&allowing, None)
            )]),
            "inline_function",
            "lookup_code",
            Vec::new(),
            vec![STOP_TOOL_USE],
        ),
    ];

    for (index, (case, hooks, tool_type, tool_name, deniers, stops)) in
        rows.into_iter().enumerate()
    {
        let harness = create_harness(
            &router,
            &format!("paired{index}"),
            hooks,
            Some(json!([registered_tool_of(tool_type, tool_name)])),
        )
        .await;
        let frames = invoke_harness(&router, case, &harness, conversation()).await;
        let kinds = event_kinds(&frames);
        let reasons = stop_reasons(&frames);
        let asked = requested_tool_use_ids(&frames);
        let answered = result_tool_use_ids(&frames);
        // The denial is a refusal of the one request the turn made, so a denied turn owes
        // exactly as many results as it made requests.
        let denied = if deniers.is_empty() { 0 } else { asked.len() };

        assert_eq!(
            reasons,
            stops
                .iter()
                .map(|stop| (*stop).to_string())
                .collect::<Vec<String>>(),
            "case {case:?}: expected the stop reasons {stops:?}, got {reasons:?} from the \
             event kinds {kinds:?}"
        );
        // The pairing itself: one `tool_use` per request the turn made, one `tool_result`
        // per request that was denied.
        let requested_stops = reasons.iter().filter(|stop| *stop == STOP_TOOL_USE).count();
        let result_stops = reasons
            .iter()
            .filter(|stop| *stop == STOP_TOOL_RESULT)
            .count();
        assert_eq!(
            (requested_stops, result_stops),
            (asked.len(), denied),
            "case {case:?}: expected {} tool_use and {denied} tool_result stop reasons, got \
             {requested_stops} and {result_stops} from {reasons:?}",
            asked.len()
        );
        // Each result the loop fed back answers the request it was composed for, under the
        // very id that request was issued with.
        assert_eq!(
            answered,
            asked[..denied].to_vec(),
            "case {case:?}: expected each fed-back result to carry the id of the request it \
             answers ({asked:?}), got {answered:?}"
        );
        let statuses = result_statuses(&frames);
        assert_eq!(
            statuses,
            vec![STATUS_ERROR.to_string(); denied],
            "case {case:?}: expected {denied} result(s) reporting {STATUS_ERROR:?}, got \
             {statuses:?}"
        );
        // What the model is told: the tool that was not invoked, and every hook that
        // withheld it.
        let texts = result_texts(&frames);
        assert_eq!(
            texts.len(),
            denied,
            "case {case:?}: expected {denied} tool-result text(s), got {texts:?}"
        );
        for text in &texts {
            assert!(
                text.contains(tool_name),
                "case {case:?}: expected the result to name the tool {tool_name:?}, got \
                 {text:?}"
            );
            for denier in &deniers {
                assert!(
                    text.contains(denier),
                    "case {case:?}: expected the result to name the hook {denier:?} that \
                     denied the call, got {text:?}"
                );
            }
        }
        // A result is the model's INPUT, so it is fed back on the caller's side of the
        // conversation; the messages around it are the assistant's.
        let roles = message_roles(&frames);
        let expected_roles: Vec<String> = if denied == 0 {
            vec!["assistant".to_string()]
        } else {
            vec![
                "assistant".to_string(),
                "user".to_string(),
                "assistant".to_string(),
            ]
        };
        assert_eq!(
            roles, expected_roles,
            "case {case:?}: expected the messages {expected_roles:?}, got {roles:?} from the \
             event kinds {kinds:?}"
        );
        // The loop CONTINUED: the model answered in text after being given the result. A
        // request that stands is still open, so there is nothing for it to answer yet.
        assert_eq!(
            carries_text(&frames),
            denied > 0,
            "case {case:?}: expected the model to answer in text only once it had been given \
             the skipped result, got the event kinds {kinds:?}"
        );
    }
}

/// RULE, on the usage the invocation reports: the result fed back to the model is INPUT the
/// model was given rather than output the stream carried, so an invocation whose call was
/// denied accounts for more input than the same invocation whose call stood, and every total
/// stays the sum of the two counted halves.
#[tokio::test]
async fn the_result_fed_back_is_counted_as_input_the_model_was_given() {
    let router = router();
    let allowing = create_function(&router, "counted-allow", &deciding_hook_source("allow")).await;
    let denying = create_function(&router, "counted-deny", &deciding_hook_source("deny")).await;

    // The two invocations differ in NOTHING but the decision the hook of the call states, so
    // the difference in what they account for is the result the denied one fed back.
    let rows: Vec<(&str, &str)> = vec![
        ("the call denied", denying.as_str()),
        ("the call allowed", allowing.as_str()),
    ];
    let mut counted: Vec<(&str, i64)> = Vec::new();
    for (index, (case, arn)) in rows.into_iter().enumerate() {
        let harness = create_harness(
            &router,
            &format!("counted{index}"),
            json!([hook("beforeToolCall", "guard", lambda_target(arn, None))]),
            Some(json!([registered_tool_of("inline_function", "lookup_code")])),
        )
        .await;
        let frames = invoke_harness(&router, case, &harness, conversation()).await;
        let usage = frames
            .iter()
            .find(|(event_type, _)| event_type == "metadata")
            .map(|(_, payload)| payload["usage"].clone())
            .unwrap_or(Value::Null);
        let count = |name: &str| usage[name].as_i64().unwrap_or(-1);
        assert_eq!(
            count("totalTokens"),
            count("inputTokens") + count("outputTokens"),
            "case {case:?}: expected the total to be the sum of the counted halves, got \
             {usage}"
        );
        assert!(
            count("inputTokens") > 0,
            "case {case:?}: expected the input that went in to be counted, got {usage}"
        );
        counted.push((case, count("inputTokens")));
    }
    let allowed = counted
        .iter()
        .find(|(case, _)| *case == "the call allowed")
        .map_or(0, |(_, tokens)| *tokens);
    let denied = counted
        .iter()
        .find(|(case, _)| *case == "the call denied")
        .map_or(0, |(_, tokens)| *tokens);
    assert!(
        denied > allowed,
        "case \"a denied call against an allowed one\": expected the fed-back result to be \
         counted as input, got {denied} against {allowed}"
    );
}
