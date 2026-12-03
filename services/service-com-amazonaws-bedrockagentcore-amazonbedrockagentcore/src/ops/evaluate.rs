// SPDX-License-Identifier: CC0-1.0

//! @op Evaluate
//! Reads the agent trace a request carries and answers one result per unit the request
//! asks to have evaluated, with the evaluator its URI names.
//!
//! This is the SYNCHRONOUS, on-demand evaluation surface: the spans to evaluate, the
//! unit to evaluate them at and the ground truth to evaluate them against all arrive in
//! the request, and no modelled operation of this service reports an on-demand
//! evaluation afterwards — so this operation computes its answer from the request it was
//! handed and persists nothing ([`crate::state`] holds the records that ARE read back:
//! memory events and tool sessions).
//!
//! ## Which units are evaluated
//!
//! `evaluationTarget` chooses the level: one result per `spanIds` entry (a single tool
//! call) or per `traceIds` entry (one request-response interaction). With nothing
//! targeted the units are the contexts the `evaluationReferenceInputs` address, and
//! with neither a target nor a reference input the unit is the whole session the
//! submitted spans belong to. Every id a caller supplies has to be its own: a span id
//! repeated inside `evaluationInput.sessionSpans`, an id repeated inside
//! `evaluationTarget`, or two `evaluationReferenceInputs` entries addressing one
//! context all name a single unit twice, which is refused as a 400
//! `ValidationException` instead of evaluated.
//!
//! ## What a result carries
//!
//! A result reports the evaluator it was asked for, the `spanContext` of the span data it
//! was computed from, and an `errorCode` saying why it carries no rating: `value`, `label`,
//! `explanation` and `tokenUsage` are left out of every result rather than filled with a
//! number or a sentence nothing produced, because a rating is what an EVALUATOR produces
//! and no judge model runs in this emulator.
//!
//! Which code applies is decided by COMPLETENESS first. The spans a request submits are the
//! session's span data, and a span carries its own log event only when it records what
//! happened inside it: the input it was given, the output it answered with, or the tool it
//! called — stated as a span attribute in either of the conventions this operation reads,
//! or as a log record attached to the span ([`REQUEST_ATTRIBUTES`],
//! [`RESPONSE_ATTRIBUTES`], [`TOOL_NAME_ATTRIBUTES`], [`EVENT_MEMBERS`]). One submitted
//! span that records none of them leaves the SESSION's span data incomplete, so every
//! result of the request reports that one span as the span whose log event is missing
//! ([`LOG_EVENT_MISSING_CODE`]), whichever trace each result is about. A unit whose span
//! data is complete reports instead that nothing judged it ([`NO_JUDGE_MODEL_CODE`]). The
//! ground truth a request supplies is read for the contexts it addresses and for the
//! uniqueness rule above, and nothing is compared against it.
//!
//! A CODE-BASED evaluator is different: its own function is the evaluator, so the result is
//! the verdict that function returned ([`scored`]).
//!
//! The span members read here are the OpenTelemetry ones, in both the spelling the
//! OTLP/JSON encoding uses and the snake_case several exporters write
//! ([`SPAN_ID_MEMBERS`], [`TRACE_ID_MEMBERS`], [`NAME_MEMBERS`],
//! [`START_TIME_MEMBERS`]), and the
//! attributes are those of the OpenTelemetry and OpenInference conventions the
//! instrumentations named in this operation's `evaluationInput` documentation emit
//! ([`SESSION_ID_ATTRIBUTE`], [`TOOL_NAME_ATTRIBUTES`], [`RESPONSE_ATTRIBUTES`]).
//!
//! ## Which evaluator can be asked for
//!
//! The evaluator the URI names has to EXIST before anything is evaluated with it: a
//! `Builtin.` id names one of the built-in evaluators this service provides
//! ([`BUILTIN_EVALUATORS`]) and any other `Builtin.` name is refused as the bad value it
//! is, while an id of the customer-evaluator family names a custom evaluator, which only
//! the control plane creates, so one that was never created is reported missing.
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `Evaluate::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back:
//!
//! ```ignore
//!     let state = crate::state::service_state(&*self.engine)
//!         .ok_or(/* a modelled server error */)?;
//!     state.lock().your_field = /* ... */;
//! ```
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! @generated by the emulator core scaffold op-stub generator.
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `Evaluate`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/smithy-model/com-amazonaws-bedrockagentcore-amazonbedrockagentcore.json")
//! ```
//!
//! Performs on-demand evaluation of agent traces using a specified evaluator. This
//! synchronous API accepts traces in OpenTelemetry format and returns immediate scoring
//! results with detailed explanations.
//!
//! ## Input
//!
//! * `evaluationInput` (EvaluationInput) **required** — The input data containing agent
//!   session spans to be evaluated. Includes a list of spans in OpenTelemetry format from
//!   supported frameworks like Strands (AgentCore Runtime) or LangGraph with OpenInference
//!   instrumentation.
//! * `evaluationReferenceInputs` (EvaluationReferenceInputs, len 1..1000) — Ground truth data
//!   to compare against agent responses during evaluation. Allows to provide expected
//!   responses, assertions, and expected tool trajectories at different evaluation levels.
//!   Session-level reference inputs apply to the entire conversation, while trace-level
//!   reference inputs target specific request-response interactions identified by trace ID.
//! * `evaluationTarget` (EvaluationTarget) — The specific trace or span IDs to evaluate
//!   within the provided input. Allows targeting evaluation at different levels: individual
//!   tool calls, single request-response interactions (traces), or entire conversation
//!   sessions.
//! * `evaluatorId` (EvaluatorId, len 1..111, pattern
//!   ^(Builtin\.[a-zA-Z0-9._-]+|ThirdParty\.[a-zA-Z0-9_-]+\.[a-zA-Z0-9_-]+|[a-zA-Z][a-zA-Z0-9-_]{0,99}-[a-zA-Z0-9]{10})$)
//!   **required** — The unique identifier of the evaluator to use for scoring. Can be a
//!   built-in evaluator (e.g., Builtin.Helpfulness, Builtin.Correctness) or a custom
//!   evaluator Id created through the control plane API.
//!
//! ## Output
//!
//! * `evaluationResults` (EvaluationResults) **required** — The detailed evaluation results
//!   containing scores, explanations, and metadata. Includes the evaluator information,
//!   numerical or categorical ratings based on the evaluator's rating scale, and token usage
//!   statistics for the evaluation process.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — The exception that occurs when you do not have
//!   sufficient permissions to perform an action. Verify that your IAM policy includes the
//!   necessary permissions for the operation you are trying to perform.
//! * `ConflictException` (HTTP 409) — The exception that occurs when the request conflicts
//!   with the current state of the resource. This can happen when trying to modify a resource
//!   that is currently being modified by another request, or when trying to create a resource
//!   that already exists.
//! * `DuplicateIdException` (HTTP 409) — An exception thrown when attempting to create a
//!   resource with an identifier that already exists.
//! * `InternalServerException` (HTTP 500) — The exception that occurs when the service
//!   encounters an unexpected internal error. This is a temporary condition that will resolve
//!   itself with retries. We recommend implementing exponential backoff retry logic in your
//!   application.
//! * `ResourceNotFoundException` (HTTP 404) — The exception that occurs when the specified
//!   resource does not exist. This can happen when using an invalid identifier or when trying
//!   to access a resource that has been deleted.
//! * `ServiceQuotaExceededException` (HTTP 402) — The exception that occurs when the request
//!   would cause a service quota to be exceeded. Review your service quotas and either reduce
//!   your request rate or request a quota increase.
//! * `ThrottlingException` (HTTP 429) — The exception that occurs when the request was denied
//!   due to request throttling. This happens when you exceed the allowed request rate for an
//!   operation. Reduce the frequency of requests or implement exponential backoff retry logic
//!   in your application.
//! * `UnauthorizedException` (HTTP 401) — This exception is thrown when the JWT bearer token
//!   is invalid or not found for OAuth bearer token based access
//! * `ValidationException` (HTTP 400) — The exception that occurs when the input fails to
//!   satisfy the constraints specified by the service. Check the error message for details
//!   about which input parameter is invalid and correct your request.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `EvaluateError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-bedrockagentcore-amazonbedrockagentcore.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `EvaluateError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.bedrockagentcore#Evaluate")]
#[derive(Debug)]
pub enum EvaluateErrorModeled {
    AccessDeniedException(AccessDeniedException),
    ConflictException(ConflictException),
    DuplicateIdException(DuplicateIdException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ServiceQuotaExceededException(ServiceQuotaExceededException),
    ThrottlingException(ThrottlingException),
    UnauthorizedException(UnauthorizedException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::evaluate::EvaluateError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type EvaluateError = crate::scaffolded::Scaffolded<EvaluateErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<EvaluateErrorModeled> for EvaluateError {
    fn from(modeled: EvaluateErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `Evaluate` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct Evaluate<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> Evaluate<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for Evaluate<Eng>
{
    type Input = EvaluateInput;
    type Output = EvaluateOutput;
    type Error = EvaluateError;

    const NAME: &'static str = "Evaluate";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::EVALUATE_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::EVALUATE_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // On-demand evaluation is synchronous: every input it reads arrives in the
        // request, and nothing in this service's API reports an on-demand evaluation
        // back, so there is no record to keep. What is READ is the evaluator the URI
        // names, which the control plane holds.
        let now = ::std::time::SystemTime::now();

        // The evaluator the URI names is resolved BEFORE the body is read: asking for an
        // evaluator that does not exist is refused on that pre-condition alone, whatever
        // the request asked to have evaluated with it.
        let evaluator = resolve_evaluator(&*self.engine, &input.evaluator_id, now)?;
        let spans = read_spans(&input.evaluation_input)?;
        let references = read_references(input.evaluation_reference_inputs.as_deref())?;
        // An evaluator REGISTERED at a level evaluates at that level alone, so what the
        // request asks to have evaluated has to address it.
        if let Some(level) = evaluator.level.as_deref() {
            check_level(level, input.evaluation_target.as_ref(), &references)?;
        }
        let units = target_units(
            input.evaluation_target.as_ref(),
            &spans,
            &references,
            evaluator.level.as_deref(),
        )?;

        // A CODE-BASED evaluator evaluates by running its own function, one invocation
        // per unit, and the verdict that function returns is the unit's result: the
        // function IS the evaluator, and it is handed the submitted spans to decide on.
        // Every other evaluator is one the service scores ([`reported`]).
        let EvaluationInput::sessionSpans(submitted) = &input.evaluation_input;
        let mut evaluation_results = Vec::with_capacity(units.len());
        for unit in &units {
            evaluation_results.push(match &evaluator.lambda {
                None => reported(unit, &evaluator, &spans),
                Some(function) => {
                    let payload = code_evaluator_payload(
                        &evaluator,
                        unit,
                        submitted,
                        input.evaluation_reference_inputs.as_deref(),
                    );
                    let answered =
                        crate::state::invoke_code_evaluator(ctx, function, payload).await;
                    scored(unit, &evaluator, answered)
                }
            });
        }

        Ok(EvaluateOutput { evaluation_results })
    }
}

/// The members an OpenTelemetry span states its own id under, in each spelling this
/// operation accepts: the OTLP/JSON encoding's `spanId` and the `span_id` several
/// exporters write instead.
const SPAN_ID_MEMBERS: [&str; 2] = ["spanId", "span_id"];

/// The members a span states the trace it belongs to under, in the same two spellings.
const TRACE_ID_MEMBERS: [&str; 2] = ["traceId", "trace_id"];

/// The members a span states its own name under: OpenTelemetry's `name`, and the two
/// span-prefixed spellings an exporter that flattens a span into a record writes instead.
const NAME_MEMBERS: [&str; 3] = ["name", "spanName", "span_name"];

/// The members a span states its start instant under, in the same two spellings. It is
/// what puts the submitted spans in trace order, which is the order the trace is read
/// in.
const START_TIME_MEMBERS: [&str; 2] = ["startTimeUnixNano", "start_time_unix_nano"];

/// The member a span states its attributes under.
const ATTRIBUTES_MEMBER: &str = "attributes";

/// The attribute carrying the id of the session an interaction belongs to: `session.id`
/// from the OpenTelemetry semantic conventions, which the OpenInference instrumentation
/// this operation's `evaluationInput` documentation names spells the same way.
const SESSION_ID_ATTRIBUTE: &str = "session.id";

/// The attributes carrying the name of the tool a span invoked: `gen_ai.tool.name` from
/// the OpenTelemetry GenAI conventions, and `tool.name` from the OpenInference ones. A
/// span carrying one records a tool call.
const TOOL_NAME_ATTRIBUTES: [&str; 2] = ["gen_ai.tool.name", "tool.name"];

/// The attributes carrying what a span was GIVEN: the prompt or input messages of the
/// OpenTelemetry GenAI conventions, and the input value of the OpenInference ones. A span
/// carrying one records the request half of what happened inside it.
const REQUEST_ATTRIBUTES: [&str; 6] = [
    "gen_ai.prompt",
    "gen_ai.input.messages",
    "gen_ai.content.prompt",
    "input.value",
    "llm.input_messages",
    "llm.prompts",
];

/// The attributes carrying the text a span answered with: `gen_ai.completion`,
/// `gen_ai.output.messages` and `gen_ai.content.completion` from the OpenTelemetry GenAI
/// conventions, and `output.value` and the message lists from the OpenInference ones. A
/// span carrying one records an answer.
const RESPONSE_ATTRIBUTES: [&str; 6] = [
    "gen_ai.completion",
    "gen_ai.output.messages",
    "gen_ai.content.completion",
    "output.value",
    "llm.output_messages",
    "llm.completions",
];

/// The members a span states the LOG RECORDS attached to it under: OpenTelemetry's
/// `events`, and the two spellings an exporter that carries a span's log events beside it
/// writes. The GenAI conventions emit a span's message content as log records rather than
/// as attributes, so a span's own content is read from these as well as from its
/// attributes — which is what "a corresponding log event" is about.
const EVENT_MEMBERS: [&str; 3] = ["events", "logs", "logEvents"];

/// The members one log record states its own name under.
const EVENT_NAME_MEMBERS: [&str; 3] = ["name", "eventName", "event.name"];

/// The members one log record states its content under, beside its attributes.
const EVENT_BODY_MEMBERS: [&str; 2] = ["body", "content"];

/// The log-record names the GenAI conventions emit what a span was GIVEN under: the
/// messages of the conversation that reached it.
const REQUEST_EVENT_NAMES: [&str; 5] = [
    "gen_ai.user.message",
    "gen_ai.system.message",
    "gen_ai.tool.message",
    "gen_ai.prompt",
    "gen_ai.content.prompt",
];

/// The log-record names the same conventions emit what a span ANSWERED under.
const RESPONSE_EVENT_NAMES: [&str; 4] = [
    "gen_ai.choice",
    "gen_ai.assistant.message",
    "gen_ai.completion",
    "gen_ai.content.completion",
];

/// How deeply a structured attribute value is read for the text it holds. A caller
/// chooses how deeply its spans nest, so the read stops here rather than recursing as
/// far as the request asks; this is the EMULATOR's own bound, set far above the two
/// levels an OTLP typed value and a chat-message list take.
const MAX_ATTRIBUTE_DEPTH: usize = 8;

/// How many text leaves one attribute value contributes, for the same reason.
const MAX_ATTRIBUTE_LEAVES: usize = 256;

/// The longest `evaluatorName` a result may carry (`EvaluatorName` `@length(1..48)`),
/// which is shorter than `EvaluatorId`'s own maximum of 111.
const MAX_EVALUATOR_NAME: usize = 48;

/// The `ValidationExceptionReason` for a request whose values break a rule of the
/// service (source: smithy_query query="shape" shape="ValidationExceptionReason").
const FIELD_VALIDATION_FAILED: &str = "FieldValidationFailed";

/// The `ValidationExceptionReason` for a request this operation cannot read at all,
/// from the same enum.
const CANNOT_PARSE: &str = "CannotParse";

/// The id prefix of an evaluator AWS itself provides, from `EvaluatorId`'s first
/// pattern alternative.
const BUILTIN_PREFIX: &str = "Builtin.";

/// The id prefix of a partner-provided evaluator, from the second alternative.
const THIRD_PARTY_PREFIX: &str = "ThirdParty.";

/// The `errorCode` the service reports for a context whose log events it does not have,
/// which here is a context the submitted spans record nothing for. The spelling is the
/// one the behavioural recording this operation was implemented against requires of
/// such a result; `EvaluationErrorCode` is a bare string shape, so the model states no
/// code of its own.
const LOG_EVENT_MISSING_CODE: &str = "LogEventMissingException";

/// The built-in evaluators this service provides, which are the only names a `Builtin.`
/// `evaluatorId` can carry: the `Builtin.<name>` family the AgentCore models document as
/// evaluators the service itself ships (source: smithy_query query="shape"
/// shape="EvaluatorId" and query="doc" shape="EvaluationResultContent"
/// member="evaluatorName", which name `Helpfulness` and `Correctness`), together with the
/// rest of the published family this emulator provides beside them. Each entry is the
/// name AFTER the [`BUILTIN_PREFIX`], and the comparison is exact: `EvaluatorId`'s
/// pattern fixes the prefix's spelling, so a built-in evaluator has one id.
///
/// A CUSTOM evaluator is not here — it exists only once the control plane created it —
/// and neither is a partner evaluator, of whose family no model of this service publishes
/// a catalogue.
const BUILTIN_EVALUATORS: [&str; 9] = [
    "Coherence",
    "Completeness",
    "Correctness",
    "Faithfulness",
    "Goal.Accuracy",
    "Groundedness",
    "Helpfulness",
    "Relevance",
    "ToolUse",
];

/// The longest `errorMessage` a result may carry (`EvaluationErrorMessage`
/// `@length(max 2048)`, source: smithy_query query="shape"
/// shape="EvaluationResultContent"). A span's own name is the one part of such a message
/// whose length a request chooses, so the message is held to this bound rather than
/// reported past it.
const MAX_ERROR_MESSAGE: usize = 2048;

/// How a message spells the name of a span that states none: the same way this service
/// spells a value a context does not carry when it refuses a repeated context, so one
/// absent value reads the same wherever it is reported.
const UNNAMED_SPAN: &str = "None";

/// The `evaluationInput.sessionSpans` member path a refusal names.
const SESSION_SPANS: &str = "evaluationInput.sessionSpans";

/// The `evaluationTarget.spanIds` member path a refusal names.
const TARGET_SPAN_IDS: &str = "evaluationTarget.spanIds";

/// The `evaluationTarget.traceIds` member path a refusal names.
const TARGET_TRACE_IDS: &str = "evaluationTarget.traceIds";

/// The `evaluationReferenceInputs` member path a refusal names.
const REFERENCE_INPUTS: &str = "evaluationReferenceInputs";

/// Refuse the request, naming the member it was refused over both in the message and in
/// the `fieldList` a client reads programmatically.
fn refused(member: &str, message: String, reason: &str) -> EvaluateError {
    EvaluateErrorModeled::ValidationException(ValidationException {
        message: message.clone(),
        reason: reason.to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: member.to_string(),
            message,
        }]),
    })
    .into()
}

/// One submitted span, as this operation reads it.
#[derive(Debug, Clone)]
struct TraceSpan {
    /// The span's own id, which every span has to carry.
    span_id: String,
    /// The trace it belongs to, when it states one.
    trace_id: Option<String>,
    /// Its own name, when it states one ([`NAME_MEMBERS`]): what a result reporting this
    /// span calls it.
    name: Option<String>,
    /// The session it belongs to, from [`SESSION_ID_ATTRIBUTE`].
    session_id: Option<String>,
    /// What the span RECORDS of what happened inside it, read from its attributes and
    /// from the log records attached to it. A span that records nothing is one whose log
    /// event did not arrive with it ([`SpanContent::carries_log_event`]).
    content: SpanContent,
    /// Whether the span records a TOOL CALL ([`TOOL_NAME_ATTRIBUTES`]), which is what
    /// makes it a unit of the tool-call level.
    calls_tool: bool,
    /// Its start instant in nanoseconds, or 0 when it states none.
    start: u128,
    /// Where it arrived in `sessionSpans`, which orders spans sharing a start instant.
    at: usize,
}

/// What one span records of the operation it spans: the request that reached it, the
/// answer it gave, the tool it called, and any other content its log records carry.
///
/// This is the span's own LOG EVENT as this operation reads it. The GenAI and
/// OpenInference conventions put that content either in attributes or in log records
/// attached to the span, and an exporter writes whichever its instrumentation emits, so
/// both are read and neither spelling makes a span look empty.
#[derive(Debug, Clone, Default)]
struct SpanContent {
    /// What reached the span: the prompt, the input messages, the conversation so far.
    request: Option<String>,
    /// What the span answered with.
    response: Option<String>,
    /// The tool the span invoked, by name.
    tool: Option<String>,
    /// Content of the span's log records that states neither half: it is still a record
    /// of what happened inside the span, so it is what keeps such a span from being read
    /// as one whose log event is missing.
    other: Option<String>,
}

impl SpanContent {
    /// Whether the span carries its corresponding log event: it records something of what
    /// happened inside it — what it was given, what it answered, the tool it called, or
    /// another log record of its own. A span that records none of them arrived without
    /// its log event.
    fn carries_log_event(&self) -> bool {
        self.request.is_some()
            || self.response.is_some()
            || self.tool.is_some()
            || self.other.is_some()
    }
}

/// The context one `evaluationReferenceInputs` entry addresses. The ground truth that
/// entry supplies is not read: a rating comes from an evaluator, and none runs here, so
/// nothing is compared against it (see the module header).
#[derive(Debug, Clone)]
struct ReferenceInput<'a> {
    session_id: &'a str,
    trace_id: Option<&'a str>,
    span_id: Option<&'a str>,
}

