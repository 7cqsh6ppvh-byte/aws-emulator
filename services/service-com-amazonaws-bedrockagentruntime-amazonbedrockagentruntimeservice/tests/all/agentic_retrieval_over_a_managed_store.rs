// SPDX-License-Identifier: CC0-1.0

//! What `AgenticRetrieveStream` (`POST /agenticRetrieveStream`) serves, and what it refuses,
//! end to end over HTTP.
//!
//! THE RULES UNDER TEST:
//!
//! * the retrievers this operation serves are the knowledge bases whose vector store the
//!   SERVICE manages — the agent plans over that store, so a knowledge base of any other
//!   kind is no retriever of it and is refused with the modelled `ValidationException`
//!   (HTTP 400) — and a service-managed knowledge base carries no `storageConfiguration` by
//!   design, so it is READ rather than reported as a knowledge base with no vector store;
//! * what such a retrieval reports is what the knowledge base's own ingestion recorded: the
//!   passage an ingested object was taken in as, annotated with the identity of the document
//!   it came from, which is the identity every retrieval of this plane names that document
//!   by;
//! * the stream carries the STEPS the retrieval took, then the generated answer, then the
//!   one `result` event it ends on — and a retrieval the request allows no iteration is read
//!   without a planning step, because none was taken;
//! * the request-level rules the service states are refused before any stream opens (the
//!   iteration ceiling, and a memory configuration that does not say what it reads), while a
//!   refusal the ACCEPTED retrieval runs into travels as the stream's own
//!   `validationException` member after the steps it got through.
//!
//! The tables span what those rules generalise over: the KIND of knowledge base a retriever
//! names, whether the knowledge base has ingested anything, how many iterations the request
//! allows and whether it asks for an answer, which leg a memory configuration carries, and
//! which model reference the planner cannot use.

use serde_json::{json, Value};

use crate::agent_and_flow_invocations::{frame_names, Frame, EVENT_STREAM};
use crate::knowledge_base_retrieval::{collapsed, Emulator};
use crate::sessions::call;
use crate::streaming_retrieval::{agentic_request, retriever, stream_post, StreamReply};

/// The bucket the suite's source objects live in.
const BUCKET: &str = "agentic-managed-sources";

/// The one object the suite ingests, as `(key, text)`.
const SOURCE: (&str, &str) = (
    "harbour/pier.txt",
    "Pier nine is dredged every spring by the harbour crew.",
);

/// The query the retrievals are run for: it shares terms with the ingested passage.
const QUERY: &str = "pier dredging schedule";

/// A model the Bedrock Runtime data plane of this emulator publishes and serves a streamed
/// conversation from, which a `CUSTOM` retrieval may be planned with.
const CHAT_MODEL: &str = "arn:aws:bedrock:us-west-2::foundation-model/\
     anthropic.claude-3-5-sonnet-20240620-v1:0";

/// A model that plane does not hold at all.
const ABSENT_MODEL: &str =
    "arn:aws:bedrock:us-west-2::foundation-model/amazon.absent-planner-v9:0";

/// A model that plane holds and the Converse API does not serve: an embeddings model is no
/// text or chat model, so no conversation is streamed against it.
const EMBEDDING_MODEL: &str =
    "arn:aws:bedrock:us-west-2::foundation-model/amazon.titan-embed-text-v2:0";

/// A model that plane holds as RETIRED: the identifier names a resource, and that resource
/// serves no inference.
const END_OF_LIFE_MODEL: &str =
    "arn:aws:bedrock:us-west-2::foundation-model/anthropic.claude-v2:1";

/// A Kendra index ARN matching the Bedrock Agent model's `KendraIndexArn` pattern, for the
/// row whose knowledge base is a Kendra one.
const KENDRA_INDEX: &str =
    "arn:aws:kendra:us-west-2:000000000000:index/aaaaaaaa-1111-2222-3333-444444444444";

