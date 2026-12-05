// SPDX-License-Identifier: CC0-1.0

//! @op InvokeHarness
//!
//! `POST /harnesses/invoke -> 200`. Invokes the managed agent loop of one harness and
//! answers with the turn it served as a `vnd.amazon.eventstream` body: the `messageStart`,
//! `contentBlockStart`, `contentBlockDelta`, `contentBlockStop`, `messageStop`, `hookEvent`
//! and `metadata` events of `InvokeHarnessStreamOutput`.
//!
//! This operation is hand-authored rather than generated: its output member `stream`
//! targets a `@streaming` union, which the op-stub generator declines
//! (`src/ops/SKIPPED_STUBS.md`) and whose generated `ErasedOperation` shim refuses the
//! request. The framing and the routing seam live in `service_common::event_stream` and
//! `src/service.rs`; this file holds the behaviour, the shapes are in
//! `src/ops/types/invoke_harness_types.rs`, and what the turn is composed from is
//! [`crate::state::harness_turn`].
//!
//! # What one invocation does
//!
//! 1. IAM decides, before anything the request named is resolved: the identity-based
//!    policies in force on the calling principal say whether it may invoke the harness the
//!    request addresses ([`crate::state::authorize`]), so a refusal discloses nothing about
//!    what exists.
//! 2. The HARNESS is resolved against the AgentCore CONTROL plane, which owns harnesses
//!    and their endpoints ([`crate::state::resolve_harness`]); a `harnessArn` naming none,
//!    and a `qualifier` naming no endpoint on one, are the modelled 404.
//! 3. The MODEL is the one the invocation configured, else the one the stored harness is
//!    configured with. An invocation with neither cannot run a turn at all, and a model
//!    served by a third-party provider cannot be reached from this emulator — each is
//!    refused in its own modelled class rather than answered with a turn nothing composed.
//! 4. The SESSION the invocation runs in is recorded against the AgentCore Runtime
//!    environment the harness runs on ([`crate::state::harness_session`]), which is what a
//!    later `StopRuntimeSession` addressed at that environment's runtime ARN stops.
//! 5. The HOOKS the harness is configured with are applied at the points of the agent loop
//!    they are attached to ([`crate::state::apply_hooks`]), and every decision they yield is
//!    reported on the stream as a `hookEvent`: a `before_invocation` deny stops the turn,
//!    and a `before_tool_call` deny skips the tool the turn asked for while the loop
//!    continues — the request the loop made is answered with the result
//!    [`crate::state::skipped_tool_result`] composes for a call that was not carried out,
//!    fed back into the conversation before the turn ends.
//! 6. The TURN is composed and framed: a turn offered tools requests one
//!    ([`crate::state::tool_request_for_turn`]), and one that is not — or that is handed a
//!    tool's result — carries one assistant text block, then the stop reason and the
//!    metadata.
//!
//! # No language model runs in this emulator
//!
//! The text the stream carries is the notice the Bedrock Runtime plane of this same
//! emulator answers every inference surface with, composed by that plane's own generation
//! stage from the facts of the invocation really served (see
//! [`crate::state::harness_turn`]). It is never the caller's own messages handed back as if
//! an agent had replied, and never prose synthesised to look like orchestration. Everything
//! around it is real: the token counts are that plane's tokenizer over the text that went
//! in and the text that came out, the stop reason is what ended each message the loop
//! served, and the latency is how long serving this invocation took.
//!
//! WHICH TOOL a turn asks for is not a model's choice here either: it is taken from the
//! state of the conversation, by the one rule this emulator's inference plane already
//! applies to a request that offers tools ([`crate::state::tool_request_for_turn`]). The
//! arguments are the instantiation of the schema the tool was DECLARED with, and a request
//! that STANDS is handed to the CALLER, which answers it with a `toolResult` in the
//! conversation of the next invocation: nothing here reports a tool as having run. A request
//! a hook of the call denied is answered by the loop itself, with a result stating that the
//! tool was not invoked and what withheld it — never with output invented for the tool.
//!
//! ## Input
//!
//! * `harnessArn` (HarnessArn, `@httpQuery("harnessArn")`) **required** — the harness to
//!   invoke.
//! * `qualifier` (HarnessEndpointName, `@httpQuery("qualifier")`) — an endpoint of that
//!   harness; an invocation that names none addresses the harness itself.
//! * `runtimeSessionId` (SessionId, len 33..100,
//!   `@httpHeader("X-Amzn-Bedrock-AgentCore-Runtime-Session-Id")`) **required** — the
//!   session this invocation runs in.
//! * `messages` (HarnessMessages) **required** — the conversation.
//! * `model` (HarnessModelConfiguration) — the model to run the turn against; the stored
//!   harness's own is used when the invocation names none.
//! * `systemPrompt`, `allowedTools`, `maxIterations`, `maxTokens`, `timeoutSeconds`,
//!   `actorId`, `runtimeUserId` and the tracing headers — the rest of the invocation.
//!
//! ## Output
//!
//! * `stream` (InvokeHarnessStreamOutput, `@httpPayload`, `@streaming`) — the body.
//!
//! ## Errors
//!
//! * `ResourceNotFoundException` (HTTP 404) — the `harnessArn` names no harness of this
//!   account, or the `qualifier` names no endpoint on it.
//! * `ValidationException` (HTTP 400) — the request could not be read, or neither it nor
//!   the harness it addresses configures a model to run the turn against.
//! * `RuntimeClientError` (HTTP 424) — the configured model is served by a provider this
//!   emulator cannot reach.
//! * `AccessDeniedException` (403), `InternalServerException` (500),
//!   `ServiceQuotaExceededException` (402), `ThrottlingException` (429).

