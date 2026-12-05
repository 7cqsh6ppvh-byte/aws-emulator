// SPDX-License-Identifier: CC0-1.0

//! @op InvokeAgentRuntimeCommand
//!
//! `POST /runtimes/{agentRuntimeArn}/commands -> 200`. PERFORMS one shell command line on an
//! agent runtime and answers with what it produced as a `vnd.amazon.eventstream` body: the
//! `contentStart`, `contentDelta` and `contentStop` events `InvokeAgentRuntimeCommandStreamOutput`
//! carries on its `chunk` member.
//!
//! This operation is hand-authored rather than generated: its output member `stream` targets
//! a `@streaming` union, which the op-stub generator declines
//! (`src/ops/SKIPPED_STUBS.md`) and whose generated `ErasedOperation` shim refuses the
//! request. The framing and the routing seam live in `service_common::event_stream` and
//! `src/service.rs`; this file holds the behaviour, the shapes are in
//! `src/ops/types/invoke_agent_runtime_command_types.rs`, and the shell the command is
//! performed in is [`crate::state::run_runtime_command`].
//!
//! # What one command invocation does
//!
//! 1. IAM decides, before anything the request named is resolved: the identity-based
//!    policies in force on the calling principal say whether it may invoke the agent the
//!    request addresses ([`crate::state::authorize`]), so a refusal discloses nothing about
//!    what exists.
//! 2. The ENDPOINT is resolved against the AgentCore CONTROL plane, which owns agent
//!    runtimes and their endpoints ([`crate::state::resolve_runtime_endpoint`]): an
//!    `agentRuntimeArn` naming no runtime of this account, and a `qualifier` naming no
//!    endpoint on one, are the modelled `ResourceNotFoundException` (404) that names the
//!    qualifier the request asked for and the agent it asked for it on.
//! 3. The DEPLOYMENT that endpoint serves is read off the same plane
//!    ([`crate::state::deployed_agent`]), because the command runs in the environment that
//!    deployment configures. A runtime deployed from a container image runs nothing here —
//!    this emulator starts no container — so a command sent to one is the modelled
//!    `RuntimeClientError` (424) rather than output nothing produced.
//! 4. The SESSION the command runs in is the one the caller's `runtimeSessionId` names, else
//!    the one this service mints for the session the invocation establishes
//!    ([`crate::state::RuntimeSessionRecord`]) — which is what a later `StopRuntimeSession`
//!    addressed at this runtime stops. The session holds the working tree the commands of
//!    that session read and write, so a file one command wrote is a file the next one reads;
//!    a session a stop has ENDED runs nothing more, so a command naming it establishes a
//!    fresh session under that id rather than reviving the tree the stopped one held.
//! 5. The COMMAND is PERFORMED, in the one bounded, session-local POSIX shell this workspace
//!    drives for caller-supplied shell text ([`crate::state::run_runtime_command`]), with the
//!    deployment's environment variables in scope and the session's tree as its working tree.
//!    No host process is started — nothing on this path names `std::process::Command` or any
//!    other spawn — no host `PATH` is resolved, no host file is opened and no socket is
//!    reached: a command naming anything that session provides no program for does not run at
//!    all. Nothing here reads the command text to decide an answer: the lines the stream
//!    carries are the lines the shell wrote, the exit code is the status it exited with, and
//!    the status is `COMPLETED` or the `TIMED_OUT` of a command the runtime ended for passing
//!    the time the invocation allowed it. What one command may spend is bounded by that
//!    module's ceilings (commands performed, output lines and line bytes, the files and bytes
//!    of the session's tree, the memory it holds, and that allowance), and by the run permit
//!    this operation holds over every caller of the endpoint.
//!
//! ## Input
//!
//! * `agentRuntimeArn` (String, `@httpLabel`) **required** — the agent runtime to perform the
//!   command on.
//! * `qualifier` (String, `@httpQuery("qualifier")`) — an endpoint of that runtime; an
//!   invocation that names none addresses the endpoint the service manages.
//! * `accountId` (String, `@httpQuery("accountId")`, pattern `^[0-9]{12}$`) — the account the
//!   runtime belongs to, for a request that names an agent id rather than a full ARN.
//! * `runtimeSessionId` (SessionType, len 33..256,
//!   `@httpHeader("X-Amzn-Bedrock-AgentCore-Runtime-Session-Id")`, `@idempotencyToken`) — the
//!   session the command runs in.
//! * `body` (InvokeAgentRuntimeCommandRequestBody, `@httpPayload`) **required** — `command`,
//!   the shell command line, and `timeout`, how long the caller allows it.
//! * `contentType`, `accept` and the tracing headers — the rest of the invocation.
//!
//! ## Output
//!
//! * `stream` (InvokeAgentRuntimeCommandStreamOutput, `@httpPayload`, `@streaming`) — the
//!   body.
//! * `runtimeSessionId`, `contentType`, `statusCode` and the tracing headers — the response
//!   headers, which [`crate::ops::types::InvokeAgentRuntimeCommandHeaders`] carries.
//!
//! ## Errors
//!
//! * `ValidationException` (HTTP 400) — the request could not be read.
//! * `ResourceNotFoundException` (HTTP 404) — the ARN names no agent runtime of this
//!   account, or the qualifier names no endpoint on it.
//! * `RuntimeClientError` (HTTP 424) — the deployment the endpoint serves runs nothing in
//!   this emulator, so no command ran on it.
//! * `ThrottlingException` (HTTP 429) — every run slot of this endpoint is busy.
//! * `AccessDeniedException` (403), `InternalServerException` (500),
//!   `RetryableConflictException` (409), `ServiceQuotaExceededException` (402).