/// The `AgenticRetrieveStreamResponseOutput` members this suite reads off the stream
/// (`smithy_query(query="shape",shape="AgenticRetrieveStreamResponseOutput")`).
const TRACE_EVENT: &str = "traceEvent";
const RESPONSE_EVENT: &str = "responseEvent";
const RESULT_EVENT: &str = "result";
const VALIDATION_EVENT: &str = "validationException";
const RESOURCE_NOT_FOUND_EVENT: &str = "resourceNotFoundException";

/// The `AgenticRetrieveStep` the agent reports for deciding what to read
/// (`smithy_query(query="shape",shape="AgenticRetrieveStep")`).
const PLANNING_STEP: &str = "Planning";

/// See [`PLANNING_STEP`]: the step the reading itself is reported under.
const RETRIEVAL_STEP: &str = "Retrieval";

/// The `AgenticRetrieveMetadata` key an item of an agentic retrieval carries the identity of
/// its document under.
const DOCUMENT_ID_METADATA: &str = "_document_id";

/// The most iterations the service plans, which a caller learns from the refusal of a
/// request past it.
const MAX_AGENT_ITERATION: i64 = 5;

/// One emulator holding a service-managed knowledge base over the one ingested object.
struct Managed {
    emulator: Emulator,
    /// The service-managed knowledge base, with the object ingested into it.
    knowledge_base_id: String,
    /// The data source that ingestion ran over.
    data_source_id: String,
    /// The passage the ingestion recorded for the object.
    passage: String,
}

impl Managed {
    async fn new(index: &str) -> Self {
        let emulator = Emulator::new(index);
        emulator.put_object(BUCKET, SOURCE.0, SOURCE.1);
        let knowledge_base_id = emulator.managed_knowledge_base("harbour").await;
        let data_source_id = emulator
            .managed_data_source(&knowledge_base_id, "harbour", BUCKET)
            .await;
        emulator
            .data_source_ready(&knowledge_base_id, &data_source_id)
            .await;
        emulator
            .ingest(&knowledge_base_id, &data_source_id)
            .await;
        Self {
            emulator,
            knowledge_base_id,
            data_source_id,
            passage: collapsed(SOURCE.1),
        }
    }

    /// One `AgenticRetrieveStream` call.
    async fn agentic(&self, body: Value) -> StreamReply {
        stream_post(&self.emulator.router, "/agenticRetrieveStream", body).await
    }

    /// The `s3://` URI of the ingested object, which is the identity its knowledge base
    /// addresses the document by.
    fn document_id(&self) -> String {
        format!("s3://{BUCKET}/{}", SOURCE.0)
    }
}