impl ReferenceInput<'_> {
    /// Whether this entry's context addresses the unit identified by `trace_id` and
    /// `span_id`, whichever session that unit belongs to: a span-level entry addresses
    /// just that span, a trace-level one every unit of that trace, and a session-level
    /// one — the documented "session-level reference inputs apply to the entire
    /// conversation" — every unit of its session.
    fn addresses(&self, trace_id: Option<&str>, span_id: Option<&str>) -> bool {
        if let Some(wanted) = self.span_id {
            return span_id.is_some_and(|got| got.eq_ignore_ascii_case(wanted));
        }
        if let Some(wanted) = self.trace_id {
            return trace_id.is_some_and(|got| got.eq_ignore_ascii_case(wanted));
        }
        true
    }
}

/// One unit of evaluation: the context a result reports, and the spans that belong to
/// it.
#[derive(Debug)]
struct Unit<'a> {
    session_id: String,
    trace_id: Option<String>,
    span_id: Option<String>,
    spans: Vec<&'a TraceSpan>,
}

impl Unit<'_> {
    /// What the unit's level is called in the message a result carries. The three levels
    /// are the ones an evaluator is defined at (source: smithy_query query="shape"
    /// shape="EvaluatorLevel" on the AgentCore control plane's model, values
    /// SESSION | TRACE | TOOL_CALL).
    fn level(&self) -> &'static str {
        match (&self.trace_id, &self.span_id) {
            (_, Some(_)) => "tool call",
            (Some(_), None) => "trace",
            (None, None) => "session",
        }
    }
}