#[allow(unused_imports)]
use super::types::*;
use aws_smithy_runtime_api::http::{Request, Response};
use service_common::event_stream::{
    error_response, event_stream_only_response, frame_event, read_request, RequestRefusal,
};
use smithy_server_runtime::{BoxFuture, OperationContext, ServerHttpProtocol, Service};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

smithy_macros::smithy_model!("smithy-model/com-amazonaws-bedrockagentcore-amazonbedrockagentcore.json");

/// The operation's MODELED errors; `#[operation_error]` accepts only variants the model
/// declares for it.
#[smithy_macros::operation_error("com.amazonaws.bedrockagentcore#InvokeHarness")]
#[derive(Debug)]
pub enum InvokeHarnessErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    RuntimeClientError(RuntimeClientError),
    ServiceQuotaExceededException(ServiceQuotaExceededException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// The index of the one content block a served turn carries: the whole assistant message
/// is one text block, so every event about it names block zero.
const FIRST_CONTENT_BLOCK: i32 = 0;

/// The `InvokeHarnessStreamOutput` members a served turn is framed as, each the
/// `:event-type` of one frame (source: `smithy_query(query="shape",
/// shape="InvokeHarnessStreamOutput")`).
const EVENT_MESSAGE_START: &str = "messageStart";
/// See [`EVENT_MESSAGE_START`].
const EVENT_CONTENT_BLOCK_START: &str = "contentBlockStart";
/// See [`EVENT_MESSAGE_START`].
const EVENT_CONTENT_BLOCK_DELTA: &str = "contentBlockDelta";
/// See [`EVENT_MESSAGE_START`].
const EVENT_CONTENT_BLOCK_STOP: &str = "contentBlockStop";
/// See [`EVENT_MESSAGE_START`].
const EVENT_MESSAGE_STOP: &str = "messageStop";
/// See [`EVENT_MESSAGE_START`].
const EVENT_HOOK_EVENT: &str = "hookEvent";
/// See [`EVENT_MESSAGE_START`].
const EVENT_METADATA: &str = "metadata";

/// This operation's modelled 400, for a request that cannot be read or that configures no
/// model to run its turn against.
///
/// `reason` is `ValidationExceptionReason`'s `FieldValidationFailed` (source:
/// `smithy_query(query="shape", shape="ValidationExceptionReason")`), which is the
/// member-level failure each case here is.
fn validation(message: impl Into<String>) -> InvokeHarnessErrorModeled {
    InvokeHarnessErrorModeled::ValidationException(ValidationException {
        message: message.into(),
        reason: "FieldValidationFailed".to_string(),
        field_list: None,
    })
}

fn internal(message: impl Into<String>) -> InvokeHarnessErrorModeled {
    InvokeHarnessErrorModeled::InternalServerException(InternalServerException {
        message: Some(message.into()),
    })
}

/// How this service states the refusal of a request this operation read itself.
///
/// A boundary refusal is worded by [`crate::service::validation`], the one place this service
/// words a broken requirement, so a request an operation reads for itself is refused in
/// exactly the words the framework's own refusal seam would have used for the same violation;
/// a body the codec could not parse at all has no violation form, so the reader's own
/// sentence carries it.
fn stated_refusal(refusal: RequestRefusal) -> InvokeHarnessErrorModeled {
    match refusal {
        RequestRefusal::Invalid(violations) => {
            validation(crate::service::validation::stated_envelope(&violations))
        }
        RequestRefusal::Unreadable(message) => validation(message),
    }
}

/// The `InvokeHarness` operation.
///
/// Owns the shared engine (the constructor seam). The generated routing table holds one of
/// these and `service.rs` holds another wrapped in an `EventStreamRoute`; both reach the
/// same state, because the state lives in the shared engine, not on the operation.
pub struct InvokeHarness<Eng> {
    engine: Arc<Eng>,
}

impl<Eng> InvokeHarness<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: Send + Sync + 'static> InvokeHarness<Eng> {
    /// The whole request: resolve the harness, compose the turn it serves, record the
    /// session it ran in, and frame the turn as this operation's event stream.
    async fn respond(
        &self,
        protocol: &dyn ServerHttpProtocol,
        req: &Request,
        ctx: &OperationContext<'_>,
    ) -> Result<Response, InvokeHarnessErrorModeled> {
        let started = Instant::now();
        let input: InvokeHarnessInput =
            read_request(protocol, req, &InvokeHarnessInput::SCHEMA).map_err(stated_refusal)?;

        // IAM decides FIRST: the resource this call addresses is the harness its ARN names,
        // taken from the request alone.
        crate::state::authorize(&*self.engine, ctx, "InvokeHarness", &input.harness_arn)
            .map_err(InvokeHarnessErrorModeled::AccessDeniedException)?;

        let state = crate::state::service_state(&*self.engine)
            .ok_or_else(|| internal("the shared engine does not carry this service's state"))?;

        // The harness this invocation reached, read off the component that owns harnesses.
        // Resolved and released before this service's own store is taken, which is the lock
        // order every reader of the owner's store keeps.
        let harness = crate::state::resolve_harness(
            &*self.engine,
            &input.harness_arn,
            input.qualifier.as_deref(),
        )
        .map_err(|unavailable| match unavailable {
            crate::state::HarnessUnavailable::NotFound(message) => {
                InvokeHarnessErrorModeled::ResourceNotFoundException(ResourceNotFoundException {
                    message: Some(message),
                })
            }
            crate::state::HarnessUnavailable::StoreUnavailable(message) => internal(message),
        })?;

        // The model the turn runs against: the invocation's own configuration, else the
        // stored harness's. Neither is `@required`, and AWS publishes no default model id,
        // so an invocation with neither has no model to run a turn against rather than one
        // this emulator invented.
        let model = input
            .model
            .as_ref()
            .map(crate::state::ConfiguredModel::of_request)
            .or_else(|| harness.model.clone())
            .ok_or_else(|| {
                validation(
                    "No model is configured for this harness. Configure a model on the \
                     harness or supply one in the request.",
                )
            })?;
        // A model served by a third-party provider would have to be reached over the
        // public internet, which this emulator does not do: there is no turn to report for
        // a model nothing asked, and `RuntimeClientError` is the modelled class for a
        // runtime client that could not reach what it was configured against.
        if !model.provider.is_served_in_process() {
            return Err(InvokeHarnessErrorModeled::RuntimeClientError(
                RuntimeClientError {
                    message: Some(format!(
                        "The harness is configured to run {} on {}, which this emulator \
                         cannot reach.",
                        model.model_id,
                        model.provider.label()
                    )),
                },
            ));
        }

        // The generation ceiling in force: the invocation's own, else the model
        // configuration's, else the harness's.
        let max_output_tokens = input.max_tokens.or(model.max_tokens).or(harness.max_tokens);
        // The system prompt in force: the invocation's own when it carries one, else the
        // harness's — the request REPLACES the configured prompt rather than appending to
        // it, which is what makes an invocation able to run the harness with another one.
        let system_prompt: Vec<String> = match input.system_prompt.as_ref() {
            Some(blocks) => blocks
                .iter()
                .map(|block| match block {
                    HarnessSystemContentBlock::Text(text) => text.clone(),
                })
                .collect(),
            None => harness.system_prompt.clone(),
        };
        // Counting the tokens of a conversation the CALLER chose the size of is CPU-bound
        // work (a byte-pair encode), so it happens on a blocking thread rather than on an
        // async worker, with no state guard of this service held: one invocation's prompt
        // cannot stall another caller's request.
        let prompt = crate::state::harness_prompt_text(&input.messages, &system_prompt);
        let counted = prompt.clone();
        let input_tokens =
            ::tokio::task::spawn_blocking(move || crate::state::harness_text_tokens(&counted))
                .await
                .map_err(|error| internal(format!("the turn could not be composed: {error}")))?;
        let model_id = model.model_id.clone();
        let message_count = u32::try_from(input.messages.len()).unwrap_or(u32::MAX);
        let now = SystemTime::now();
        // Invoking a harness is what this operation DOES, so the session it ran in is
        // written: the runtime environment the harness runs on holds it, which is what a
        // later stop of that session addresses. The sequence value taken here is what the
        // ids this invocation mints — its `hookEventId`s and its `toolUseId` — are derived
        // from, so no two invocations mint the same one.
        let seq = {
            let mut store = state.lock();
            store.insert_runtime_session(crate::state::harness_session(
                &harness,
                &input.runtime_session_id,
                now,
            ));
            store.next_seq()
        };

        let hook_conversation = crate::state::conversation_json(&input.messages);
        let hook_context = crate::state::HookEventContext {
            harness_arn: &input.harness_arn,
            harness_id: &harness.harness_id,
            runtime_session_id: &input.runtime_session_id,
            actor_id: input.actor_id.as_deref(),
            messages: &hook_conversation,
        };
        let mut stream = ServedStream::new(protocol);

        // The hooks attached to the start of the loop decide whether this invocation runs
        // at all. Every decision they applied is reported, and one deny among them stops
        // the turn on the stop reason `HarnessStopReason` declares for exactly that.
        let before_invocation = crate::state::apply_hooks(
            ctx,
            &harness.hooks,
            crate::state::HOOK_EVENT_BEFORE_INVOCATION,
            hook_context,
            None,
            seq,
        )
        .await;
        stream.hook_events(&before_invocation)?;
        if crate::state::any_hook_denies(&before_invocation) {
            stream.message_start(crate::state::HARNESS_ROLE_ASSISTANT)?;
            stream.message_stop(crate::state::HARNESS_STOP_HOOK_STOPPED)?;
            return self.answer(stream, input_tokens, started);
        }

        // The tools the agent may use: the invocation's own narrowing when it carries one,
        // else the harness's own.
        let allowed_tools = input
            .allowed_tools
            .clone()
            .unwrap_or_else(|| harness.allowed_tools.clone());
        let requested = crate::state::tool_request_for_turn(
            &harness.tools,
            &allowed_tools,
            &input.messages,
            seq,
        );

        let Some(tool) = requested else {
            // A turn with no tool to ask for answers in text.
            let turn = Self::compose_text_turn(&model_id, message_count, input_tokens, max_output_tokens)
                .await?;
            stream.message_start(crate::state::HARNESS_ROLE_ASSISTANT)?;
            stream.text_block(&turn.text)?;
            stream.message_stop(&turn.stop_reason)?;
            let after = crate::state::apply_hooks(
                ctx,
                &harness.hooks,
                crate::state::HOOK_EVENT_AFTER_INVOCATION,
                hook_context,
                None,
                seq,
            )
            .await;
            stream.hook_events(&after)?;
            return self.answer(stream, input_tokens, started);
        };

        // The turn asks for the tool, and the hooks attached to a tool call then decide
        // whether the loop carries it out.
        stream.message_start(crate::state::HARNESS_ROLE_ASSISTANT)?;
        stream.tool_request(&tool)?;
        stream.message_stop(crate::state::HARNESS_STOP_TOOL_USE)?;
        let hook_call = crate::state::HookToolCall {
            tool_use_id: tool.tool_use_id.clone(),
            name: tool.name.clone(),
            tool_type: tool.tool_type.clone(),
            input: tool.input_json(),
        };
        let before_tool_call = crate::state::apply_hooks(
            ctx,
            &harness.hooks,
            crate::state::HOOK_EVENT_BEFORE_TOOL_CALL,
            hook_context,
            Some(&hook_call),
            seq,
        )
        .await;
        stream.hook_events(&before_tool_call)?;
        if crate::state::any_hook_denies(&before_tool_call) {
            // The tool is SKIPPED, and the loop GOES ON. A request the loop made is owed a
            // result, so the one the model is handed for the call that was not carried out
            // is composed and fed back into the conversation under the very id the request
            // was issued with ([`crate::state::skipped_tool_result`]) — which is what lets
            // the model answer another way instead of the turn ending on a request nothing
            // ever answered.
            let skipped = crate::state::skipped_tool_result(&tool, &before_tool_call);
            stream.message_start(crate::state::HARNESS_ROLE_USER)?;
            stream.tool_result(&skipped)?;
            stream.message_stop(crate::state::HARNESS_STOP_TOOL_RESULT)?;
            // That result is input the model had not been given when the conversation was
            // counted, and the conversation it answers over is one message longer, so both
            // are counted rather than reported as they stood before the loop continued.
            let fed_back =
                input_tokens.saturating_add(crate::state::harness_text_tokens(&skipped.text));
            let turn = Self::compose_text_turn(
                &model_id,
                message_count.saturating_add(1),
                fed_back,
                max_output_tokens,
            )
            .await?;
            stream.message_start(crate::state::HARNESS_ROLE_ASSISTANT)?;
            stream.text_block(&turn.text)?;
            stream.message_stop(&turn.stop_reason)?;
            let after = crate::state::apply_hooks(
                ctx,
                &harness.hooks,
                crate::state::HOOK_EVENT_AFTER_INVOCATION,
                hook_context,
                None,
                seq,
            )
            .await;
            stream.hook_events(&after)?;
            return self.answer(stream, fed_back, started);
        }
        // Nothing denied the call: the request stands, and the CALLER answers it with the
        // `toolResult` of the next invocation. The invocation is not complete, so the hooks
        // attached to its completion have not been reached.
        self.answer(stream, input_tokens, started)
    }

    /// The text turn one iteration of the loop serves, composed off the async worker: the
    /// composition is the Bedrock Runtime plane's generation stage plus a tokenizer over
    /// what it produced, both CPU-bound.
    async fn compose_text_turn(
        model_id: &str,
        message_count: u32,
        input_tokens: u32,
        max_output_tokens: Option<i32>,
    ) -> Result<crate::state::HarnessTurn, InvokeHarnessErrorModeled> {
        let model_id = model_id.to_string();
        ::tokio::task::spawn_blocking(move || {
            crate::state::harness_text_turn(
                &model_id,
                message_count,
                input_tokens,
                max_output_tokens,
            )
        })
        .await
        .map_err(|error| internal(format!("the turn could not be composed: {error}")))
    }

    /// The response one served invocation is: its frames, closed by the metadata of the
    /// tokens it accounted for and the latency it took.
    fn answer(
        &self,
        mut stream: ServedStream<'_>,
        input_tokens: u32,
        started: Instant,
    ) -> Result<Response, InvokeHarnessErrorModeled> {
        // The latency the metadata reports is measured, not chosen: how long this
        // invocation took from the request being read to its turn being framed.
        let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        stream.metadata(input_tokens, latency_ms)?;
        let mut frames = stream.into_frames();
        frames.shrink_to_fit();
        Ok(event_stream_only_response(frames))
    }
}

