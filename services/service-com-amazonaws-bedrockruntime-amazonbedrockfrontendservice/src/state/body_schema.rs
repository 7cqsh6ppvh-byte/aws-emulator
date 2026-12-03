// SPDX-License-Identifier: CC0-1.0

//! The JSON TYPE each member of a provider's own invoke request is declared as,
//! and the refusal a body that binds one to another type earns.
//!
//! # The rule this module implements
//!
//! `InvokeModel$body` is the invoked model's own request object, so the service
//! checks it against that provider's request SCHEMA before the inference is
//! served and names the offending member when it does not fit:
//! `ValidationException`, HTTP 400, stating the JSON Pointer of the member, the
//! type the schema declares for it and the type the body bound it to
//! ([`type_violation_message`]). It is the same validator, and the same wording,
//! that reports a member the schema REQUIRES and the body omits
//! (`super::invoke_body_violation`'s "required key [<name>] not found") and a
//! member the schema does not declare at all
//! (`super::extraneous_parameter_message`): one schema, three ways of not fitting
//! it.
//!
//! Refusing it is the point: a body whose member is of the wrong type is a
//! programming error in the caller's request assembly, and the one diagnostic
//! that locates it is the pointer in this message. A served answer would make the
//! bug look like a working call.
//!
//! The types are the PROVIDER's, from the per-family request formats in
//! "Inference request parameters and response fields for foundation models" in the
//! Amazon Bedrock User Guide — the same tables [`super::body_parameter_names`],
//! [`super::body_max_token_pointers`] and [`super::body_inference_ranges`] read
//! their own members off. A member no table here names is not type-checked: a
//! bound that was never published cannot refuse a request. The stop-sequence
//! member of each family is deliberately not among them — a provider that takes a
//! LIST of sequences accepts one sequence written as the bare string it is
//! ([`super::body_stop_sequences`]), so the two spellings are one value and
//! neither is a type violation.

use super::ModelFamily;

/// A JSON type, as a provider's request validator names it in a refusal.
///
/// The names are the ones the message carries — `JSONArray` and `JSONObject` for
/// the two containers, and the JSON scalar names for the rest — so the expected
/// and the found half of a refusal are written in one vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonType {
    Object,
    Array,
    String,
    Number,
    Boolean,
    Null,
}

impl JsonType {
    /// The type `value` IS.
    #[must_use]
    pub fn of(value: &serde_json::Value) -> Self {
        match value {
            serde_json::Value::Object(_) => Self::Object,
            serde_json::Value::Array(_) => Self::Array,
            serde_json::Value::String(_) => Self::String,
            serde_json::Value::Number(_) => Self::Number,
            serde_json::Value::Bool(_) => Self::Boolean,
            serde_json::Value::Null => Self::Null,
        }
    }

    /// The name a refusal states this type by.
    #[must_use]
    pub fn named(self) -> &'static str {
        match self {
            Self::Object => "JSONObject",
            Self::Array => "JSONArray",
            Self::String => "String",
            Self::Number => "Number",
            Self::Boolean => "Boolean",
            Self::Null => "Null",
        }
    }

    /// Whether `value` is of this type. A number bound where a number is declared
    /// fits whether it was written with a fractional part or without one, which is
    /// what the ranges in [`super::inference_bounds`] and
    /// [`super::body_inference_ranges`] then bound.
    fn admits(self, value: &serde_json::Value) -> bool {
        Self::of(value) == self
    }
}

/// One member of a provider's request object, with the JSON type that provider's
/// request format declares for it.
#[derive(Debug, Clone, Copy)]
pub struct MemberType {
    /// The JSON Pointer of the member inside the request object. A refusal states
    /// it as the pointer it is, behind the `#` that names the document root.
    pub pointer: &'static str,
    pub declared: JsonType,
}

/// One declared member.
const fn member(pointer: &'static str, declared: JsonType) -> MemberType {
    MemberType { pointer, declared }
}

