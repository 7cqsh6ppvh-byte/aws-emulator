// SPDX-License-Identifier: CC0-1.0

//! How `AgenticRetrieveStream` (`POST /agenticRetrieveStream`) WORDS the refusals it answers,
//! end to end over HTTP.
//!
//! THE RULES UNDER TEST — every refusal of this operation carries the sentence its error
//! class is worded with on the wire, which is not the model's doc prose and not a sentence of
//! this emulator's own:
//!
//! * an incomplete `memoryConfiguration` is refused with the sentence naming the MEMBER that
//!   was incomplete and each of the two alternatives that completes it, with what each one
//!   reads — fixed text, so it is the same whatever the memory the request named;
//! * a request past the ceiling on the planning the service runs reports BOTH figures the
//!   caller needs: the count it asked for, taken from the request, and the maximum allowed;
//! * a model reference the PLANNER cannot stream a turn against ends the accepted stream on
//!   the union's `validationException` member carrying the planner's failed call whole — the
//!   operation it called and the sentence the STREAMING surface of the Converse API states
//!   for a model it cannot stream, which is a different sentence from the unary surface's.
//!
//! The tables span what those rules generalise over: which memory the configuration names and
//! which legs it carries, how far past the ceiling the request asks (each published bound and
//! one past it), and which unstreamable model reference the planner resolves — provider and
//! modality both — none of which may change the fixed text of the sentence.

use serde_json::{json, Value};

use crate::agent_and_flow_invocations::{frame_names, EVENT_STREAM};
use crate::knowledge_base_retrieval::Emulator;
use crate::streaming_retrieval::{agentic_request, retriever, stream_post, StreamReply};

/// The query the retrievals are run for.
const QUERY: &str = "pier dredging schedule";

/// The `AgenticRetrieveStreamResponseOutput` member a refusal the ACCEPTED retrieval ran into
/// travels under (`smithy_query(query="shape",shape="AgenticRetrieveStreamResponseOutput")`).
const VALIDATION_EVENT: &str = "validationException";

/// The step a planner refusal is reported beside
/// (`smithy_query(query="shape",shape="AgenticRetrieveStep")`).
const TRACE_EVENT: &str = "traceEvent";

/// The most iterations the service plans: the figure the ceiling's refusal reports as the
/// maximum allowed, which a request up to it is served for.
const MAX_AGENT_ITERATION: i64 = 5;

/// One emulator holding a service-managed knowledge base, which is the kind this operation
/// retrieves from — what the request-level refusals are read on.
struct Plane {
    emulator: Emulator,
    knowledge_base_id: String,
}

impl Plane {
    async fn new(index: &str) -> Self {
        let emulator = Emulator::new(index);
        let knowledge_base_id = emulator.managed_knowledge_base("harbour-wording").await;
        Self {
            emulator,
            knowledge_base_id,
        }
    }

    /// One `AgenticRetrieveStream` call over the knowledge base this plane holds, with
    /// `extra` merged into the request body.
    async fn agentic(&self, extra: Value) -> StreamReply {
        stream_post(
            &self.emulator.router,
            "/agenticRetrieveStream",
            agentic_request(
                QUERY,
                json!([retriever(&self.knowledge_base_id, None)]),
                extra,
            ),
        )
        .await
    }
}

/// The whole sentence an incomplete `memoryConfiguration` is refused with: fixed text naming
/// the member and both alternatives.
const MEMORY_SENTENCE: &str = "memoryConfiguration must include at least one of sessionBinding \
                               (short-term memory) or retrievalConfigs (long-term memory).";

