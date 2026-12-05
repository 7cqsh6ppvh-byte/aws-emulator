// SPDX-License-Identifier: CC0-1.0

//! @op AgenticRetrieveStream
//!
//! `POST /agenticRetrieveStream -> 200`. Serves one agentic retrieval as a
//! `vnd.amazon.eventstream` body: a `traceEvent` per STEP the retrieval took, the
//! `responseEvent` carrying the answer generated from what it found, and — last — the one
//! `result` event carrying the items and that answer whole. Those are the members the
//! modelled `AgenticRetrieveStreamResponseOutput` union declares for a retrieval that
//! completes, and they travel in the order the retrieval produced them, so a client reading
//! the stream sees the steps, then the text, then the result the stream ENDS on.
//!
//! ## What is real here
//!
//! * every retriever names a KNOWLEDGE BASE of the Bedrock Agent build-time plane whose
//!   vector store the SERVICE manages, which is the one kind this operation serves (see
//!   below), and the items reported for it are the chunks its ingestion recorded, ranked by
//!   the same nearest-neighbour geometry `Retrieve` and `RetrieveAndGenerate` answer from
//!   (`crate::state::knowledge_base_retrieval`), so the three cannot disagree about what a
//!   knowledge base holds. A knowledge base that plane does not hold is the modelled
//!   `ResourceNotFoundException` (HTTP 404), never an empty result;
//! * the query is the text of the last message the CONVERSATION carries from the user,
//!   which is what the retrieval is run for;
//! * `retrievalOverrides` is honoured: `filter` narrows the items to those whose own
//!   metadata it admits and `maxNumberOfResults` bounds how many each retriever reports;
//! * every citation of the generated answer carries the SPAN of the answer its item was
//!   quoted into and the position of that item in `results`, so a client resolves a
//!   citation to the item it came from;
//! * the STEPS the trace reports are the steps the retrieval really took: the planning the
//!   request allowed it ([`plans_the_retrieval`] — a retrieval allowed no iteration is read
//!   without planning, so no planning step is reported for one) and the read that planning
//!   called for, each naming the query it ran and the retrievers it went to.
//!
//! NO LANGUAGE MODEL RUNS IN THIS EMULATOR: the answer is the one
//! `crate::state::generated_answer` composes, which says so and then quotes the retrieved
//! passages exactly as the ingestion recorded them. A `CUSTOM` retrieval resolves the model
//! it names against the catalogue the Bedrock Runtime data plane serves inference from, so
//! the answer names a model this emulator really publishes; a `MANAGED` one is generated
//! against the model the service selects, which the answer says it was.
//!
//! ## What it refuses rather than answers
//!
//! The rules the SERVICE itself states about a request are read FIRST, before anything the
//! request names is resolved, because such a request is wrong whatever the stores hold: a
//! guardrail is only evaluated beside the model a `CUSTOM` retrieval names, a generated
//! response takes an iteration so it cannot be asked for beside `maxAgentIteration` 0, a
//! memory configuration says what it reads from the memory it names, a message's content
//! text is bounded, and each retriever reads a knowledge base of its own
//! ([`inconsistent_request`]). Each is the modelled `ValidationException` (HTTP 400) — the
//! status class that tells a client to fix the request — rather than the 404 the knowledge
//! base it named would have answered.
//!
//! Which knowledge bases are RETRIEVERS of this operation is then decided on each knowledge
//! base itself: the agent plans over the store the SERVICE manages, so a knowledge base of
//! any other kind is refused with the same 400 ([`unsupported_knowledge_base_message`]),
//! after the 404 a knowledge base nothing holds earns.
//!
//! A bound on the PLANNING the service runs over those retrievers is read once they are
//! resolved, not before: the ceiling on `maxAgentIteration` bounds how many passes the
//! planner makes over the knowledge bases a retrieval reads, so it is decided on a
//! retrieval whose knowledge bases are there to be read ([`iteration_ceiling`]) — one
//! naming a knowledge base nothing holds earns that knowledge base's 404 whatever iteration
//! count it asks for.
//!
//! A refusal the accepted retrieval runs INTO travels on the stream instead, as the union's
//! own error member: the model a `CUSTOM` retrieval names is resolved by the planner, which
//! is the first thing the retrieval does, so a reference the planner cannot use ends the
//! stream on its `validationException` member ([`PlannerRefusal`]) rather than replacing the
//! 200 the request already earned.
//!
//! A leg this emulator cannot compute is REFUSED with the same error, because a
//! plausible-looking success is worse than an error: a retrieval that
//! ignored the member would report items the caller asked to have filtered, reordered or
//! withheld. Those legs are `policyConfiguration` (no guardrail policy is evaluated, so
//! neither an intervention nor its absence can be reported), `memoryConfiguration` (this
//! emulator holds no AgentCore memory to read), `retrievalInstructionConfiguration` (it
//! names a build-time instruction resource nothing here applies), a reranking model (no
//! reranker runs, so the order one would put the items in cannot be computed) and a Mantle
//! foundation model (not a model this emulator publishes). `nextToken` is NOT one of them:
//! this service hands out none, so there is no cursor of this operation for a value of it to
//! disagree with and nothing of the answer depends on one — a request carrying a well-formed
//! token is answered exactly as the same request without it.
//!
//! `userContext` IS served: it names the identity the items are narrowed to the authorized
//! documents of, and that narrowing withholds nothing here, because no document of a
//! knowledge base is ingested with an access control list and a document no ACL names is
//! withheld from nobody (the rule is stated once, in
//! [`crate::state::knowledge_base_retrieval`]).
//!
//! This operation is hand-authored rather than generated: its output is a `@streaming`
//! union, which the op-stub generator declines (`src/ops/SKIPPED_STUBS.md`) and whose
//! generated `ErasedOperation` shim would decline the request. The framing and the routing
//! seam live in `service_common::event_stream`, the shapes in
//! `super::types::agentic_retrieve_stream_types`, and `crate::service` routes a request
//! here through `Service::override_operation`.
//!
//! ## Input
//!
//! * `messages` (AgenticRetrieveMessages, len 1..) **required** — the conversation.
//! * `retrievers` (AgenticRetrievers, len 1..) **required** — what to read.
//! * `agenticRetrieveConfiguration` (AgenticRetrieveConfiguration) **required** — its
//!   `foundationModelType` is one of CUSTOM | MANAGED (default MANAGED).
//! * `policyConfiguration`, `nextToken` (len 1..2048, pattern `^\S*$`), `userContext`,
//!   `memoryConfiguration`, `retrievalInstructionConfiguration`, `generateResponse`
//!   (Boolean, default true).
//!
//! ## Output
//!
//! * `stream` (AgenticRetrieveStreamResponseOutput, `@httpPayload`, `@streaming`)
//!   **required** — the body; the response binds no modelled header.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (403), `BadGatewayException` (502), `ConflictException` (409),
//!   `DependencyFailedException` (424), `InternalServerException` (500),
//!   `ResourceNotFoundException` (404), `ServiceQuotaExceededException` (400),
//!   `ThrottlingException` (429), `ValidationException` (400).