/// The evaluator a request named, as a result reports it and an evaluation runs it.
#[derive(Debug)]
struct ResolvedEvaluator {
    id: String,
    name: String,
    arn: String,
    /// The level the evaluator is REGISTERED at, for one this account created; `None` for
    /// an evaluator the service provides, whose level no model of this emulator publishes.
    level: Option<String>,
    /// The function the evaluator evaluates WITH, for a code-based one.
    lambda: Option<crate::state::LambdaEvaluator>,
}

/// The text `document` states, for a scalar: a string as itself, a number or boolean as
/// its spelling, and a composite or null as nothing.
fn text(document: &::aws_smithy_types::Document) -> Option<String> {
    use ::aws_smithy_types::{Document, Number};
    match document {
        Document::String(value) => Some(value.clone()),
        Document::Number(Number::PosInt(value)) => Some(value.to_string()),
        Document::Number(Number::NegInt(value)) => Some(value.to_string()),
        Document::Number(Number::Float(value)) => Some(value.to_string()),
        Document::Bool(value) => Some(value.to_string()),
        Document::Object(_) | Document::Array(_) | Document::Null => None,
    }
}

/// Every scalar leaf `document` holds, joined by a space: the text of a plain attribute
/// value, of an OTLP typed one (`{"stringValue": …}`) and of a structured one (a list of
/// chat messages) alike.
fn leaf_text(document: &::aws_smithy_types::Document) -> Option<String> {
    let mut leaves: Vec<String> = Vec::new();
    collect_leaves(document, 0, &mut leaves);
    (!leaves.is_empty()).then(|| leaves.join(" "))
}

/// The bounded walk behind [`leaf_text`].
fn collect_leaves(document: &::aws_smithy_types::Document, depth: usize, leaves: &mut Vec<String>) {
    use ::aws_smithy_types::Document;
    if depth > MAX_ATTRIBUTE_DEPTH || leaves.len() >= MAX_ATTRIBUTE_LEAVES {
        return;
    }
    match document {
        // Read in member-name order: a document's members are held in a `HashMap`,
        // whose iteration order would otherwise make one span read two ways.
        Document::Object(members) => {
            for (_, value) in members.iter().collect::<std::collections::BTreeMap<_, _>>() {
                collect_leaves(value, depth.saturating_add(1), leaves);
            }
        }
        Document::Array(items) => {
            for item in items {
                collect_leaves(item, depth.saturating_add(1), leaves);
            }
        }
        scalar => {
            if let Some(value) = text(scalar) {
                leaves.push(value);
            }
        }
    }
}

/// The first of `names` the span states, as text.
fn text_member(
    members: &std::collections::HashMap<String, ::aws_smithy_types::Document>,
    names: &[&str],
) -> Option<String> {
    names
        .iter()
        .find_map(|name| members.get(*name).and_then(text))
}

