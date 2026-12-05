// SPDX-License-Identifier: CC0-1.0

//! The ANSWER a `RetrieveAndGenerate` serves: the text of the response, and which segment
//! of that text each cited passage occupies.
//!
//! NO LANGUAGE MODEL RUNS IN THIS EMULATOR, and nothing here pretends otherwise. The
//! response is composed of two parts, and neither is prose synthesised to look like
//! inference:
//!
//! * it OPENS with the notice the Bedrock Runtime plane of this same emulator answers every
//!   inference surface with (`EMULATED_COMPLETION_FLOOR`, the one place that sentence is
//!   worded), extended with the model the response was asked of — so a client reading a
//!   response can always tell that no model generated it;
//! * it then QUOTES the passages the knowledge base retrieved for the query, most relevant
//!   first, exactly as the ingestion recorded them
//!   ([`crate::state::knowledge_base_retrieval`]). The text is therefore text the knowledge
//!   base really holds, and never the caller's own query answered back.
//!
//! The CITATIONS are what ties the two together: one per quoted passage, carrying the span
//! of the response that passage occupies and the retrieved reference it was quoted from. A
//! span is a pair of character offsets into the response text — `start` the first character
//! of the segment and `end` the offset just past its last, so `end - start` is the length of
//! the segment and `text[start..end]` IS the cited segment. The spans of one response never
//! overlap, and they run in the order the passages were quoted.
//!
//! What the caller's `inferenceConfig` asks of generation is honoured where it bounds the
//! text: `maxTokens` is a CEILING on the response, so passages are quoted only while the
//! budget still fits one (a passage that does not fit is left out, and so is its citation,
//! which is what keeps the citations and the text in agreement), and generation ends where
//! the first configured stop sequence completes, which cuts the response and clips the
//! citations to what is left. Both are the Bedrock Runtime plane's own rules, read through
//! that plane's helpers, so one emulator counts tokens and halts generation one way.
//! `temperature` and `topP` steer which tokens a model would pick, and no model picks any
//! here, so they bound nothing about the text that is served.

use ::service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state as runtime_state;

use super::knowledge_base_retrieval::RetrievedChunk;

/// Why a response cannot be generated at all.
#[derive(Debug, Clone)]
pub enum GenerationRefusal {
    /// The model catalogue is not on this engine, so nothing can be said about the model —
    /// answered with a modelled server error, never with a client fault.
    StoreUnavailable,
    /// The reference names no model this emulator can generate a response with: a client
    /// input fault, answered with `ValidationException` (HTTP 400).
    InvalidModel(String),
    /// The reference names a model or a resource this emulator does not hold: answered with
    /// `ResourceNotFoundException` (HTTP 404).
    ModelNotFound(String),
}

/// The model a response is generated with, as the catalogue holds it.
#[derive(Debug, Clone)]
pub struct GenerationModel {
    /// The bare model id, exactly as the catalogue spells it.
    pub model_id: String,
    /// The model's own ceiling on generated tokens, which caps what the request's
    /// `maxTokens` can ask for.
    pub max_output_tokens: u32,
    /// Which request envelope the model speaks, which is what decides the inference
    /// parameters it understands ([`GenerationModel::unsupported_parameter`]).
    pub family: Option<runtime_state::ModelFamily>,
}

impl GenerationModel {
    /// The generation budget one response is composed to fit: the request's own `maxTokens`
    /// under the model's ceiling, and the ceiling itself when the request names none.
    ///
    /// The ceiling is the model's, exactly as the inference plane applies it, so a request
    /// cannot ask this plane for a longer response than the model it names could generate.
    pub fn budget(&self, max_tokens: Option<i32>) -> u32 {
        max_tokens
            .and_then(|requested| u32::try_from(requested).ok())
            .map_or(self.max_output_tokens, |requested| {
                requested.min(self.max_output_tokens)
            })
    }

    /// The refusal the first parameter of `fields` this model does not understand earns, or
    /// `None` when it understands every one of them.
    ///
    /// `additionalModelRequestFields` carries "additional model parameters and corresponding
    /// values ... specific to the language model being used", so a name is a parameter of the
    /// MODEL rather than a member of this API: which names the model understands is the
    /// inference plane's own catalogue of that model family's request
    /// (`runtime_state::unsupported_model_parameter`), and a name it does not declare is one
    /// the model rejects when it is asked to generate — so the generation fails, reported as
    /// that model's own refusal ([`model_refused_message`]), rather than answering a response
    /// the model would never have produced. A name it DOES declare steers which tokens a
    /// model would pick, which no model picks here, so it changes nothing about the response
    /// and is served.
    ///
    /// The names are read in sorted order, so a request wrong in two of them is refused on
    /// the same one every time whatever order the map stored them in.
    pub fn unsupported_parameter(
        &self,
        fields: &::std::collections::HashMap<String, ::aws_smithy_types::Document>,
    ) -> Option<String> {
        let family = self.family?;
        let names: ::std::collections::BTreeSet<&str> =
            fields.keys().map(String::as_str).collect();
        runtime_state::unsupported_model_parameter(family, names).map(|refused| {
            // The sentence is the MODEL's own request validator's; what this plane adds is
            // the report of the inference call that answered it.
            model_refused_message(&refused)
        })
    }
}

