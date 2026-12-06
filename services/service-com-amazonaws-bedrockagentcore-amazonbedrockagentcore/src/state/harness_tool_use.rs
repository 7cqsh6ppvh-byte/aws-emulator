// SPDX-License-Identifier: CC0-1.0

//! Which TOOL one turn of a harness's agent loop requests, and what it requests it with.
//!
//! A harness is configured with the tools its agent may call (`CreateHarness`'s `tools`,
//! read off the stored harness by [`super::resolve_harness`]) and with the ones it is
//! allowed to use (`allowedTools`, which an invocation may narrow). A turn that is offered
//! tools either requests one or answers in text, and `HarnessStopReason` declares
//! `tool_use` for the first of those — a turn that requested a tool and is waiting for its
//! result.
//!
//! # Which of them a turn requests
//!
//! No language model runs in this emulator ([`super::harness_invocation`]), so the choice
//! is not a model's: it is taken from the state of the CONVERSATION, exactly as this
//! emulator's inference plane takes it for a request that offers tools
//! (`…bedrockruntime…::state::tool_use_for_turn`) — a turn whose latest message answers no
//! tool request asks for the first tool the harness offers, and the turn that is handed the
//! tool's result answers in text. One rule, one place it is stated, so the harness loop and
//! the inference surface cannot disagree about when a tool is requested.
//!
//! The ARGUMENTS are the instantiation of the schema the requested tool was DECLARED with
//! (`…bedrockruntime…::state::declared_tool_arguments`), so a client reading the request's
//! `input` finds the argument object the tool's own `inputSchema` describes rather than
//! values invented for it.

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control_plane;
use service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state as runtime_state;

use crate::ops::types::{HarnessContentBlock, HarnessMessage};

/// `HarnessToolUseType` for a tool the loop requests of its caller (source:
/// `smithy_query(query="shape", shape="HarnessToolUseType")`, values
/// `tool_use | server_tool_use | mcp_tool_use`).
pub const HARNESS_TOOL_USE_TYPE: &str = "tool_use";

/// The `allowedTools` pattern that admits every tool: "* for all tools"
/// (`CreateHarnessRequest$allowedTools`).
const ALLOWED_TOOLS_WILDCARD: &str = "*";

/// One tool a harness offers its agent loop, as the loop reads it.
#[derive(Debug, Clone)]
pub struct RegisteredTool {
    /// The tool's own name, which a request for it carries. `HarnessTool$name` is
    /// optional, so a tool configured without one offers nothing a request could name.
    pub name: String,
    /// The KIND of tool it is, as `HarnessToolType` spells it (`HarnessTool$type`,
    /// `@required`): what serves the tool, which is what a policy deciding on a call to it
    /// reads beside its name.
    pub tool_type: String,
    /// The JSON Schema the tool declares its input with, when it declares one.
    pub input_schema: Option<serde_json::Value>,
}

/// The tools a stored harness offers, in the order the harness holds them.
///
/// A tool with no name of its own is not among them: a request names the tool it is for,
/// so a tool nothing can name is not requestable. An `inline_function` declares the schema
/// its input takes (`HarnessInlineFunctionConfig$inputSchema`, `@required`); the other tool
/// types carry a reference to the resource serving them and declare no schema here, so a
/// request for one carries the empty argument object.
pub fn registered_tools(
    tools: &[control_plane::ops::types_local::harness_types::HarnessTool],
) -> Vec<RegisteredTool> {
    use control_plane::ops::types_local::harness_types::HarnessToolConfiguration as Configured;
    tools
        .iter()
        .filter_map(|tool| {
            let name = tool.name.clone().filter(|name| !name.is_empty())?;
            let input_schema = match &tool.config {
                Some(Configured::inlineFunction(config)) => {
                    Some(runtime_state::document_to_json(&config.input_schema))
                }
                Some(_) | None => None,
            };
            Some(RegisteredTool {
                name,
                tool_type: tool.r#type.clone(),
                input_schema,
            })
        })
        .collect()
}

/// Whether `allowed` admits a tool named `name`.
///
/// An invocation that narrows nothing admits every tool the harness offers. A pattern is
/// matched as `allowedTools` describes them: `*` admits every tool, a `@server/tool`
/// pattern admits the tool its last segment names, and every other pattern admits the tool
/// of exactly that name.
pub fn tool_is_allowed(allowed: &[String], name: &str) -> bool {
    if allowed.is_empty() {
        return true;
    }
    allowed.iter().any(|pattern| {
        pattern == ALLOWED_TOOLS_WILDCARD
            || pattern == name
            || pattern
                .rsplit('/')
                .next()
                .is_some_and(|last| last == name && pattern.contains('/'))
    })
}