#[allow(unused_imports)]
use super::types::*;
use aws_smithy_runtime_api::http::{Request, Response};
use service_common::event_stream::{
    error_response, event_stream_response, frame_event, read_request, RequestRefusal,
    EVENT_STREAM_CONTENT_TYPE,
};
use smithy_server_runtime::{BoxFuture, OperationContext, ServerHttpProtocol, Service};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

smithy_macros::smithy_model!("smithy-model/com-amazonaws-bedrockagentcore-amazonbedrockagentcore.json");

/// The operation's MODELED errors; `#[operation_error]` accepts only variants the model
/// declares for it.
#[smithy_macros::operation_error("com.amazonaws.bedrockagentcore#InvokeAgentRuntimeCommand")]
#[derive(Debug)]
pub enum InvokeAgentRuntimeCommandErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    RetryableConflictException(RetryableConflictException),
    RuntimeClientError(RuntimeClientError),
    ServiceQuotaExceededException(ServiceQuotaExceededException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// The `InvokeAgentRuntimeCommandStreamOutput` member every event of a served command is
/// carried on, which the frame carries as its `:event-type` (source:
/// `smithy_query(query="shape", shape="InvokeAgentRuntimeCommandStreamOutput")`).
const EVENT_CHUNK: &str = "chunk";

/// How many commands this service performs at once.
///
/// An EMULATOR bound: each one runs a shell in this process, so the number of them bounds
/// what the engine can hold however many calls arrive at once, and it keeps the blocking pool
/// from filling with CPU-bound runs. It is the service's own, over every caller of this
/// endpoint.
const MAX_CONCURRENT_COMMANDS: usize = 4;

/// How long a call waits for one of those run slots before it is answered with the modelled
/// `ThrottlingException` instead of queueing behind other callers' commands.
const PERMIT_WAIT: Duration = Duration::from_secs(5);

/// The longest WAIT one command invocation is honoured for.
///
/// A command line may ask to wait (`sleep`), and the caller observes that wait by not being
/// answered sooner — but the span is the CALLER's text, so what one request may park an async
/// task, its request state and its connection for is decided here, not by the command. The
/// time the invocation ALLOWS the command ([`crate::state::allowed_command_time`]) is what
/// decides whether it completed or timed out; this bounds only how much of a stated wait this
/// call spends before answering.
const MAX_HONOURED_WAIT: Duration = Duration::from_secs(5);

/// This operation's modelled 400, for a request that cannot be read.
///
/// A boundary refusal is worded by [`crate::service::validation`], the one place this
/// service words a broken requirement, so a request this operation reads itself is refused
/// in exactly the words the framework's own seam would have used for the same violation; a
/// body the codec could not parse at all has no violation form, so the reader's own sentence
/// carries it.
///
/// `reason` is `ValidationExceptionReason`'s `FieldValidationFailed` (source:
/// `smithy_query(query="shape", shape="ValidationExceptionReason")`), which is the
/// member-level failure the case here is.
fn validation(message: impl Into<String>) -> InvokeAgentRuntimeCommandErrorModeled {
    InvokeAgentRuntimeCommandErrorModeled::ValidationException(ValidationException {
        message: message.into(),
        reason: crate::service::validation::FIELD_VALIDATION_FAILED.to_string(),
        field_list: None,
    })
}

/// How this service states the refusal of a request this operation read itself.
fn stated(refusal: RequestRefusal) -> InvokeAgentRuntimeCommandErrorModeled {
    match refusal {
        RequestRefusal::Invalid(violations) => {
            validation(crate::service::validation::stated_envelope(&violations))
        }
        RequestRefusal::Unreadable(message) => validation(message),
    }
}

/// This operation's modelled 500, for what is this emulator's fault rather than the
/// request's.
fn internal(message: impl Into<String>) -> InvokeAgentRuntimeCommandErrorModeled {
    InvokeAgentRuntimeCommandErrorModeled::InternalServerException(InternalServerException {
        message: Some(message.into()),
    })
}

/// This operation's modelled 424: the deployment the endpoint serves produced no answer
/// because nothing in this emulator can run it, so no command ran on that runtime.
fn runtime_client_error(message: impl Into<String>) -> InvokeAgentRuntimeCommandErrorModeled {
    InvokeAgentRuntimeCommandErrorModeled::RuntimeClientError(RuntimeClientError {
        message: Some(message.into()),
    })
}

/// The `InvokeAgentRuntimeCommand` operation.
///
/// Owns the shared engine (the constructor seam). `service.rs` holds one wrapped in an
/// `EventStreamRoute` and routes a request to it, because the generated routing table carries
/// no servable form of an operation whose output is a `@streaming` union.
pub struct InvokeAgentRuntimeCommand<Eng> {
    engine: Arc<Eng>,
    /// The run slots [`MAX_CONCURRENT_COMMANDS`] declares, held by the operation rather than
    /// by one request, so the bound is over every caller of this endpoint.
    runs: Arc<::tokio::sync::Semaphore>,
}

impl<Eng> InvokeAgentRuntimeCommand<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            engine,
            runs: Arc::new(::tokio::sync::Semaphore::new(MAX_CONCURRENT_COMMANDS)),
        }
    }
}

