// SPDX-License-Identifier: CC0-1.0

//! The LIFECYCLE HOOKS a harness invocation applies: the hooks the harness is configured
//! with, the decision each one returns, and what the stream reports for it.
//!
//! A harness's hooks are configured through the CONTROL plane (`CreateHarness`,
//! `UpdateHarness`), a different service, so they are read off the stored harness
//! ([`super::resolve_harness`]) and normalised here into the three things applying one
//! needs: which point of the agent loop it is attached to, what receives the event, and
//! what happens when the target does not answer with a decision.
//!
//! # What applying a hook is
//!
//! A `lambda` target "invokes an Amazon Web Services Lambda function synchronously and
//! waits for its response" (`HarnessHookTarget$lambda`), so applying such a hook is an
//! invocation of that function, through the in-process callback into this same emulator,
//! bounded by the target's own `timeoutSeconds` ("The maximum number of seconds to wait
//! for the Lambda function response. The default is 60 seconds."). The DECISION is what
//! that function answered: the `decision` member of its response, which
//! `HarnessHookDecision` admits `allow` and `deny` for.
//!
//! A response that is not one of those two — a function that failed, a payload that is no
//! decision, a function that did not answer inside its timeout — is what `failureMode`
//! settles: "The behavior when the Lambda function times out, returns an error, or returns
//! an invalid response. The default is DENY" (`HarnessHookLambdaTarget$failureMode`,
//! `@default` `deny`). So every hook of a served invocation yields exactly one APPLIED
//! decision, which is what the stream reports as a `hookEvent`.
//!
//! The `sns` and `eventBridge` targets "publish the hook event without waiting for a
//! response", so they apply no decision at all; this emulator does not deliver to them,
//! and reports no decision for a hook nothing answered.

use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control_plane;
use service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state as runtime_state;

use crate::ops::types::{
    HarnessContentBlock, HarnessMessage, HarnessReasoningContentBlock,
    HarnessToolResultContentBlock,
};

/// `HarnessHookEventType` for the point before an invocation begins (source:
/// `smithy_query(query="shape", shape="HarnessHookEventType")`, values
/// `before_tool_call | after_tool_call | before_invocation | after_invocation`).
pub const HOOK_EVENT_BEFORE_INVOCATION: &str = "before_invocation";
/// See [`HOOK_EVENT_BEFORE_INVOCATION`].
pub const HOOK_EVENT_AFTER_INVOCATION: &str = "after_invocation";
/// See [`HOOK_EVENT_BEFORE_INVOCATION`].
pub const HOOK_EVENT_BEFORE_TOOL_CALL: &str = "before_tool_call";
/// See [`HOOK_EVENT_BEFORE_INVOCATION`].
pub const HOOK_EVENT_AFTER_TOOL_CALL: &str = "after_tool_call";

/// `HarnessHookDecision` for a hook that lets the action go ahead (source:
/// `smithy_query(query="shape", shape="HarnessHookDecision")`, values `allow | deny`).
pub const HOOK_DECISION_ALLOW: &str = "allow";
/// See [`HOOK_DECISION_ALLOW`].
pub const HOOK_DECISION_DENY: &str = "deny";

/// The most of a hook target's own `reason` a `hookEvent` carries: `HarnessHookEvent$reason`
/// is `@length(max: 1024)`, so a longer one is cut to what the wire admits rather than
/// refused.
const MAX_REASON_LEN: usize = 1024;

/// The reason reported for a decision the target's `failureMode` settled rather than the
/// target itself: the hook did not answer with one of the two decisions, and the mode in
/// force says what happens then.
///
/// Carries nothing of the target's own failure detail — which Lambda error it was, what it
/// wrote — because that detail is the target's, not the caller's; it is logged instead.
const FAILURE_MODE_REASON: &str = "The hook target did not return a valid decision.";

