// SPDX-License-Identifier: CC0-1.0

//! Every refusal both invoke surfaces make, in the order they make them — and, for an
//! invocation that turns a GUARDRAIL on, the format that invocation's own input has to
//! be in before the guardrail it names is looked for.
//!
//! `InvokeModel` and `InvokeModelWithResponseStream` take the SAME request
//! ([`InvokeRequest`]), so the order lives here once and both surfaces read it.
//!
//! # The guardrail-enabled input format
//!
//! A guardrail READS the request's input before the model is reached: it evaluates the
//! text the request submits, and it can only do that over an input in the form a
//! guardrail-enabled invocation requires. So a request that turns a guardrail on is
//! answered on its own input FIRST — before the guardrail reference is resolved against
//! what this account holds, and before the revision that reference selects — in the one
//! sentence the service states that class in
//! ([`GUARDRAIL_REFERENCE_FORMAT_MESSAGE`], entirely fixed text, naming nothing of the
//! request).
//!
//! What that form is, is [`guardrail_enabled_input_violation`]: the invoked provider's
//! own request object, carrying text to guard, with the marking a body that asks for
//! SELECTIVE guarding has to carry. A request whose input IS in that form is answered on
//! the guardrail it named, in the order that reference is read: a value addressing no
//! guardrail at all, then a reference naming no revision, then the revision this account
//! does not hold.

use super::*;

/// The request both invoke surfaces take, as the validation stage reads it.
///
/// Carried as one value because the two surfaces take the SAME request — their
/// shapes differ only in which header `accept` binds — so there is one thing to
/// pass and one order to read it in.
#[derive(Debug, Clone, Copy)]
pub struct InvokeRequest<'r> {
    /// The MIME type of the body, as the request declared it.
    pub content_type: Option<&'r str>,
    /// The MIME type the caller asked the answer in.
    pub accept: Option<&'r str>,
    /// The invoked provider's own request object.
    pub body: &'r [u8],
    /// The guardrail this invocation is to apply, where the request named one.
    pub guardrail_identifier: Option<&'r str>,
    /// The revision of that guardrail the request selected.
    pub guardrail_version: Option<&'r str>,
}

/// The member a body that asks for SELECTIVE guarding marks the content to guard with.
///
/// A guardrail-enabled invocation either guards the whole input or only the parts the
/// body marked: the marking is an inline configuration naming a tag suffix
/// ([`INLINE_GUARDRAIL_CONFIG_FIELD`]'s `tagSuffix`, "Use tags to selectively evaluate
/// content" in the Amazon Bedrock User Guide) plus the tags themselves around the text,
/// spelled [`GUARD_CONTENT_TAG_PREFIX`]`<suffix>`.
const TAG_SUFFIX_MEMBER: &str = "tagSuffix";

/// The opening of the tag a body marks content to guard with, before the suffix its
/// inline configuration named: `<amazon-bedrock-guardrails-guardContent_<suffix>>`.
const GUARD_CONTENT_TAG_PREFIX: &str = "<amazon-bedrock-guardrails-guardContent_";