impl<Eng: Send + Sync + 'static> InvokeAgentRuntimeCommand<Eng> {
    /// The whole request: resolve the runtime endpoint and what it has deployed, perform the
    /// command in the session it was sent to, and frame what it produced.
    async fn respond(
        &self,
        protocol: &dyn ServerHttpProtocol,
        req: &Request,
        ctx: &OperationContext<'_>,
    ) -> Result<Response, InvokeAgentRuntimeCommandErrorModeled> {
        let input: InvokeAgentRuntimeCommandInput =
            read_request(protocol, req, &InvokeAgentRuntimeCommandInput::SCHEMA).map_err(stated)?;

        // IAM decides FIRST: the resource this call addresses is the agent its ARN names,
        // taken from the request alone.
        crate::state::authorize(
            &*self.engine,
            ctx,
            "InvokeAgentRuntimeCommand",
            &input.agent_runtime_arn,
        )
        .map_err(InvokeAgentRuntimeCommandErrorModeled::AccessDeniedException)?;

        // The endpoint this command is addressed to, read off the component that owns agent
        // runtimes: a command cannot be performed on an agent that does not exist, and an
        // alias naming no endpoint on one addresses nothing either.
        let addressed = crate::state::resolve_runtime_endpoint(
            &*self.engine,
            &input.agent_runtime_arn,
            input.qualifier.as_deref(),
            SystemTime::now(),
        )
        .map_err(|unavailable| match unavailable {
            crate::state::RuntimeEndpointUnavailable::NotFound(message) => {
                InvokeAgentRuntimeCommandErrorModeled::ResourceNotFoundException(
                    ResourceNotFoundException {
                        message: Some(message),
                    },
                )
            }
            crate::state::RuntimeEndpointUnavailable::StoreUnavailable(message) => {
                internal(message)
            }
        })?;

        // WHAT that endpoint runs: the command is performed in the environment the deployed
        // version configures, so the deployment is what says there is a runtime environment
        // to perform it in at all.
        let deployed = crate::state::deployed_agent(
            &*self.engine,
            &input.agent_runtime_arn,
            &addressed.agent_runtime_id,
            &addressed.endpoint_name,
        )
        .map_err(|unavailable| match unavailable {
            crate::state::AgentUnavailable::NotFound(message) => {
                InvokeAgentRuntimeCommandErrorModeled::ResourceNotFoundException(
                    ResourceNotFoundException {
                        message: Some(message),
                    },
                )
            }
            crate::state::AgentUnavailable::StoreUnavailable(message) => internal(message),
            crate::state::AgentUnavailable::NotRunnable(message) => runtime_client_error(message),
        })?;

        let state = crate::state::service_state(&*self.engine)
            .ok_or_else(|| internal("the shared engine does not carry this service's state"))?;
        // The session this command runs in, which `StopRuntimeSession` stops: the caller's own
        // id names it, and one that named none runs under the id this service mints for the
        // session it is establishing.
        let session_id = match input.runtime_session_id.clone() {
            Some(named) if !named.is_empty() => named,
            _ => {
                let mut store = state.lock();
                let seq = store.next_seq();
                crate::state::mint_runtime_session_id(seq)
            }
        };
        // The working tree of that session as it stands, so this command reads what the
        // session's earlier commands wrote. A session a `StopRuntimeSession` ENDED runs nothing
        // more, so its tree is not handed to this command: an invocation establishes the
        // session it runs in ([`crate::state::RuntimeSessionRecord`]), and this one establishes
        // a fresh one under the same id rather than reviving what the stopped session held.
        let files: BTreeMap<String, String> = {
            let store = state.lock();
            store
                .runtime_session(&addressed.agent_runtime_id, &session_id)
                .filter(|session| session.is_running())
                .map(|session| session.command_files.clone())
                .unwrap_or_default()
        };

        // One of the service's run slots, waited for only as long as [`PERMIT_WAIT`]: past
        // that the caller is throttled rather than left queueing behind other callers'
        // commands. Held until this run ends, however it ends.
        let permit = ::tokio::time::timeout(PERMIT_WAIT, Arc::clone(&self.runs).acquire_owned())
            .await
            .map_err(|_| {
                InvokeAgentRuntimeCommandErrorModeled::ThrottlingException(ThrottlingException {
                    message: Some(
                        "Too many commands are running on this agent runtime. Retry the request."
                            .to_string(),
                    ),
                })
            })?
            .map_err(|error| internal(format!("the run slots are gone: {error}")))?;

        // Performing the caller's command line is CPU-bound work (a tokenize, a parse and the
        // session's own utilities), so it happens on a blocking thread rather than on an async
        // worker, with no state guard of this service held: one caller's command cannot stall
        // another caller's request.
        let allowed = crate::state::allowed_command_time(input.body.timeout);
        let command = input.body.command.clone();
        let environment = deployed.environment.clone();
        let (run, files) = ::tokio::task::spawn_blocking(move || {
            let mut files = files;
            let run = crate::state::run_runtime_command(&command, &environment, &mut files, allowed);
            (run, files)
        })
        .await
        .map_err(|error| internal(format!("the command could not be performed: {error}")))?;
        drop(permit);

        // The command really ran in the session, so the session is recorded with the tree the
        // command left behind: a stop addresses the session an invocation established, and the
        // next command of this session reads what this one wrote. A record the id already holds
        // is written in place while that session is RUNNING; one a stop had ended is replaced by
        // the session this invocation establishes, so nothing of the stopped session survives
        // it and the stop it already served is not undone for anybody holding the old tree.
        {
            let now = SystemTime::now();
            let mut store = state.lock();
            let running = store
                .runtime_session_mut(&addressed.agent_runtime_id, &session_id)
                .filter(|session| session.is_running());
            match running {
                Some(session) => {
                    session.command_files = files;
                    session.written_at = now;
                }
                None => {
                    let mut session = crate::state::RuntimeSessionRecord::started(
                        &addressed.agent_runtime_id,
                        &addressed.endpoint_name,
                        &session_id,
                        now,
                    );
                    session.command_files = files;
                    store.insert_runtime_session(session);
                }
            }
        }

        // The time the command's own program asked to take, honoured by answering no sooner
        // than that: the caller observes the span its command waited for. Nothing is held while
        // this call waits — no state guard, no run slot and no thread — and the span itself is
        // held to what one call may spend ([`MAX_HONOURED_WAIT`]), because the command line
        // that asked for it is the caller's: a command stating a longer wait is answered once
        // that ceiling has passed. The compression is in the ANSWERING only — nothing of the
        // answer states a duration, the model declares no member for one, and the command's own
        // account of its time is what decided `COMPLETED` against `TIMED_OUT` before this
        // point, so no span nothing waited for is ever reported.
        let waited = run.slept.min(MAX_HONOURED_WAIT);
        if !waited.is_zero() {
            ::tokio::time::sleep(waited).await;
        }

        self.answer(protocol, &input, &session_id, &run)
    }

    /// The response one performed command is: the `contentStart` that opens the stream, one
    /// `contentDelta` per stream the command wrote to, and the `contentStop` carrying the
    /// status it ended in and the code it exited with.
    fn answer(
        &self,
        protocol: &dyn ServerHttpProtocol,
        input: &InvokeAgentRuntimeCommandInput,
        session_id: &str,
        run: &crate::state::RuntimeCommandRun,
    ) -> Result<Response, InvokeAgentRuntimeCommandErrorModeled> {
        let mut chunks = vec![ResponseChunk {
            content_start: Some(ContentStartEvent {}),
            ..ResponseChunk::default()
        }];
        // One increment per stream the command really wrote to: a stream it wrote nothing on
        // carries no event rather than an empty one.
        if !run.stdout.is_empty() {
            chunks.push(ResponseChunk {
                content_delta: Some(ContentDeltaEvent {
                    stdout: Some(run.stdout.clone()),
                    stderr: None,
                }),
                ..ResponseChunk::default()
            });
        }
        if !run.stderr.is_empty() {
            chunks.push(ResponseChunk {
                content_delta: Some(ContentDeltaEvent {
                    stdout: None,
                    stderr: Some(run.stderr.clone()),
                }),
                ..ResponseChunk::default()
            });
        }
        chunks.push(ResponseChunk {
            content_stop: Some(ContentStopEvent {
                exit_code: run.exit_code,
                status: run.status().to_string(),
            }),
            ..ResponseChunk::default()
        });

        let mut frames: Vec<u8> = Vec::new();
        for chunk in &chunks {
            let framed = frame_event(protocol, EVENT_CHUNK, false, chunk, &ResponseChunk::SCHEMA)
                .map_err(|error| {
                    internal(format!("a command event could not be framed: {error}"))
                })?;
            frames.extend(framed);
        }
        frames.shrink_to_fit();

        event_stream_response(
            protocol,
            "InvokeAgentRuntimeCommand",
            &InvokeAgentRuntimeCommandHeaders {
                // The session the command ran in, which a later call addresses it by.
                runtime_session_id: Some(session_id.to_string()),
                // The trace context travels back to the caller as the request carried it:
                // these are the caller's own values, propagated rather than minted here.
                trace_id: input.trace_id.clone(),
                trace_parent: input.trace_parent.clone(),
                trace_state: input.trace_state.clone(),
                baggage: input.baggage.clone(),
                // The body IS the event stream, so that is the type it is answered in.
                content_type: EVENT_STREAM_CONTENT_TYPE.to_string(),
                // The invocation was served; how the COMMAND itself ended travels in the
                // `contentStop` event, as its status and its exit code.
                status_code: Some(200),
            },
            &InvokeAgentRuntimeCommandHeaders::SCHEMA,
            frames,
        )
        .map_err(|error| internal(format!("the response could not be serialized: {error}")))
    }
}

impl<Eng: Send + Sync + 'static> service_common::event_stream::EventStreamOperation
    for InvokeAgentRuntimeCommand<Eng>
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
                operation = "InvokeAgentRuntimeCommand",
                service = ctx.identity().signing_name(),
                method = ctx.parts().method.as_str(),
                status = response.status().as_u16(),
                "served an event-stream request"
            );
            response
        })
    }
}