/// One hook of a harness, as the agent loop applies it.
#[derive(Debug, Clone)]
pub struct ConfiguredHook {
    /// The hook's own name, which the `hookEvent` reporting its decision carries.
    pub name: String,
    /// The point of the agent loop this hook is attached to, as
    /// `HarnessHookEventType` spells it.
    pub event: &'static str,
    /// What receives the hook event.
    pub target: ConfiguredHookTarget,
}

/// What receives one hook's event.
#[derive(Debug, Clone)]
pub enum ConfiguredHookTarget {
    /// A Lambda function invoked synchronously, whose response is the decision.
    Lambda {
        arn: String,
        /// How long the invocation waits for the function's response.
        timeout: Duration,
        /// Which decision is applied when the function does not answer with one, as
        /// `HarnessHookFailureMode` spells it.
        failure_mode: String,
    },
    /// A target the event is PUBLISHED to without waiting for a response, which decides
    /// nothing and which this emulator does not deliver to.
    Asynchronous,
}

/// One APPLIED hook decision: what the stream reports as a `hookEvent`.
#[derive(Debug, Clone)]
pub struct AppliedHookDecision {
    /// The id this decision is reported under ([`hook_event_id`]).
    pub hook_event_id: String,
    /// The hook the decision came from.
    pub name: String,
    /// The point of the agent loop it was attached to.
    pub event: &'static str,
    /// `allow` or `deny`, as `HarnessHookDecision` spells it.
    pub decision: String,
    /// Why, when the hook stated a reason or the failure mode supplied one.
    pub reason: Option<String>,
}

impl AppliedHookDecision {
    /// Whether this decision denies the action the hook was asked about.
    pub fn denies(&self) -> bool {
        self.decision == HOOK_DECISION_DENY
    }
}

/// Whether any decision of `applied` denies the action they were asked about: one hook
/// denying is what stops it, whatever the others answered.
pub fn any_hook_denies(applied: &[AppliedHookDecision]) -> bool {
    applied.iter().any(AppliedHookDecision::denies)
}

/// The hooks a stored harness is configured with, normalised, in the order the harness
/// holds them.
pub fn configured_hooks(
    hooks: &[control_plane::ops::types_local::harness_types::HarnessHook],
) -> Vec<ConfiguredHook> {
    use control_plane::ops::types_local::harness_types::HarnessHook as Configured;
    hooks
        .iter()
        .map(|hook| {
            let (name, event, target) = match hook {
                Configured::beforeInvocation(hook) => {
                    (&hook.name, HOOK_EVENT_BEFORE_INVOCATION, &hook.target)
                }
                Configured::afterInvocation(hook) => {
                    (&hook.name, HOOK_EVENT_AFTER_INVOCATION, &hook.target)
                }
                Configured::beforeToolCall(hook) => {
                    (&hook.name, HOOK_EVENT_BEFORE_TOOL_CALL, &hook.target)
                }
                Configured::afterToolCall(hook) => {
                    (&hook.name, HOOK_EVENT_AFTER_TOOL_CALL, &hook.target)
                }
            };
            ConfiguredHook {
                name: name.clone(),
                event,
                target: configured_target(target),
            }
        })
        .collect()
}

/// One hook target, normalised.
fn configured_target(
    target: &control_plane::ops::types_local::harness_types::HarnessHookTarget,
) -> ConfiguredHookTarget {
    use control_plane::ops::types_local::harness_types::HarnessHookTarget as Configured;
    match target {
        Configured::Lambda(lambda) => ConfiguredHookTarget::Lambda {
            arn: lambda.arn.clone(),
            // `timeoutSeconds` carries `@default 60` and `@range(1..900)`, so the stored
            // value is always one of those seconds.
            timeout: Duration::from_secs(u64::try_from(lambda.timeout_seconds).unwrap_or(
                DEFAULT_HOOK_TIMEOUT_SECONDS,
            )),
            failure_mode: lambda.failure_mode.clone(),
        },
        Configured::Sns(_) | Configured::eventBridge(_) => ConfiguredHookTarget::Asynchronous,
    }
}

