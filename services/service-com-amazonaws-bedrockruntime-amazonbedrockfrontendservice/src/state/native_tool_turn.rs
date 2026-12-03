// SPDX-License-Identifier: CC0-1.0

//! The tool request a NATIVE invoke body's own `toolConfig` obliges a turn to
//! make, and when such a turn cannot be completed at all.
//!
//! # The rules this module implements
//!
//! A request that offers tools is answered with a TOOL REQUEST rather than with
//! text, and the turn ends on the tool-use stop reason — that is how a client
//! learns it must run the tool and hand a `toolResult` back. The Converse APIs
//! read that decision off their modelled `toolConfig`
//! ([`super::tool_use_turn`] and
//! `super::ComAmazonawsBedrockruntimeAmazonbedrockfrontendserviceState::tool_use_for_turn`);
//! a native invoke body of a Converse-SHAPED family carries the same
//! configuration in its own JSON, so the same decision is made from it here and
//! the two surfaces cannot answer one request two ways.
//!
//! The second rule is what happens when the turn CANNOT be made: a tool request
//! is a structured sequence the model has to produce whole, so a generation
//! budget too small to carry it leaves the turn unfinishable — and a streaming
//! surface, whose response has already begun, ends its event stream with
//! `modelStreamErrorException` carrying [`UNFINISHABLE_TOOL_TURN_MESSAGE`] rather
//! than finishing a turn whose tool request was never completed. The exception is
//! a member of the streaming output unions alone
//! (`smithy_query(query="shape",shape="ConverseStreamOutput,ResponseStream")`),
//! which is why only those surfaces report it, and the transport status stays 200
//! because the frame is in-band.
//!
//! No language model runs in this emulator, so nothing here judges whether a
//! prompt NEEDS a tool: which tool is requested follows from the configuration and
//! the conversation exactly as it does on the Converse surfaces, and the arguments
//! are the instantiation of the schema the tool was DECLARED with
//! ([`super::declared_tool_arguments`]).

/// What Amazon Bedrock ends a stream with when the tool sequence the turn had to
/// produce was not completed. Entirely fixed text: it names no tool and no budget,
/// so nothing of the request leaks into it.
pub const UNFINISHABLE_TOOL_TURN_MESSAGE: &str = "Model produced invalid sequence as part of \
                                                  ToolUse. Please refer to the model tool use \
                                                  troubleshooting guide.";

/// One tool request a native-body turn makes: the id it was issued under, the tool
/// it names and the argument document it carries.
#[derive(Debug, Clone)]
pub struct NativeToolUse {
    pub tool_use_id: String,
    pub name: String,
    pub input: serde_json::Value,
}

impl NativeToolUse {
    /// The tool request as the Converse-shaped response envelope and the streaming
    /// events carry it.
    #[must_use]
    pub fn as_content_block(&self) -> serde_json::Value {
        serde_json::json!({
            "toolUse": {
                "toolUseId": self.tool_use_id,
                "name": self.name,
                "input": self.input,
            },
        })
    }

    /// The tokens this request is charged as the turn's output: the same measure a
    /// modelled `toolUse` content block is counted by
    /// (`super::content_block_tokens`) — the tool's name and its argument
    /// document — so a tool request costs the same whichever surface serves it.
    #[must_use]
    pub fn output_tokens(&self) -> u32 {
        super::count_text_tokens(&self.name)
            .saturating_add(super::count_text_tokens(&self.input_text()))
    }

    /// The argument document, as the one JSON text a streaming surface delivers in
    /// the increments of the tool-request block.
    #[must_use]
    pub fn input_text(&self) -> String {
        self.input.to_string()
    }
}

/// The member a Converse-shaped request carries its tool configuration under.
pub const TOOL_CONFIG_MEMBER: &str = "toolConfig";