/// The frames one served invocation is, as they are written, with the output tokens the
/// assistant content among them accounts for.
///
/// Every number the metadata reports is counted here rather than chosen: one message's text
/// and one tool request are each tokenized by the Bedrock Runtime plane's own tokenizer as
/// they are framed, so the usage reported at the end is the usage of what the stream
/// really carried.
struct ServedStream<'p> {
    protocol: &'p dyn ServerHttpProtocol,
    frames: Vec<u8>,
    output_tokens: u32,
}

impl<'p> ServedStream<'p> {
    /// An empty stream, framed with `protocol`.
    fn new(protocol: &'p dyn ServerHttpProtocol) -> Self {
        Self {
            protocol,
            frames: Vec::new(),
            output_tokens: 0,
        }
    }

    /// One event of `InvokeHarnessStreamOutput`, appended.
    fn framed(
        &mut self,
        event_type: &str,
        event: &dyn ::aws_smithy_schema::serde::SerializableStruct,
        schema: &::aws_smithy_schema::Schema,
    ) -> Result<(), InvokeHarnessErrorModeled> {
        let frame = frame_event(self.protocol, event_type, false, event, schema)
            .map_err(|error| internal(format!("the {event_type} event could not be framed: {error}")))?;
        self.frames.extend(frame);
        Ok(())
    }

