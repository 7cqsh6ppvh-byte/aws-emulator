// SPDX-License-Identifier: CC0-1.0

//! @op InvokeModelWithBidirectionalStream
//!
//! `POST /model/{modelId}/invoke-with-bidirectional-stream -> 200`. Serves the DUPLEX
//! session a speech-to-speech model carries: the request's body is a
//! `vnd.amazon.eventstream` sequence of `chunk` events, each one event of the session
//! protocol ([`crate::state::bidirectional_session`]), and the response's body is the
//! sequence of `chunk` events the service answers with — the turns the session asked
//! for, each with its own usage report, or the ONE in-band `validationException` a
//! session out of order ends with.
//!
//! This operation is hand-authored rather than generated: BOTH its input and its output
//! bind a `@streaming` union, which the op-stub generator declines
//! (`src/ops/SKIPPED_STUBS.md`) and whose generated `ErasedOperation` shim refuses the
//! request. The framing and the routing seam live in `service_common::event_stream`;
//! this file holds the behaviour, and `src/service.rs` routes the request here through
//! `Service::override_operation`.
//!
//! ## What is computed, and what cannot be
//!
//! Every value in the answer comes from this service's own state and from the events the
//! request carried: the model is resolved out of the inventory, the ids the events name
//! are minted here, the token counts are this service's own tokenizer's over the text
//! that arrived, and each served turn is appended to the inference log and published to
//! the `AWS/Bedrock` series dimensioned on the invoked model, exactly as every other
//! inference surface of this service records one. No model and no speech synthesizer
//! runs in this emulator, so a turn is answered with the one generation stage's text as
//! a `TEXT` content and nothing is emitted as audio.
//!
//! What this handler cannot serve is the part of the session that is about WHEN events
//! arrive rather than in which order — the service's idle limit on the gap between input
//! events. The router hands an operation a buffered request and takes a buffered
//! response (`emulator-server`'s serve path), so every event of a session reaches this
//! file at once and a session has no observable gaps; an idle-limit refusal would have to
//! be invented rather than measured, so none is produced. Reaching this operation at all
//! also needs an HTTP/2 front door: the duplex exchange is one request, and the data
//! listener offers only `http/1.1` in its TLS ALPN list
//! (`DATA_LISTENER_ALPN` in the vendored server crate), which is its own open gap.
//!
//! ## Input
//!
//! * `modelId` (InvokeModelIdentifier, len 1..2048, `@httpLabel`) **required**
//! * `body` (InvokeModelWithBidirectionalStreamInput, `@httpPayload`, `@streaming`)
//!   **required** — the request stream's `chunk` events, whose only member is the
//!   opaque blob `bytes`.
//!
//! ## Output
//!
//! * `body` (InvokeModelWithBidirectionalStreamOutput, `@httpPayload`, `@streaming`)
//!   **required** — the response stream: `chunk` events, and the in-band
//!   `validationException`, `modelStreamErrorException`, `internalServerException`,
//!   `throttlingException`, `modelTimeoutException` and `serviceUnavailableException`
//!   members the output union declares.
//!
//! ## Errors
//!
//! * `ValidationException` (HTTP 400) — the request itself is refused before the stream
//!   opens: a `modelId` outside its modelled constraints, one naming a model this action
//!   does not serve, or a body that is not a readable event stream.
//! * `ResourceNotFoundException` (HTTP 404) — the model identifier names no model.
//! * `AccessDeniedException` (403), `InternalServerException` (500),
//!   `ModelErrorException` (424), `ModelNotReadyException` (429),
//!   `ModelStreamErrorException` (424), `ModelTimeoutException` (408),
//!   `ServiceQuotaExceededException` (400), `ServiceUnavailableException` (503),
//!   `ThrottlingException` (429).

#[allow(unused_imports)]
use super::types::*;
use aws_smithy_runtime_api::http::{Request, Response};
use aws_smithy_schema_server::constraints;
use service_common::event_stream::{
    decode_input_stream, error_response, event_stream_only_response, frame_event, DecodedEvent,
    RequestRefusal,
};
use smithy_server_runtime::{BoxFuture, OperationContext, ServerHttpProtocol, Service};
use std::sync::Arc;

use crate::state::bidirectional_session::{self, Clause, SessionEvent, MAX_SESSION_EVENTS};

smithy_macros::smithy_model!("smithy-model/com-amazonaws-bedrockruntime-amazonbedrockfrontendservice.json");

/// The `@streaming` union member a chunk of EITHER stream travels as: the only member
/// the input union declares, and the data member of the output union
/// (`smithy_query(query="shape",shape="InvokeModelWithBidirectionalStreamInput")`).
const CHUNK_MEMBER: &str = "chunk";

/// The output union's in-band `ValidationException` member, which is what
/// `:exception-type` names on the one frame a session out of order ends with.
const VALIDATION_EXCEPTION_MEMBER: &str = "validationException";