/// RULE: a `memoryConfiguration` that names neither the session to continue nor a long-term
/// namespace to read is refused with the sentence that error class is worded with — naming the
/// member and both alternatives, and nothing taken from the request, so every such request
/// reads the same sentence.
#[tokio::test]
async fn an_incomplete_memory_configuration_names_the_member_and_both_alternatives() {
    let plane = Plane::new("agentic-wording-memory").await;

    // The rows differ along the memory the configuration names (its length and its spelling,
    // both inside `AgentCoreMemoryId`'s pattern) and along the members it DOES carry beside
    // `memoryId` — none of which the sentence may depend on.
    let rows: Vec<(&str, Value)> = vec![
        (
            "a memory configuration carrying memoryId alone",
            json!({ "memoryId": "absentMemory-9f8e7d6c5b" }),
        ),
        (
            "another memory, so the sentence is shown to quote none of the request",
            json!({ "memoryId": "harbourNotes-0a1b2c3d4e" }),
        ),
        (
            "a memory configuration saying how the answer would be persisted, not what it reads",
            json!({
                "memoryId": "absentMemory-9f8e7d6c5b",
                "persistenceMode": "NONE",
            }),
        ),
        (
            "a longer memory name, inside the same identifier pattern",
            json!({ "memoryId": "harbourOperationsNotebook-1a2b3c4d5e" }),
        ),
    ];

    for (case, memory) in rows {
        let reply = plane
            .agentic(json!({ "memoryConfiguration": memory, "generateResponse": false }))
            .await;
        assert_eq!(
            reply.status,
            400,
            "case {case:?}: expected 400, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(
            reply.error_code(case),
            "ValidationException",
            "case {case:?}: expected the modelled ValidationException, got {:?}",
            reply.message(case)
        );
        assert_eq!(
            reply.message(case),
            MEMORY_SENTENCE,
            "case {case:?}: expected {MEMORY_SENTENCE:?}, got {:?}",
            reply.message(case)
        );
        assert_ne!(
            reply.content_type, EVENT_STREAM,
            "case {case:?}: a refused request must not answer an event stream"
        );
    }

    // A configuration that DOES say what it reads is past this rule: it is refused for the
    // memory resource this emulator holds none of, so the sentence above belongs to the
    // incompleteness class rather than to every memory configuration.
    let case = "a memory configuration naming the session to continue";
    let reply = plane
        .agentic(json!({
            "memoryConfiguration": {
                "memoryId": "absentMemory-9f8e7d6c5b",
                "sessionBinding": { "actorId": "actor-1", "sessionId": "session-1" },
            },
            "generateResponse": false,
        }))
        .await;
    assert_eq!(
        reply.status,
        400,
        "case {case:?}: expected 400, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    assert_ne!(
        reply.message(case),
        MEMORY_SENTENCE,
        "case {case:?}: a configuration that says what it reads is not refused for saying \
         nothing, got {:?}",
        reply.message(case)
    );
}

/// The whole sentence a retrieval asking for more planning than the service runs is refused
/// with: fixed text around the count the request asked for and the maximum allowed.
fn ceiling_sentence(requested: i64) -> String {
    format!(
        "The max number of agent iterations ({requested}) exceeds the maximum allowed \
         ({MAX_AGENT_ITERATION})."
    )
}