#[allow(unused_imports)]
use super::types::*;

use aws_smithy_runtime_api::http::{Request, Response};
use service_common::event_stream::{
    error_response, event_stream_only_response, frame_event, read_request, EventStreamOperation,
    RequestRefusal,
};
use smithy_server_runtime::{BoxFuture, OperationContext, ServerHttpProtocol, Service};

use crate::state::generated_answer as generation;
use crate::state::knowledge_base_retrieval as retrieval;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice.json");

/// The operation's MODELED errors; `#[operation_error]` accepts only variants the model
/// declares for it. No `Scaffolded` wrapper: this operation is implemented, so the 501
/// channel has nothing to carry.
#[smithy_macros::operation_error("com.amazonaws.bedrockagentruntime#AgenticRetrieveStream")]
#[derive(Debug)]
pub enum AgenticRetrieveStreamError {
    AccessDeniedException(AccessDeniedException),
    BadGatewayException(BadGatewayException),
    ConflictException(ConflictException),
    DependencyFailedException(DependencyFailedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ServiceQuotaExceededException(ServiceQuotaExceededException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's modelled 400 `ValidationException`, naming the member that was wrong
/// and what it requires.
fn validation(message: impl Into<String>) -> AgenticRetrieveStreamError {
    AgenticRetrieveStreamError::ValidationException(ValidationException {
        message: Some(message.into()),
    })
}

/// This operation's modelled 404 `ResourceNotFoundException`.
fn not_found(message: String) -> AgenticRetrieveStreamError {
    AgenticRetrieveStreamError::ResourceNotFoundException(ResourceNotFoundException {
        message: Some(message),
    })
}

/// This operation's modelled 500 `InternalServerException`.
fn internal(message: impl Into<String>) -> AgenticRetrieveStreamError {
    AgenticRetrieveStreamError::InternalServerException(InternalServerException {
        message: Some(message.into()),
        reason: None,
    })
}

/// This operation's modelled 424 `DependencyFailedException`: the knowledge base's content
/// does not live anywhere this plane can read it.
fn dependency_failed(resource: String) -> AgenticRetrieveStreamError {
    AgenticRetrieveStreamError::DependencyFailedException(DependencyFailedException {
        message: Some(retrieval::unreachable_store_message(&resource)),
        resource_name: Some(resource),
    })
}

/// This operation's modelled 400 `ServiceQuotaExceededException`, answered when a resource
/// guard of this emulator is reached.
fn quota(message: String) -> AgenticRetrieveStreamError {
    AgenticRetrieveStreamError::ServiceQuotaExceededException(ServiceQuotaExceededException {
        message: Some(message),
    })
}

/// The `AgenticRetrieveStreamResponseOutput` members a completed retrieval travels under,
/// which the frames carry as their `:event-type`
/// (`smithy_query(query="shape",shape="AgenticRetrieveStreamResponseOutput")`).
const RESULT_EVENT: &str = "result";

/// See [`RESULT_EVENT`]: the member the generated answer travels under.
const RESPONSE_EVENT: &str = "responseEvent";

/// See [`RESULT_EVENT`]: the member one step of the retrieval travels under.
const TRACE_EVENT: &str = "traceEvent";

/// See [`RESULT_EVENT`]: the member a refusal the retrieval ran into travels under, once the
/// request itself has been admitted.
const VALIDATION_EVENT: &str = "validationException";

/// See [`RESULT_EVENT`]: the member such a refusal travels under when what it reports is a
/// resource that is not there.
const RESOURCE_NOT_FOUND_EVENT: &str = "resourceNotFoundException";

/// The `AgenticRetrieveStep` the agent reports for deciding WHAT to read
/// (`smithy_query(query="shape",shape="AgenticRetrieveStep")` -> Planning, Retrieval,
/// SpeculativeRetrieval, FullDocumentExpansion, SessionHistoryLoad, CodeExecution).
const PLANNING_STEP: &str = "Planning";

/// See [`PLANNING_STEP`]: the step the reading itself is reported under.
const RETRIEVAL_STEP: &str = "Retrieval";

/// The `AgenticRetrieveStatus` of a step that ran to completion
/// (`smithy_query(query="shape",shape="AgenticRetrieveStatus")` -> IN_PROGRESS, SUCCEEDED,
/// FAILED). Every step this service reports has already completed when its trace is framed.
const STEP_SUCCEEDED: &str = "SUCCEEDED";

/// See [`STEP_SUCCEEDED`]: the status of the step a refusal stopped.
const STEP_FAILED: &str = "FAILED";

/// The `AgenticRetrieveType` a retriever of this operation is
/// (`smithy_query(query="shape",shape="AgenticRetrieveType")` -> BedrockKnowledgeBase,
/// BedrockAgentCoreMemory): every retriever names a knowledge base.
const KNOWLEDGE_BASE_SOURCE: &str = "BedrockKnowledgeBase";

/// The `message` the Planning step reports.
///
/// NO LANGUAGE MODEL RUNS IN THIS EMULATOR, so nothing reformulates the question into
/// sub-queries: the plan a retrieval really runs is one read of every retriever the request
/// named, for the question the conversation carries, and the step says so.
const PLANNING_STEP_MESSAGE: &str =
    "Planned one retrieval per retriever for the last user message of the conversation; no \
     model reformulated the query, so the plan is that message.";

/// The `message` the Retrieval step reports: the reading the plan called for, which is what
/// the items of the result event came from.
const RETRIEVAL_STEP_MESSAGE: &str =
    "Read every retriever the plan named with the planned query and ranked what they \
     returned, most relevant first.";

/// The `ConversationRole` whose message a retrieval is run for
/// (`smithy_query(query="shape",shape="ConversationRole")` -> user, assistant).
const USER_ROLE: &str = "user";

/// The `FoundationModelType` that names a model in the REQUEST
/// (`smithy_query(query="shape",shape="FoundationModelType")` -> CUSTOM, MANAGED).
const CUSTOM_MODEL: &str = "CUSTOM";

/// The `FoundationModelConfigurationType` whose model this emulator publishes
/// (`smithy_query(query="shape",shape="FoundationModelConfigurationType")` ->
/// BEDROCK_FOUNDATION_MODEL, MANTLE_FOUNDATION_MODEL).
const BEDROCK_FOUNDATION_MODEL: &str = "BEDROCK_FOUNDATION_MODEL";

/// The `AgenticRetrieveRerankingModelType` that asks for NO reranking
/// (`smithy_query(query="shape",shape="AgenticRetrieveRerankingModelType")` -> CUSTOM,
/// MANAGED, NONE).
const NO_RERANKING: &str = "NONE";

/// The media type of a retrieved item's content: the chunk's text, exactly as the
/// ingestion recorded it.
const TEXT_MEDIA_TYPE: &str = "text/plain";

/// The `AgenticRetrieveMetadata` key an item of an agentic retrieval carries the identity of
/// its DOCUMENT under: the document the chunk came from, as the knowledge base addresses one
/// ([`retrieval::document_identity`]).
///
/// RECORDED, not modelled: `AgenticRetrieveMetadata` is an open map, and this is the key the
/// retrieval the SERVICE runs annotates every item with — the system fields of such a
/// retrieval are spelled with a leading underscore, which is what keeps them apart from the
/// metadata a document's own ingestion recorded.
const DOCUMENT_ID_METADATA: &str = "_document_id";

/// The operation name, which names the IAM action this call is authorized against
/// (`bedrock:AgenticRetrieveStream`). Declared here because this operation has no generated
/// `impl Operation` to carry a `NAME`.
const OPERATION_NAME: &str = "AgenticRetrieveStream";

/// The literal single segment of this operation's modelled URI,
/// `POST /agenticRetrieveStream`.
const SEGMENT: &str = "agenticRetrieveStream";

/// The `AgenticRetrieveStream` operation.
///
/// Owns the shared engine (the constructor seam). Held by `crate::service` behind an
/// `EventStreamRoute`, because the generated routing table cannot serve a
/// `@streaming`-output operation.
pub struct AgenticRetrieveStream<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> AgenticRetrieveStream<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

/// Whether `req` addresses this operation's modelled route: `POST` on that one literal
/// segment.
///
/// The seam that routes it ([`crate::service::EmulatedService::override_operation`]) asks
/// this, so the path this operation recognises is stated once, beside the operation.
pub fn addresses(req: &Request) -> bool {
    if req.method() != "POST" {
        return false;
    }
    let path = service_common::uri_path(req.uri());
    let mut segments = path.trim_start_matches('/').split('/');
    matches!((segments.next(), segments.next()), (Some(SEGMENT), None))
}

/// One retriever's read, once the request has been understood.
struct RetrieverRead<'request> {
    /// The knowledge base the retriever names.
    knowledge_base_id: &'request str,
    /// What the request overrides about the read.
    search: retrieval::SearchConfiguration<'request>,
}

impl<Eng: Send + Sync + 'static> AgenticRetrieveStream<Eng> {
    /// The whole request once it has been read: refuse what cannot be computed, authorize
    /// it, read every retriever and frame what they found.
    fn respond(
        &self,
        protocol: &dyn ServerHttpProtocol,
        input: &AgenticRetrieveStreamInput,
        ctx: &OperationContext<'_>,
    ) -> Result<Response, AgenticRetrieveStreamError> {
        // The request is read in full BEFORE anything is looked up: a request this service
        // may not serve is refused whatever the stores hold, and that refusal depends on the
        // request alone, so it says nothing about which knowledge bases exist.
        //
        // The rules the SERVICE states come first, then the legs this emulator cannot
        // compute: a request the service itself refuses is refused for that reason wherever
        // it is sent.
        inconsistent_request(input)?;
        unservable_leg(input)?;
        let query = query_text(input)?;
        let reads = retriever_reads(input)?;

        // Authorization is decided against every knowledge base the call reads — the
        // resources an identity-based policy for `bedrock:AgenticRetrieveStream` names —
        // and before any store is read, so an unauthorized call is answered the same way
        // whether or not those knowledge bases exist.
        for read in &reads {
            let resource = retrieval::knowledge_base_resource_arn(ctx, read.knowledge_base_id);
            if let Err(denied) =
                crate::state::authorize(&*self.engine, ctx, OPERATION_NAME, &resource)
            {
                return Err(AgenticRetrieveStreamError::AccessDeniedException(denied));
            }
        }

        // Which knowledge bases this operation SERVES is decided on each knowledge base
        // itself, and before the planner's own reference is resolved: the retrievers a
        // request names are what it asks to have read, so a request naming a knowledge base
        // this operation does not serve is refused for that whatever else it carries.
        // Resolved per retriever in the order the request named them, so a knowledge base
        // that is not there is still the missing resource it is.
        for read in &reads {
            let kind = retrieval::knowledge_base_kind(&*self.engine, read.knowledge_base_id)
                .map_err(|refusal| retrieval_refusal(read.knowledge_base_id, refusal))?;
            if kind != retrieval::SERVICE_MANAGED_KNOWLEDGE_BASE_KIND {
                return Err(validation(unsupported_knowledge_base_message(
                    read.knowledge_base_id,
                )));
            }
        }

        // How much PLANNING the service runs over those retrievers is bounded, and that
        // bound is read once they are resolved: the planner takes one iteration per pass it
        // makes over the knowledge bases the retrieval reads, so there is a ceiling to
        // apply only where those knowledge bases are there to be read.
        iteration_ceiling(&input.agentic_retrieve_configuration)?;

        // The model the retrieval is PLANNED with and the answer generated against,
        // resolved before anything is retrieved so a reference this emulator cannot use is
        // answered whatever the retrieval would have found. A request that does not name a
        // model to plan with at all is a bad request; a model the PLANNER cannot use is
        // reported on the stream, because resolving it is the first thing the admitted
        // retrieval does ([`refused_stream`]).
        let model = match self.answer_model(&input.agentic_retrieve_configuration) {
            Ok(model) => model,
            Err(PlannerRefusal::Request(refusal)) => return Err(refusal),
            Err(PlannerRefusal::Planner(refusal)) => {
                return self.refused_stream(protocol, input, &query, &reads, refusal)
            }
        };

        let mut chunks: Vec<(String, retrieval::RetrievedChunk)> = Vec::new();
        for read in &reads {
            let found = retrieval::nearest_chunks(
                &*self.engine,
                read.knowledge_base_id,
                &query,
                read.search.results,
                read.search.filter,
            )
            .map_err(|refusal| retrieval_refusal(read.knowledge_base_id, refusal))?;
            for chunk in found {
                chunks.push((read.knowledge_base_id.to_string(), chunk));
            }
        }
        // One order for one request: the items are reported most relevant first across
        // every retriever that was read, and a tie keeps the order the retrievers were
        // named in.
        chunks.sort_by(|left, right| {
            right
                .1
                .score
                .partial_cmp(&left.1.score)
                .unwrap_or(::std::cmp::Ordering::Equal)
        });

        let results: Vec<AgenticRetrieveResultItem> = chunks
            .iter()
            .map(|(retriever, chunk)| result_item(retriever, chunk))
            .collect();
        // The answer quotes the retrieved chunks in the order the items report them, so the
        // n-th passage of the answer is the n-th item and a citation names it by position.
        let answer = input.generate_response.then(|| {
            let quoted: Vec<retrieval::RetrievedChunk> =
                chunks.into_iter().map(|(_, chunk)| chunk).collect();
            match &model {
                AnswerModel::Managed => generation::compose_managed_answer(quoted),
                AnswerModel::Named(named) => {
                    generation::compose_answer(&named.model_id, quoted, named.budget(None), &[])
                }
            }
        });

        let mut frames = Vec::new();
        // The STEPS the agent took, each as the stream's own trace member and in the order
        // it took them: the planning the request allowed it, and then the retrieval it ran.
        // A request that allows the planner no iteration is retrieved without planning, so
        // no planning step is reported for one — there was none.
        if plans_the_retrieval(input) {
            self.frame(
                protocol,
                &mut frames,
                TRACE_EVENT,
                &planning_step(&query, &reads),
                &AgenticRetrieveTraceEvent::SCHEMA,
            )?;
        }
        self.frame(
            protocol,
            &mut frames,
            TRACE_EVENT,
            &retrieval_step(&query, &reads, &results),
            &AgenticRetrieveTraceEvent::SCHEMA,
        )?;
        // The generated answer travels BEFORE the result that reports it whole, so a client
        // reads the text as the retrieval produces it and the result event is the LAST event
        // of the stream: the concatenation of the response events IS the answer the result
        // carries.
        if let Some(answer) = &answer {
            self.frame(
                protocol,
                &mut frames,
                RESPONSE_EVENT,
                &AgenticRetrieveResponseEvent {
                    text: answer.text.clone(),
                },
                &AgenticRetrieveResponseEvent::SCHEMA,
            )?;
        }
        self.frame(
            protocol,
            &mut frames,
            RESULT_EVENT,
            &AgenticRetrieveResultEvent {
                results,
                generated_response: answer.as_ref().map(generated_response),
                // This service reports every item it found in one page, so there is no
                // position for a later page to resume from.
                next_token: None,
            },
            &AgenticRetrieveResultEvent::SCHEMA,
        )?;
        // `AgenticRetrieveStreamResponse` binds no header: the stream IS the response.
        Ok(event_stream_only_response(frames))
    }

    /// The whole body of a stream the PLANNER refused: the steps the retrieval took before
    /// it ran into the refusal — the planning it was in, which FAILED — and then the member
    /// of the response stream the refusal travels under, an in-band exception frame a client
    /// reads off the open stream, which ends it.
    ///
    /// The request was admitted and the retrieval begun, so what a client reads is a 200
    /// whose stream says how far the retrieval got and why it stopped. WHICH member carries
    /// it is the class the call the planner made failed under ([`InStreamRefusal`]), so a
    /// client dispatches on the same union member it would have dispatched on for that call.
    fn refused_stream(
        &self,
        protocol: &dyn ServerHttpProtocol,
        input: &AgenticRetrieveStreamInput,
        query: &str,
        reads: &[RetrieverRead<'_>],
        refusal: InStreamRefusal,
    ) -> Result<Response, AgenticRetrieveStreamError> {
        let mut frames = Vec::new();
        if plans_the_retrieval(input) {
            self.frame(
                protocol,
                &mut frames,
                TRACE_EVENT,
                &failed_planning_step(query, reads, &refusal.message),
                &AgenticRetrieveTraceEvent::SCHEMA,
            )?;
        }
        let member = refusal.member;
        let framed = match member {
            RESOURCE_NOT_FOUND_EVENT => frame_event(
                protocol,
                member,
                true,
                &ResourceNotFoundException {
                    message: Some(refusal.message),
                },
                &SCHEMA_RESOURCE_NOT_FOUND_EXCEPTION,
            ),
            _ => frame_event(
                protocol,
                member,
                true,
                &ValidationException {
                    message: Some(refusal.message),
                },
                &SCHEMA_VALIDATION_EXCEPTION,
            ),
        };
        let frame = framed.map_err(|error| {
            internal(format!("the {member} event could not be framed: {error}"))
        })?;
        frames.extend_from_slice(&frame);
        Ok(event_stream_only_response(frames))
    }

    /// The model the retrieval is planned with and the answer generated against: the one a
    /// `CUSTOM` retrieval names, resolved against the catalogue the Bedrock Runtime data
    /// plane serves inference from, or the model the SERVICE selects.
    ///
    /// The two refusals are two different moments of one request: a request that does not
    /// NAME a model to plan with is wrong on its own shape, and a model the planner cannot
    /// use is learnt only by resolving the reference the request did carry — which the
    /// accepted retrieval does, so it is reported on the stream.
    fn answer_model(
        &self,
        configuration: &AgenticRetrieveConfiguration,
    ) -> Result<AnswerModel, PlannerRefusal> {
        if configuration.foundation_model_type != CUSTOM_MODEL {
            return Ok(AnswerModel::Managed);
        }
        let Some(named) = configuration.foundation_model_configuration.as_ref() else {
            return Err(PlannerRefusal::Request(validation(format!(
                "{MODEL_MEMBER} is required when {CONFIGURATION_MEMBER}.foundationModelType \
                 is {CUSTOM_MODEL}: it names the model the answer is generated with"
            ))));
        };
        let Some(bedrock) = named.bedrock_foundation_model_configuration.as_ref() else {
            return Err(PlannerRefusal::Request(validation(format!(
                "{MODEL_MEMBER}.bedrockFoundationModelConfiguration is required when \
                 {MODEL_MEMBER}.type is {BEDROCK_FOUNDATION_MODEL}: it names the model the \
                 answer is generated with"
            ))));
        };
        generation::resolve_streaming_model(&*self.engine, &bedrock.model_configuration.model_arn)
            .map(AnswerModel::Named)
            .map_err(|refusal| match refusal {
                generation::StreamingModelRefusal::StoreUnavailable => {
                    PlannerRefusal::Request(internal("the model catalogue is unavailable"))
                }
                // The call the planner made, refused: what the stream carries is that
                // call's own failure — the member its error class travels under, and the
                // sentence that class states — so a client reads why its model was refused.
                generation::StreamingModelRefusal::ConverseStream { error, message } => {
                    PlannerRefusal::Planner(InStreamRefusal {
                        member: stream_member_of(error),
                        message: planner_call_failed_message(error, &message),
                    })
                }
            })
    }

    /// Append one `AgenticRetrieveStreamResponseOutput` event to the stream.
    fn frame(
        &self,
        protocol: &dyn ServerHttpProtocol,
        frames: &mut Vec<u8>,
        event_type: &str,
        event: &dyn ::aws_smithy_schema::serde::SerializableStruct,
        schema: &::aws_smithy_schema::Schema,
    ) -> Result<(), AgenticRetrieveStreamError> {
        let frame = frame_event(protocol, event_type, false, event, schema).map_err(|error| {
            internal(format!(
                "the {event_type} event could not be framed: {error}"
            ))
        })?;
        frames.extend_from_slice(&frame);
        Ok(())
    }
}

/// The sentence a retrieval naming a knowledge base this operation does not serve is refused
/// with: the agentic retrieval the service plans and runs reads the store the SERVICE
/// manages, so a knowledge base of any other kind is no retriever of it.
///
/// The knowledge base the retriever named fills the one variable part; the rest is fixed
/// text for this error class, and it names the operation because what a knowledge base is
/// admissible for is decided per operation.
fn unsupported_knowledge_base_message(identifier: &str) -> String {
    format!("Knowledge Base with id {identifier} is not supported for {OPERATION_NAME}")
}

/// What a retrieval that could not read `identifier`'s content is refused with: one refusal
/// per reason, so a knowledge base that is not there, a store this emulator does not hold
/// and a dependency that is gone are told apart by the status class a client acts on.
fn retrieval_refusal(
    identifier: &str,
    refusal: retrieval::RetrievalRefusal,
) -> AgenticRetrieveStreamError {
    match refusal {
        retrieval::RetrievalRefusal::UnknownKnowledgeBase => {
            not_found(retrieval::knowledge_base_not_found_message(identifier))
        }
        retrieval::RetrievalRefusal::StoreUnavailable => {
            internal("the knowledge base store is unavailable")
        }
        retrieval::RetrievalRefusal::UnreachableVectorStore(resource)
        | retrieval::RetrievalRefusal::MissingVectorIndex(resource) => dependency_failed(resource),
    }
}

/// The model one answer is generated against.
enum AnswerModel {
    /// The model the SERVICE selects, which this emulator publishes no catalogue entry for.
    Managed,
    /// The model the request named, as the catalogue holds it.
    Named(generation::GenerationModel),
}

/// Why a retrieval cannot be planned with the model the request names.
enum PlannerRefusal {
    /// The REQUEST does not name a model to plan with at all: a fault in its own shape,
    /// which is refused before any stream opens, as every other request-level rule of this
    /// operation is.
    Request(AgenticRetrieveStreamError),
    /// The model the request named is not one the planner can use. The request itself was
    /// well formed, so the retrieval had been admitted by the time the reference was
    /// resolved: the refusal travels on the stream the caller is already reading.
    Planner(InStreamRefusal),
}

/// One refusal the ACCEPTED retrieval ran into, as the stream carries it.
struct InStreamRefusal {
    /// The `AgenticRetrieveStreamResponseOutput` member it travels under: the one for the
    /// error class the failure belongs to, so a client dispatches on the class rather than
    /// on the sentence.
    member: &'static str,
    /// What that member states.
    message: String,
}

/// The member of the response stream one modelled error shape travels under: the union
/// names a member per error shape it carries
/// (`smithy_query(query="shape",shape="AgenticRetrieveStreamResponseOutput")`), so the class
/// a failure belongs to decides the member, and an error class this operation reports no
/// other way travels as the request fault it is.
fn stream_member_of(error: &str) -> &'static str {
    if error == generation::CONVERSE_STREAM_NOT_FOUND_ERROR {
        return RESOURCE_NOT_FOUND_EVENT;
    }
    VALIDATION_EVENT
}

/// The sentence the stream's error member carries when the call the PLANNER made failed:
/// the operation the planner called, the error class that call failed under and the sentence
/// that class states, as the planner's own client reports a failed call.
///
/// RECORDED, not modelled: this is the text the recorded stream's own `message` member
/// carries for such a refusal — the planner plans by calling the Converse API's streaming
/// surface, and what the stream reports is that call's failure rather than a sentence of its
/// own, so a client reads the reason its model reference was refused.
fn planner_call_failed_message(error: &str, message: &str) -> String {
    format!(
        "An error occurred ({error}) when calling the {PLANNER_OPERATION} operation: {message}"
    )
}

/// The operation the planner calls to plan with the model a `CUSTOM` retrieval names: the
/// Converse API's streaming surface, which is what a planner streams a conversation through.
const PLANNER_OPERATION: &str = "ConverseStream";

/// Whether the retrieval `input` asks for is PLANNED at all: the planner takes one of the/// iterations the request allows it, so a retrieval allowed none runs the question against
/// the retrievers without a planning step.
fn plans_the_retrieval(input: &AgenticRetrieveStreamInput) -> bool {
    input.agentic_retrieve_configuration.max_agent_iteration > NO_AGENT_ITERATION
}

/// The Planning step of one retrieval: the query the agent planned to read with, and the
/// retrievers it planned to read.
fn planning_step(query: &str, reads: &[RetrieverRead<'_>]) -> AgenticRetrieveTraceEvent {
    trace_event(AgenticRetrieveTraceEventAttributes {
        step: PLANNING_STEP.to_string(),
        status: STEP_SUCCEEDED.to_string(),
        message: PLANNING_STEP_MESSAGE.to_string(),
        actions: Some(vec![AgenticRetrieveAction {
            retrieve: Some(retrieve_action(query, reads)),
        }]),
        ..AgenticRetrieveTraceEventAttributes::default()
    })
}

/// The Planning step a retrieval the planner refused reports: the same plan it set out to
/// run, and the failure that stopped it — the one the stream then ends on.
fn failed_planning_step(
    query: &str,
    reads: &[RetrieverRead<'_>],
    failure: &str,
) -> AgenticRetrieveTraceEvent {
    trace_event(AgenticRetrieveTraceEventAttributes {
        step: PLANNING_STEP.to_string(),
        status: STEP_FAILED.to_string(),
        message: failure.to_string(),
        actions: Some(vec![AgenticRetrieveAction {
            retrieve: Some(retrieve_action(query, reads)),
        }]),
        failures: Some(vec![AgenticRetrieveFailure {
            message: failure.to_string(),
        }]),
        ..AgenticRetrieveTraceEventAttributes::default()
    })
}

/// The Retrieval step of one retrieval: the read the plan called for, the sources it went
/// to, and what they returned — which is what the result event reports.
fn retrieval_step(
    query: &str,
    reads: &[RetrieverRead<'_>],
    results: &[AgenticRetrieveResultItem],
) -> AgenticRetrieveTraceEvent {
    trace_event(AgenticRetrieveTraceEventAttributes {
        step: RETRIEVAL_STEP.to_string(),
        status: STEP_SUCCEEDED.to_string(),
        message: RETRIEVAL_STEP_MESSAGE.to_string(),
        actions: Some(vec![AgenticRetrieveAction {
            retrieve: Some(retrieve_action(query, reads)),
        }]),
        retrieval_metadata: Some(
            reads
                .iter()
                .map(|read| AgenticRetrieveSourceMetadata {
                    identifier: Some(read.knowledge_base_id.to_string()),
                    retrieval_type: Some(KNOWLEDGE_BASE_SOURCE.to_string()),
                })
                .collect(),
        ),
        retrieval_response: Some(results.iter().map(trace_result_item).collect())
            .filter(|items: &Vec<_>| !items.is_empty()),
        ..AgenticRetrieveTraceEventAttributes::default()
    })
}

/// One read of every retriever `reads` names, with the query it was read for: the action
/// both the planning and the retrieval step report, because the plan and the read are the
/// same one read.
fn retrieve_action(query: &str, reads: &[RetrieverRead<'_>]) -> AgenticRetrieveActionDetails {
    AgenticRetrieveActionDetails {
        input_query: AgenticRetrieveMessageContent {
            text: Some(query.to_string()),
        },
        source_retrievers: reads
            .iter()
            .map(|read| AgenticRetrieveSourceRetriever {
                identifier: read.knowledge_base_id.to_string(),
            })
            .collect(),
    }
}

/// One retrieved item as a STEP reports it, which is the same item the result event carries.
fn trace_result_item(item: &AgenticRetrieveResultItem) -> AgenticRetrieveTraceResultItem {
    AgenticRetrieveTraceResultItem {
        content: Some(item.content.clone()),
        metadata: item.metadata.clone(),
        source_retriever: Some(item.source_retriever.clone()),
    }
}

/// One trace event carrying `attributes`: a step the retrieval really took, identified on
/// its own and stamped with the instant it was taken.
fn trace_event(attributes: AgenticRetrieveTraceEventAttributes) -> AgenticRetrieveTraceEvent {
    AgenticRetrieveTraceEvent {
        // Every step of every stream is identified on its own, through the ONE identifier
        // mint of this service, so two steps of one retrieval are never the same event.
        id: crate::state::new_uuid(),
        timestamp: trace_timestamp(::std::time::SystemTime::now()),
        attributes,
    }
}

/// The instant a trace event reports, as its modelled `Long` `timestamp` carries it:
/// milliseconds since the epoch, which is how a `Long` timestamp spells an instant.
fn trace_timestamp(at: ::std::time::SystemTime) -> i64 {
    at.duration_since(::std::time::SystemTime::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

/// The member path the retrieval's configuration travels in, so a refusal names the member
/// the request actually carried.
const CONFIGURATION_MEMBER: &str = "agenticRetrieveConfiguration";

/// See [`CONFIGURATION_MEMBER`]: the model leg of that configuration.
const MODEL_MEMBER: &str = "agenticRetrieveConfiguration.foundationModelConfiguration";

/// The sentence a retrieval that names a GUARDRAIL to be evaluated against a model the
/// SERVICE selects is refused with: a guardrail is evaluated by the planner, and only a
/// retrieval that plans with the model the request itself names has one to evaluate it.
///
/// Fixed text: it states the rule, so it carries nothing taken from the request.
const GUARDRAIL_NEEDS_A_NAMED_MODEL: &str =
    "Guardrail is only supported when foundationModelType is CUSTOM.";

/// The sentence a retrieval that asks for a generated answer while allowing the planner NO
/// iteration is refused with: generating one takes an iteration, so the two members
/// contradict each other. Fixed text, naming the two MODELLED members rather than any value
/// of them.
const RESPONSE_NEEDS_AN_ITERATION: &str =
    "generateResponse must be false when maxAgentIteration is 0, because generating a \
     response requires at least one LLM call.";

/// The `maxAgentIteration` that allows the planner no iteration at all
/// (`smithy_query(query="shape",shape="AgenticRetrieveConfiguration")`: `Integer`, `@range`
/// min 0, default 5).
const NO_AGENT_ITERATION: i32 = 0;

/// The most iterations one retrieval may allow its planner.
///
/// RECORDED, not modelled: the model states only the FLOOR of `maxAgentIteration` (`@range`
/// min 0) beside the number the service plans when a request names none (`default` 5), and
/// the recorded behaviour of this operation is that a retrieval allowed SIX iterations is
/// refused while one allowed that default, and one allowed two, are served — so the ceiling
/// is that default, and a request past it asks for more planning than the service runs. A
/// caller learns the figure from the refusal ([`iteration_ceiling_message`] states it).
const MAX_AGENT_ITERATION: i32 = 5;

/// The ceiling on the PLANNING one retrieval may ask for: the planner takes one iteration
/// per pass it makes over the knowledge bases the retrieval reads, and past
/// [`MAX_AGENT_ITERATION`] the request asks for more passes than the service runs.
///
/// Read AFTER the retrievers are resolved, unlike the rules [`inconsistent_request`]
/// states: this bound is about the planning run over those knowledge bases, so a retrieval
/// naming a knowledge base nothing holds is answered with that knowledge base's own 404
/// rather than with this 400 — the order the recorded behaviour of this operation shows, a
/// request carrying an absent knowledge base beside an iteration count past the ceiling
/// being answered with the modelled `ResourceNotFoundException`.
fn iteration_ceiling(
    configuration: &AgenticRetrieveConfiguration,
) -> Result<(), AgenticRetrieveStreamError> {
    if configuration.max_agent_iteration > MAX_AGENT_ITERATION {
        return Err(validation(iteration_ceiling_message(
            configuration.max_agent_iteration,
        )));
    }
    Ok(())
}

/// The sentence a retrieval asking for more iterations than the service plans is refused
/// with, as AWS words it for this error class.
///
/// Fixed text with TWO variable parts, and both are reported: `requested` is the count the
/// request asked for, read from the request itself, and the maximum is the bound the service
/// plans, taken FROM that bound ([`MAX_AGENT_ITERATION`]) rather than restated — so a client
/// reading the refusal learns both the value that was rejected and the figure it has to come
/// under.
fn iteration_ceiling_message(requested: i32) -> String {
    format!(
        "The max number of agent iterations ({requested}) exceeds the maximum allowed \
         ({MAX_AGENT_ITERATION})."
    )
}

/// The sentence a retrieval that names an AgentCore memory without saying what it reads
/// from it is refused with: a memory configuration says either which SESSION's history is
/// restored or which long-term NAMESPACES the agent may retrieve from, and one naming
/// neither asks for a memory read with nothing to read.
///
/// The model states the RULE as prose
/// (`smithy_query(query="shape",shape="AgenticRetrieveMemoryConfiguration")`: "Set
/// sessionBinding to restore and continue a session. Set retrievalConfigs to let the agent
/// retrieve from long-term memory. You must specify at least one of the two.") but states no
/// message, so the sentence is the one this error class is worded with on the wire: it names
/// the member that was incomplete and each of the two alternatives that completes it, with
/// what each one reads. Fixed text, carrying nothing taken from the request.
const MEMORY_NEEDS_A_LEG: &str = "memoryConfiguration must include at least one of \
                                 sessionBinding (short-term memory) or retrievalConfigs \
                                 (long-term memory).";

/// The sentence a retrieval that names one knowledge base TWICE is refused with: a
/// retriever is one pass over the knowledge base it names, and two passes over one knowledge
/// base would report its chunks twice over. Fixed text, naming neither the knowledge base nor
/// the retrievers that repeated it.
const DUPLICATE_KNOWLEDGE_BASE: &str = "Duplicate knowledge base ID found.";

/// The request-level rule a retrieval has to satisfy whatever this emulator holds: two
/// members of it that CONTRADICT each other, as the modelled `ValidationException` states
/// them.
///
/// Read before any knowledge base, retriever or model is resolved, because the fault is in
/// the request alone: a request the service refuses on its own shape earns that refusal
/// whether or not the resources it names exist, so the status class stays the one a client
/// has to fix the request for (400) rather than becoming a report about a missing resource
/// (404).
fn inconsistent_request(
    input: &AgenticRetrieveStreamInput,
) -> Result<(), AgenticRetrieveStreamError> {
    let configuration = &input.agentic_retrieve_configuration;
    // A guardrail is only evaluated where a model the REQUEST names does the planning, so
    // naming one beside any other `foundationModelType` asks for a policy nothing would
    // apply.
    if input
        .policy_configuration
        .as_ref()
        .is_some_and(|policy| policy.bedrock_guardrail_configuration.is_some())
        && configuration.foundation_model_type != CUSTOM_MODEL
    {
        return Err(validation(GUARDRAIL_NEEDS_A_NAMED_MODEL));
    }
    // Generating a response is itself one of the iterations `maxAgentIteration` bounds, so a
    // retrieval allowed none cannot be asked for one.
    if configuration.max_agent_iteration == NO_AGENT_ITERATION && input.generate_response {
        return Err(validation(RESPONSE_NEEDS_AN_ITERATION));
    }
    // A memory configuration says WHAT the retrieval reads from the memory resource it
    // names, and the service refuses one that says nothing — whether or not that memory
    // exists, so the rule is read here rather than beside the resources.
    if input.memory_configuration.as_ref().is_some_and(|memory| {
        memory.session_binding.is_none() && memory.retrieval_configs.is_none()
    }) {
        return Err(validation(MEMORY_NEEDS_A_LEG));
    }
    // A message's content text is what the retrieval is planned and ranked over, and this
    // service bounds how much of it one message may carry — every message of the
    // conversation, not only the one the query is taken from.
    if input
        .messages
        .iter()
        .filter_map(|message| message.content.text.as_deref())
        .any(|text| text.chars().count() > MAX_MESSAGE_CHARACTERS)
    {
        return Err(validation(MESSAGE_TEXT_TOO_LONG));
    }
    // Each retriever reads ONE knowledge base, so naming one twice asks for the same pass
    // twice: every item it found would be reported once per retriever that named it.
    let mut named: ::std::collections::BTreeSet<&str> = ::std::collections::BTreeSet::new();
    for retriever in &input.retrievers {
        let RetrieverConfiguration::knowledgeBase(knowledge_base) = &retriever.configuration;
        if !named.insert(knowledge_base.knowledge_base_id.as_str()) {
            return Err(validation(DUPLICATE_KNOWLEDGE_BASE));
        }
    }
    Ok(())
}

/// The first leg of the request this service cannot compute, as the sentence the modelled
/// `ValidationException` states. See the module docs for why each one is refused.
fn unservable_leg(input: &AgenticRetrieveStreamInput) -> Result<(), AgenticRetrieveStreamError> {
    // `nextToken` is not among them: this service reports every item it found in one page
    // and hands out no token, so there is no cursor of this operation for a value of it to
    // disagree with and nothing of the answer depends on one — a request carrying a
    // well-formed token is answered exactly as the same request without it. Only the
    // modelled constraints on the member are checked, by the boundary validator before this
    // handler runs.
    // A guardrail the SERVICE admits (one named beside the model a `CUSTOM` retrieval
    // plans with — [`inconsistent_request`] refuses every other) is still a policy this
    // emulator evaluates none of.
    if input
        .policy_configuration
        .as_ref()
        .is_some_and(|policy| policy.bedrock_guardrail_configuration.is_some())
    {
        return Err(validation(
            "policyConfiguration: it names the guardrail a retrieval is run under, and this \
             service evaluates no guardrail policy, so neither an intervention nor its \
             absence can be reported; omit policyConfiguration to retrieve ungoverned",
        ));
    }
    // A memory configuration the SERVICE admits (one that says what it reads from the
    // memory it names — [`inconsistent_request`] refuses every other) still names a memory
    // resource this emulator holds none of.
    if input.memory_configuration.is_some() {
        return Err(validation(
            "memoryConfiguration: it names an AgentCore memory to retrieve from beside the \
             knowledge bases, and this emulator holds none, so nothing could be read from \
             it; omit memoryConfiguration to retrieve from the retrievers alone",
        ));
    }
    if input.retrieval_instruction_configuration.is_some() {
        return Err(validation(
            "retrievalInstructionConfiguration: it names a retrieval instruction that \
             steers how the query is planned, and no model plans one here, so the \
             instruction cannot change what is retrieved; omit it",
        ));
    }
    let configuration = &input.agentic_retrieve_configuration;
    if configuration
        .reranking_model_type
        .as_deref()
        .is_some_and(|kind| kind != NO_RERANKING)
        || configuration.reranking_configuration.is_some()
    {
        return Err(validation(format!(
            "{CONFIGURATION_MEMBER}.rerankingModelType: this service runs no reranking \
             model, so the order a reranker would put the items in cannot be computed; \
             supply {NO_RERANKING} to take the retrieval's own order"
        )));
    }
    if configuration
        .foundation_model_configuration
        .as_ref()
        .is_some_and(|named| named.r#type != BEDROCK_FOUNDATION_MODEL)
    {
        return Err(validation(format!(
            "{MODEL_MEMBER}.type: {:?} names no model this emulator publishes. An answer is \
             generated against a model the Bedrock Runtime plane of this emulator serves \
             inference from; supply {BEDROCK_FOUNDATION_MODEL} with one of those models",
            configuration
                .foundation_model_configuration
                .as_ref()
                .map(|named| named.r#type.as_str())
                .unwrap_or_default()
        )));
    }
    Ok(())
}

/// The most text one message of the conversation may carry, in characters.
///
/// Source: the bound this service states in its own refusal of a message past it
/// ([`MESSAGE_TEXT_TOO_LONG`] quotes the figure), which is how a caller learns it — the model
/// declares no `@length` on `AgenticRetrieveMessageContent$text` at all.
const MAX_MESSAGE_CHARACTERS: usize = 10_000;

/// The sentence a message carrying more text than that is refused with, as AWS words it for
/// this error class: fixed text quoting the bound ([`MAX_MESSAGE_CHARACTERS`]) and nothing
/// the caller sent — neither the message's position nor its text.
const MESSAGE_TEXT_TOO_LONG: &str = "Message content text must not exceed 10000 characters.";

/// The text the retrievers are read for: the last message of the conversation the USER
/// carries.
///
/// A conversation whose last user message carries no text carries no query, and a retrieval
/// ranked against nothing would report the index's first chunks as if they answered
/// something, so it is refused.
fn query_text(input: &AgenticRetrieveStreamInput) -> Result<String, AgenticRetrieveStreamError> {
    let text = input
        .messages
        .iter()
        .rev()
        .find(|message| message.role == USER_ROLE)
        .and_then(|message| message.content.text.as_deref())
        .filter(|text| text.split_whitespace().next().is_some());
    text.map(str::to_string).ok_or_else(|| {
        validation(format!(
            "messages must carry a message with role {USER_ROLE} whose content.text is the \
             query the retrievers are read for"
        ))
    })
}

/// What every retriever of the request asks to have read.
fn retriever_reads(
    input: &AgenticRetrieveStreamInput,
) -> Result<Vec<RetrieverRead<'_>>, AgenticRetrieveStreamError> {
    // Each retriever is one pass over a vector index, and the modelled list has no length
    // ceiling, so how many passes one request may ask for is bounded before any of them
    // runs.
    if input.retrievers.len() > crate::state::MAX_RETRIEVERS_PER_RETRIEVAL {
        return Err(quota(format!(
            "The number of requests exceeds the service quota: one retrieval reads at most \
             {} retrievers",
            crate::state::MAX_RETRIEVERS_PER_RETRIEVAL
        )));
    }
    let mut reads = Vec::new();
    for (index, retriever) in input.retrievers.iter().enumerate() {
        let RetrieverConfiguration::knowledgeBase(knowledge_base) = &retriever.configuration;
        let member = format!("retrievers[{index}].configuration.knowledgeBase.retrievalOverrides");
        let overrides = knowledge_base.retrieval_overrides.as_ref();
        let search = retrieval::SearchConfiguration {
            results: overrides
                .and_then(|overrides| overrides.max_number_of_results)
                .and_then(|requested| usize::try_from(requested).ok())
                .filter(|requested| *requested > 0)
                .unwrap_or(retrieval::DEFAULT_NUMBER_OF_RESULTS),
            filter: overrides.and_then(|overrides| overrides.filter.as_ref()),
            member,
        };
        // How big a filter may be is decided BEFORE anything is ranked: past the bounds
        // this service evaluates, the request is refused rather than walked.
        if let Some(too_big) = retrieval::filter_bounds_refusal(&search) {
            return Err(validation(too_big));
        }
        reads.push(RetrieverRead {
            knowledge_base_id: knowledge_base.knowledge_base_id.as_str(),
            search,
        });
    }
    Ok(reads)
}

/// One retrieved chunk as the modelled result item: its text, the metadata the ingestion
/// recorded with it, and the retriever it came from.
fn result_item(retriever: &str, chunk: &retrieval::RetrievedChunk) -> AgenticRetrieveResultItem {
    // What the ingestion recorded ABOUT the chunk, beside the fields the SERVICE records on
    // every item of a retrieval it ran itself ([`DOCUMENT_ID_METADATA`]).
    let mut metadata: ::std::collections::HashMap<String, ::aws_smithy_types::Document> = chunk
        .metadata
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if let Some(document) = retrieval::document_identity(chunk) {
        metadata.insert(
            DOCUMENT_ID_METADATA.to_string(),
            ::aws_smithy_types::Document::String(document),
        );
    }
    AgenticRetrieveResultItem {
        content: RetrievalContent {
            // The chunk's content is the text the ingestion recorded; nothing here carries
            // bytes of another media type.
            byte_content: None,
            text: Some(chunk.text.clone()),
            mime_type: TEXT_MEDIA_TYPE.to_string(),
        },
        // `AgenticRetrieveMetadata` has no length floor, but a chunk the ingestion recorded
        // nothing about is reported with the member absent rather than with an empty map.
        metadata: Some(metadata).filter(|metadata| !metadata.is_empty()),
        source_retriever: AgenticRetrieveSourceRetriever {
            identifier: retriever.to_string(),
        },
    }
}

/// The generated answer as the modelled response, with one citation per quoted passage: the
/// span of the answer the passage occupies, and the position of the item it was quoted from.
fn generated_response(answer: &generation::GeneratedAnswer) -> AgenticRetrieveGeneratedResponse {
    AgenticRetrieveGeneratedResponse {
        answer: answer.text.clone(),
        citations: Some(
            answer
                .passages
                .iter()
                .enumerate()
                .map(|(index, passage)| AgenticRetrieveCitation {
                    start_index: span_index(passage.start),
                    end_index: span_index(passage.end),
                    references: vec![AgenticRetrieveCitationReference {
                        result_index: span_index(index),
                    }],
                })
                .collect(),
        )
        .filter(|citations: &Vec<_>| !citations.is_empty()),
    }
}

/// One index as the modelled `Integer` members carry it.
///
/// An answer long enough to overflow it cannot be composed — what bounds it is the
/// retrieval page the request asked for — so the saturation is the unreachable arm of a
/// total conversion.
fn span_index(index: usize) -> i32 {
    i32::try_from(index).unwrap_or(i32::MAX)
}

/// Serving this operation is hand-authored because the generated `ErasedOperation` shim of
/// a `@streaming`-output operation declines the request.
///
/// The request half is the model's own: the framework's deserializer and constraint walk
/// over THIS operation's input, refused in this service's own wording
/// (`Service::override_refusal`), so a `foundationModelType` outside the modelled enum is
/// refused exactly as one from a non-streaming operation of the same service.
impl<Eng: Send + Sync + 'static> EventStreamOperation for AgenticRetrieveStream<Eng> {
    fn serve<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r Request,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, Response> {
        Box::pin(async move {
            let definition = svc.definition();
            let protocol = definition.protocol();
            let input = match read_request::<AgenticRetrieveStreamInput>(
                protocol,
                req,
                &AgenticRetrieveStreamInput::SCHEMA,
            ) {
                Ok(input) => input,
                Err(RequestRefusal::Invalid(violations)) => {
                    // This service's ONE refusal seam for a hand-authored operation, so the
                    // clause about a COLLECTION member quotes the collection the request
                    // carried (see `crate::service::submitted_collections`).
                    return crate::service::submitted_collections::quoted_refusal_response::<
                        AgenticRetrieveStreamInput,
                    >(svc, req, &AgenticRetrieveStreamInput::SCHEMA, violations);
                }
                // A body the protocol's codec could not parse has no violation form, so the
                // reader's own sentence is what the modelled 400 carries.
                Err(RequestRefusal::Unreadable(message)) => {
                    return error_response(protocol, &validation(message))
                }
            };
            match self.respond(protocol, &input, ctx) {
                Ok(response) => response,
                Err(error) => error_response(protocol, &error),
            }
        })
    }
}