/// The operation's MODELED errors; `#[operation_error]` accepts only variants the
/// model declares for it.
#[smithy_macros::operation_error(
    "com.amazonaws.bedrockruntime#InvokeModelWithBidirectionalStream"
)]
#[derive(Debug)]
pub enum InvokeModelWithBidirectionalStreamErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ModelErrorException(ModelErrorException),
    ModelNotReadyException(ModelNotReadyException),
    ModelStreamErrorException(ModelStreamErrorException),
    ModelTimeoutException(ModelTimeoutException),
    ResourceNotFoundException(ResourceNotFoundException),
    ServiceQuotaExceededException(ServiceQuotaExceededException),
    ServiceUnavailableException(ServiceUnavailableException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's own modelled 400 `ValidationException`.
fn validation(message: impl Into<String>) -> InvokeModelWithBidirectionalStreamErrorModeled {
    InvokeModelWithBidirectionalStreamErrorModeled::ValidationException(ValidationException {
        message: Some(message.into()),
    })
}

fn internal(message: impl Into<String>) -> InvokeModelWithBidirectionalStreamErrorModeled {
    InvokeModelWithBidirectionalStreamErrorModeled::InternalServerException(
        InternalServerException {
            message: Some(message.into()),
        },
    )
}

/// The `InvokeModelWithBidirectionalStream` operation.
///
/// Owns the shared engine (the constructor seam). The generated routing table holds one
/// of these — where it declines the request — and `service.rs` holds another wrapped in
/// an `EventStreamRoute`; both reach the same state, because the state lives in the
/// shared engine, not on the operation.
pub struct InvokeModelWithBidirectionalStream<Eng> {
    engine: Arc<Eng>,
}

impl<Eng> InvokeModelWithBidirectionalStream<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: Send + Sync + 'static> InvokeModelWithBidirectionalStream<Eng> {
    /// The whole request: refuse what is wrong with the request itself before the
    /// stream opens, then read the session off the request stream, serve it, record
    /// what it served, and frame the answer.
    async fn respond(
        &self,
        protocol: &dyn ServerHttpProtocol,
        req: &Request,
    ) -> Result<Response, InvokeModelWithBidirectionalStreamErrorModeled> {
        let started = std::time::Instant::now();
        // The `@httpLabel` read off the REQUEST LINE: the payload is an event stream, so
        // there is no body for the protocol's deserializer to read the input out of
        // (`crate::ops::types::BidirectionalStreamRequest`). The label is decoded the way
        // that deserializer decodes one.
        let model_id = service_common::nth_path_segment(
            service_common::request_path(req.uri()),
            1,
        )
        .map(service_common::percent_decode_path_label)
        .unwrap_or_default();
        let input = BidirectionalStreamRequest { model_id };
        // The model's own `@length` and `@pattern` on `modelId`, checked by the
        // framework's validating walk and worded the way every other operation of this
        // service words a boundary refusal (`crate::service::stated_refusal`).
        let violations = constraints::validate(&input, &BidirectionalStreamRequest::SCHEMA);
        if !violations.is_empty() {
            return Err(validation(crate::service::stated_refusal(
                &RequestRefusal::Invalid(violations),
            )));
        }

        let state = crate::state::service_state(&*self.engine)
            .ok_or_else(|| internal("the Bedrock Runtime emulator has no state store"))?;

        let model = {
            let guard = state.lock();
            match guard.resolve_model_for_invocation(&input.model_id) {
                Ok(entry) => entry.clone(),
                // An identifier the service cannot interpret is a 400, as is one naming
                // a model that is not offered for on-demand invocation; one naming a
                // model or resource that is not available here is a 404 (see
                // `crate::state::resolve_model_for_invocation`).
                Err(crate::state::ModelRejection::Invalid(message)) => {
                    return Err(validation(message))
                }
                Err(crate::state::ModelRejection::NotFound(message)) => {
                    return Err(
                        InvokeModelWithBidirectionalStreamErrorModeled::ResourceNotFoundException(
                            ResourceNotFoundException {
                                message: Some(message),
                            },
                        ),
                    )
                }
            }
        };
        // This stream serves the models the inventory publishes on it and no other: a
        // model a UNARY action serves is not carried as a duplex conversation, so it is
        // refused here as the model id this action does not support — the sentence the
        // invoke family words that class in — before the stream opens.
        if model.serves_unary_inference() {
            return Err(validation(
                crate::state::model_surface::INVOKE_UNSUPPORTED_MODEL_MESSAGE.to_string(),
            ));
        }

        // The request stream's frames. A body that is not a readable message stream at
        // all is a refusal of the REQUEST, before any frame of the answer: nothing of
        // the session could be read from it.
        let body = req
            .body()
            .bytes()
            .ok_or_else(|| internal("the request body did not reach this operation as bytes"))?;
        let frames = decode_input_stream(body, MAX_SESSION_EVENTS)
            .map_err(|refusal| validation(refusal.stated()))?;

        // Every frame that reads as a session event, and the clause the first one that
        // does not earns. A frame the session protocol cannot read is reported IN BAND,
        // after the turns the events before it asked for: the stream is already open by
        // then, which is the direction such a failure reaches a client in.
        let (events, unreadable) = read_session(&frames);

        let at_millis = crate::state::now_millis();
        let session_id = state
            .lock()
            .mint_session_identifier(&model.model_id, at_millis);
        // Serving a session is synchronous, CPU-bound work over caller-supplied text — the
        // tokenizer runs over every turn it carries — so it runs OFF the async worker,
        // under the one time budget every CPU-bound stage of this service makes a caller
        // wait for, exactly as the Converse surfaces compose their turn.
        let mut served = {
            let session_id = session_id.clone();
            let model_id = model.model_id.clone();
            match crate::state::turn_composition::off_worker(move || {
                bidirectional_session::serve_session(&session_id, &model_id, &events)
            })
            .await
            {
                Ok(served) => served,
                Err(failed) => return Err(internal(failed.message)),
            }
        };
        if let Some(clause) = unreadable.filter(|_| served.refusal.is_none()) {
            served.refusal = Some(bidirectional_session::stream_refusal_message(
                &session_id,
                &clause,
            ));
        }

        // A session that answered at least one turn is a served inference, recorded
        // where every other inference surface of this service records one: the inference
        // log, and the `AWS/Bedrock` series dimensioned on the invoked model.
        if served.completions > 0 {
            let logged = crate::state::InvocationLogEntry {
                model_id: model.model_id.clone(),
                kind: crate::state::InvokeKind::Bidirectional,
                input_tokens: served.input_tokens,
                output_tokens: served.output_tokens,
                at_millis,
            };
            state.lock().log_invocation(logged.clone());
            crate::state::invocation_metrics::publish_served_invocation(
                &*self.engine,
                &logged,
                crate::state::latency_ms(started.elapsed()),
            );
        }

        // The answer: one `chunk` frame per event the session produced, and the one
        // in-band exception frame a session out of order ends with, with nothing after
        // it. The transport status stays 200 either way, because the refusal is a frame
        // of an open stream rather than a status.
        //
        // Each frame carries exactly what the model declares and nothing else: the `p`
        // padding member this service's other two event streams write
        // (`crate::ops::types::event_padding`) is recorded on THOSE streams' frames, and
        // adding an unmodelled member here on the strength of that would be an
        // assumption about this surface rather than an observation of it.
        let mut body = Vec::new();
        for event in &served.events {
            let payload = serde_json::to_vec(&serde_json::json!({ "event": event }))
                .map_err(|error| internal(format!("a session event could not be rendered: {error}")))?;
            let frame = frame_event(
                protocol,
                CHUNK_MEMBER,
                false,
                &BidirectionalOutputPayloadPart {
                    bytes: Some(payload),
                },
                &BidirectionalOutputPayloadPart::SCHEMA,
            )
            .map_err(|error| internal(format!("a chunk event could not be framed: {error}")))?;
            body.extend_from_slice(&frame);
        }
        if let Some(message) = served.refusal {
            let frame = frame_event(
                protocol,
                VALIDATION_EXCEPTION_MEMBER,
                true,
                &ValidationException {
                    message: Some(message),
                },
                &SCHEMA_VALIDATION_EXCEPTION,
            )
            .map_err(|error| {
                internal(format!(
                    "the {VALIDATION_EXCEPTION_MEMBER} frame could not be framed: {error}"
                ))
            })?;
            body.extend_from_slice(&frame);
        }

        // `InvokeModelWithBidirectionalStreamResponse` binds no header: the stream IS
        // the response.
        Ok(event_stream_only_response(body))
    }
}

