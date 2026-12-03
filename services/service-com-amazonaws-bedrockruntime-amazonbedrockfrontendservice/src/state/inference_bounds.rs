// SPDX-License-Identifier: CC0-1.0

//! The INTEGER inference parameters a provider bounds, and the refusal a value
//! outside one of those ranges earns before anything is generated for the request.
//!
//! # The rule this module implements
//!
//! A tuning parameter a model's own request format publishes a RANGE for is
//! refused when the submitted value lies outside it — `ValidationException`,
//! HTTP 400 — and the refusal is made before the inference is served, so no
//! response is ever composed under a parameter the model would have rejected.
//! That is the same contract [`super::body_inference_ranges`] already applies to
//! the probability-style parameters a body carries (`temperature`, `topP`); the
//! parameters here are the ones whose published range is over the INTEGERS: the
//! count of candidate tokens a model samples from (`topK`) and the generation
//! budget a request allows (`maxTokens` / `max_new_tokens`). They are kept apart
//! from the floating-point table only because a refusal states an integer bound
//! as the whole number it is.
//!
//! Where the parameter travels does not change the rule: the Converse APIs carry
//! a parameter they do not model in `additionalModelRequestFields` — "additional
//! inference parameters that the model supports, beyond the base set", which
//! Amazon Bedrock passes to the provider as part of that provider's own request —
//! and the invoke APIs carry it in the native body. One value, read with the same
//! pointers either way.
//!
//! The Converse APIs report a refusal the MODEL made of a turn they were about to
//! serve behind [`super::context_window::MODEL_ERRORS_PREFIX`], as they do for
//! every other model-side refusal, while the invoke APIs hand the provider's own
//! sentence back unchanged.
//!
//! The bounds themselves are the PROVIDER's and are taken from the resolved model
//! (its family's published request format and its own token ceiling), never from
//! the request.

use super::{ModelEntry, ModelFamily};

/// One integer-valued inference parameter of a provider's own request, with the
/// range that provider publishes for it.
#[derive(Debug, Clone, Copy)]
pub struct IntegerBound {
    /// The name the parameter is called by in a refusal — the name the provider
    /// publishes the parameter under, which is not always the spelling the body
    /// used: Amazon Nova takes its generation budget as either `max_new_tokens`
    /// or `maxTokens` and states `maxTokens` in the refusal of both.
    pub name: &'static str,
    /// Every JSON Pointer the parameter can arrive under, in the order they are
    /// read: a parameter the provider publishes under more than one name is the
    /// same parameter whichever spelling the request used.
    pub pointers: &'static [&'static str],
    /// The smallest value the provider accepts.
    pub min: u64,
    /// The largest value the provider accepts.
    pub max: u64,
}

impl IntegerBound {
    /// The value `value` carries for this parameter, read at the first of its
    /// pointers the document binds to a number.
    fn submitted(&self, value: &serde_json::Value) -> Option<f64> {
        self.pointers
            .iter()
            .filter_map(|pointer| value.pointer(pointer))
            .find_map(serde_json::Value::as_f64)
    }

    /// Whether `submitted` lies outside the published range.
    fn excludes(&self, submitted: f64) -> bool {
        #[allow(clippy::cast_precision_loss)]
        let (min, max) = (self.min as f64, self.max as f64);
        submitted < min || submitted > max
    }
}

/// The count of candidate tokens the Amazon Nova models sample from, as their own
/// request format publishes it: `inferenceConfig.topK`, bounded at
/// [`NOVA_MAX_TOP_K`].
const NOVA_TOP_K: IntegerBound = IntegerBound {
    name: "topK",
    pointers: &["/inferenceConfig/topK", "/inferenceConfig/top_k"],
    min: 1,
    max: NOVA_MAX_TOP_K,
};

/// The largest `topK` the Amazon Nova models accept. Recorded behaviour of the
/// provider's own request validator: the range is the provider's and the Smithy
/// model states none for it, since the parameter reaches the provider through an
/// untyped document (`ConverseStream$additionalModelRequestFields`) or through the
/// native body.
pub const NOVA_MAX_TOP_K: u64 = 128;

/// The name each family publishes its generation budget under — the name a refusal
/// of a value outside the budget's range states.
///
/// It is the published name, not the spelling the request used: Amazon Nova's
/// request format takes the budget as `max_new_tokens` beside the `maxTokens` of
/// the Converse-shaped body it is, and the provider's refusal of either states
/// `maxTokens`.
const fn token_budget_name(family: ModelFamily) -> &'static str {
    match family {
        ModelFamily::Nova => "maxTokens",
        ModelFamily::TitanText => "maxTokenCount",
        ModelFamily::Llama => "max_gen_len",
        ModelFamily::AnthropicMessages
        | ModelFamily::Mistral
        | ModelFamily::CohereCommand
        | ModelFamily::OpenAiChat => "max_tokens",
    }
}

/// Every integer-valued parameter of `model`'s own request that is bounded, in the
/// order they are read, so a request outside two of them is refused on the first.
///
/// The generation budget is bounded for every family: its floor is one token — a
/// request allowing none allows no response at all — and its ceiling is the
/// model's own ([`ModelEntry::max_token_budget`]). `topK` is bounded only for a
/// family whose provider publishes a range for it; a family that publishes none
/// bounds nothing here, because a bound that was never published cannot refuse a
/// request.
#[must_use]
pub fn integer_bounds(model: &ModelEntry, family: ModelFamily) -> Vec<IntegerBound> {
    let mut bounds = Vec::new();
    if matches!(family, ModelFamily::Nova) {
        bounds.push(NOVA_TOP_K);
    }
    bounds.push(IntegerBound {
        name: token_budget_name(family),
        pointers: super::body_max_token_pointers(family),
        min: 1,
        max: u64::from(model.max_token_budget),
    });
    bounds
}