    /// The start of one message of the turn, on the side of the conversation `role` names.
    fn message_start(&mut self, role: &str) -> Result<(), InvokeHarnessErrorModeled> {
        self.framed(
            EVENT_MESSAGE_START,
            &HarnessMessageStartEvent {
                role: role.to_string(),
            },
            &HarnessMessageStartEvent::SCHEMA,
        )
    }

    /// The one text block of a message that answers in text.
    fn text_block(&mut self, text: &str) -> Result<(), InvokeHarnessErrorModeled> {
        self.output_tokens = self
            .output_tokens
            .saturating_add(crate::state::harness_text_tokens(text));
        self.framed(
            EVENT_CONTENT_BLOCK_DELTA,
            &HarnessContentBlockDeltaEvent {
                content_block_index: FIRST_CONTENT_BLOCK,
                delta: HarnessContentBlockDelta::Text(text.to_string()),
            },
            &HarnessContentBlockDeltaEvent::SCHEMA,
        )?;
        self.framed(
            EVENT_CONTENT_BLOCK_STOP,
            &HarnessContentBlockStopEvent {
                content_block_index: FIRST_CONTENT_BLOCK,
            },
            &HarnessContentBlockStopEvent::SCHEMA,
        )
    }

    /// The one tool-request block of a message that asks for a tool: the block opening
    /// under the id the request is issued with, the arguments it carries, and the block's
    /// end.
    fn tool_request(
        &mut self,
        tool: &crate::state::RequestedTool,
    ) -> Result<(), InvokeHarnessErrorModeled> {
        let arguments = tool.input_json().to_string();
        // What the stream carries for a tool request is the tool's name and the argument
        // document, so that is what its output tokens are counted over.
        self.output_tokens = self
            .output_tokens
            .saturating_add(crate::state::harness_text_tokens(&tool.name))
            .saturating_add(crate::state::harness_text_tokens(&arguments));
        self.framed(
            EVENT_CONTENT_BLOCK_START,
            &HarnessContentBlockStartEvent {
                content_block_index: FIRST_CONTENT_BLOCK,
                start: HarnessContentBlockStart::toolUse(HarnessToolUseBlockStart {
                    tool_use_id: tool.tool_use_id.clone(),
                    name: tool.name.clone(),
                    r#type: Some(crate::state::HARNESS_TOOL_USE_TYPE.to_string()),
                    // A tool of the harness itself is served by no MCP server, so there is
                    // no server name to report for it.
                    server_name: None,
                }),
            },
            &HarnessContentBlockStartEvent::SCHEMA,
        )?;
        self.framed(
            EVENT_CONTENT_BLOCK_DELTA,
            &HarnessContentBlockDeltaEvent {
                content_block_index: FIRST_CONTENT_BLOCK,
                delta: HarnessContentBlockDelta::toolUse(HarnessToolUseBlockDelta {
                    input: arguments,
                }),
            },
            &HarnessContentBlockDeltaEvent::SCHEMA,
        )?;
        self.framed(
            EVENT_CONTENT_BLOCK_STOP,
            &HarnessContentBlockStopEvent {
                content_block_index: FIRST_CONTENT_BLOCK,
            },
            &HarnessContentBlockStopEvent::SCHEMA,
        )
    }