/// The service the generation asks for the response, as the report of a failed inference
/// call names it.
const INFERENCE_SERVICE: &str = "BedrockRuntime";

/// The status that call answered, as that report names it: a request the model's own
/// validator rejected is a client fault of that call.
const MODEL_REFUSAL_STATUS: u16 = 400;

/// The `ValidationException` message a knowledge-base query answers when the MODEL it asked
/// rejected the request: this plane's own opening, the sentence that model's own request
/// validator answered, and the tail that names the call behind it — the inference service,
/// the status it answered and the id of that one call.
///
/// The request id is drawn afresh per call — it is what correlates this answer with the
/// inference call behind it — so it is derived from nothing in the request
/// (`service_common::query_error_envelope::new_request_id`, the one place this workspace
/// mints such an id).
pub fn model_refused_message(inner: &str) -> String {
    format!(
        "The model returned the following errors: {inner} (Service: {INFERENCE_SERVICE}, \
         Status Code: {MODEL_REFUSAL_STATUS}, Request ID: {})",
        ::service_common::query_error_envelope::new_request_id()
    )
}

/// The model `model_arn` names, as the Bedrock Runtime data plane's catalogue holds it.
///
/// `modelArn` is "The ARN of the foundation model or inference profile used to generate a
/// response" (`smithy_query(query="shape",shape="KnowledgeBaseRetrieveAndGenerateConfiguration")`),
/// and every spelling of such a reference — the bare model id, a cross-region inference
/// profile id, a `foundation-model` ARN and an `inference-profile` ARN — is read by the
/// plane that OWNS the catalogue (`resolve_model_for_inference`), so the models this plane
/// generates with are exactly the models that plane serves inference from and the two cannot
/// disagree about which exist.
///
/// `member` is the member path the reference travelled in, so a refusal names the member the
/// request actually carried.
///
/// READ-ONLY: the catalogue is published, not stored per account, so nothing is written.
pub fn resolve_model<Eng: Send + Sync + 'static>(
    engine: &Eng,
    member: &str,
    model_arn: &str,
) -> Result<GenerationModel, GenerationRefusal> {
    let Some(runtime) = runtime_state::service_state(engine) else {
        return Err(GenerationRefusal::StoreUnavailable);
    };
    let guard = runtime.lock();
    match guard.resolve_model_for_inference(model_arn) {
        // A model that generates no text at all — every non-text modality — can generate no
        // response to cite passages in, so the reference is refused rather than answered
        // with a response the model could not have produced.
        Ok(entry) if entry.max_output_tokens == 0 => Err(GenerationRefusal::InvalidModel(
            format!("{member}: {} generates no text, so it generates no response to a knowledge base query", entry.model_id),
        )),
        Ok(entry) => Ok(GenerationModel {
            model_id: entry.model_id.clone(),
            max_output_tokens: entry.max_output_tokens,
            family: entry.family,
        }),
        Err(runtime_state::ModelRejection::Invalid(detail)) => {
            Err(GenerationRefusal::InvalidModel(format!("{member}: {detail}")))
        }
        Err(runtime_state::ModelRejection::NotFound(detail)) => {
            Err(GenerationRefusal::ModelNotFound(detail))
        }
    }
}

/// Why the model an agentic retrieval would be PLANNED with cannot be used.
///
/// The planner plans by STREAMING a turn against that model through the Converse API, so
/// every reason a reference cannot be planned with is that call's: either the catalogue is
/// not here at all, or the call the planner made is one that API refuses.
#[derive(Debug, Clone)]
pub enum StreamingModelRefusal {
    /// The model catalogue is not on this engine, so nothing can be said about the model —
    /// answered with a modelled server error, never with a client fault.
    StoreUnavailable,
    /// The call the planner made is refused by the Converse API: the modelled error shape
    /// that call answered under, and the sentence it carried. Both are that API's own, so
    /// the planner reports its call's failure rather than a sentence of its own.
    ConverseStream {
        error: &'static str,
        message: String,
    },
}