/// Whether the input of a guardrail-ENABLED invocation is NOT in the format such an
/// invocation requires — the one question that refusal answers, so `true` carries no
/// wording of its own ([`GUARDRAIL_REFERENCE_FORMAT_MESSAGE`] is the whole sentence).
///
/// A guardrail evaluates the TEXT the request submits, out of the invoked provider's own
/// request object, so three things have to hold of the body, and none of them is about
/// the guardrail the request named:
///
/// 1. it is a request object of the invoked model's family at all — parseable JSON, an
///    object, binding the members that family's documented request format requires and
///    binding each of them to the JSON type that format declares
///    ([`invoke_body_violation`], [`body_schema::violation`]);
/// 2. it carries text to guard: a body whose input is images, documents or nothing at
///    all submits nothing a guardrail can read ([`super::prompt_text_pieces_of_json`] is
///    the one reader of the members a body carries prompt text under);
/// 3. where it asks for SELECTIVE guarding, the marking that selects the content is
///    there: an inline configuration naming a [`TAG_SUFFIX_MEMBER`] and text carrying
///    the matching [`GUARD_CONTENT_TAG_PREFIX`] tag, since a guardrail asked to evaluate
///    the marked content alone has nothing to evaluate without it.
///
/// `parsed` is the body already decoded, which the caller holds because the stages after
/// this one read it too.
#[must_use]
pub fn guardrail_enabled_input_violation(
    family: ModelFamily,
    body: &[u8],
    parsed: Option<&serde_json::Value>,
) -> bool {
    if invoke_body_violation(family, body).is_some() {
        return true;
    }
    let Some(parsed) = parsed else {
        return true;
    };
    if body_schema::violation(family, parsed).is_some() {
        return true;
    }
    let pieces = super::prompt_text_pieces_of_json(parsed);
    if pieces.iter().all(|piece| piece.trim().is_empty()) {
        return true;
    }
    match tag_suffix(parsed) {
        // No inline configuration, or one that marks nothing: the whole input is
        // guarded, which needs no marking.
        None => false,
        Some(suffix) => {
            let opening = format!("{GUARD_CONTENT_TAG_PREFIX}{suffix}>");
            !pieces.iter().any(|piece| piece.contains(&opening))
        }
    }
}

/// The tag suffix the body's inline guardrail configuration marks the content to guard
/// with, or `None` when it carries no such configuration or asks for no marking.
fn tag_suffix(parsed: &serde_json::Value) -> Option<&str> {
    parsed
        .get(INLINE_GUARDRAIL_CONFIG_FIELD)?
        .get(TAG_SUFFIX_MEMBER)?
        .as_str()
        .filter(|suffix| !suffix.is_empty())
}