/// Whether `family`'s own request declares the Converse-shaped tool configuration
/// this module reads.
///
/// Read off the one table of each family's declared request members
/// ([`super::body_parameter_names`]), so a family whose provider publishes its
/// tool protocol under other names (Anthropic Claude's `tools` and `tool_choice`,
/// with its own `tool_use` content blocks) is not read as if it published this
/// one, and a family the table grows a `toolConfig` for needs no change here.
#[must_use]
pub fn carries_tool_config(family: super::ModelFamily) -> bool {
    super::body_parameter_names(family).contains(&TOOL_CONFIG_MEMBER)
}

/// Which tool a native body's `toolConfig` obliges this turn to request, or `None`
/// when the turn answers in text instead.
///
/// The configuration is read exactly as the modelled one is: `toolChoice.tool`
/// obliges the named tool, `toolChoice.any` obliges some tool, and `auto` — the
/// default, and what a body carrying no choice gets — leaves it to the state of the
/// conversation, so a turn whose latest message answers no tool request asks for
/// the first tool offered and the turn handed a `toolResult` answers in text.
///
/// A choice naming a tool the body does not offer obliges nothing: the request is
/// refused for it by the provider's own schema stage rather than answered with a
/// tool that was never declared.
#[must_use]
pub fn requested_tool(body: &serde_json::Value) -> Option<String> {
    let config = body.get("toolConfig")?;
    let offered: Vec<&str> = config
        .get("tools")
        .and_then(serde_json::Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool.pointer("/toolSpec/name").and_then(serde_json::Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let choice = config.get("toolChoice");
    if let Some(named) = choice
        .and_then(|choice| choice.pointer("/tool/name"))
        .and_then(serde_json::Value::as_str)
    {
        return offered
            .contains(&named)
            .then(|| named.to_string());
    }
    if choice.is_some_and(|choice| choice.get("any").is_some()) {
        return offered.first().map(|name| (*name).to_string());
    }
    // `auto`, and a body that states no choice at all.
    if latest_turn_answers_a_tool_request(body) {
        return None;
    }
    offered.first().map(|name| (*name).to_string())
}

/// The argument document the tool `name` is requested with: the instantiation of
/// the `inputSchema` that tool was declared with in this very body, through the one
/// projection every tool request of this emulator instantiates a schema with.
#[must_use]
pub fn requested_arguments(body: &serde_json::Value, name: &str) -> serde_json::Value {
    let declared = body
        .pointer("/toolConfig/tools")
        .and_then(serde_json::Value::as_array)
        .and_then(|tools| {
            tools.iter().find_map(|tool| {
                let spec = tool.get("toolSpec")?;
                if spec.get("name").and_then(serde_json::Value::as_str) != Some(name) {
                    return None;
                }
                spec.pointer("/inputSchema/json")
            })
        });
    match declared {
        Some(schema) => super::document_to_json(&super::declared_tool_arguments(schema)),
        None => serde_json::Value::Object(serde_json::Map::new()),
    }
}

/// Whether the body's latest turn is one that has already answered a tool request:
/// a message carrying at least one `toolResult` content block.
///
/// The native counterpart of [`super::tool_use_turn::latest_turn_answers_a_tool_request`],
/// and the same rule: only the LATEST turn counts, because the turn in front of the
/// model is the one this answer is for.
fn latest_turn_answers_a_tool_request(body: &serde_json::Value) -> bool {
    body.get("messages")
        .and_then(serde_json::Value::as_array)
        .and_then(|messages| messages.last())
        .and_then(|message| message.get("content"))
        .and_then(serde_json::Value::as_array)
        .is_some_and(|content| content.iter().any(|block| block.get("toolResult").is_some()))
}

/// Whether a tool request of `output_tokens` tokens fits the generation budget
/// `max_output_tokens` the request allowed.
///
/// A tool request is produced whole or not at all — half a `toolUse` block names no
/// call a client could make — so a budget smaller than the request is a turn that
/// cannot be completed, which is what [`UNFINISHABLE_TOOL_TURN_MESSAGE`] reports. A
/// budget that fits it exactly is enough.
#[must_use]
pub fn fits_budget(output_tokens: u32, max_output_tokens: u32) -> bool {
    output_tokens <= max_output_tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A native body offering one tool, with the choice given.
    fn body(choice: serde_json::Value, latest_answers_a_tool: bool) -> serde_json::Value {
        let content = if latest_answers_a_tool {
            serde_json::json!([{"toolResult": {"toolUseId": "tooluse_1", "content": []}}])
        } else {
            serde_json::json!([{"text": "Which station is nearest?"}])
        };
        serde_json::json!({
            "messages": [{"role": "user", "content": content}],
            "toolConfig": {
                "tools": [{"toolSpec": {
                    "name": "find_station",
                    "inputSchema": {"json": {
                        "type": "object",
                        "properties": {"city": {"type": "string"}},
                        "required": ["city"],
                    }},
                }}],
                "toolChoice": choice,
            },
        })
    }

    /// RULE: the tool a native body's own `toolChoice` obliges is the one requested,
    /// an `auto` choice follows the conversation, and a choice naming a tool the body
    /// does not offer obliges nothing.
    #[test]
    fn the_tool_a_native_body_obliges_is_read_from_its_own_configuration() {
        // (case, the choice, whether the latest turn answers a tool request, the tool owed)
        let rows: Vec<(&str, serde_json::Value, bool, Option<&str>)> = vec![
            (
                "a choice naming the offered tool",
                serde_json::json!({"tool": {"name": "find_station"}}),
                false,
                Some("find_station"),
            ),
            (
                "a choice naming a tool the body does not offer",
                serde_json::json!({"tool": {"name": "find_platform"}}),
                false,
                None,
            ),
            (
                "any tool",
                serde_json::json!({"any": {}}),
                false,
                Some("find_station"),
            ),
            (
                "auto, with the tool not yet called",
                serde_json::json!({"auto": {}}),
                false,
                Some("find_station"),
            ),
            (
                "auto, with the result already in hand",
                serde_json::json!({"auto": {}}),
                true,
                None,
            ),
        ];
        for (case, choice, answered, expected) in rows {
            let actual = requested_tool(&body(choice, answered));
            assert_eq!(
                actual.as_deref(),
                expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }

        let none = requested_tool(&serde_json::json!({"messages": []}));
        assert!(
            none.is_none(),
            "case \"a body offering no tools\": expected no tool request, got {none:?}"
        );
    }

    /// RULE: the arguments a tool is requested with are the instantiation of the
    /// schema that tool was declared with in the body.
    #[test]
    fn the_arguments_instantiate_the_declared_schema() {
        let arguments = requested_arguments(
            &body(serde_json::json!({"any": {}}), false),
            "find_station",
        );
        assert!(
            arguments.get("city").and_then(serde_json::Value::as_str).is_some(),
            "case \"a declared string property\": expected the required property of the declared \
             schema, got {arguments}"
        );
        let undeclared = requested_arguments(
            &body(serde_json::json!({"any": {}}), false),
            "find_platform",
        );
        assert_eq!(
            undeclared,
            serde_json::json!({}),
            "case \"a tool the body does not declare\": expected no arguments, got {undeclared}"
        );
    }

    /// RULE: a tool request fits a budget as large as itself and not a smaller one.
    #[test]
    fn a_tool_request_fits_a_budget_as_large_as_itself() {
        // (case, the tokens of the request, the budget, whether it fits)
        let rows = [
            ("a budget larger than the request", 12u32, 64u32, true),
            ("a budget exactly the size of the request", 12, 12, true),
            ("a budget one token short", 12, 11, false),
            ("no budget at all", 12, 0, false),
        ];
        for (case, tokens, budget, expected) in rows {
            let actual = fits_budget(tokens, budget);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected fits={expected}, got {actual}"
            );
        }
    }
}