/// The modelled error a `ConverseStream` call refuses an identifier it does not resolve
/// with: its `modelId` names a CONVERSATIONAL model, so an identifier that names no model
/// that API streams a turn against is a fault in the request the planner sent.
pub const CONVERSE_STREAM_VALIDATION_ERROR: &str = "ValidationException";

/// The modelled error that call refuses a model it DOES hold but no longer serves with: the
/// identifier named a resource, and that resource serves no inference.
pub const CONVERSE_STREAM_NOT_FOUND_ERROR: &str = "ResourceNotFoundException";

/// The model the PLANNER of an agentic retrieval streams with, resolved the way the
/// `ConverseStream` call the planner makes resolves it, so the models an agentic retrieval
/// can be planned with are exactly the models that plane serves a streamed conversation
/// from.
///
/// The reference is read in the two steps that call reads it in, and each refusal carries
/// what that step answers:
///
/// * an identifier the plane cannot interpret as naming a model it offers names no model to
///   stream a turn against, and neither does one of the right form naming nothing stored:
///   the call's `modelId` is a conversational model id either way, so what it carried is an
///   identifier that call does not resolve, and the plane's fixed sentence for one is what
///   it answers (`runtime_state::INVALID_MODEL_IDENTIFIER_MESSAGE`);
/// * a model the catalogue DOES hold past its end of life is a resource that serves no
///   inference, which that plane reports as the missing resource it is, with its own reason
///   (`runtime_state::END_OF_LIFE_MESSAGE`);
/// * a model that plane serves on the bidirectional stream ALONE is served by no unary
///   action of it, which is the class every such action states one sentence for, and the
///   call the planner made states it too
///   (`runtime_state::CONVERSE_UNSUPPORTED_MODEL_MESSAGE`);
/// * every other model that plane cannot STREAM a turn against is outside what the call the
///   planner made accepts, with that plane's sentence for the STREAMING surface it called
///   (`runtime_state::CONVERSE_STREAM_UNSUPPORTED_MODEL_MESSAGE`), which is the capability
///   the planner needs and the one worded differently from the unary surface's.
///
/// READ-ONLY: the catalogue is published, not stored per account, so nothing is written.
pub fn resolve_streaming_model<Eng: Send + Sync + 'static>(
    engine: &Eng,
    model_arn: &str,
) -> Result<GenerationModel, StreamingModelRefusal> {
    let Some(runtime) = runtime_state::service_state(engine) else {
        return Err(StreamingModelRefusal::StoreUnavailable);
    };
    let guard = runtime.lock();
    let refused = |error: &'static str, message: &str| StreamingModelRefusal::ConverseStream {
        error,
        message: message.to_string(),
    };
    let Ok(entry) = guard.recognise_model(model_arn) else {
        return Err(refused(
            CONVERSE_STREAM_VALIDATION_ERROR,
            runtime_state::INVALID_MODEL_IDENTIFIER_MESSAGE,
        ));
    };
    if entry.lifecycle == runtime_state::ModelLifecycle::EndOfLife {
        return Err(refused(
            CONVERSE_STREAM_NOT_FOUND_ERROR,
            runtime_state::END_OF_LIFE_MESSAGE,
        ));
    }
    if !entry.serves_unary_inference() {
        return Err(refused(
            CONVERSE_STREAM_VALIDATION_ERROR,
            runtime_state::CONVERSE_UNSUPPORTED_MODEL_MESSAGE,
        ));
    }
    if !entry.supports_converse {
        return Err(refused(
            CONVERSE_STREAM_VALIDATION_ERROR,
            runtime_state::CONVERSE_STREAM_UNSUPPORTED_MODEL_MESSAGE,
        ));
    }
    Ok(GenerationModel {
        model_id: entry.model_id.clone(),
        max_output_tokens: entry.max_output_tokens,
        family: entry.family,
    })
}

/// One cited segment of a response: the passage, where it sits in the response text, and the
/// retrieved chunk it was quoted from.
#[derive(Debug, Clone)]
pub struct CitedPassage {
    /// The passage, exactly as it reads in the response text.
    pub text: String,
    /// The character offset of the passage's first character in the response text.
    pub start: usize,
    /// The character offset just PAST the passage's last character, so the segment is
    /// `text[start..end]` and `end - start` is its length.
    pub end: usize,
    /// The chunk the passage was quoted from: what a citation reports as its retrieved
    /// reference.
    pub chunk: RetrievedChunk,
}

/// One generated response: the text served, and the cited passages it quotes.
///
/// INVARIANT: every passage's span indexes this text — `start < end <= text.chars().count()`,
/// and `end - start` is the length of the passage — and the spans are disjoint and ascending,
/// because the text is composed BY quoting the passages in that order.
#[derive(Debug, Clone)]
pub struct GeneratedAnswer {
    pub text: String,
    pub passages: Vec<CitedPassage>,
}