/// The attributes a span carries, as one map from name to the text it states — read
/// from the OTLP encoding's list of `{key, value}` entries and from the plain JSON
/// object other exporters write, so one reading covers both.
fn attributes(
    members: &std::collections::HashMap<String, ::aws_smithy_types::Document>,
) -> std::collections::BTreeMap<String, String> {
    use ::aws_smithy_types::Document;
    let mut read = std::collections::BTreeMap::new();
    match members.get(ATTRIBUTES_MEMBER) {
        Some(Document::Array(entries)) => {
            for entry in entries {
                let Document::Object(entry) = entry else {
                    continue;
                };
                let Some(key) = entry.get("key").and_then(text) else {
                    continue;
                };
                if let Some(value) = entry.get("value").and_then(leaf_text) {
                    read.insert(key, value);
                }
            }
        }
        Some(Document::Object(map)) => {
            for (key, value) in map {
                if let Some(value) = leaf_text(value) {
                    read.insert(key.clone(), value);
                }
            }
        }
        _ => {}
    }
    read
}

/// The first of `names` the attributes state WITH text: a name stated with no text at all
/// states nothing, so the next candidate spelling is read instead of it.
fn stated_attribute(
    attributes: &std::collections::BTreeMap<String, String>,
    names: &[&str],
) -> Option<String> {
    names.iter().find_map(|name| {
        attributes
            .get(*name)
            .filter(|text| !text.trim().is_empty())
            .cloned()
    })
}

/// How many log records attached to ONE span this operation reads. A caller chooses how
/// many it attaches, so this is the EMULATOR's own bound on that side of the walk, well
/// above the handful of message records one interaction emits.
const MAX_SPAN_LOG_RECORDS: usize = 64;

/// One log record attached to a span: the name it states, and the content it carries.
#[derive(Debug)]
struct LogRecord {
    name: Option<String>,
    text: Option<String>,
}

/// The log records attached to a span ([`EVENT_MEMBERS`]), each with the name it states
/// and the content it carries — its body, or the attributes it states that content in.
fn log_records(
    members: &std::collections::HashMap<String, ::aws_smithy_types::Document>,
) -> Vec<LogRecord> {
    use ::aws_smithy_types::Document;
    let mut records: Vec<LogRecord> = Vec::new();
    for member in EVENT_MEMBERS {
        let Some(Document::Array(entries)) = members.get(member) else {
            continue;
        };
        for entry in entries {
            if records.len() >= MAX_SPAN_LOG_RECORDS {
                return records;
            }
            let Document::Object(entry) = entry else {
                continue;
            };
            let body = EVENT_BODY_MEMBERS
                .iter()
                .find_map(|name| entry.get(*name).and_then(leaf_text));
            let text = body
                .or_else(|| {
                    let stated = attributes(entry);
                    let joined: Vec<&str> = stated.values().map(String::as_str).collect();
                    (!joined.is_empty()).then(|| joined.join(" "))
                })
                .filter(|text| !text.trim().is_empty());
            records.push(LogRecord {
                name: text_member(entry, &EVENT_NAME_MEMBERS),
                text,
            });
        }
    }
    records
}

/// What one span records of the operation it spans ([`SpanContent`]): the content its
/// attributes state, and the content of the log records attached to it.
///
/// An attribute and a log record carry the same thing in different places, so both are
/// read: the first attribute of each half is the span's own value for it, and every log
/// record adds what it carries to the half its name says it is of.
fn span_content(
    members: &std::collections::HashMap<String, ::aws_smithy_types::Document>,
    attributes: &std::collections::BTreeMap<String, String>,
) -> SpanContent {
    let mut content = SpanContent {
        request: stated_attribute(attributes, &REQUEST_ATTRIBUTES),
        response: stated_attribute(attributes, &RESPONSE_ATTRIBUTES),
        tool: stated_attribute(attributes, &TOOL_NAME_ATTRIBUTES),
        other: None,
    };
    for record in log_records(members) {
        let Some(text) = record.text else {
            continue;
        };
        let half = match record.name.as_deref() {
            Some(name) if REQUEST_EVENT_NAMES.contains(&name) => &mut content.request,
            Some(name) if RESPONSE_EVENT_NAMES.contains(&name) => &mut content.response,
            // A record of another kind is still a record of what happened inside the
            // span, so it is kept — as content of neither half, because its name does not
            // say which half it is of.
            _ => &mut content.other,
        };
        match half {
            Some(held) => {
                held.push(' ');
                held.push_str(&text);
            }
            None => *half = Some(text),
        }
    }
    content
}

/// The submitted spans in trace order, refusing a request whose spans cannot be read or
/// do not each carry their own id.
fn read_spans(input: &EvaluationInput) -> Result<Vec<TraceSpan>, EvaluateError> {
    use ::aws_smithy_types::Document;
    let EvaluationInput::sessionSpans(documents) = input;
    let mut spans: Vec<TraceSpan> = Vec::with_capacity(documents.len());
    // Keyed by the lowercased id: a trace or span id is hexadecimal (`TraceId` is 32
    // characters, `SpanId` 16), so two spellings of one id are one id.
    let mut seen: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (at, document) in documents.iter().enumerate() {
        let Document::Object(members) = document else {
            return Err(refused(
                SESSION_SPANS,
                format!("{SESSION_SPANS}[{at}] is not a span object."),
                CANNOT_PARSE,
            ));
        };
        // Every refusal below WITHHOLDS the values it is about: `sessionSpans` is a
        // `@sensitive` member, so a refusal states which entry was wrong and why, never
        // what that entry held.
        let span_id = text_member(members, &SPAN_ID_MEMBERS).ok_or_else(|| {
            refused(
                SESSION_SPANS,
                format!("{SESSION_SPANS}[{at}] carries no span id."),
                FIELD_VALIDATION_FAILED,
            )
        })?;
        if let Some(first) = seen.insert(span_id.to_ascii_lowercase(), at) {
            return Err(refused(
                SESSION_SPANS,
                format!(
                    "{SESSION_SPANS}[{at}] carries the same span id as {SESSION_SPANS}[{first}]; \
                     every span of one evaluation input must carry its own span id."
                ),
                FIELD_VALIDATION_FAILED,
            ));
        }
        let attributes = attributes(members);
        // A span that states a start instant has to state a readable one: the order the
        // spans are read in is taken off it, so a value this operation cannot read would
        // silently reorder the trace.
        let start = match text_member(members, &START_TIME_MEMBERS) {
            None => 0,
            Some(stated) => stated.parse::<u128>().map_err(|_| {
                refused(
                    SESSION_SPANS,
                    format!(
                        "{SESSION_SPANS}[{at}] states a start instant that is not a whole \
                         number of nanoseconds."
                    ),
                    CANNOT_PARSE,
                )
            })?,
        };
        let content = span_content(members, &attributes);
        let calls_tool = content.tool.is_some();
        spans.push(TraceSpan {
            span_id,
            trace_id: text_member(members, &TRACE_ID_MEMBERS),
            name: text_member(members, &NAME_MEMBERS),
            session_id: attributes.get(SESSION_ID_ATTRIBUTE).cloned(),
            content,
            calls_tool,
            start,
            at,
        });
    }
    spans.sort_by_key(|span| (span.start, span.at));
    Ok(spans)
}

/// The contexts the request's ground truth addresses, refusing two entries that address
/// one context.
fn read_references(
    entries: Option<&[EvaluationReferenceInput]>,
) -> Result<Vec<ReferenceInput<'_>>, EvaluateError> {
    let mut references: Vec<ReferenceInput<'_>> = Vec::new();
    let mut seen: std::collections::BTreeMap<(String, String, String), usize> =
        std::collections::BTreeMap::new();
    for (at, entry) in entries.unwrap_or_default().iter().enumerate() {
        let Context::spanContext(context) = &entry.context;
        let key = (
            context.session_id.clone(),
            context
                .trace_id
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase(),
            context
                .span_id
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase(),
        );
        if seen.insert(key, at).is_some() {
            // The wording AWS answers a repeated context with, which names the context
            // itself: the members it carries in single quotes and the ones it does not
            // as `None`. `SpanContext` models no parent span id, so that member of the
            // context is never one a request can state.
            return Err(refused(
                REFERENCE_INPUTS,
                format!(
                    "Duplicate context found: session_id={} parent_span_id={} trace_id={} \
                     span_id={}",
                    context_member(Some(context.session_id.as_str())),
                    context_member(None),
                    context_member(context.trace_id.as_deref()),
                    context_member(context.span_id.as_deref()),
                ),
                FIELD_VALIDATION_FAILED,
            ));
        }
        references.push(ReferenceInput {
            session_id: context.session_id.as_str(),
            trace_id: context.trace_id.as_deref(),
            span_id: context.span_id.as_deref(),
        });
    }
    Ok(references)
}

/// How a message spells one member of a context: a value it carries in single quotes,
/// and one it does not as `None`.
fn context_member(value: Option<&str>) -> String {
    value.map_or_else(|| "None".to_string(), |value| format!("'{value}'"))
}