/// The sentence a provider refuses an integer parameter outside its published
/// range with.
///
/// Fixed text for this refusal class, with the parameter's own published name and
/// the two whole numbers of its range interpolated — all three from the model
/// ([`integer_bounds`]), never from the request. It is the integer form of the
/// sentence [`super::out_of_range_parameter_message`] states for a
/// probability-style parameter: one refusal class, one wording.
#[must_use]
pub fn out_of_range_message(bound: &IntegerBound) -> String {
    format!(
        "Malformed input request: the provided {} must be between {} and {}, please reformat \
         your input and try again.",
        bound.name, bound.min, bound.max
    )
}

/// The refusal `fields` earns for the first bounded integer parameter it carries
/// outside the range `model`'s provider publishes, or `None` when every value it
/// carries lies inside its range.
///
/// `fields` is the provider-request fragment the parameters arrive in: a native
/// invoke body, or the `additionalModelRequestFields` document of a Converse
/// request. A parameter the fragment does not carry, or carries as something other
/// than a number, bounds nothing.
#[must_use]
pub fn violation(
    model: &ModelEntry,
    family: ModelFamily,
    fields: &serde_json::Value,
) -> Option<String> {
    integer_bounds(model, family)
        .iter()
        .find_map(|bound| {
            let submitted = bound.submitted(fields)?;
            bound.excludes(submitted).then(|| out_of_range_message(bound))
        })
}

/// The refusal a Converse request's `additionalModelRequestFields` earns for a
/// bounded integer parameter outside the range `model`'s provider publishes, or
/// `None` when it carries none outside its range.
///
/// Those fields ARE a fragment of the provider's own request — "additional
/// inference parameters that the model supports, beyond the base set" — so they
/// are read with the same pointers and bounded by the same ranges as the native
/// body's ([`violation`]). The refusal is the MODEL's refusal of a turn the
/// Converse API was about to serve, so it is reported the way those APIs report a
/// model-side refusal: behind
/// [`super::context_window::MODEL_ERRORS_PREFIX`].
///
/// A model that generates no text has no request format to bound anything with,
/// and the Converse APIs serve no turn for one.
#[must_use]
pub fn additional_fields_violation(
    model: &ModelEntry,
    fields: Option<&::aws_smithy_types::Document>,
) -> Option<String> {
    let family = model.family?;
    let document = super::document_to_json(fields?);
    violation(model, family, &document).map(|detail| super::context_window::model_errors_message(&detail))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Nova-family model entry, as the catalogue seeds one.
    fn nova() -> ModelEntry {
        crate::state::model_catalog::seed_models()
            .into_iter()
            .find(|entry| entry.model_id == "amazon.nova-lite-v1:0")
            .expect("the catalogue carries the Nova Lite model")
    }

    /// RULE: a bounded integer parameter is refused exactly outside its published
    /// range, under either published spelling, and the sentence states the
    /// parameter's published name and its two bounds.
    #[test]
    fn an_integer_parameter_is_refused_outside_its_published_range() {
        let model = nova();
        let family = ModelFamily::Nova;
        let ceiling = u64::from(model.max_token_budget);
        // (case, the provider-request fragment, whether it is refused)
        let rows: Vec<(String, serde_json::Value, bool)> = vec![
            (
                "no parameter at all".to_string(),
                serde_json::json!({}),
                false,
            ),
            (
                "topK at its floor".to_string(),
                serde_json::json!({"inferenceConfig": {"topK": 1}}),
                false,
            ),
            (
                format!("topK at its ceiling {NOVA_MAX_TOP_K}"),
                serde_json::json!({"inferenceConfig": {"topK": NOVA_MAX_TOP_K}}),
                false,
            ),
            (
                "topK one past its ceiling".to_string(),
                serde_json::json!({"inferenceConfig": {"topK": NOVA_MAX_TOP_K + 1}}),
                true,
            ),
            (
                "topK below its floor".to_string(),
                serde_json::json!({"inferenceConfig": {"topK": 0}}),
                true,
            ),
            (
                "the budget at its floor".to_string(),
                serde_json::json!({"inferenceConfig": {"max_new_tokens": 1}}),
                false,
            ),
            (
                "the budget at its ceiling".to_string(),
                serde_json::json!({"inferenceConfig": {"maxTokens": ceiling}}),
                false,
            ),
            (
                "the budget one past its ceiling".to_string(),
                serde_json::json!({"inferenceConfig": {"maxTokens": ceiling + 1}}),
                true,
            ),
            (
                "the budget at zero, under the other spelling".to_string(),
                serde_json::json!({"inferenceConfig": {"max_new_tokens": 0}}),
                true,
            ),
            (
                "a value that is not a number".to_string(),
                serde_json::json!({"inferenceConfig": {"topK": "many"}}),
                false,
            ),
        ];
        for (case, fields, refused) in rows {
            let actual = violation(&model, family, &fields);
            assert_eq!(
                actual.is_some(),
                refused,
                "case {case:?}: expected refused={refused}, got {actual:?}"
            );
        }

        let refused = violation(
            &model,
            family,
            &serde_json::json!({"inferenceConfig": {"topK": 1_000}}),
        );
        assert_eq!(
            refused.as_deref(),
            Some(
                format!(
                    "Malformed input request: the provided topK must be between 1 and \
                     {NOVA_MAX_TOP_K}, please reformat your input and try again."
                )
                .as_str()
            ),
            "case \"the sentence\": expected the published name and bounds, got {refused:?}"
        );
    }
}