/// The tool request one turn makes, or `None` for a turn that answers in text.
#[derive(Debug, Clone)]
pub struct RequestedTool {
    /// The id this request is issued under, which a `toolResult` answering it addresses.
    pub tool_use_id: String,
    /// The tool being requested.
    pub name: String,
    /// The kind of tool it is, as the harness configured it
    /// ([`RegisteredTool::tool_type`]).
    pub tool_type: String,
    /// The arguments it is requested with: the instantiation of its declared schema.
    pub input: ::aws_smithy_types::Document,
}

impl RequestedTool {
    /// The request's arguments as JSON, for the hook event that decides about the call and
    /// for the delta the stream carries them in.
    pub fn input_json(&self) -> serde_json::Value {
        runtime_state::document_to_json(&self.input)
    }
}

/// The tool this turn requests: the first tool the harness offers and the invocation
/// allows, for a conversation whose latest turn does not already answer a tool request.
///
/// `seq` is the invocation's own sequence value, which the `toolUseId` is minted from.
pub fn tool_request_for_turn(
    tools: &[RegisteredTool],
    allowed: &[String],
    messages: &[HarnessMessage],
    seq: u64,
) -> Option<RequestedTool> {
    if latest_turn_answers_a_tool_request(messages) {
        return None;
    }
    let tool = tools
        .iter()
        .find(|tool| tool_is_allowed(allowed, &tool.name))?;
    let input = match &tool.input_schema {
        Some(schema) => runtime_state::declared_tool_arguments(schema),
        None => runtime_state::declared_tool_arguments(&serde_json::json!({"type": "object"})),
    };
    Some(RequestedTool {
        tool_use_id: mint_tool_use_id(seq),
        name: tool.name.clone(),
        tool_type: tool.tool_type.clone(),
        input,
    })
}

/// Whether the conversation's latest turn ANSWERS a tool request: a message carrying a
/// `toolResult` block is the result of a request a previous turn made, so the turn that is
/// handed it has what it asked for and answers in text.
pub fn latest_turn_answers_a_tool_request(messages: &[HarnessMessage]) -> bool {
    messages.last().is_some_and(|message| {
        message
            .content
            .iter()
            .any(|block| matches!(block, HarnessContentBlock::toolResult(_)))
    })
}

/// The id a tool request is issued under.
///
/// `HarnessToolUseId` is `@length(1..64)` `@pattern(^[a-zA-Z0-9_-]+$)`, so the id is the
/// prefix every tool request of this emulator carries followed by the invocation's own
/// sequence value in hexadecimal — minted here, which is what lets a `toolResult` be
/// checked against a request this service really issued.
fn mint_tool_use_id(seq: u64) -> String {
    format!("tooluse_{seq:016x}")
}

/// `HarnessToolUseStatus` for a tool call that produced no result of the tool's own
/// (source: `smithy_query(query="shape", shape="HarnessToolUseStatus")`, values
/// `success | error`).
pub const HARNESS_TOOL_RESULT_STATUS_ERROR: &str = "error";

/// The tool RESULT the agent loop itself feeds back for a proposed call that was NOT
/// carried out.
///
/// A proposed tool call that a hook of the call denies is not dropped: the loop owes the
/// model a result for every request it made, so it synthesises this one for the id the
/// request was issued under and continues ([`crate::ops::invoke_harness`]). It reports what
/// really happened — that the tool was not invoked, and what withheld it — and never a
/// value invented for the tool's own output.
#[derive(Debug, Clone)]
pub struct SkippedToolResult {
    /// The request this result answers: the `toolUseId` the loop issued it under.
    pub tool_use_id: String,
    /// How the call ended, as `HarnessToolUseStatus` spells it: nothing ran, so the call
    /// produced no successful result.
    pub status: String,
    /// The text of the result: that the tool was not invoked, and what withheld it.
    pub text: String,
}