/// Refuse a list of targeted ids that names one id twice. `EvaluationTarget` carries no
/// `@sensitive` trait, so a refusal over it states the id it is about.
fn unique_ids(member: &str, kind: &str, ids: &[String]) -> Result<(), EvaluateError> {
    let mut seen: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (at, id) in ids.iter().enumerate() {
        if let Some(first) = seen.insert(id.to_ascii_lowercase(), at) {
            return Err(refused(
                member,
                format!(
                    "{member} names the {kind} {id} at index {first} and again at index {at}; \
                     every id a request targets must be its own."
                ),
                FIELD_VALIDATION_FAILED,
            ));
        }
    }
    Ok(())
}

/// Whether `span` is one of the trace or span a context addresses — the half of
/// belonging that does not depend on the session.
fn matches_ids(span: &TraceSpan, trace_id: Option<&str>, span_id: Option<&str>) -> bool {
    if let Some(wanted) = trace_id {
        if !span
            .trace_id
            .as_deref()
            .is_some_and(|carried| carried.eq_ignore_ascii_case(wanted))
        {
            return false;
        }
    }
    if let Some(wanted) = span_id {
        if !span.span_id.eq_ignore_ascii_case(wanted) {
            return false;
        }
    }
    true
}

/// The session a unit belongs to: the one the spans it addresses state, else the one
/// the reference input addressing it states, else the single session every reference
/// input shares, else the session the submitted spans are of.
///
/// A unit with none of those has no session at all, and `context.sessionId` is
/// `@required` on every result, so such a request is refused rather than answered with
/// an invented session.
fn session_of(
    addressed: &[&TraceSpan],
    spans: &[TraceSpan],
    references: &[ReferenceInput<'_>],
    ids: (Option<&str>, Option<&str>),
) -> Option<String> {
    if let Some(stated) = addressed.iter().find_map(|span| span.session_id.clone()) {
        return Some(stated);
    }
    if let Some(covering) = references
        .iter()
        .find(|reference| reference.addresses(ids.0, ids.1))
    {
        return Some(covering.session_id.to_string());
    }
    let sessions: std::collections::BTreeSet<&str> = references
        .iter()
        .map(|reference| reference.session_id)
        .collect();
    if sessions.len() == 1 {
        return sessions.into_iter().next().map(str::to_string);
    }
    spans.iter().find_map(|span| span.session_id.clone())
}

/// The units the request asks for, in the order it names them: the ids
/// `evaluationTarget` names, and — with nothing targeted — the units of the LEVEL the
/// evaluator is defined at, which for an evaluator the service provides (one this emulator
/// knows no level for) are the contexts the reference inputs address and otherwise the one
/// session the submitted spans are.
///
/// A unit the submitted spans carry nothing for is kept rather than refused: it is
/// reported as a result whose log events are missing (see [`reported`]).
fn target_units<'a>(
    target: Option<&EvaluationTarget>,
    spans: &'a [TraceSpan],
    references: &[ReferenceInput<'_>],
    level: Option<&str>,
) -> Result<Vec<Unit<'a>>, EvaluateError> {
    // One entry per context to evaluate: the session it NAMES (only a reference input's
    // context names one), the trace and the span.
    type Addressed = (Option<String>, Option<String>, Option<String>);

    /// How many units ONE evaluation evaluates.
    ///
    /// The request bounds this itself wherever it NAMES the units — `evaluationTarget`
    /// holds at most 10 ids and `evaluationReferenceInputs` at most 1000 entries — but a
    /// request that targets nothing has the units of the evaluator's level among the
    /// SUBMITTED SPANS evaluated, and `evaluationInput.sessionSpans` holds up to 20000 of
    /// them (`Spans` is `@length(1..20000)`). Each unit is one pass over those spans, and
    /// for a code-based evaluator one invocation of its function, so this is the EMULATOR's
    /// own bound on that amplification, set two orders above the units a request can name.
    const MAX_EVALUATED_UNITS: usize = 100;

    /// Refuse an evaluation of more units than [`MAX_EVALUATED_UNITS`], naming the bound
    /// and what to send instead, rather than evaluating some of them and reporting nothing
    /// about the rest.
    /// Refuse an evaluation of more units than [`MAX_EVALUATED_UNITS`], naming the member
    /// whose entries the units were derived from, the bound and what to send instead,
    /// rather than evaluating some of them and reporting nothing about the rest.
    fn bounded_units(
        member: &str,
        derived: Vec<Addressed>,
    ) -> Result<Vec<Addressed>, EvaluateError> {
        match derived.len() <= MAX_EVALUATED_UNITS {
            true => Ok(derived),
            false => Err(refused(
                member,
                format!(
                    "{member} holds {} units to evaluate, and one evaluation evaluates at \
                     most {MAX_EVALUATED_UNITS}. Name the units to evaluate in \
                     {EVALUATION_TARGET} and retry.",
                    derived.len()
                ),
                FIELD_VALIDATION_FAILED,
            )),
        }
    }

    let contexts: Vec<Addressed> = match target {
        Some(EvaluationTarget::traceIds(ids)) => {
            unique_ids(TARGET_TRACE_IDS, "trace id", ids)?;
            ids.iter()
                .map(|id| (None, Some(id.clone()), None))
                .collect()
        }
        Some(EvaluationTarget::spanIds(ids)) => {
            unique_ids(TARGET_SPAN_IDS, "span id", ids)?;
            ids.iter()
                .map(|id| (None, None, Some(id.clone())))
                .collect()
        }
        // An evaluator defined at a level evaluates the units of THAT level in what was
        // submitted: each request-response interaction of the session for a trace-level
        // evaluator, each tool call for a tool-call-level one, and the whole conversation
        // — one unit — for a session-level one.
        None if level == Some(crate::state::EVALUATOR_LEVEL_TRACE) => bounded_units(
            SESSION_SPANS,
            submitted_traces(spans)
                .into_iter()
                .map(|trace_id| (None, Some(trace_id), None))
                .collect(),
        )?,
        None if level == Some(crate::state::EVALUATOR_LEVEL_TOOL_CALL) => bounded_units(
            SESSION_SPANS,
            spans
                .iter()
                .filter(|span| span.calls_tool)
                .map(|span| (None, None, Some(span.span_id.clone())))
                .collect(),
        )?,
        None if level == Some(crate::state::EVALUATOR_LEVEL_SESSION) => vec![(None, None, None)],
        None if !references.is_empty() => bounded_units(
            REFERENCE_INPUTS,
            references
                .iter()
                .map(|reference| {
                    (
                        Some(reference.session_id.to_string()),
                        reference.trace_id.map(str::to_string),
                        reference.span_id.map(str::to_string),
                    )
                })
                .collect(),
        )?,
        None => vec![(None, None, None)],
    };

    let mut units = Vec::with_capacity(contexts.len());
    for (named_session, trace_id, span_id) in contexts {
        // The scan below is one pass over the submitted spans per unit. Both factors are
        // bounded: at most the units one evaluation evaluates (`MAX_EVALUATED_UNITS`) over
        // at most 20000 spans (`Spans` is `@length(1..20000)`, source: smithy_query
        // query="shape" shape="Spans"), so no request can ask for work that grows without
        // limit. Every branch above that derives units from something a REQUEST sizes — the
        // contexts its reference inputs address, up to 1000 of them, and the units of the
        // evaluator's own level the submitted spans yield — goes through `bounded_units`,
        // which is what holds the first factor; the 10 ids a request can target are inside
        // that bound by the member's own `@length`.
        let addressed: Vec<&TraceSpan> = spans
            .iter()
            .filter(|span| matches_ids(span, trace_id.as_deref(), span_id.as_deref()))
            .collect();
        let named = named_session.is_some();
        let session_id = match named_session {
            Some(session) => session,
            None => session_of(
                &addressed,
                spans,
                references,
                (trace_id.as_deref(), span_id.as_deref()),
            )
            .ok_or_else(|| {
                refused(
                    SESSION_SPANS,
                    format!(
                        "the evaluated context has no session: no span states a \
                         {SESSION_ID_ATTRIBUTE} attribute and no reference input supplies a \
                         session id."
                    ),
                    FIELD_VALIDATION_FAILED,
                )
            })?,
        };
        let held: Vec<&TraceSpan> = addressed
            .into_iter()
            .filter(|span| {
                if named {
                    // A context that NAMES a session is matched against what the spans
                    // state: a span that states another session, or none at all, is not
                    // a log event of the named one.
                    span.session_id.as_deref() == Some(session_id.as_str())
                } else {
                    // Where the session was read off the spans themselves, a span that
                    // states none of its own is part of the session its siblings state.
                    span.session_id
                        .as_deref()
                        .is_none_or(|carried| carried == session_id)
                }
            })
            .collect();
        // The trace a result reports is the one its unit NAMES, and otherwise the one
        // the span data it was computed from belongs to: a unit whose spans all belong to
        // one trace is about that trace, and one whose spans belong to several is about
        // none of them on its own, so it reports no trace rather than one of them.
        let trace_id = trace_id.or_else(|| single_trace(&held));
        units.push(Unit {
            session_id,
            trace_id,
            span_id,
            spans: held,
        });
    }
    Ok(units)
}