/// The wait a Lambda hook target declares no `timeoutSeconds` of: "The default is 60
/// seconds" (`HarnessHookLambdaTarget$timeoutSeconds`, `@default 60`).
const DEFAULT_HOOK_TIMEOUT_SECONDS: u64 = 60;

/// What one hook event says about the invocation it was raised in.
#[derive(Debug, Clone, Copy)]
pub struct HookEventContext<'r> {
    /// The harness the invocation addressed.
    pub harness_arn: &'r str,
    /// Its `harnessId`.
    pub harness_id: &'r str,
    /// The session the invocation runs in.
    pub runtime_session_id: &'r str,
    /// The actor the invocation acts for, when it names one.
    pub actor_id: Option<&'r str>,
    /// The CONVERSATION the invocation carries, as the wire spells it
    /// ([`conversation_json`]) — what a hook attached to the start of the loop decides
    /// about, carried in the event's `context`.
    pub messages: &'r Value,
}

/// The conversation an invocation carries, as the hook event carries it: the `messages`
/// list of `InvokeHarnessRequest`, member for member and under the names the wire gives
/// them, so a hook target reads the conversation in exactly the form the API states it.
pub fn conversation_json(messages: &[HarnessMessage]) -> Value {
    Value::Array(
        messages
            .iter()
            .map(|message| {
                json!({
                    "role": message.role,
                    "content": Value::Array(
                        message.content.iter().map(content_block_json).collect(),
                    ),
                })
            })
            .collect(),
    )
}

/// One content block of the conversation, as the wire spells it: the union member that is
/// set, carrying the members the model declares for it.
fn content_block_json(block: &HarnessContentBlock) -> Value {
    match block {
        HarnessContentBlock::Text(text) => json!({"text": text}),
        HarnessContentBlock::toolUse(tool) => json!({"toolUse": {
            "name": tool.name,
            "toolUseId": tool.tool_use_id,
            "input": runtime_state::document_to_json(&tool.input),
        }}),
        HarnessContentBlock::toolResult(result) => json!({"toolResult": {
            "toolUseId": result.tool_use_id,
            "content": Value::Array(
                result
                    .content
                    .iter()
                    .map(|block| match block {
                        HarnessToolResultContentBlock::Text(text) => json!({"text": text}),
                        HarnessToolResultContentBlock::Json(document) => {
                            json!({"json": runtime_state::document_to_json(document)})
                        }
                    })
                    .collect(),
            ),
            "status": result.status,
        }}),
        HarnessContentBlock::reasoningContent(reasoning) => match reasoning {
            HarnessReasoningContentBlock::reasoningText(block) => {
                json!({"reasoningContent": {"reasoningText": {"text": block.text}}})
            }
            // Reasoning the model redacted carries no text to hand on.
            HarnessReasoningContentBlock::redactedContent(_) => {
                json!({"reasoningContent": {}})
            }
        },
    }
}

/// The tool call a `before_tool_call` / `after_tool_call` hook decides about, as the event
/// carries it.
#[derive(Debug, Clone)]
pub struct HookToolCall {
    pub tool_use_id: String,
    pub name: String,
    /// The KIND of tool it is, as `HarnessToolType` spells it: what serves the tool the
    /// call is for, which is what a policy on tool calls decides on beside its name.
    pub tool_type: String,
    /// The arguments the tool was requested with.
    pub input: Value,
}