/// RULE: the ceiling's refusal reports both figures — the `maxAgentIteration` the request
/// carried and the maximum the service allows — so a client learns which value was rejected
/// and what it has to come under, while every count up to the ceiling is served.
#[tokio::test]
async fn the_iteration_ceiling_refusal_reports_the_requested_count_and_the_maximum() {
    let plane = Plane::new("agentic-wording-ceiling").await;

    // The rows differ along the count the request asks for: the floor the model states
    // (`@range` min 0) and the ceiling itself, which are served, then the first count past
    // it, one further, and the largest an `Integer` carries.
    let rows: Vec<(&str, i64)> = vec![
        ("no iteration at all, the floor the model states", 0),
        ("the ceiling itself", MAX_AGENT_ITERATION),
        ("the first count past the ceiling", MAX_AGENT_ITERATION + 1),
        ("two past the ceiling", MAX_AGENT_ITERATION + 2),
        ("far past the ceiling", 97),
        (
            "the largest count an Integer carries",
            i64::from(i32::MAX),
        ),
    ];

    for (case, requested) in rows {
        let reply = plane
            .agentic(json!({
                "agenticRetrieveConfiguration": { "maxAgentIteration": requested },
                // Generating an answer takes an iteration of its own, so it is not asked
                // for: the rows differ along the count ALLOWED, nothing else.
                "generateResponse": false,
            }))
            .await;
        if requested <= MAX_AGENT_ITERATION {
            assert_eq!(
                reply.status,
                200,
                "case {case:?}: a count the service plans is served, got {} {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            continue;
        }
        assert_eq!(
            reply.status,
            400,
            "case {case:?}: expected 400, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(
            reply.error_code(case),
            "ValidationException",
            "case {case:?}: expected the modelled ValidationException, got {:?}",
            reply.message(case)
        );
        let expected = ceiling_sentence(requested);
        assert_eq!(
            reply.message(case),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            reply.message(case)
        );
    }
}

/// What the stream reports for a planner call that failed under `ValidationException` with
/// `sentence`: the envelope the planner's own client puts a failed call in.
fn reported(sentence: &str) -> String {
    format!(
        "An error occurred (ValidationException) when calling the ConverseStream operation: \
         {sentence}"
    )
}

/// The sentence the STREAMING surface of the Converse API states for a model it cannot stream
/// a turn against, read from the plane that OWNS that surface rather than restated here, so
/// the planner cannot drift from the call it reports.
fn unstreamable_sentence() -> String {
    reported(
        service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::
            CONVERSE_STREAM_UNSUPPORTED_MODEL_MESSAGE,
    )
}

/// The sentence every action of that plane states for a model it does not serve AT ALL,
/// read from the same plane: a model published on the bidirectional stream alone is served by
/// no action the planner could call.
fn unserved_sentence() -> String {
    reported(
        service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::
            CONVERSE_UNSUPPORTED_MODEL_MESSAGE,
    )
}

/// RULE: a `CUSTOM` retrieval naming a model the planner cannot STREAM a turn against is
/// admitted — the request was well formed — and the stream it earned ends on the union's
/// `validationException` member carrying the planner's failed `ConverseStream` call: the
/// operation it called and the sentence that call answered, which is the streaming surface's
/// own for a model it cannot stream and the all-actions one for a model no action serves.
#[tokio::test]
async fn a_planner_model_nothing_streams_against_ends_the_stream_on_the_streaming_sentence() {
    let plane = Plane::new("agentic-wording-planner").await;

    // Every row names a model the Bedrock Runtime plane of this emulator HOLDS and streams no
    // conversation against, spanning provider and modality (source: that plane's published
    // catalogue, `state::model_catalog`) — so the sentence is shown to be the one the class
    // states rather than one model's.
    let rows: Vec<(&str, &str, String)> = vec![
        (
            "an Amazon text-embedding model",
            "arn:aws:bedrock:us-west-2::foundation-model/amazon.titan-embed-text-v2:0",
            unstreamable_sentence(),
        ),
        (
            "a Cohere text-embedding model",
            "arn:aws:bedrock:us-west-2::foundation-model/cohere.embed-english-v3",
            unstreamable_sentence(),
        ),
        (
            "an image-generation model",
            "arn:aws:bedrock:us-west-2::foundation-model/amazon.titan-image-generator-v2:0",
            unstreamable_sentence(),
        ),
        (
            "a reranking model",
            "arn:aws:bedrock:us-west-2::foundation-model/amazon.rerank-v1:0",
            unstreamable_sentence(),
        ),
        (
            "a speech-to-speech model, which no action the planner calls serves",
            "arn:aws:bedrock:us-west-2::foundation-model/amazon.nova-2-sonic-v1:0",
            unserved_sentence(),
        ),
    ];

    for (case, model, expected) in rows {
        let reply = plane
            .agentic(json!({
                "agenticRetrieveConfiguration": {
                    "foundationModelType": "CUSTOM",
                    "foundationModelConfiguration": {
                        "type": "BEDROCK_FOUNDATION_MODEL",
                        "bedrockFoundationModelConfiguration": {
                            "modelConfiguration": { "modelArn": model },
                        },
                    },
                },
                "generateResponse": false,
            }))
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: a well-formed request earns its stream, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let frames = reply.frames(case);
        let last = frames
            .last()
            .unwrap_or_else(|| panic!("case {case:?}: the stream carries at least one frame"));
        assert_eq!(
            last.name, VALIDATION_EVENT,
            "case {case:?}: expected the stream to end on {VALIDATION_EVENT}, got {:?}",
            frame_names(&frames)
        );
        assert_eq!(
            last.payload["message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected {expected:?}, got {:?}",
            last.payload["message"]
        );
        for frame in &frames[..frames.len() - 1] {
            assert_eq!(
                frame.name, TRACE_EVENT,
                "case {case:?}: only the steps the retrieval got through precede the refusal, \
                 got {:?}",
                frame_names(&frames)
            );
        }
    }

    // The model the SERVICE selects needs no such call, so the same retrieval planned that
    // way is served: the sentence above belongs to the reference the request named.
    let case = "the model the service selects";
    let reply = plane
        .agentic(json!({
            "agenticRetrieveConfiguration": { "foundationModelType": "MANAGED" },
            "generateResponse": false,
        }))
        .await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: expected 200, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    assert!(
        !frame_names(&reply.frames(case)).contains(&VALIDATION_EVENT),
        "case {case:?}: a retrieval the planner can run refuses nothing, got {:?}",
        frame_names(&reply.frames(case))
    );
}