/// Every trace the submitted spans belong to, each once, in the order the spans first
/// state it — which is trace order, so the interactions of the session are evaluated in
/// the order they happened. A span that states no trace belongs to none of them.
fn submitted_traces(spans: &[TraceSpan]) -> Vec<String> {
    let mut traces: Vec<String> = Vec::new();
    // Keyed by the lowercased id, as every other reading of a trace id here is: a trace id
    // is hexadecimal, so two spellings of one id are one id.
    let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for span in spans {
        let Some(trace_id) = span.trace_id.as_deref() else {
            continue;
        };
        if seen.insert(trace_id.to_ascii_lowercase()) {
            traces.push(trace_id.to_string());
        }
    }
    traces
}

/// The one trace every span of `spans` belongs to, or nothing where they belong to
/// several or state no trace at all. A span that states no trace of its own is no
/// evidence of a second one, so it does not make the answer ambiguous.
fn single_trace(spans: &[&TraceSpan]) -> Option<String> {
    let mut stated = spans.iter().filter_map(|span| span.trace_id.as_deref());
    let first = stated.next()?;
    stated
        .all(|trace_id| trace_id.eq_ignore_ascii_case(first))
        .then(|| first.to_string())
}

/// The evaluator the request named.
///
/// The id's family decides where it is resolved, and an id that names no evaluator is
/// refused HERE, before anything is evaluated:
///
/// * a BUILT-IN evaluator is one of the ones this service provides
///   ([`BUILTIN_EVALUATORS`]); a `Builtin.` id naming any other is a bad value, so it is
///   refused as a `ValidationException` that says which name was not one;
/// * a PARTNER evaluator belongs to a family no model of this service publishes a
///   catalogue of, so an id of that family names one;
/// * any other id is a CUSTOM evaluator, which is the record the AgentCore CONTROL PLANE
///   holds under that id ([`crate::state::resolve_custom_evaluator`]) — the plane that
///   creates, updates and deletes evaluators — so an id that plane holds nothing under is
///   reported missing and every other one is evaluated with the configuration it holds.
///
/// A provided evaluator's ARN is the account-free form `EvaluatorArn`'s second pattern
/// alternative states
/// (`^arn:aws[a-zA-Z-]*:bedrock-agentcore:::evaluator/(Builtin|ThirdParty)\.…$`, source:
/// smithy_query query="shape" shape="EvaluatorArn"); a custom evaluator's is the one the
/// control plane minted for it, which is the account's own.
fn resolve_evaluator<Eng: Send + Sync + 'static>(
    engine: &Eng,
    evaluator_id: &str,
    now: ::std::time::SystemTime,
) -> Result<ResolvedEvaluator, EvaluateError> {
    match evaluator_id.strip_prefix(BUILTIN_PREFIX) {
        Some(name) if !BUILTIN_EVALUATORS.contains(&name) => {
            // The wording AWS refuses an unknown built-in evaluator with, which names the
            // id the request spelled and says what to send instead. `ValidationException`
            // requires a `reason`, and a value that is not one the service offers is a
            // field that failed validation.
            return Err(EvaluateErrorModeled::ValidationException(ValidationException {
                message: format!(
                    "Builtin evaluator {evaluator_id} does not exist. Please provide valid \
                     Builtin evaluator name and retry."
                ),
                reason: FIELD_VALIDATION_FAILED.to_string(),
                field_list: None,
            })
            .into());
        }
        Some(_) => {}
        None if !evaluator_id.starts_with(THIRD_PARTY_PREFIX) => {
            return custom_evaluator(engine, evaluator_id, now);
        }
        None => {}
    }
    Ok(ResolvedEvaluator {
        id: evaluator_id.to_string(),
        // `EvaluatorName` admits the `Builtin.`/`ThirdParty.` spellings an id uses, so a
        // provided evaluator's name IS its id — except that the name's own maximum is
        // shorter than the id's, and clipping an id would leave a spelling the name's
        // pattern does not admit, so a longer id is named by its last segment, which is
        // the evaluator's own name within its family.
        name: match evaluator_id.chars().count() <= MAX_EVALUATOR_NAME {
            true => evaluator_id.to_string(),
            false => evaluator_id
                .rsplit('.')
                .next()
                .unwrap_or(evaluator_id)
                .chars()
                .take(MAX_EVALUATOR_NAME)
                .collect(),
        },
        arn: format!("arn:aws:bedrock-agentcore:::evaluator/{evaluator_id}"),
        // The service provides this evaluator: nothing of this account registered a level
        // for it, and there is no function of the account's to run.
        level: None,
        lambda: None,
    })
}

/// The CUSTOM evaluator `evaluator_id` names, as the control plane holds it.
fn custom_evaluator<Eng: Send + Sync + 'static>(
    engine: &Eng,
    evaluator_id: &str,
    now: ::std::time::SystemTime,
) -> Result<ResolvedEvaluator, EvaluateError> {
    match crate::state::resolve_custom_evaluator(engine, evaluator_id, now) {
        crate::state::ResolvedCustomEvaluator::Held(held) => Ok(ResolvedEvaluator {
            id: held.evaluator_id,
            name: held.name,
            arn: held.evaluator_arn,
            level: Some(held.level),
            lambda: held.lambda,
        }),
        crate::state::ResolvedCustomEvaluator::Missing => Err(
            EvaluateErrorModeled::ResourceNotFoundException(ResourceNotFoundException {
                message: Some(crate::state::resource_not_found_message(
                    crate::state::NotFoundResource::CustomEvaluator,
                    evaluator_id,
                )),
            })
            .into(),
        ),
        // Nothing is known about the evaluator: this emulator could not reach the plane
        // that holds it, which is its own failure and not a missing evaluator.
        crate::state::ResolvedCustomEvaluator::StoreUnavailable => Err(
            EvaluateErrorModeled::InternalServerException(InternalServerException {
                message: Some(crate::state::EVALUATOR_STORE_UNAVAILABLE.to_string()),
            })
            .into(),
        ),
    }
}

/// The `evaluationTarget` member path a refusal names.
const EVALUATION_TARGET: &str = "evaluationTarget";

/// The revision of the code-based evaluator contract an invocation payload declares, under
/// the member that payload states it in, so a function can tell which contract it was
/// handed.
const PAYLOAD_SCHEMA_VERSION_MEMBER: &str = "schemaVersion";
/// See [`PAYLOAD_SCHEMA_VERSION_MEMBER`].
const PAYLOAD_SCHEMA_VERSION: &str = "1.0";

/// The member an invocation payload states the level the evaluation is being made at in.
const PAYLOAD_LEVEL_MEMBER: &str = "evaluationLevel";