    /// The one tool-result block of the message the loop feeds back for a proposed call it
    /// did not carry out: the block opening under the id of the request it answers and the
    /// status that call ended in, the text of the result, and the block's end.
    ///
    /// Its text is INPUT the model is given rather than output a message produced, so it is
    /// not counted among the tokens this stream carried out; the invocation counts it with
    /// the rest of what went in ([`crate::ops::invoke_harness`]).
    fn tool_result(
        &mut self,
        result: &crate::state::SkippedToolResult,
    ) -> Result<(), InvokeHarnessErrorModeled> {
        self.framed(
            EVENT_CONTENT_BLOCK_START,
            &HarnessContentBlockStartEvent {
                content_block_index: FIRST_CONTENT_BLOCK,
                start: HarnessContentBlockStart::toolResult(HarnessToolResultBlockStart {
                    tool_use_id: result.tool_use_id.clone(),
                    status: Some(result.status.clone()),
                }),
            },
            &HarnessContentBlockStartEvent::SCHEMA,
        )?;
        self.framed(
            EVENT_CONTENT_BLOCK_DELTA,
            &HarnessContentBlockDeltaEvent {
                content_block_index: FIRST_CONTENT_BLOCK,
                delta: HarnessContentBlockDelta::toolResult(vec![
                    HarnessToolResultBlockDelta::Text(result.text.clone()),
                ]),
            },
            &HarnessContentBlockDeltaEvent::SCHEMA,
        )?;
        self.framed(
            EVENT_CONTENT_BLOCK_STOP,
            &HarnessContentBlockStopEvent {
                content_block_index: FIRST_CONTENT_BLOCK,
            },
            &HarnessContentBlockStopEvent::SCHEMA,
        )
    }