/// Apply every hook of `event`, in the order the harness holds them, and report the
/// decision each one yielded.
///
/// EVERY hook attached to the point fires: a hook that denies does not keep the ones after
/// it from being asked, because each hook's own decision is reported, and it is the
/// presence of a deny among them ([`any_hook_denies`]) that stops the action rather than
/// the order they were asked in.
///
/// What one invocation can spend here is bounded by the model: a harness holds at most 20
/// hooks (`HarnessHooks` is `@length(max: 20)`), each waited for no longer than its target's
/// own `timeoutSeconds` (`@range(1..900)`), and the event they are handed is composed once
/// per invocation rather than once per hook.
///
/// `seq` is the invocation's own sequence value, which the `hookEventId` of each event is
/// minted from ([`hook_event_id`]).
pub async fn apply_hooks(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    hooks: &[ConfiguredHook],
    event: &str,
    context: HookEventContext<'_>,
    tool_call: Option<&HookToolCall>,
    seq: u64,
) -> Vec<AppliedHookDecision> {
    let mut applied = Vec::new();
    for (index, hook) in hooks.iter().filter(|hook| hook.event == event).enumerate() {
        let ConfiguredHookTarget::Lambda {
            arn,
            timeout,
            failure_mode,
        } = &hook.target
        else {
            // An asynchronous target decides nothing, so there is no decision to apply
            // and none is reported.
            continue;
        };
        let event_id = hook_event_id(seq, event, index);
        let payload = hook_event_payload(&event_id, hook, context, tool_call);
        let answered = ::tokio::time::timeout(
            *timeout,
            control_plane::state::invoke_lambda_tool(ctx, arn, payload, None),
        )
        .await;
        applied.push(decision_of(hook, event_id, failure_mode, answered));
    }
    applied
}

/// The decision one hook yielded, from what its target answered: the function's own
/// `decision` when it returned one of the two the model declares, and the one the target's
/// `failureMode` settles otherwise.
fn decision_of(
    hook: &ConfiguredHook,
    hook_event_id: String,
    failure_mode: &str,
    answered: Result<
        Result<control_plane::state::LambdaInvocation, String>,
        ::tokio::time::error::Elapsed,
    >,
) -> AppliedHookDecision {
    let stated = match &answered {
        Ok(Ok(invocation)) if invocation.function_error.is_none() => {
            stated_decision(&invocation.payload)
        }
        // A function that failed, an invocation that was refused and one that did not
        // answer inside its timeout are the three cases `failureMode` is documented for.
        Ok(Ok(_)) | Ok(Err(_)) | Err(_) => None,
    };
    match stated {
        Some((decision, reason)) => AppliedHookDecision {
            hook_event_id,
            name: hook.name.clone(),
            event: hook.event,
            decision,
            reason,
        },
        None => {
            ::tracing::warn!(
                hook = %hook.name,
                hook_event = %hook.event,
                failure_mode = %failure_mode,
                "a harness hook target returned no decision; the failure mode decided"
            );
            AppliedHookDecision {
                hook_event_id,
                name: hook.name.clone(),
                event: hook.event,
                decision: failure_mode_decision(failure_mode).to_string(),
                reason: Some(FAILURE_MODE_REASON.to_string()),
            }
        }
    }
}

/// The decision a hook target's response STATES, or `None` when it states none.
///
/// The response is read as the hook contract's object: its `decision` member, which has to
/// name one of the two decisions `HarnessHookDecision` declares, and its optional `reason`.
/// A value outside those two — and a response that is no object at all — states no
/// decision, which is what the target's `failureMode` then settles.
fn stated_decision(payload: &[u8]) -> Option<(String, Option<String>)> {
    let answered: Value = ::serde_json::from_slice(payload).ok()?;
    let stated = answered.get("decision")?.as_str()?;
    let decision = [HOOK_DECISION_ALLOW, HOOK_DECISION_DENY]
        .into_iter()
        .find(|declared| stated.eq_ignore_ascii_case(declared))?;
    let reason = answered
        .get("reason")
        .and_then(Value::as_str)
        .map(bounded_reason);
    Some((decision.to_string(), reason))
}

/// Which decision a `failureMode` applies: the mode names it, and `deny` is what a mode
/// this emulator cannot read means — the documented default, and the safe side of a hook
/// that did not answer.
fn failure_mode_decision(failure_mode: &str) -> &'static str {
    if failure_mode.eq_ignore_ascii_case(HOOK_DECISION_ALLOW) {
        HOOK_DECISION_ALLOW
    } else {
        HOOK_DECISION_DENY
    }
}