/// The result the loop feeds back for `tool` when the decisions `applied` to the call
/// include a deny.
///
/// The text names the tool the request was for and every hook that denied it, so a model
/// handed this result learns the call was refused rather than that it returned nothing.
pub fn skipped_tool_result(
    tool: &RequestedTool,
    applied: &[super::AppliedHookDecision],
) -> SkippedToolResult {
    let denied_by: Vec<&super::AppliedHookDecision> = applied
        .iter()
        .filter(|decision| decision.denies())
        .collect();
    let named = denied_by
        .iter()
        .map(|decision| format!("{:?}", decision.name))
        .collect::<Vec<String>>()
        .join(", ");
    let withheld = match denied_by.split_first() {
        Some((first, [])) => {
            format!("the {} hook {named} denied the call", first.event)
        }
        Some((first, _)) => format!("the {} hooks {named} denied the call", first.event),
        // Composed only for a call something denied, so there is always at least one; a
        // caller that asks otherwise gets the fact and no invented denier.
        None => "the call was not carried out".to_string(),
    };
    SkippedToolResult {
        tool_use_id: tool.tool_use_id.clone(),
        status: HARNESS_TOOL_RESULT_STATUS_ERROR.to_string(),
        text: format!("The tool {:?} was not invoked: {withheld}.", tool.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str) -> RegisteredTool {
        RegisteredTool {
            name: name.to_string(),
            tool_type: "inline_function".to_string(),
            input_schema: None,
        }
    }

    fn message(role: &str, blocks: Vec<HarnessContentBlock>) -> HarnessMessage {
        HarnessMessage {
            role: role.to_string(),
            content: blocks,
        }
    }

    /// One row of the table below: the case, the tools the invocation allows, the
    /// conversation it carries and the tool the turn is expected to request.
    type Row = (&'static str, Vec<String>, Vec<HarnessMessage>, Option<&'static str>);

    /// RULE: a turn whose latest message answers no tool request asks for the first tool
    /// the harness offers and the invocation allows; the turn handed a tool result asks
    /// for none.
    #[test]
    fn the_turn_requests_the_first_offered_tool_until_a_result_answers_it() {
        let offered = vec![tool("lookup_code"), tool("write_note")];
        let rows: Vec<Row> = vec![
            (
                "a first turn with nothing narrowed",
                Vec::new(),
                vec![message(
                    "user",
                    vec![HarnessContentBlock::Text("look it up".to_string())],
                )],
                Some("lookup_code"),
            ),
            (
                "a wildcard",
                vec!["*".to_string()],
                vec![message(
                    "user",
                    vec![HarnessContentBlock::Text("look it up".to_string())],
                )],
                Some("lookup_code"),
            ),
            (
                "a narrowing that names the second tool",
                vec!["write_note".to_string()],
                vec![message(
                    "user",
                    vec![HarnessContentBlock::Text("note it".to_string())],
                )],
                Some("write_note"),
            ),
            (
                "a narrowing that names a tool of a server",
                vec!["@notes/write_note".to_string()],
                vec![message(
                    "user",
                    vec![HarnessContentBlock::Text("note it".to_string())],
                )],
                Some("write_note"),
            ),
            (
                "a narrowing that admits no offered tool",
                vec!["other_tool".to_string()],
                vec![message(
                    "user",
                    vec![HarnessContentBlock::Text("look it up".to_string())],
                )],
                None,
            ),
            (
                "a conversation whose latest turn answers a tool request",
                Vec::new(),
                vec![
                    message(
                        "user",
                        vec![HarnessContentBlock::Text("look it up".to_string())],
                    ),
                    message(
                        "user",
                        vec![HarnessContentBlock::toolResult(
                            crate::ops::types::HarnessToolResultBlock {
                                tool_use_id: "tooluse_0000000000000001".to_string(),
                                content: vec![
                                    crate::ops::types::HarnessToolResultContentBlock::Text(
                                        "42".to_string(),
                                    ),
                                ],
                                status: None,
                                r#type: None,
                            },
                        )],
                    ),
                ],
                None,
            ),
        ];
        for (case, allowed, messages, expected) in rows {
            let requested = tool_request_for_turn(&offered, &allowed, &messages, 7);
            assert_eq!(
                requested.as_ref().map(|tool| tool.name.as_str()),
                expected,
                "case {case:?}: expected {expected:?}, got {requested:?}"
            );
        }
    }

    /// RULE: a harness that offers no tool at all has none to request.
    #[test]
    fn a_harness_with_no_tools_requests_none() {
        let requested = tool_request_for_turn(&[], &[], &[], 1);
        assert!(
            requested.is_none(),
            "case \"a harness with no tools\": expected no tool request, got {requested:?}"
        );
    }

    /// RULE: the result the loop feeds back for a denied call answers the request it was
    /// composed for — the same `toolUseId`, the status of a call that produced nothing of
    /// the tool's own — and states the tool that was not invoked and every hook that
    /// withheld it, whatever the decisions around them were.
    #[test]
    fn the_result_fed_back_answers_the_request_it_was_denied_for() {
        let requested = RequestedTool {
            tool_use_id: "tooluse_000000000000002a".to_string(),
            name: "lookup_code".to_string(),
            tool_type: "inline_function".to_string(),
            input: ::aws_smithy_types::Document::Object(Default::default()),
        };
        let decision = |name: &str, decision: &str| super::super::AppliedHookDecision {
            hook_event_id: format!("{name}-id"),
            name: name.to_string(),
            event: super::super::HOOK_EVENT_BEFORE_TOOL_CALL,
            decision: decision.to_string(),
            reason: None,
        };
        // One row per shape the decisions of one point can take around a deny.
        let rows: Vec<(&str, Vec<super::super::AppliedHookDecision>, Vec<&str>)> = vec![
            (
                "one hook denying",
                vec![decision("guard", "deny")],
                vec!["guard"],
            ),
            (
                "a deny among allows",
                vec![
                    decision("first", "allow"),
                    decision("second", "deny"),
                    decision("third", "allow"),
                ],
                vec!["second"],
            ),
            (
                "two hooks denying the one call",
                vec![decision("first", "deny"), decision("second", "deny")],
                vec!["first", "second"],
            ),
        ];
        for (case, applied, deniers) in rows {
            let result = skipped_tool_result(&requested, &applied);
            assert_eq!(
                (result.tool_use_id.as_str(), result.status.as_str()),
                (
                    requested.tool_use_id.as_str(),
                    HARNESS_TOOL_RESULT_STATUS_ERROR
                ),
                "case {case:?}: expected the result to answer the request under its own id, \
                 got {result:?}"
            );
            assert!(
                result.text.contains(&requested.name),
                "case {case:?}: expected the result to name the tool, got {:?}",
                result.text
            );
            assert!(
                result.text.contains(super::super::HOOK_EVENT_BEFORE_TOOL_CALL),
                "case {case:?}: expected the result to name the point the denial came from, \
                 got {:?}",
                result.text
            );
            for denier in &deniers {
                assert!(
                    result.text.contains(denier),
                    "case {case:?}: expected the result to name the hook {denier:?}, got {:?}",
                    result.text
                );
            }
            for allowed in applied
                .iter()
                .filter(|applied| !applied.denies())
                .map(|applied| applied.name.as_str())
            {
                assert!(
                    !result.text.contains(allowed),
                    "case {case:?}: expected only the hooks that denied the call to be named, \
                     got {:?}",
                    result.text
                );
            }
        }
    }

    /// RULE: the KIND the harness configured a tool as is what the loop reads for it, for
    /// every kind the model declares, and the request the turn makes carries that kind.
    #[test]
    fn the_kind_a_tool_is_configured_as_is_what_the_loop_reads() {
        use control_plane::ops::types_local::harness_types::{
            HarnessAgentCoreBrowserConfig, HarnessAgentCoreCodeInterpreterConfig,
            HarnessAgentCoreGatewayConfig, HarnessInlineFunctionConfig, HarnessRemoteMcpConfig,
            HarnessTool, HarnessToolConfiguration,
        };
        // Every member of `HarnessToolType` (source: the control plane's
        // `smithy_query(query="shape", shape="HarnessToolType")`), each configured the way
        // `HarnessToolConfiguration` configures that kind.
        let rows: Vec<(&str, Option<HarnessToolConfiguration>)> = vec![
            (
                "remote_mcp",
                Some(HarnessToolConfiguration::remoteMcp(HarnessRemoteMcpConfig {
                    url: "https://mcp.example.test/mcp".to_string(),
                    headers: None,
                    outbound_auth: None,
                })),
            ),
            (
                "agentcore_browser",
                Some(HarnessToolConfiguration::agentCoreBrowser(
                    HarnessAgentCoreBrowserConfig::default(),
                )),
            ),
            (
                "agentcore_gateway",
                Some(HarnessToolConfiguration::agentCoreGateway(
                    HarnessAgentCoreGatewayConfig::default(),
                )),
            ),
            (
                "inline_function",
                Some(HarnessToolConfiguration::inlineFunction(
                    HarnessInlineFunctionConfig {
                        description: "look up a station code".to_string(),
                        input_schema: ::aws_smithy_types::Document::Object(Default::default()),
                    },
                )),
            ),
            (
                "agentcore_code_interpreter",
                Some(HarnessToolConfiguration::agentCoreCodeInterpreter(
                    HarnessAgentCoreCodeInterpreterConfig::default(),
                )),
            ),
            // A tool the harness configured with no configuration at all is still of the
            // kind it declared: the kind is `HarnessTool$type`, which is `@required`.
            ("inline_function", None),
        ];
        for (tool_type, config) in rows {
            let configured = vec![HarnessTool {
                r#type: tool_type.to_string(),
                name: Some("lookup_code".to_string()),
                config,
            }];
            let registered = registered_tools(&configured);
            assert_eq!(
                registered
                    .first()
                    .map(|tool| (tool.name.as_str(), tool.tool_type.as_str())),
                Some(("lookup_code", tool_type)),
                "case {tool_type:?}: expected the configured kind to be read, got {registered:?}"
            );
            let messages = vec![message(
                "user",
                vec![HarnessContentBlock::Text("look it up".to_string())],
            )];
            let requested = tool_request_for_turn(&registered, &[], &messages, 3);
            assert_eq!(
                requested
                    .as_ref()
                    .map(|tool| (tool.name.as_str(), tool.tool_type.as_str())),
                Some(("lookup_code", tool_type)),
                "case {tool_type:?}: expected the request to carry the tool's kind, got \
                 {requested:?}"
            );
        }
    }
}