    /// The end of one message of the turn, and why it ended.
    fn message_stop(&mut self, stop_reason: &str) -> Result<(), InvokeHarnessErrorModeled> {
        self.framed(
            EVENT_MESSAGE_STOP,
            &HarnessMessageStopEvent {
                stop_reason: stop_reason.to_string(),
            },
            &HarnessMessageStopEvent::SCHEMA,
        )
    }

    /// One `hookEvent` per decision a hook applied, in the order they were applied.
    fn hook_events(
        &mut self,
        applied: &[crate::state::AppliedHookDecision],
    ) -> Result<(), InvokeHarnessErrorModeled> {
        for decision in applied {
            self.framed(
                EVENT_HOOK_EVENT,
                &HarnessHookEvent {
                    hook_event_id: decision.hook_event_id.clone(),
                    name: decision.name.clone(),
                    r#type: decision.event.to_string(),
                    decision: Some(decision.decision.clone()),
                    reason: decision.reason.clone(),
                },
                &HarnessHookEvent::SCHEMA,
            )?;
        }
        Ok(())
    }

    /// The metadata of the invocation: the tokens that went in, the tokens the stream
    /// carried out, and the latency serving it took.
    fn metadata(
        &mut self,
        input_tokens: u32,
        latency_ms: i64,
    ) -> Result<(), InvokeHarnessErrorModeled> {
        let output_tokens = self.output_tokens;
        self.framed(
            EVENT_METADATA,
            &HarnessMetadataEvent {
                usage: HarnessTokenUsage {
                    input_tokens: crate::state::harness_token_count(input_tokens),
                    output_tokens: crate::state::harness_token_count(output_tokens),
                    total_tokens: crate::state::harness_token_count(
                        input_tokens.saturating_add(output_tokens),
                    ),
                    // No prompt cache is served, so nothing was read from or written to
                    // one.
                    cache_read_input_tokens: None,
                    cache_write_input_tokens: None,
                },
                metrics: HarnessStreamMetrics { latency_ms },
            },
            &HarnessMetadataEvent::SCHEMA,
        )
    }

    /// The frames this stream is, once nothing more will be written to it.
    fn into_frames(self) -> Vec<u8> {
        self.frames
    }
}

impl<Eng: Send + Sync + 'static> service_common::event_stream::EventStreamOperation
    for InvokeHarness<Eng>
{
    fn serve<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r Request,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, Response> {
        Box::pin(async move {
            let protocol = svc.definition().protocol();
            let response = match self.respond(protocol, req, ctx).await {
                Ok(response) => response,
                Err(error) => error_response(protocol, &error),
            };
            // One access record per request, so a refused invocation is diagnosable. No
            // request payload and no credential reaches it.
            tracing::debug!(
                operation = "InvokeHarness",
                service = ctx.identity().signing_name(),
                method = ctx.parts().method.as_str(),
                status = response.status().as_u16(),
                "served an event-stream request"
            );
            response
        })
    }
}