/// A target's own reason as a `hookEvent` carries it: at most [`MAX_REASON_LEN`] bytes of
/// it, cut on a character boundary.
fn bounded_reason(reason: &str) -> String {
    if reason.len() <= MAX_REASON_LEN {
        return reason.to_string();
    }
    let mut cut = MAX_REASON_LEN;
    while cut > 0 && !reason.is_char_boundary(cut) {
        cut -= 1;
    }
    reason[..cut].to_string()
}

/// The event one hook target is invoked with: which hook it is, which point of the loop it
/// was raised at, the invocation it belongs to, and the CONTEXT it decides on — the
/// conversation the invocation carries and, for a hook about a tool call, the tool request
/// that call is for.
///
/// Carries nothing the invocation did not: no credential of this emulator's, and nothing
/// beyond the invocation's own input and the tool request a tool hook exists to decide on.
fn hook_event_payload(
    event_id: &str,
    hook: &ConfiguredHook,
    context: HookEventContext<'_>,
    tool_call: Option<&HookToolCall>,
) -> Vec<u8> {
    let mut decided_on = json!({"messages": context.messages});
    if let (Some(members), Some(call)) = (decided_on.as_object_mut(), tool_call) {
        members.insert(TOOL_NAME_CONTEXT_MEMBER.to_string(), json!(call.name));
        members.insert(TOOL_TYPE_CONTEXT_MEMBER.to_string(), json!(call.tool_type));
        members.insert(
            TOOL_USE_ID_CONTEXT_MEMBER.to_string(),
            json!(call.tool_use_id),
        );
        members.insert(TOOL_INPUT_CONTEXT_MEMBER.to_string(), call.input.clone());
    }
    let mut payload = json!({
        "hookEventId": event_id,
        "name": hook.name,
        // The POINT of the agent loop that raised this event, as `HarnessHookEventType`
        // spells it. A target that serves several points reads it to tell which one is
        // asking, so it is carried under the one member name a hook target reads it from.
        HOOK_POINT_PAYLOAD_MEMBER: hook.event,
        "harnessArn": context.harness_arn,
        "harnessId": context.harness_id,
        "runtimeSessionId": context.runtime_session_id,
        "context": decided_on,
    });
    if let (Some(members), Some(actor_id)) = (payload.as_object_mut(), context.actor_id) {
        members.insert("actorId".to_string(), json!(actor_id));
    }
    payload.to_string().into_bytes()
}

/// The member of a hook event that names the POINT of the agent loop the event was raised
/// at, as `HarnessHookEventType` spells its value: a hook target that serves more than one
/// point branches on it, so it is what tells `before_invocation` from `before_tool_call` in
/// the event a target is handed.
///
/// The event a hook function receives is a Lambda event rather than a modelled shape, so the
/// VALUE comes from `HarnessHookEventType` while the member NAME comes from the behaviour
/// recorded for a `lambda` hook target: a function registered at the start of an invocation
/// is handed an event whose `event` member is that point's own name.
const HOOK_POINT_PAYLOAD_MEMBER: &str = "event";

/// The members of a hook event's `context` that carry the tool request a hook about a tool
/// call decides on, beside the `messages` every hook event carries: WHICH tool is being
/// proposed ([`TOOL_NAME_CONTEXT_MEMBER`]), what serves it ([`TOOL_TYPE_CONTEXT_MEMBER`], a
/// `HarnessToolType` value), the id the request was issued under
/// ([`TOOL_USE_ID_CONTEXT_MEMBER`]) and the arguments it was requested with
/// ([`TOOL_INPUT_CONTEXT_MEMBER`]) — everything a policy that allows one tool and denies
/// another needs to decide the call it is being asked about.
///
/// The event a hook function receives is a Lambda event rather than a modelled shape, so
/// these member NAMES come from the behaviour recorded for a `lambda` hook target at a tool
/// point, which is handed the proposed tool's name, type and use id under the event's
/// `context`; the VALUES are the request's own, the type being the one `HarnessToolType`
/// gives the tool the harness was configured with.
const TOOL_NAME_CONTEXT_MEMBER: &str = "toolName";
/// See [`TOOL_NAME_CONTEXT_MEMBER`].
const TOOL_TYPE_CONTEXT_MEMBER: &str = "toolType";
/// See [`TOOL_NAME_CONTEXT_MEMBER`].
const TOOL_USE_ID_CONTEXT_MEMBER: &str = "toolUseId";
/// See [`TOOL_NAME_CONTEXT_MEMBER`].
const TOOL_INPUT_CONTEXT_MEMBER: &str = "toolInput";