/// Whether what the request asks to have evaluated addresses `level`, the level the
/// evaluator is registered at.
///
/// An evaluator is defined at ONE level — "`TOOL_CALL` for individual tool invocations,
/// `TRACE` for single request-response interactions, or `SESSION` for entire conversation
/// sessions" (source: smithy_query query="shape" shape="EvaluatorLevel" on the AgentCore
/// control plane's model) — so the units a request names have to be units of that level:
/// `spanIds` names tool calls, `traceIds` names traces, and a session-level evaluator
/// evaluates the whole submitted session, which is the request that targets nothing.
///
/// Ground truth is supplied at the levels the API documents for it: "Session-level
/// reference inputs apply to the entire conversation, while trace-level reference inputs
/// target specific request-response interactions identified by trace ID"
/// (`evaluationReferenceInputs`), so a reference input addressing a single SPAN addresses
/// no level reference inputs are supplied at, whatever the evaluator's own level.
fn check_level(
    level: &str,
    target: Option<&EvaluationTarget>,
    references: &[ReferenceInput<'_>],
) -> Result<(), EvaluateError> {
    if let Some(at) = references.iter().position(|entry| entry.span_id.is_some()) {
        return Err(refused(
            REFERENCE_INPUTS,
            format!(
                "Invalid evaluation reference input at index {at}. Span-level reference inputs \
                 are not currently supported. Remove the spanId from the context, or use a \
                 session-level or trace-level reference input."
            ),
            FIELD_VALIDATION_FAILED,
        ));
    }
    let named = match target {
        None => return Ok(()),
        Some(EvaluationTarget::spanIds(_)) => TARGET_SPAN_IDS,
        Some(EvaluationTarget::traceIds(_)) => TARGET_TRACE_IDS,
    };
    let addresses = match level {
        crate::state::EVALUATOR_LEVEL_TOOL_CALL => named == TARGET_SPAN_IDS,
        crate::state::EVALUATOR_LEVEL_TRACE => named == TARGET_TRACE_IDS,
        // A session-level evaluator evaluates the whole session the submitted spans are,
        // which no list of ids names.
        _ => false,
    };
    match addresses {
        true => Ok(()),
        false => Err(refused(
            EVALUATION_TARGET,
            format!(
                "{named} does not name units of the {level} level the evaluator is defined \
                 at. Target the evaluation at that level and retry."
            ),
            FIELD_VALIDATION_FAILED,
        )),
    }
}

/// What a code-based evaluator's function is invoked with for ONE unit: the contract's
/// version, the evaluator it is running as and the level it is defined at, the session
/// spans the request submitted, the unit of that level being evaluated, and the ground
/// truth that applies to it.
///
/// The target names the ONE unit this invocation is about, in the member the unit's level
/// is addressed by — a tool call by its span id, a trace by its trace id — and a
/// session-level evaluation names none, because the unit is the whole submitted session.
/// The ground truth is the entries that are ground truth for an evaluation of this unit at
/// the evaluator's level ([`applies_at_level`]).
fn code_evaluator_payload(
    evaluator: &ResolvedEvaluator,
    unit: &Unit<'_>,
    submitted: &[::aws_smithy_types::Document],
    references: Option<&[EvaluationReferenceInput]>,
) -> Vec<u8> {
    use ::serde_json::{json, Map, Value};
    let mut payload = Map::new();
    payload.insert(
        PAYLOAD_SCHEMA_VERSION_MEMBER.to_string(),
        json!(PAYLOAD_SCHEMA_VERSION),
    );
    payload.insert("evaluatorId".to_string(), json!(evaluator.id));
    payload.insert("evaluatorArn".to_string(), json!(evaluator.arn));
    payload.insert("evaluatorName".to_string(), json!(evaluator.name));
    if let Some(level) = &evaluator.level {
        payload.insert(PAYLOAD_LEVEL_MEMBER.to_string(), json!(level));
    }
    payload.insert(
        "evaluationInput".to_string(),
        json!({"sessionSpans": submitted.iter().map(document_json).collect::<Vec<Value>>()}),
    );
    // The target names the unit at the EVALUATOR's own level, in the member that level is
    // addressed by: a tool call by its span id, a trace by its trace id. A session-level
    // evaluation names none — its unit is the whole submitted session, which no list of
    // ids narrows.
    let level = evaluator.level.as_deref().unwrap_or_default();
    match level {
        crate::state::EVALUATOR_LEVEL_TOOL_CALL => {
            if let Some(span_id) = &unit.span_id {
                payload.insert(
                    EVALUATION_TARGET.to_string(),
                    json!({"spanIds": [span_id]}),
                );
            }
        }
        crate::state::EVALUATOR_LEVEL_TRACE => {
            if let Some(trace_id) = &unit.trace_id {
                payload.insert(
                    EVALUATION_TARGET.to_string(),
                    json!({"traceIds": [trace_id]}),
                );
            }
        }
        _ => {}
    }
    let applying: Vec<Value> = references
        .unwrap_or_default()
        .iter()
        .filter(|entry| {
            let Context::spanContext(context) = &entry.context;
            applies_at_level(level, context.trace_id.as_deref(), unit)
        })
        .map(reference_input_json)
        .collect();
    if !applying.is_empty() {
        payload.insert(REFERENCE_INPUTS.to_string(), Value::Array(applying));
    }
    Value::Object(payload).to_string().into_bytes()
}

/// Whether the ground truth a reference input supplies is ground truth for an evaluation
/// made at `level` of `unit`.
///
/// A reference input is supplied at one of two levels: "Session-level reference inputs
/// apply to the entire conversation, while trace-level reference inputs target specific
/// request-response interactions identified by trace ID"
/// (`smithy_query(query="doc", shape="EvaluateRequest",
/// member="evaluationReferenceInputs")`). So a SESSION-level entry — one whose context
/// names no trace — is ground truth for every evaluation of the conversation, whatever
/// level it is made at, while a TRACE-level entry is ground truth for an evaluation OF an
/// interaction: the whole conversation it belongs to, and the trace-level evaluation of
/// its own trace — never another trace's, and never one tool call inside it.
fn applies_at_level(level: &str, entry_trace: Option<&str>, unit: &Unit<'_>) -> bool {
    // A SESSION-level evaluation is an evaluation of the entire conversation, so every
    // piece of ground truth supplied for that conversation is ground truth for it.
    if level == crate::state::EVALUATOR_LEVEL_SESSION {
        return true;
    }
    let Some(entry_trace) = entry_trace else {
        return true;
    };
    level == crate::state::EVALUATOR_LEVEL_TRACE
        && unit
            .trace_id
            .as_deref()
            .is_some_and(|evaluated| evaluated.eq_ignore_ascii_case(entry_trace))
}

/// One submitted span as the invocation payload carries it: exactly what the request sent,
/// through this tree's one reading of a `Document` as JSON.
fn document_json(document: &::aws_smithy_types::Document) -> ::serde_json::Value {
    ::service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::document_to_json(
        document,
    )
}

/// One reference input as the invocation payload carries it, under the member names the
/// API states it by (`EvaluationReferenceInput`: `context`, `expectedResponse`,
/// `assertions`, `expectedTrajectory`).
fn reference_input_json(entry: &EvaluationReferenceInput) -> ::serde_json::Value {
    use ::serde_json::{json, Map, Value};
    let Context::spanContext(context) = &entry.context;
    let mut addressed = Map::new();
    addressed.insert("sessionId".to_string(), json!(context.session_id));
    if let Some(trace_id) = &context.trace_id {
        addressed.insert("traceId".to_string(), json!(trace_id));
    }
    if let Some(span_id) = &context.span_id {
        addressed.insert("spanId".to_string(), json!(span_id));
    }
    let mut carried = Map::new();
    carried.insert(
        "context".to_string(),
        json!({"spanContext": Value::Object(addressed)}),
    );
    if let Some(expected) = &entry.expected_response {
        carried.insert("expectedResponse".to_string(), evaluation_content(expected));
    }
    if let Some(assertions) = &entry.assertions {
        carried.insert(
            "assertions".to_string(),
            Value::Array(assertions.iter().map(evaluation_content).collect()),
        );
    }
    if let Some(trajectory) = &entry.expected_trajectory {
        let mut expected = Map::new();
        if let Some(tool_names) = &trajectory.tool_names {
            expected.insert("toolNames".to_string(), json!(tool_names));
        }
        carried.insert("expectedTrajectory".to_string(), Value::Object(expected));
    }
    Value::Object(carried)
}

/// One piece of ground-truth content, under the member name its union declares
/// (`EvaluationContent$text`).
fn evaluation_content(content: &EvaluationContent) -> ::serde_json::Value {
    let EvaluationContent::Text(text) = content;
    ::serde_json::json!({"text": text})
}

/// The `errorCode` a result carries when the evaluator's function answered something that
/// is no response of the code-based evaluator contract: neither a verdict nor an error the
/// function reports.
const INVALID_LAMBDA_RESPONSE_CODE: &str = "InvalidLambdaResponse";

/// One unit's result carrying no rating, with the code and the sentence saying why.
fn unrated_result(
    unit: &Unit<'_>,
    evaluator: &ResolvedEvaluator,
    code: String,
    message: String,
) -> EvaluationResultContent {
    EvaluationResultContent {
        evaluator_arn: evaluator.arn.clone(),
        evaluator_id: evaluator.id.clone(),
        evaluator_name: evaluator.name.clone(),
        explanation: None,
        context: Context::spanContext(SpanContext {
            session_id: unit.session_id.clone(),
            trace_id: unit.trace_id.clone(),
            span_id: unit.span_id.clone(),
        }),
        evaluation_dimension_name: None,
        value: None,
        label: None,
        token_usage: None,
        error_message: Some(within_error_message_limit(message)),
        error_code: Some(code),
        ignored_reference_input_fields: None,
    }
}

/// The `errorCode` a result carries when the function never answered at all: the
/// invocation was refused or it did not answer inside the evaluator's configured timeout,
/// so there is no response to read.
const LAMBDA_NOT_INVOKED_CODE: &str = "LambdaInvocationFailed";

/// The two responses a code-based evaluator's function may answer with, and the members
/// each of them REQUIRES — the names a refusal of an answer that is neither lists.
///
/// A verdict is a rating on the evaluator's rating scale, so a success response has to
/// carry the `label` it rated the unit with; a function that cannot rate the unit reports
/// why instead, which takes both an `errorCode` and an `errorMessage`. The pairs are
/// listed in the order a refusal names them.
const REQUIRED_RESPONSE_MEMBERS: [(&str, &str); 3] = [
    ("LambdaEvaluationErrorResponse", "errorCode"),
    ("LambdaEvaluationErrorResponse", "errorMessage"),
    ("LambdaEvaluationSuccessResponse", "label"),
];

/// One unit's result as the EVALUATOR's own function decided it.
///
/// The function's response is read as the code-based evaluator contract's: the VERDICT it
/// rated the unit with (the `label` on the evaluator's rating scale, the `value` it scored
/// and the `explanation` it reasoned with), or the ERROR it reports for this unit
/// (`errorCode` and `errorMessage`), which the result carries as the function stated it —
/// the function is the evaluator, so its own refusal to rate a unit is the result. An
/// answer that is neither is reported as the invalid response it is, naming the members
/// each response of the contract requires and that this one left out.
fn scored(
    unit: &Unit<'_>,
    evaluator: &ResolvedEvaluator,
    answered: crate::state::CodeEvaluatorAnswer,
) -> EvaluationResultContent {
    let unrated = |code: String, message: String| unrated_result(unit, evaluator, code, message);
    let payload = match &answered {
        crate::state::CodeEvaluatorAnswer::Answered(payload) => payload,
        crate::state::CodeEvaluatorAnswer::NotAnswered { detail } => {
            return unrated(
                LAMBDA_NOT_INVOKED_CODE.to_string(),
                format!("The evaluator's function was not invoked: {detail}"),
            )
        }
    };
    match stated_response(payload) {
        LambdaResponse::Verdict(verdict) => EvaluationResultContent {
            evaluator_arn: evaluator.arn.clone(),
            evaluator_id: evaluator.id.clone(),
            evaluator_name: evaluator.name.clone(),
            explanation: verdict.explanation,
            context: Context::spanContext(SpanContext {
                session_id: unit.session_id.clone(),
                trace_id: unit.trace_id.clone(),
                span_id: unit.span_id.clone(),
            }),
            evaluation_dimension_name: verdict.dimension_name,
            value: verdict.value,
            label: Some(verdict.label),
            // `tokenUsage` is what a JUDGE MODEL spent on the evaluation, and a function
            // the caller wrote spends none.
            token_usage: None,
            error_message: None,
            error_code: None,
            ignored_reference_input_fields: None,
        },
        LambdaResponse::Reported { code, message } => unrated(code, message),
        LambdaResponse::Invalid(missing) => {
            unrated(INVALID_LAMBDA_RESPONSE_CODE.to_string(), missing)
        }
    }
}

/// What a function's response STATES.
#[derive(Debug)]
enum LambdaResponse {
    /// A rating of the unit.
    Verdict(Verdict),
    /// The error the function reports for this unit, as it stated it.
    Reported { code: String, message: String },
    /// Neither, with the sentence naming the required members the answer left out.
    Invalid(String),
}

/// The verdict a function's response STATES.
#[derive(Debug)]
struct Verdict {
    label: String,
    value: Option<f64>,
    explanation: Option<String>,
    dimension_name: Option<String>,
}

/// Read `payload` as a response of the code-based evaluator contract
/// ([`REQUIRED_RESPONSE_MEMBERS`]).
///
/// An error response is read first: a function that reports an error for the unit has said
/// it cannot rate it, whatever else it carried.
fn stated_response(payload: &[u8]) -> LambdaResponse {
    let answered = ::serde_json::from_slice::<::serde_json::Value>(payload).unwrap_or_default();
    let text = |member: &str| {
        answered
            .get(member)
            .and_then(::serde_json::Value::as_str)
            .map(str::to_string)
    };
    if let (Some(code), Some(message)) = (text("errorCode"), text("errorMessage")) {
        return LambdaResponse::Reported { code, message };
    }
    if let Some(label) = text("label") {
        return LambdaResponse::Verdict(Verdict {
            label,
            value: answered
                .get("value")
                .and_then(::serde_json::Value::as_f64),
            explanation: text("explanation"),
            dimension_name: text("evaluationDimensionName"),
        });
    }
    LambdaResponse::Invalid(invalid_response_message(&answered))
}

/// The sentence an answer that is no response of the contract is reported with: fixed
/// text, then every required member of either response the answer left out, named
/// `<response>.<member>`, in the order the contract declares them.
fn invalid_response_message(answered: &::serde_json::Value) -> String {
    let missing: Vec<String> = REQUIRED_RESPONSE_MEMBERS
        .iter()
        .filter(|(_, member)| answered.get(*member).is_none())
        .map(|(response, member)| format!("'{response}.{member}': Field required"))
        .collect();
    format!("Invalid Lambda response: {}", missing.join(", "))
}

/// The span of the SUBMITTED session span data whose log event is missing: the first one,
/// in trace order, that records nothing of what happened inside it.
///
/// The check is over the WHOLE submitted set, not over one unit's spans. The spans a
/// request submits are the session's span data — which is what the refusal is about — so
/// one span that arrived without its log event leaves that data incomplete for every unit
/// the request asks to have evaluated, and every result names that one span, whichever
/// trace the result itself is about.
fn incomplete_span(spans: &[TraceSpan]) -> Option<&TraceSpan> {
    spans
        .iter()
        .find(|span| !span.content.carries_log_event())
}

/// The message a result carries for a span with no corresponding log event: AWS's
/// incomplete-span-data text, templated on the span this result is about — its own id and
/// the name it states ([`UNNAMED_SPAN`] where it states none).
///
/// A caller chooses how long a span's name is, and the fixed text carries the remediation,
/// so where the name would push the message past what `errorMessage` admits the NAME is
/// what gives way ([`MAX_ERROR_MESSAGE`]) rather than the end of the sentence.
fn incomplete_span_message(span_id: &str, span_name: Option<&str>) -> String {
    let stated = span_name.unwrap_or(UNNAMED_SPAN);
    let room = MAX_ERROR_MESSAGE.saturating_sub(incomplete_span_text(span_id, "").chars().count());
    let name: String = stated.chars().take(room).collect();
    within_error_message_limit(incomplete_span_text(span_id, &name))
}

/// The incomplete-span-data sentence itself: fixed text, with the span's id and name
/// substituted into it.
fn incomplete_span_text(span_id: &str, span_name: &str) -> String {
    format!(
        "Session span data is incomplete. Span with ID: {span_id} and name: {span_name} is \
         missing a corresponding log event. Please retry the request with the complete span data"
    )
}

/// `message` held to what `errorMessage` admits ([`MAX_ERROR_MESSAGE`]).
fn within_error_message_limit(message: String) -> String {
    match message.chars().count() <= MAX_ERROR_MESSAGE {
        true => message,
        false => message.chars().take(MAX_ERROR_MESSAGE).collect(),
    }
}

/// One unit's result where the evaluator is one the SERVICE scores: the reason it carries
/// no rating.
///
/// The completeness of the submitted span data is decided first and over the whole
/// submitted set ([`incomplete_span`]): one span that arrived without its log event leaves
/// the session's span data incomplete, so every result of that request reports that span. A
/// unit the submitted spans carry NOTHING for is reported the same way, about the context
/// it was asked about. A unit whose span data IS complete carries no rating either, because
/// a rating is an evaluator's output and no judge model runs here
/// ([`NO_JUDGE_MODEL_CODE`]) — the three cases differ only in which code and sentence say
/// why.
fn reported(
    unit: &Unit<'_>,
    evaluator: &ResolvedEvaluator,
    spans: &[TraceSpan],
) -> EvaluationResultContent {
    // One span of the submitted session span data arrived without its log event: every
    // result says which span it was and what to resubmit.
    if let Some(span) = incomplete_span(spans) {
        return unrated_result(
            unit,
            evaluator,
            LOG_EVENT_MISSING_CODE.to_string(),
            incomplete_span_message(&span.span_id, span.name.as_deref()),
        );
    }
    // No span of the context arrived at all. A unit that targets ONE span still names it,
    // so the span it was about is reported the same way, with no name to state; a trace- or
    // session-level unit names no span, so the message states the fact instead — the
    // recordings this wording follows cover the span case only.
    if unit.spans.is_empty() {
        return unrated_result(
            unit,
            evaluator,
            LOG_EVENT_MISSING_CODE.to_string(),
            match unit.span_id.as_deref() {
                Some(span_id) => incomplete_span_message(span_id, None),
                None => within_error_message_limit(
                    "Session span data is incomplete. No span of the evaluated context is \
                     among the submitted session spans. Please retry the request with the \
                     complete span data"
                        .to_string(),
                ),
            },
        );
    }
    // The context's log events ARE among the submitted spans, and a rating is an
    // EVALUATOR's output: no judge model runs in this emulator, so the result reports that
    // instead of a number nothing computed.
    unrated_result(
        unit,
        evaluator,
        NO_JUDGE_MODEL_CODE.to_string(),
        within_error_message_limit(format!(
            "No judge model runs in this emulator, so evaluator {} rated nothing for this \
             {} context.",
            evaluator.id,
            unit.level()
        )),
    )
}

/// The `errorCode` a result carries when the context's log events ARE there and no judge
/// model ran over them. It is the EMULATOR's own code — a rating comes from an evaluator,
/// no evaluator runs here, and reporting that is the honest answer where a number would be
/// one nothing produced.
const NO_JUDGE_MODEL_CODE: &str = "NoJudgeModelAvailable";