/// Every refusal both invoke surfaces make, in the order they make them.
///
/// `InvokeModel` and `InvokeModelWithResponseStream` take the SAME request
/// ([`InvokeRequest`]), so they refuse the same requests for the same reasons, and
/// both call this. `Err` carries the sentence the caller answers with its own
/// modelled `ValidationException` (400).
///
/// `model` is the model the identifier resolved to, whose family and published
/// bounds the body is read against, and `holds_guardrail` answers whether this
/// account holds the guardrail a reference names — the state lookup that tells a
/// guardrail this account does not hold from a value that addresses no guardrail
/// at all.
pub fn validate_invoke_request(
    model: &ModelEntry,
    family: ModelFamily,
    request: InvokeRequest<'_>,
    holds_guardrail: impl Fn(&str) -> bool,
) -> Result<(), String> {
    let InvokeRequest {
        content_type,
        accept,
        body,
        guardrail_identifier,
        guardrail_version,
    } = request;
    // "You must provide the body in JSON format", and the response is in the
    // format the `accept` header asks for, whose only documented value is
    // `application/json` (its default).
    if let Some(content_type) = content_type {
        if mime_essence(content_type) != JSON_MIME {
            return Err(INVALID_CONTENT_TYPE_MESSAGE.to_string());
        }
    }
    if let Some(accept) = accept {
        let essence = mime_essence(accept);
        if essence != JSON_MIME && essence != "*/*" {
            return Err(INVALID_ACCEPT_MESSAGE.to_string());
        }
    }
    if body.is_empty() {
        return Err("The request body must contain the prompt and inference parameters.".to_string());
    }
    // The body, decoded ONCE: the guardrail rule below and the inference-parameter
    // ranges further down both read it, so no request is parsed twice.
    let parsed = serde_json::from_slice::<serde_json::Value>(body).ok();

    // The three guardrail combinations the model documents as errors. The
    // second one ("you enable the guardrail but the contentType isn't
    // application/json") is already refused above, for guarded and unguarded
    // requests alike.
    let guardrail_identifier = guardrail_identifier.filter(|value| !value.is_empty());
    let guardrail_version = guardrail_version.filter(|value| !value.is_empty());
    // An empty header value names no guardrail — the member's own `@pattern`
    // (`smithy_query(query="shape",shape="GuardrailIdentifier")`) admits the empty
    // string — so an unguarded request drops out of all of this.
    if let Some(identifier) = guardrail_identifier {
        // A request that turns a guardrail ON is answered on its own INPUT first: the
        // guardrail reads that input before the model is reached, so an input outside
        // the format a guardrail-enabled invocation requires is refused in the
        // service's one sentence for that class — before anything about the guardrail
        // itself, none of which the input's format depends on (see this module's docs).
        if guardrail_enabled_input_violation(family, body, parsed.as_ref()) {
            return Err(GUARDRAIL_REFERENCE_FORMAT_MESSAGE.to_string());
        }
        // Then the reference, READ before it is looked for: the header's `@pattern`
        // admits far more than a guardrail reference — a guardrail's NAME, for one —
        // so a value that addresses no guardrail at all is refused on the identifier
        // ([`INVALID_GUARDRAIL_IDENTIFIER_MESSAGE`]) whatever else the request says.
        if !reads_as_guardrail_identifier(identifier) {
            return Err(INVALID_GUARDRAIL_IDENTIFIER_MESSAGE.to_string());
        }
        // A reference that DOES address a guardrail states which revision of it
        // applies: a guardrail turned on without the version that selects one is an
        // incomplete guardrail input, answered in the same fixed sentence as every
        // other guardrail-enabled input this service cannot read — it states no
        // wording of its own for it. Read before the guardrail is looked for, because
        // what is looked for is a revision and this request names none.
        if guardrail_version.is_none() {
            return Err(GUARDRAIL_REFERENCE_FORMAT_MESSAGE.to_string());
        }
        // And last, whether this account holds the guardrail that complete reference
        // addresses: a failed lookup, not a malformed value, so it is refused on the
        // identifier.
        if !holds_guardrail(identifier) {
            return Err(INVALID_GUARDRAIL_IDENTIFIER_MESSAGE.to_string());
        }
    }
    if guardrail_identifier.is_none()
        && parsed
            .as_ref()
            .is_some_and(|value| value.get(INLINE_GUARDRAIL_CONFIG_FIELD).is_some())
    {
        return Err(format!(
            "guardrailIdentifier must be specified when the request body contains \
             {INLINE_GUARDRAIL_CONFIG_FIELD}."
        ));
    }

    // The body is model-specific, so the model's own family is what says
    // whether it can be read: a body that is not a JSON object, or that omits a
    // member the family's documented request schema requires, is refused naming
    // the violation.
    if let Some(message) = invoke_body_violation(family, body) {
        return Err(message);
    }
    // The members that body DOES carry, against the JSON type the family's request
    // schema declares each of them as: a member of another type is refused naming
    // its own pointer ([`body_schema`]), which is the diagnostic that locates it.
    if let Some(message) = parsed
        .as_ref()
        .and_then(|value| body_schema::violation(family, value))
    {
        return Err(message);
    }
    // The body's inference parameters, against the ranges the provider documents
    // for them: a value outside one is refused rather than ignored, which is the
    // same contract the Converse API's own `inferenceConfig` is validated under.
    if let Some(message) = body_inference_range_violation(family, parsed.as_ref()) {
        return Err(message);
    }
    // The same contract over the parameters whose published range is over the
    // integers — the sampling width and the generation budget the request allows
    // ([`inference_bounds`]) — read against the ranges THIS model publishes.
    if let Some(message) = parsed
        .as_ref()
        .and_then(|value| inference_bounds::violation(model, family, value))
    {
        return Err(message);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! The input-format question itself, driven on bodies built by hand. What the two
    //! invoke surfaces ANSWER a guardrail-enabled request with, over their own wire, is
    //! `tests/all/guardrail_enabled_input_format.rs`.

    use super::*;

    /// RULE: the input of a guardrail-enabled invocation is in the required format when
    /// it is the invoked family's own request object carrying text to guard, with the
    /// marking a body that asks for selective guarding has to carry — and is outside it
    /// otherwise. The rows differ along HOW a body leaves that format: its JSON form, a
    /// member the family requires, a member's type, what the input carries, and the
    /// marking.
    #[test]
    fn a_guardrail_enabled_input_is_read_against_the_format_a_guardrail_requires() {
        // (case, the family, the body, whether it is OUTSIDE the required format)
        let rows: Vec<(&str, ModelFamily, String, bool)> = vec![
            (
                "a chat body of the family, carrying text",
                ModelFamily::Nova,
                r#"{"messages":[{"role":"user","content":[{"text":"Name one planet."}]}]}"#
                    .to_string(),
                false,
            ),
            (
                "a body of another family's format",
                ModelFamily::Nova,
                r#"{"inputText":"Name one planet."}"#.to_string(),
                true,
            ),
            (
                "bytes that are not JSON at all",
                ModelFamily::Nova,
                "Name one planet.".to_string(),
                true,
            ),
            (
                "JSON that is not an object",
                ModelFamily::Nova,
                r#"["Name one planet."]"#.to_string(),
                true,
            ),
            (
                "a member bound to another JSON type",
                ModelFamily::Nova,
                r#"{"messages":"Name one planet."}"#.to_string(),
                true,
            ),
            (
                "a conversation with no turn in it",
                ModelFamily::Nova,
                r#"{"messages":[]}"#.to_string(),
                true,
            ),
            (
                "an input of images alone",
                ModelFamily::Nova,
                r#"{"messages":[{"role":"user","content":[{"image":{"format":"png",
                   "source":{"bytes":"aGk="}}}]}]}"#
                    .to_string(),
                true,
            ),
            (
                "the raw-prompt family, carrying text",
                ModelFamily::Llama,
                r#"{"prompt":"Name one planet."}"#.to_string(),
                false,
            ),
            (
                "the raw-prompt family, the prompt left empty",
                ModelFamily::Llama,
                r#"{"prompt":"   "}"#.to_string(),
                true,
            ),
            (
                "selective guarding, the marked text present",
                ModelFamily::Llama,
                format!(
                    r#"{{"prompt":"{GUARD_CONTENT_TAG_PREFIX}xyz>Name one planet.</>",
                       "{INLINE_GUARDRAIL_CONFIG_FIELD}":{{"{TAG_SUFFIX_MEMBER}":"xyz"}}}}"#
                ),
                false,
            ),
            (
                "selective guarding, nothing marked",
                ModelFamily::Llama,
                format!(
                    r#"{{"prompt":"Name one planet.",
                       "{INLINE_GUARDRAIL_CONFIG_FIELD}":{{"{TAG_SUFFIX_MEMBER}":"xyz"}}}}"#
                ),
                true,
            ),
            (
                "selective guarding, another suffix marked",
                ModelFamily::Llama,
                format!(
                    r#"{{"prompt":"{GUARD_CONTENT_TAG_PREFIX}abc>Name one planet.</>",
                       "{INLINE_GUARDRAIL_CONFIG_FIELD}":{{"{TAG_SUFFIX_MEMBER}":"xyz"}}}}"#
                ),
                true,
            ),
            (
                "an inline configuration that marks nothing",
                ModelFamily::Llama,
                format!(
                    r#"{{"prompt":"Name one planet.",
                       "{INLINE_GUARDRAIL_CONFIG_FIELD}":{{}}}}"#
                ),
                false,
            ),
        ];

        for (case, family, body, outside) in rows {
            let parsed = serde_json::from_str::<serde_json::Value>(&body).ok();
            let answered =
                guardrail_enabled_input_violation(family, body.as_bytes(), parsed.as_ref());
            assert_eq!(
                answered, outside,
                "case {case:?}: expected outside-the-format={outside}, got {answered}"
            );
        }
    }
}
