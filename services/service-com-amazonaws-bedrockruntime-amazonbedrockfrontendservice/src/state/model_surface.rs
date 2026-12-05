// SPDX-License-Identifier: CC0-1.0

//! Which inference ACTION serves a catalogued model.
//!
//! The model inventory beside this module ([`super::model_catalog`]) records what each
//! base model takes and produces; this module reads that back as the one question every
//! inference surface of this service asks before it serves a request — whether the action
//! the caller chose is an action that model is served on at all.
//!
//! A model is published with the invocation APIs it is reachable through, and an action
//! that does not serve it refuses the request instead of generating a turn for it: the
//! service answers `ValidationException` (400) with the sentence the action's own API
//! FAMILY words that class in — the Converse family's
//! [`super::CONVERSE_UNSUPPORTED_MODEL_MESSAGE`], which says the action does not support
//! the model that was provided, and the invoke family's
//! [`INVOKE_UNSUPPORTED_MODEL_MESSAGE`], which says the model ID given is not supported.
//! That refusal is about the ACTION rather than about what
//! this emulator can compute, which is why it is not the model-processing error a
//! recognised model of a modality this emulator renders no payload for earns
//! (`ModelErrorException`, 424): such a model IS served by the action it was named on.

use super::{ModelEntry, ModelModality};

/// The service's fixed message for a call to an INVOKE-family action — `InvokeModel`,
/// `InvokeModelWithResponseStream` and `InvokeModelWithBidirectionalStream` — naming a
/// model that action does not serve.
///
/// A refusal of this class is worded by the API FAMILY the action belongs to, not by one
/// sentence for the whole plane: the invoke family addresses the model by its ID and says
/// that the ID given is not one it supports, while the Converse family says that the action
/// does not support the model and names the kind of model to retry with
/// ([`super::CONVERSE_UNSUPPORTED_MODEL_MESSAGE`]). The whole sentence is fixed text — it
/// has no variable part, so it names neither the model nor the action.
///
/// RECORDED, not modelled: the model states only that these operations answer a
/// `ValidationException` for such a request, and this is the sentence they put on the wire
/// for the class.
pub const INVOKE_UNSUPPORTED_MODEL_MESSAGE: &str =
    "The provided model ID is not supported. Try again with valid model ID.";

impl ModelEntry {
    /// Whether a UNARY inference action serves this model — one that takes a whole request
    /// and answers either a whole response or a one-way response stream: `Converse`,
    /// `ConverseStream`, `InvokeModel` and `InvokeModelWithResponseStream`.
    ///
    /// A speech-to-speech model ([`ModelModality::Speech`]) carries a spoken conversation
    /// in both directions at once, so the only action it is published on is the
    /// bidirectional stream: it is neither a text nor a chat model, and a unary action
    /// refuses it in its own family's words — [`super::CONVERSE_UNSUPPORTED_MODEL_MESSAGE`]
    /// or [`INVOKE_UNSUPPORTED_MODEL_MESSAGE`] — rather than answering
    /// a turn for it. Every other modality the inventory carries IS named on these actions
    /// — a text model is served by them, and a model whose payload this emulator renders
    /// none of is refused by the modelled model-processing error inside them.
    #[must_use]
    pub fn serves_unary_inference(&self) -> bool {
        self.modality != ModelModality::Speech
    }
}