/// Anthropic Claude (Messages API): a transcript of messages, the tool
/// declarations and the tool choice.
const ANTHROPIC_MEMBERS: &[MemberType] = &[
    member("/messages", JsonType::Array),
    member("/max_tokens", JsonType::Number),
    member("/temperature", JsonType::Number),
    member("/top_p", JsonType::Number),
    member("/top_k", JsonType::Number),
    member("/tools", JsonType::Array),
    member("/tool_choice", JsonType::Object),
];

/// Amazon Titan Text: the prompt and its generation configuration.
const TITAN_TEXT_MEMBERS: &[MemberType] = &[
    member("/inputText", JsonType::String),
    member("/textGenerationConfig", JsonType::Object),
    member("/textGenerationConfig/maxTokenCount", JsonType::Number),
    member("/textGenerationConfig/temperature", JsonType::Number),
    member("/textGenerationConfig/topP", JsonType::Number),
];

/// Amazon Nova: the Converse-shaped request its body is.
const NOVA_MEMBERS: &[MemberType] = &[
    member("/messages", JsonType::Array),
    member("/system", JsonType::Array),
    member("/inferenceConfig", JsonType::Object),
    member("/inferenceConfig/max_new_tokens", JsonType::Number),
    member("/inferenceConfig/maxTokens", JsonType::Number),
    member("/inferenceConfig/temperature", JsonType::Number),
    member("/inferenceConfig/topP", JsonType::Number),
    member("/inferenceConfig/topK", JsonType::Number),
    member("/toolConfig", JsonType::Object),
    member("/toolConfig/tools", JsonType::Array),
    member("/toolConfig/toolChoice", JsonType::Object),
];

/// Meta Llama: a raw prompt, optional images and the sampling parameters.
const LLAMA_MEMBERS: &[MemberType] = &[
    member("/prompt", JsonType::String),
    member("/images", JsonType::Array),
    member("/temperature", JsonType::Number),
    member("/top_p", JsonType::Number),
    member("/max_gen_len", JsonType::Number),
];

/// Mistral AI, which takes either a raw prompt or a transcript, so neither is
/// typed here and both are read by the required-member stage instead.
const MISTRAL_MEMBERS: &[MemberType] = &[
    member("/temperature", JsonType::Number),
    member("/top_p", JsonType::Number),
    member("/top_k", JsonType::Number),
    member("/max_tokens", JsonType::Number),
    member("/tools", JsonType::Array),
];

/// Cohere Command, likewise taking either a prompt or a chat message.
const COHERE_MEMBERS: &[MemberType] = &[
    member("/temperature", JsonType::Number),
    member("/p", JsonType::Number),
    member("/k", JsonType::Number),
    member("/max_tokens", JsonType::Number),
    member("/chat_history", JsonType::Array),
    member("/documents", JsonType::Array),
];

/// The OpenAI-compatible chat completions request.
const OPENAI_CHAT_MEMBERS: &[MemberType] = &[
    member("/messages", JsonType::Array),
    member("/temperature", JsonType::Number),
    member("/top_p", JsonType::Number),
    member("/tools", JsonType::Array),
];

/// The members of each family's own request object whose declared JSON type this
/// plane checks, in the order they are read — so a body wrong in two of them is
/// refused on the first, whichever call reads it.
///
/// The transcript-or-prompt member of each family comes first, since a body
/// assembled wrongly is most often wrong there, followed by the configuration
/// objects and the tool declarations.
#[must_use]
pub fn member_types(family: ModelFamily) -> &'static [MemberType] {
    match family {
        ModelFamily::AnthropicMessages => ANTHROPIC_MEMBERS,
        ModelFamily::TitanText => TITAN_TEXT_MEMBERS,
        ModelFamily::Nova => NOVA_MEMBERS,
        ModelFamily::Llama => LLAMA_MEMBERS,
        ModelFamily::Mistral => MISTRAL_MEMBERS,
        ModelFamily::CohereCommand => COHERE_MEMBERS,
        ModelFamily::OpenAiChat => OPENAI_CHAT_MEMBERS,
    }
}