/// The model a response names when the SERVICE selects it rather than the request: the
/// managed model AWS picks for an agentic retrieval, which this emulator publishes no
/// catalogue entry for — so the response says which model generated it without naming one
/// this emulator does not serve.
pub const MANAGED_MODEL: &str = "the service-managed model";

/// The response this service generates against the model the SERVICE selects.
///
/// No model ceiling bounds it: a ceiling is a property of the model a request named, and
/// this response is generated against none — what bounds it is the retrieval that answered,
/// whose page size the request itself chose.
pub fn compose_managed_answer(chunks: Vec<RetrievedChunk>) -> GeneratedAnswer {
    compose_answer(MANAGED_MODEL, chunks, u32::MAX, &[])
}

/// The response this service generates for a query whose retrieval answered `chunks`, most
/// relevant chunk first.
///
/// `budget` is the generation ceiling in tokens ([`GenerationModel::budget`]) and
/// `stop_sequences` the sequences the request configured; see the module docs for how each
/// bounds the text and the citations together.
pub fn compose_answer(
    model_id: &str,
    chunks: Vec<RetrievedChunk>,
    budget: u32,
    stop_sequences: &[String],
) -> GeneratedAnswer {
    let opening = if chunks.is_empty() {
        nothing_retrieved_notice(model_id)
    } else {
        quoted_passages_notice(model_id)
    };
    // A budget smaller than the notice is the only way a response is cut off before it has
    // quoted anything: there is no room for the opening, so there is none for a passage.
    if runtime_state::count_text_tokens(&opening) > budget {
        return halt_generation(
            GeneratedAnswer {
                text: runtime_state::truncate_to_tokens(&opening, budget),
                passages: Vec::new(),
            },
            stop_sequences,
        );
    }
    let mut text = opening;
    let mut characters = text.chars().count();
    let mut passages: Vec<CitedPassage> = Vec::new();
    for chunk in chunks {
        let passage = chunk.text.clone();
        if passage.is_empty() {
            continue;
        }
        let extended = format!("{text} {passage}");
        // The ceiling is on the WHOLE response, so a passage is quoted only while the
        // response that would carry it still fits; one that does not is left out, and the
        // loop stops rather than quoting a later, less relevant passage out of order.
        if runtime_state::count_text_tokens(&extended) > budget {
            break;
        }
        // The separator the passage is quoted after is not part of the cited segment.
        let start = characters + 1;
        let end = start + passage.chars().count();
        text = extended;
        characters = text.chars().count();
        passages.push(CitedPassage {
            text: passage,
            start,
            end,
            chunk,
        });
    }
    halt_generation(GeneratedAnswer { text, passages }, stop_sequences)
}

/// `answer` as the first completed stop sequence halts it, which is the inference plane's
/// own rule (`halt_at_stop_sequence`): the response ends WITH that sequence and carries
/// nothing after it.
///
/// The citations are clipped to what is left, so a span still indexes the text it is
/// reported beside: a passage that begins past the halt is not cited at all, and one the
/// halt falls inside is cited for the part of it the response carries.
fn halt_generation(answer: GeneratedAnswer, stop_sequences: &[String]) -> GeneratedAnswer {
    let Some(halted) = runtime_state::halt_at_stop_sequence(&answer.text, stop_sequences) else {
        return answer;
    };
    let kept = halted.text.chars().count();
    let passages = answer
        .passages
        .into_iter()
        .filter_map(|mut passage| {
            if passage.start >= kept {
                return None;
            }
            if passage.end > kept {
                passage.end = kept;
                passage.text = passage
                    .text
                    .chars()
                    .take(passage.end - passage.start)
                    .collect();
            }
            (!passage.text.is_empty()).then_some(passage)
        })
        .collect();
    GeneratedAnswer {
        text: halted.text,
        passages,
    }
}

/// The opening of a response that quotes retrieved passages: that no model generated it, and
/// what the passages that follow are.
fn quoted_passages_notice(model_id: &str) -> String {
    format!(
        "{} {model_id} generated no response for this query. The passages the knowledge \
         base retrieved for it follow, each cited to the source it was ingested from.",
        runtime_state::EMULATED_COMPLETION_FLOOR
    )
}

/// The whole response to a query the knowledge base retrieved nothing for: there is no
/// passage to quote, so there is nothing to cite either, and the response says so rather
/// than carrying an answer no source supports.
fn nothing_retrieved_notice(model_id: &str) -> String {
    format!(
        "{} {model_id} generated no response for this query, and the knowledge base \
         retrieved no passage for it, so this response cites no source.",
        runtime_state::EMULATED_COMPLETION_FLOOR
    )
}