/// The `hookEventId` one applied decision is reported under.
///
/// `HarnessHookEventId` is a version-4 UUID (`^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-\
/// [0-9a-f]{4}-[0-9a-f]{12}$`), rendered from 16 bytes by this tree's one rendering of that
/// form ([`::service_common::uuid_from_random_bytes`]). The bytes are the invocation's own
/// sequence value, the point of the loop the event was raised at and the hook's position
/// among the hooks of that point, so two events of one invocation never agree and two
/// invocations never do either.
pub fn hook_event_id(seq: u64, event: &str, index: usize) -> String {
    let mut bytes = [0u8; 16];
    let within = u64::try_from(index).unwrap_or(u64::MAX) ^ event_discriminator(event);
    bytes[..8].copy_from_slice(&within.to_be_bytes());
    bytes[8..].copy_from_slice(&seq.to_be_bytes());
    ::service_common::uuid_from_random_bytes(bytes)
}

/// What tells the events of two different loop points of one invocation apart in
/// [`hook_event_id`]: the bytes of the point's own name.
fn event_discriminator(event: &str) -> u64 {
    event
        .bytes()
        .fold(0u64, |carried, byte| carried.rotate_left(7) ^ u64::from(byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the event a hook target is handed names the POINT of the agent loop it was
    /// raised at, for every point a hook can be attached to, beside the hook's own name.
    #[test]
    fn every_hook_event_names_the_point_it_was_raised_at() {
        let messages = json!([{"role": "user", "content": [{"text": "hello"}]}]);
        let context = HookEventContext {
            harness_arn: "arn:aws:bedrock-agentcore:us-east-1:000000000000:harness/h-0123456789",
            harness_id: "h-0123456789",
            runtime_session_id: "session",
            actor_id: None,
            messages: &messages,
        };
        for point in [
            HOOK_EVENT_BEFORE_INVOCATION,
            HOOK_EVENT_AFTER_INVOCATION,
            HOOK_EVENT_BEFORE_TOOL_CALL,
            HOOK_EVENT_AFTER_TOOL_CALL,
        ] {
            let hook = ConfiguredHook {
                name: "screen".to_string(),
                event: point,
                target: ConfiguredHookTarget::Asynchronous,
            };
            let payload = hook_event_payload("event-id", &hook, context, None);
            let handed: Value =
                ::serde_json::from_slice(&payload).expect("the event is a JSON document");
            assert_eq!(
                handed.get(HOOK_POINT_PAYLOAD_MEMBER).and_then(Value::as_str),
                Some(point),
                "case {point:?}: expected the event to name the point it was raised at, got \
                 {handed}"
            );
            assert_eq!(
                handed.get("name").and_then(Value::as_str),
                Some(hook.name.as_str()),
                "case {point:?}: expected the event to name the hook, got {handed}"
            );
        }
    }

    /// RULE: the event a hook about a TOOL CALL is handed names the tool it is being asked
    /// about — the tool's own name, the kind of tool it is and the id the request was issued
    /// under — beside the arguments it was requested with, for every kind a harness can
    /// configure a tool as.
    #[test]
    fn a_tool_hooks_event_names_the_tool_it_decides_on() {
        let messages = json!([{"role": "user", "content": [{"text": "hello"}]}]);
        let context = HookEventContext {
            harness_arn: "arn:aws:bedrock-agentcore:us-east-1:000000000000:harness/h-0123456789",
            harness_id: "h-0123456789",
            runtime_session_id: "session",
            actor_id: None,
            messages: &messages,
        };
        // Every member of `HarnessToolType` (source: the control plane's
        // `smithy_query(query="shape", shape="HarnessToolType")`), each with a tool name and
        // a request id of its own.
        let rows: Vec<(&str, &str, &str)> = vec![
            ("remote_mcp", "lookup_code", "tooluse_0000000000000001"),
            ("agentcore_browser", "open_page", "tooluse_000000000000002a"),
            ("agentcore_gateway", "charge-card", "tooluse_00000000000003e8"),
            ("inline_function", "write_note", "tooluse_000000000000ffff"),
            (
                "agentcore_code_interpreter",
                "run_cell",
                "tooluse_ffffffffffffffff",
            ),
        ];
        for (tool_type, name, tool_use_id) in rows {
            let call = HookToolCall {
                tool_use_id: tool_use_id.to_string(),
                name: name.to_string(),
                tool_type: tool_type.to_string(),
                input: json!({"station": "dock-5"}),
            };
            for point in [HOOK_EVENT_BEFORE_TOOL_CALL, HOOK_EVENT_AFTER_TOOL_CALL] {
                let hook = ConfiguredHook {
                    name: "guard".to_string(),
                    event: point,
                    target: ConfiguredHookTarget::Asynchronous,
                };
                let payload = hook_event_payload("event-id", &hook, context, Some(&call));
                let handed: Value =
                    ::serde_json::from_slice(&payload).expect("the event is a JSON document");
                let decided_on = handed.get("context").cloned().unwrap_or(Value::Null);
                let member = |name: &str| {
                    decided_on
                        .get(name)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                };
                let case = format!("{point} of a {tool_type} tool");
                assert_eq!(
                    (
                        handed
                            .get(HOOK_POINT_PAYLOAD_MEMBER)
                            .and_then(Value::as_str),
                        member(TOOL_NAME_CONTEXT_MEMBER).as_str(),
                        member(TOOL_TYPE_CONTEXT_MEMBER).as_str(),
                        member(TOOL_USE_ID_CONTEXT_MEMBER).as_str(),
                    ),
                    (Some(point), name, tool_type, tool_use_id),
                    "case {case:?}: expected the event to name the point and the tool it \
                     decides on, got {handed}"
                );
                assert_eq!(
                    decided_on.get(TOOL_INPUT_CONTEXT_MEMBER),
                    Some(&call.input),
                    "case {case:?}: expected the arguments the tool was requested with, got \
                     {decided_on}"
                );
                // The conversation stays part of what a tool hook decides on: the tool
                // request is carried BESIDE it, not instead of it.
                assert_eq!(
                    decided_on.get("messages"),
                    Some(&messages),
                    "case {case:?}: expected the conversation beside the tool request, got \
                     {decided_on}"
                );
            }
        }
    }

    /// RULE: a hook event raised at a point that decides about no tool call carries no tool
    /// in its context.
    #[test]
    fn an_invocation_hooks_event_carries_no_tool() {
        let messages = json!([{"role": "user", "content": [{"text": "hello"}]}]);
        let context = HookEventContext {
            harness_arn: "arn:aws:bedrock-agentcore:us-east-1:000000000000:harness/h-0123456789",
            harness_id: "h-0123456789",
            runtime_session_id: "session",
            actor_id: None,
            messages: &messages,
        };
        for point in [HOOK_EVENT_BEFORE_INVOCATION, HOOK_EVENT_AFTER_INVOCATION] {
            let hook = ConfiguredHook {
                name: "screen".to_string(),
                event: point,
                target: ConfiguredHookTarget::Asynchronous,
            };
            let payload = hook_event_payload("event-id", &hook, context, None);
            let handed: Value =
                ::serde_json::from_slice(&payload).expect("the event is a JSON document");
            let decided_on = handed.get("context").cloned().unwrap_or(Value::Null);
            for member in [
                TOOL_NAME_CONTEXT_MEMBER,
                TOOL_TYPE_CONTEXT_MEMBER,
                TOOL_USE_ID_CONTEXT_MEMBER,
                TOOL_INPUT_CONTEXT_MEMBER,
            ] {
                assert!(
                    decided_on.get(member).is_none(),
                    "case {point:?}: expected no {member} where there is no tool call, got \
                     {decided_on}"
                );
            }
        }
    }

    /// RULE: the decision a hook applies is the one its target STATED when the target
    /// stated one of the two the model declares, whatever case it wrote it in, and the one
    /// its `failureMode` settles for every response that states none.
    #[test]
    fn a_stated_decision_is_read_and_everything_else_is_the_failure_mode() {
        // (case, the target's response, the decision stated, the reason stated)
        let rows: Vec<(&str, &str, Option<&str>, Option<&str>)> = vec![
            ("an allow", r#"{"decision":"allow"}"#, Some("allow"), None),
            (
                "a deny with a reason",
                r#"{"decision":"deny","reason":"blocked"}"#,
                Some("deny"),
                Some("blocked"),
            ),
            (
                "a decision in another case",
                r#"{"decision":"DENY"}"#,
                Some("deny"),
                None,
            ),
            (
                "a decision outside allow and deny",
                r#"{"decision":"maybe"}"#,
                None,
                None,
            ),
            ("no decision member", r#"{"reason":"blocked"}"#, None, None),
            ("a response that is no object", r#""allow""#, None, None),
            ("a response that is not JSON", "NaN", None, None),
            ("no response at all", "", None, None),
        ];
        for (case, answered, decision, reason) in rows {
            let stated = stated_decision(answered.as_bytes());
            let read = stated
                .as_ref()
                .map(|(decision, reason)| (decision.as_str(), reason.as_deref()));
            assert_eq!(
                read,
                decision.map(|decision| (decision, reason)),
                "case {case:?}: expected {decision:?}/{reason:?}, got {stated:?}"
            );
        }
        // (case, the mode in force, the decision it applies)
        let modes: Vec<(&str, &str, &str)> = vec![
            ("the documented default", "deny", "deny"),
            ("a mode that lets the action continue", "allow", "allow"),
            ("a mode written in another case", "ALLOW", "allow"),
            ("a mode this emulator cannot read", "", "deny"),
        ];
        for (case, mode, expected) in modes {
            let applied = failure_mode_decision(mode);
            assert_eq!(
                applied, expected,
                "case {case:?}: expected {expected:?}, got {applied:?}"
            );
        }
    }

    /// RULE: every applied decision of one invocation carries a `hookEventId` of its own,
    /// in the UUID form the model declares.
    #[test]
    fn each_hook_event_id_is_a_distinct_uuid() {
        let mut minted: Vec<String> = Vec::new();
        for seq in [1u64, 2, u64::MAX] {
            for event in [HOOK_EVENT_BEFORE_INVOCATION, HOOK_EVENT_BEFORE_TOOL_CALL] {
                for index in 0..3 {
                    let id = hook_event_id(seq, event, index);
                    assert!(
                        id.len() == 36 && id.split('-').map(str::len).eq([8, 4, 4, 4, 12]),
                        "case \"seq {seq}, {event}, hook {index}\": expected the UUID form, \
                         got {id:?}"
                    );
                    assert!(
                        id.chars()
                            .all(|c| c == '-' || c.is_ascii_digit() || c.is_ascii_lowercase()),
                        "case \"seq {seq}, {event}, hook {index}\": expected lowercase \
                         hexadecimal, got {id:?}"
                    );
                    minted.push(id);
                }
            }
        }
        let mut distinct = minted.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(
            distinct.len(),
            minted.len(),
            "case \"the ids of several invocations\": expected every id to differ, got {minted:?}"
        );
    }
}