/// The steps the trace events of one stream report, in order.
fn trace_steps(frames: &[Frame]) -> Vec<String> {
    frames
        .iter()
        .filter(|frame| frame.name == TRACE_EVENT)
        .map(|frame| {
            frame.payload["attributes"]["step"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The one `result` event of a stream, asserting the stream ends on exactly one.
fn single_result<'frames>(case: &str, frames: &'frames [Frame]) -> &'frames Value {
    let results: Vec<&Frame> = frames
        .iter()
        .filter(|frame| frame.name == RESULT_EVENT)
        .collect();
    assert_eq!(
        results.len(),
        1,
        "case {case:?}: expected exactly one result event, got {:?}",
        frame_names(frames)
    );
    assert_eq!(
        frames.last().map(|frame| frame.name.as_str()),
        Some(RESULT_EVENT),
        "case {case:?}: the stream must END on its result event, got {:?}",
        frame_names(frames)
    );
    &results[0].payload
}

/// The sentence this operation refuses a knowledge base it does not serve with. The
/// knowledge base the retriever named is the one variable part.
fn unsupported_knowledge_base(identifier: &str) -> String {
    format!("Knowledge Base with id {identifier} is not supported for AgenticRetrieveStream")
}

/// RULE: the retrievers this operation serves are the knowledge bases whose vector store the
/// SERVICE manages; a knowledge base of any other kind is refused with the modelled
/// `ValidationException` (400) naming it, before any stream opens — while the same knowledge
/// base still serves the plane's own `Retrieve`, so what the refusal reports is
/// admissibility and not a knowledge base that cannot be read.
#[tokio::test]
async fn only_a_service_managed_knowledge_base_is_a_retriever_of_this_operation() {
    let managed = Managed::new("agentic-admissibility").await;

    // A self-managed vector knowledge base over the suite's own index, and a Kendra one:
    // both kinds the model declares beside the service-managed one
    // (`smithy_query(query="shape",shape="KnowledgeBaseType")` -> VECTOR, KENDRA, SQL,
    // MANAGED), each created the way its own kind is.
    let vector_id = managed
        .emulator
        .knowledge_base("harbour-vector", "agentic-admissibility")
        .await;
    let (status, body) = call(
        &managed.emulator.router,
        "PUT",
        "/knowledgebases/",
        json!({
            "name": "harbour-kendra",
            "roleArn": "arn:aws:iam::000000000000:role/service-role/\
                         AmazonBedrockExecutionRoleForKnowledgeBase",
            "knowledgeBaseConfiguration": {
                "type": "KENDRA",
                "kendraKnowledgeBaseConfiguration": { "kendraIndexArn": KENDRA_INDEX },
            },
        }),
    )
    .await;
    assert_eq!(
        status, 202,
        "setup: expected CreateKnowledgeBase -> 202, got {status} {body:?}"
    );
    let kendra_id = body["knowledgeBase"]["knowledgeBaseId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: no knowledgeBaseId in {body:?}"))
        .to_string();

    // (case, the knowledge base the retriever names, whether the operation serves it)
    let rows: Vec<(&str, &str, bool)> = vec![
        (
            "the service-managed kind, whose store the service provisions",
            managed.knowledge_base_id.as_str(),
            true,
        ),
        (
            "a self-managed vector knowledge base over a customer index",
            vector_id.as_str(),
            false,
        ),
        ("a Kendra knowledge base", kendra_id.as_str(), false),
        (
            "a Kendra knowledge base beside a model the planner could not use either",
            kendra_id.as_str(),
            false,
        ),
    ];

    for (case, identifier, served) in rows {
        // Every row carries the SAME planner reference, one no model of the inference plane
        // answers to: which knowledge bases the operation serves is decided on the
        // knowledge bases, so a request naming one it does not serve earns that refusal
        // whatever else it carries.
        let planner = json!({
            "agenticRetrieveConfiguration": {
                "foundationModelType": "CUSTOM",
                "foundationModelConfiguration": {
                    "type": "BEDROCK_FOUNDATION_MODEL",
                    "bedrockFoundationModelConfiguration": {
                        "modelConfiguration": { "modelArn": ABSENT_MODEL },
                    },
                },
            },
        });
        let extra = if case.contains("could not use either") {
            let mut extra = planner;
            extra["generateResponse"] = json!(false);
            extra
        } else {
            json!({ "generateResponse": false })
        };
        let reply = managed
            .agentic(agentic_request(
                QUERY,
                json!([retriever(identifier, None)]),
                extra,
            ))
            .await;
        if served {
            assert_eq!(
                reply.status,
                200,
                "case {case:?}: expected the retrieval to be streamed, got {} {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            let frames = reply.frames(case);
            single_result(case, &frames);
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
        assert_eq!(
            reply.message(case),
            unsupported_knowledge_base(identifier),
            "case {case:?}: expected the sentence for this class, got {:?}",
            reply.message(case)
        );
        assert_ne!(
            reply.content_type, EVENT_STREAM,
            "case {case:?}: a refused request must not answer an event stream"
        );
    }

    // The knowledge base the agentic route refuses still serves this plane's own
    // `Retrieve`, which is what makes the refusal one about admissibility.
    let (status, answered) = call(
        &managed.emulator.router,
        "POST",
        &format!("/knowledgebases/{vector_id}/retrieve"),
        json!({ "retrievalQuery": { "text": QUERY } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the refused knowledge base still serves Retrieve\": expected 200, got \
         {status} {answered:?}"
    );
}

/// RULE: what an agentic retrieval over a service-managed knowledge base reports is what
/// that knowledge base's own ingestion recorded — the passage verbatim, annotated with the
/// identity of the document it came from — and the plane's own `Retrieve` names that
/// document by the same identity.
#[tokio::test]
async fn the_items_are_the_chunks_the_managed_store_holds() {
    let managed = Managed::new("agentic-passage").await;
    let case = "a knowledge base that has ingested one object";
    let reply = managed
        .agentic(agentic_request(
            QUERY,
            json!([retriever(&managed.knowledge_base_id, None)]),
            json!({ "generateResponse": false }),
        ))
        .await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: expected 200, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let frames = reply.frames(case);
    let result = single_result(case, &frames);
    let items = result["results"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the result event carries results, got {result:?}"))
        .clone();
    assert_eq!(
        items.len(),
        1,
        "case {case:?}: expected the one ingested passage, got {items:?}"
    );
    assert_eq!(
        items[0]["content"]["text"].as_str(),
        Some(managed.passage.as_str()),
        "case {case:?}: expected the passage the ingestion recorded, got {:?}",
        items[0]
    );
    assert_eq!(
        items[0]["metadata"][DOCUMENT_ID_METADATA].as_str(),
        Some(managed.document_id().as_str()),
        "case {case:?}: expected the item to name the document it came from, got {:?}",
        items[0]["metadata"]
    );

    // The same identity names the document in a `Retrieve` of the same knowledge base, so
    // one notion of a document's identity answers for both reads.
    let (status, answered) = call(
        &managed.emulator.router,
        "POST",
        &format!("/knowledgebases/{}/retrieve", managed.knowledge_base_id),
        json!({ "retrievalQuery": { "text": QUERY } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected Retrieve -> 200, got {status} {answered:?}"
    );
    assert_eq!(
        answered["retrievalResults"][0]["documentId"].as_str(),
        Some(managed.document_id().as_str()),
        "case {case:?}: expected Retrieve to name the same document, got {answered:?}"
    );

    // A knowledge base that has ingested nothing reports no item — and is still streamed,
    // rather than reported as a knowledge base whose store could not be queried.
    let case = "a service-managed knowledge base that has ingested nothing";
    let empty = managed.emulator.managed_knowledge_base("harbour-empty").await;
    let reply = managed
        .agentic(agentic_request(
            QUERY,
            json!([retriever(&empty, None)]),
            json!({ "generateResponse": false }),
        ))
        .await;
    assert_eq!(
        reply.status,
        200,
        "case {case:?}: expected 200, got {} {:?}",
        reply.status,
        String::from_utf8_lossy(&reply.body)
    );
    let frames = reply.frames(case);
    let result = single_result(case, &frames);
    assert_eq!(
        result["results"].as_array().map(Vec::len),
        Some(0),
        "case {case:?}: expected no item at all, got {result:?}"
    );
}

/// RULE: one stream carries the steps the retrieval took, then the generated answer, then
/// the one result event it ends on; the planning step is reported only for a retrieval the
/// request allowed an iteration, and the response events spell exactly the answer the result
/// reports.
#[tokio::test]
async fn the_stream_reports_the_steps_then_the_answer_then_one_result() {
    let managed = Managed::new("agentic-steps").await;

    // (case, the members merged into the request, whether an answer was asked for, whether
    // the agent was allowed to plan)
    let rows: Vec<(&str, Value, bool, bool)> = vec![
        (
            "the iteration count the model defaults to",
            json!({}),
            true,
            true,
        ),
        (
            "one iteration, and no answer asked for",
            json!({
                "agenticRetrieveConfiguration": { "maxAgentIteration": 1 },
                "generateResponse": false,
            }),
            false,
            true,
        ),
        (
            "the most iterations the service plans",
            json!({ "agenticRetrieveConfiguration": { "maxAgentIteration": MAX_AGENT_ITERATION } }),
            true,
            true,
        ),
        (
            "no iteration at all, so nothing is planned",
            json!({
                "agenticRetrieveConfiguration": { "maxAgentIteration": 0 },
                "generateResponse": false,
            }),
            false,
            false,
        ),
    ];

    for (case, extra, answered, planned) in rows {
        let reply = managed
            .agentic(agentic_request(
                QUERY,
                json!([retriever(&managed.knowledge_base_id, None)]),
                extra,
            ))
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected 200, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let frames = reply.frames(case);
        let result = single_result(case, &frames);

        let steps = trace_steps(&frames);
        let wanted: Vec<&str> = if planned {
            vec![PLANNING_STEP, RETRIEVAL_STEP]
        } else {
            vec![RETRIEVAL_STEP]
        };
        assert_eq!(
            steps, wanted,
            "case {case:?}: expected the steps the retrieval really took, got {steps:?}"
        );
        for frame in &frames {
            if frame.name != TRACE_EVENT {
                continue;
            }
            assert!(
                frame.payload["id"].as_str().is_some_and(|id| !id.is_empty()),
                "case {case:?}: every step is identified on its own, got {:?}",
                frame.payload
            );
            assert!(
                frame.payload["timestamp"].as_i64().unwrap_or_default() > 0,
                "case {case:?}: every step is stamped with the instant it ran, got {:?}",
                frame.payload
            );
            assert_eq!(
                frame.payload["attributes"]["status"].as_str(),
                Some("SUCCEEDED"),
                "case {case:?}: a step that ran to completion reports it, got {:?}",
                frame.payload
            );
        }

        // Every event before the result is a step or a chunk of the answer, and the answer's
        // chunks spell what the result reports.
        let spelled: String = frames
            .iter()
            .filter(|frame| frame.name == RESPONSE_EVENT)
            .map(|frame| frame.payload["text"].as_str().unwrap_or_default().to_string())
            .collect();
        if !answered {
            assert!(
                !frame_names(&frames).contains(&RESPONSE_EVENT),
                "case {case:?}: a retrieval asked for no answer streams none, got {:?}",
                frame_names(&frames)
            );
            assert!(
                result.get("generatedResponse").is_none(),
                "case {case:?}: a retrieval asked for no answer reports none, got {result:?}"
            );
            continue;
        }
        let answer = result["generatedResponse"]["answer"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the result carries the answer, got {result:?}"))
            .to_string();
        assert_eq!(
            spelled, answer,
            "case {case:?}: the response events must spell the answer the result reports"
        );
        assert!(
            answer.contains(managed.passage.as_str()),
            "case {case:?}: the answer quotes the retrieved passage, got {answer:?}"
        );
    }
}

/// RULE: the service plans at most [`MAX_AGENT_ITERATION`] iterations, so a request asking
/// for more is refused with the modelled `ValidationException` (400) before any stream
/// opens, while every count up to it is served.
#[tokio::test]
async fn a_request_past_the_iteration_ceiling_is_refused() {
    let managed = Managed::new("agentic-iterations").await;

    // (case, the iterations the request allows, whether the service plans that many)
    let rows: Vec<(&str, i64, bool)> = vec![
        ("no iteration at all, the floor the model states", 0, true),
        ("one iteration", 1, true),
        ("the ceiling itself", MAX_AGENT_ITERATION, true),
        ("one iteration past the ceiling", MAX_AGENT_ITERATION + 1, false),
        ("far past the ceiling", 100, false),
    ];

    for (case, iterations, served) in rows {
        let reply = managed
            .agentic(agentic_request(
                QUERY,
                json!([retriever(&managed.knowledge_base_id, None)]),
                json!({
                    "agenticRetrieveConfiguration": { "maxAgentIteration": iterations },
                    // An answer takes an iteration, so a retrieval allowed none cannot be
                    // asked for one — the rule this operation states for that pair.
                    "generateResponse": false,
                }),
            ))
            .await;
        if served {
            assert_eq!(
                reply.status,
                200,
                "case {case:?}: expected the retrieval to be streamed, got {} {:?}",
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
        assert_eq!(
            reply.message(case),
            format!(
                "The max number of agent iterations ({iterations}) exceeds the maximum \
                 allowed ({MAX_AGENT_ITERATION})."
            ),
            "case {case:?}: expected the sentence reporting the count and the bound, got {:?}",
            reply.message(case)
        );
        assert_ne!(
            reply.content_type, EVENT_STREAM,
            "case {case:?}: a refused request must not answer an event stream"
        );
    }
}

/// RULE: a memory configuration says WHAT the retrieval reads from the memory it names —
/// either the session whose history is restored or the long-term namespaces the agent may
/// retrieve from — so one that says neither is refused for that rule, whatever this emulator
/// holds, while one that does say it is refused for the memory this emulator holds none of.
#[tokio::test]
async fn a_memory_configuration_has_to_say_what_it_reads() {
    let managed = Managed::new("agentic-memory").await;

    // (case, the memoryConfiguration the request carries, the whole sentence the refusal
    // states when the service's own rule decides it, or the member an unservable leg's
    // refusal names)
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "a memory configuration naming neither leg",
            json!({ "memoryId": "Memory-abcdefghij" }),
            // The sentence this error class is worded with on the wire, naming the member
            // and both alternatives.
            "memoryConfiguration must include at least one of sessionBinding (short-term \
             memory) or retrievalConfigs (long-term memory).",
        ),
        (
            "a memory configuration naming the session to continue",
            json!({
                "memoryId": "Memory-abcdefghij",
                "sessionBinding": { "actorId": "actor-1", "sessionId": "session-1" },
            }),
            "memoryConfiguration",
        ),
        (
            "a memory configuration naming a long-term namespace to read",
            json!({
                "memoryId": "Memory-abcdefghij",
                "retrievalConfigs": [{ "namespace": "support/tickets" }],
            }),
            "memoryConfiguration",
        ),
    ];

    for (case, memory, stated) in rows {
        let reply = managed
            .agentic(agentic_request(
                QUERY,
                json!([retriever(&managed.knowledge_base_id, None)]),
                json!({ "memoryConfiguration": memory, "generateResponse": false }),
            ))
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
        assert!(
            reply.message(case).contains(stated),
            "case {case:?}: the refusal must state {stated:?}, got {:?}",
            reply.message(case)
        );
    }
}

/// RULE: the model a `CUSTOM` retrieval names is resolved by the PLANNER, which is what the
/// accepted retrieval runs first — so a reference the planner cannot use ends the 200 stream
/// on the member of its own error CLASS, carrying the sentence the call the planner made
/// failed with, after the step it got through, rather than replacing the stream with an HTTP
/// refusal.
#[tokio::test]
async fn a_model_the_planner_cannot_use_ends_the_stream_on_its_error_member() {
    let managed = Managed::new("agentic-planner").await;

    /// The sentence the planner reports for a call that failed under `error` with
    /// `message`: what the planner's own client makes of a failed call.
    fn reported(error: &str, message: &str) -> String {
        format!("An error occurred ({error}) when calling the ConverseStream operation: {message}")
    }

    // The sentences the inference plane states for each class, read from that plane rather
    // than restated here, so the planner cannot drift from the call it reports.
    let invalid_identifier =
        service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::
            INVALID_MODEL_IDENTIFIER_MESSAGE;
    let retired = service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::
        END_OF_LIFE_MESSAGE;
    let unsupported = service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::
        CONVERSE_STREAM_UNSUPPORTED_MODEL_MESSAGE;

    /// One row of the planner table: the model the retrieval is planned with, and the
    /// member and the whole sentence the stream must end on — `None` where the planner can
    /// use the model.
    struct Row {
        case: &'static str,
        model: &'static str,
        refusal: Option<(&'static str, String)>,
    }

    // (the model the retrieval is planned with, the member and the whole sentence the
    // stream must end on)
    let rows: Vec<Row> = vec![
        Row {
            case: "a model the inference plane serves a streamed conversation from",
            model: CHAT_MODEL,
            refusal: None,
        },
        Row {
            case: "a foundation-model reference the inference plane does not hold",
            model: ABSENT_MODEL,
            refusal: Some((
                VALIDATION_EVENT,
                reported("ValidationException", invalid_identifier),
            )),
        },
        Row {
            case: "a model nothing streams a turn against, so the planner cannot stream",
            model: EMBEDDING_MODEL,
            refusal: Some((VALIDATION_EVENT, reported("ValidationException", unsupported))),
        },
        Row {
            case: "a model the plane holds as retired, which serves no inference",
            model: END_OF_LIFE_MODEL,
            refusal: Some((
                RESOURCE_NOT_FOUND_EVENT,
                reported("ResourceNotFoundException", retired),
            )),
        },
    ];

    for Row {
        case,
        model,
        refusal,
    } in rows
    {
        let reply = managed
            .agentic(agentic_request(
                QUERY,
                json!([retriever(&managed.knowledge_base_id, None)]),
                json!({
                    "agenticRetrieveConfiguration": {
                        "foundationModelType": "CUSTOM",
                        "foundationModelConfiguration": {
                            "type": "BEDROCK_FOUNDATION_MODEL",
                            "bedrockFoundationModelConfiguration": {
                                "modelConfiguration": { "modelArn": model },
                            },
                        },
                    },
                }),
            ))
            .await;
        // The request itself was well formed, so it earns the 200 its stream travels in
        // whichever way the planner then fared.
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: expected 200, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let frames = reply.frames(case);
        let Some((member, sentence)) = refusal else {
            single_result(case, &frames);
            for refused in [VALIDATION_EVENT, RESOURCE_NOT_FOUND_EVENT] {
                assert!(
                    !frame_names(&frames).contains(&refused),
                    "case {case:?}: a planner that could use the model refuses nothing, got \
                     {:?}",
                    frame_names(&frames)
                );
            }
            continue;
        };
        let last = frames
            .last()
            .unwrap_or_else(|| panic!("case {case:?}: the stream carries at least one frame"));
        assert_eq!(
            last.name, member,
            "case {case:?}: expected the stream to END on the member of the class the call \
             failed under, got {:?}",
            frame_names(&frames)
        );
        assert_eq!(
            last.message_type, "exception",
            "case {case:?}: an in-band error travels as an exception frame, got {:?}",
            last.message_type
        );
        assert_eq!(
            last.payload["message"].as_str(),
            Some(sentence.as_str()),
            "case {case:?}: expected the sentence the call the planner made failed with, got \
             {:?}",
            last.payload
        );
        for frame in &frames[..frames.len() - 1] {
            assert_eq!(
                frame.name, TRACE_EVENT,
                "case {case:?}: only the steps it got through precede the refusal, got {:?}",
                frame_names(&frames)
            );
        }
        assert_eq!(
            trace_steps(&frames),
            vec![PLANNING_STEP],
            "case {case:?}: the step the refusal stopped is the planning one, got {:?}",
            trace_steps(&frames)
        );
        assert!(
            !frame_names(&frames).contains(&RESULT_EVENT),
            "case {case:?}: a refused retrieval reports no result, got {:?}",
            frame_names(&frames)
        );
    }

    // The data source the passages came from is the one the ingestion ran over, so the
    // retrieval the planner refused changed nothing about what the knowledge base holds.
    let (status, listed) = call(
        &managed.emulator.router,
        "POST",
        &format!(
            "/knowledgebases/{}/datasources/{}/documents",
            managed.knowledge_base_id, managed.data_source_id
        ),
        json!({}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the refused retrieval changed nothing\": expected 200, got {status} {listed:?}"
    );
    assert_eq!(
        listed["documentDetails"].as_array().map(Vec::len),
        Some(1),
        "case \"the refused retrieval changed nothing\": expected the one ingested document, \
         got {listed:?}"
    );
}