/// The session events `frames` carry, up to the first frame the protocol cannot read,
/// and the clause that frame earns.
///
/// Reading stops at the first unreadable frame rather than skipping it: the events after
/// it belong to a session whose state that frame would have changed, so serving them
/// would be serving a session the client did not send.
fn read_session(frames: &[DecodedEvent]) -> (Vec<SessionEvent>, Option<Clause>) {
    let mut events = Vec::new();
    for frame in frames {
        if frame.event_type != CHUNK_MEMBER {
            return (
                events,
                Some(Clause::Unreadable(format!(
                    "the request stream carries a frame named {}, and its only event is \
                     {CHUNK_MEMBER}",
                    frame.event_type
                ))),
            );
        }
        match bidirectional_session::read_session_event(&frame.payload) {
            Ok(event) => events.push(event),
            Err(detail) => return (events, Some(Clause::Unreadable(detail))),
        }
    }
    (events, None)
}

impl<Eng: Send + Sync + 'static> service_common::event_stream::EventStreamOperation
    for InvokeModelWithBidirectionalStream<Eng>
{
    fn serve<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r Request,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, Response> {
        Box::pin(async move {
            let protocol = svc.definition().protocol();
            let response = match self.respond(protocol, req).await {
                Ok(response) => response,
                Err(error) => error_response(protocol, &error),
            };
            // One access record per request, so a refused stream is diagnosable. No
            // request payload and no credential reaches it.
            tracing::debug!(
                operation = "InvokeModelWithBidirectionalStream",
                service = ctx.identity().signing_name(),
                method = ctx.parts().method.as_str(),
                status = response.status().as_u16(),
                "served an event-stream request"
            );
            response
        })
    }
}