/// The sentence a provider's request validator refuses a member of the wrong type
/// with.
///
/// Fixed text — `Malformed input request: `, `: expected type: `, `, found: ` and
/// the closing `, please reformat your input and try again.` — around three
/// variable parts: the pointer of the offending member, the type the schema
/// declares for it, and the type the body bound it to. The pointer is written
/// behind the `#` that names the document root, as the sibling refusals of this
/// validator write it.
#[must_use]
pub fn type_violation_message(pointer: &str, expected: JsonType, found: JsonType) -> String {
    format!(
        "Malformed input request: #{pointer}: expected type: {}, found: {}, please reformat \
         your input and try again.",
        expected.named(),
        found.named()
    )
}

/// The refusal `body` earns for the first member whose declared JSON type it does
/// not bind, or `None` when every member it carries fits `family`'s request
/// schema.
///
/// A member the body does not carry violates nothing here — whether it is
/// REQUIRED is `super::invoke_body_violation`'s question — and a member bound to
/// `null` is read as absent, which is how a provider's validator reads an
/// unbound optional member.
#[must_use]
pub fn violation(family: ModelFamily, body: &serde_json::Value) -> Option<String> {
    member_types(family).iter().find_map(|member| {
        let carried = body.pointer(member.pointer)?;
        if carried.is_null() || member.declared.admits(carried) {
            return None;
        }
        Some(type_violation_message(
            member.pointer,
            member.declared,
            JsonType::of(carried),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a member bound to a type its provider's schema does not declare is
    /// refused naming that member's pointer, the declared type and the submitted
    /// one; a member of the declared type, an absent one and one bound to null are
    /// not refused.
    #[test]
    fn a_member_of_the_wrong_type_is_refused_naming_its_pointer() {
        // (case, family, body, the refusal owed)
        let rows: Vec<(&str, ModelFamily, serde_json::Value, Option<String>)> = vec![
            (
                "a transcript bound to a string",
                ModelFamily::Nova,
                serde_json::json!({"messages": "Name a colour."}),
                Some(
                    "Malformed input request: #/messages: expected type: JSONArray, found: \
                     String, please reformat your input and try again."
                        .to_string(),
                ),
            ),
            (
                "a transcript bound to a list",
                ModelFamily::Nova,
                serde_json::json!({"messages": [{"role": "user", "content": []}]}),
                None,
            ),
            (
                "a configuration object bound to a number",
                ModelFamily::Nova,
                serde_json::json!({"messages": [], "inferenceConfig": 8}),
                Some(
                    "Malformed input request: #/inferenceConfig: expected type: JSONObject, \
                     found: Number, please reformat your input and try again."
                        .to_string(),
                ),
            ),
            (
                "a token budget bound to a string",
                ModelFamily::Nova,
                serde_json::json!({"inferenceConfig": {"maxTokens": "8"}}),
                Some(
                    "Malformed input request: #/inferenceConfig/maxTokens: expected type: \
                     Number, found: String, please reformat your input and try again."
                        .to_string(),
                ),
            ),
            (
                "another family's prompt bound to a list",
                ModelFamily::Llama,
                serde_json::json!({"prompt": ["Name a colour."]}),
                Some(
                    "Malformed input request: #/prompt: expected type: String, found: \
                     JSONArray, please reformat your input and try again."
                        .to_string(),
                ),
            ),
            (
                "a member bound to null is read as absent",
                ModelFamily::Nova,
                serde_json::json!({"messages": serde_json::Value::Null}),
                None,
            ),
            (
                "a member the schema does not type here",
                ModelFamily::Nova,
                serde_json::json!({"schemaVersion": "messages-v1"}),
                None,
            ),
            (
                "an empty body",
                ModelFamily::AnthropicMessages,
                serde_json::json!({}),
                None,
            ),
        ];
        for (case, family, body, expected) in rows {
            let actual = violation(family, &body);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
