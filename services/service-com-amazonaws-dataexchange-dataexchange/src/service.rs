// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-dataexchange-dataexchange` service: how it claims requests and how it words the
//! failures the framework hands back.
//!
//! EDIT THIS FILE. It is emitted once with working defaults and is never
//! regenerated, so a choice made here survives adding another service or
//! re-running the generator.
//!
//! `EmulatedService` is what the router mounts (`EmulatedService::new(engine)`).
//! It wraps the generated [`ServiceDefinition`], which carries the model-derived half
//! of this service — its identity, its wire protocol, and its operation routing
//! table — built from the Smithy model at compile time. You do not edit the
//! entry; you edit the behavioral seams below.
//!
//! Five opt-in seams are yours to change; every one defaults to the framework's
//! own behaviour, so an unedited service still routes and answers correctly:
//!
//! - `can_handle` — which requests this service claims. The default matches the
//!   request's resolved route key against this service's signing name. Edit it
//!   for anything the model does not express: a signing name shared by several
//!   services, or routing that keys on the access-key id.
//! - `override_operation` — serve a request the model's routing key cannot name
//!   correctly. The default returns `None`, so every request resolves through the
//!   generated routing table. THIS service takes it, without changing any routing
//!   decision: the operation the model's own routing table names is served through one
//!   layer, so a failure's text reaches the caller in the body member this model declares
//!   for it (see [`error_message_member`]).
//! - `override_refusal` — how this service words a request the framework refused
//!   before any handler ran. The default returns `None`, keeping the framework's
//!   wording. See the inline note on that method for how to reword.
//! - `override_routing_error` — how this service words a request that reached it
//!   but named no modeled operation. The default returns `None`, so the entry
//!   renders the protocol-correct default (query -> 400 InvalidAction, awsJson ->
//!   404, …). Return `Some(resp)` to answer in your own envelope if desired.
//! - `override_framework_error` — how this service words a transport-level
//!   failure the orchestrator detects up front (e.g. a malformed `aws-chunked`
//!   body). The default returns `None`, keeping the entry's protocol-correct
//!   rendering. Return `Some(resp)` to reword it if desired.
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.
//!
//! ## The upload plane
//!
//! `CreateJob` hands out an upload URL for a job that takes its content from one, and
//! such a URL is a PRESIGNED promise that whoever holds it — and only whoever holds it —
//! can WRITE there: it is signed for the emulator's own base URL, under the path space
//! `crate::state::parse_upload_path` owns, which names no modelled operation — the
//! modelled job routes stop one segment higher, at `/v1/jobs/{JobId}`. Two seams carry
//! it, the same pair any emulated data plane uses:
//!
//! - [`Service::can_handle`] also claims a request to that path space, so a client
//!   following a published URL is answered by this service rather than `UnknownService`;
//! - [`Service::override_routing_error`] serves it. An upload names no modelled
//!   operation by construction, so the router reaches exactly this seam for it.
//!
//! What ADMITS such a request is the authenticator the URL carries, which
//! [`upload_plane`] reads off the request target and the store checks against the one it
//! minted for that upload before it writes anything: the path alone is never authority
//! to write. What it then does is store the bytes as the content of the job whose URL it
//! is (`crate::state::ComAmazonawsDataexchangeDataexchangeState::record_upload`), after
//! judging them: a window the create call has already announced the end of is an expired
//! request, and bytes that are not the ones the job's declared MD5 describes are refused
//! — HTTP's own `Content-MD5`, if the client sent one, is checked against the same
//! digest. The job's own execution then reads those bytes (`crate::ops::start_job`).
//!
//! ## How an answer that carries no content is framed
//!
//! A sixth seam, `override_protocol`, is one this service DOES take, for one framing
//! decision no handler can make. Eight of this service's operations have an empty
//! (`smithy.api#Unit`) output and answer the no-content status: `CancelJob`, the five
//! deletes (`DeleteAsset`, `DeleteDataGrant`, `DeleteDataSet`, `DeleteEventAction`,
//! `DeleteRevision`) and the two tag mutations (`TagResource`, `UntagResource`). An answer
//! that carries no body still has a LENGTH, and AWS states it: such a response carries
//! `content-length: 0`. The protocol's serializer leaves that header off and the transport
//! does not frame a no-content status either, so a client, a proxy or a contract check that
//! keys on an explicit zero-length body reads the emulator's reply differently from the
//! service's.
//!
//! [`Service::override_protocol`] therefore serves a protocol that is the model's own in
//! every respect except one: a response at the no-content status carries no body and states
//! the length it has (`service_common::no_content_responses`, the SHARED reading of that
//! framing). Every response that carries content — every reader's, every create's and every
//! modelled refusal's — is left exactly as the model's protocol renders it, framed from the
//! body it carries. It is done at the one place every response of a modelled operation
//! passes through rather than per operation.
//!
//! That framing is what this service states, and it is what the in-process front door
//! delivers. An answer served over HTTP/1.1 reaches a client without it: the HTTP writer the
//! vendored transport uses removes `content-length` from a `204` (RFC 9110 §15.3.5 forbids a
//! body there), which is below anything this crate decides.
//! `tests/all/no_content_framing.rs` pins what this service states, and
//! `tests/all/no_content_wire_probe.rs` pins what a socket then delivers.

mod boundary_refusal;
mod error_message_member;
mod pattern_length;
mod upload_plane;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::{ProtocolError, ServerProtocol};
use service_common::no_content_responses::without_content;
use smithy_server_runtime::{http, ErasedOperation, Refusal, Refused, Service};
use std::sync::Arc;

/// The `com-amazonaws-dataexchange-dataexchange` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// Serves one request to a published upload URL;
    /// [`Service::override_routing_error`] hands it every request to that path space.
    ///
    /// It owns a clone of the SAME shared engine the generated entry threads into every
    /// operation, because an upload writes the one store the operations read, not a
    /// second copy.
    upload: upload_plane::UploadPlane<Eng>,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: crate::ServiceDefinition::new(Arc::clone(&engine)),
            upload: upload_plane::UploadPlane::new(engine),
        }
    }
}

/// The protocol this service answers modelled requests in: the model's own, with the one
/// framing correction the module docs state.
///
/// Implemented on the service itself because the model-derived protocol it delegates to is
/// owned by the generated entry and reached by reference (`self.entry.protocol()`), and
/// [`Service::override_protocol`] hands back a borrow of `&self` — so there is one protocol
/// instance, the generated one, and no second routing table to drift from the model.
impl<Eng: Send + Sync + 'static> ServerProtocol for EmulatedService<Eng> {
    type Request = RtRequest;
    type Response = RtResponse;

    fn protocol_id(&self) -> &aws_smithy_schema::ShapeId {
        self.entry.protocol().protocol_id()
    }

    fn routing_key<'a>(&self, request: &'a RtRequest) -> Result<&'a str, ProtocolError> {
        self.entry.protocol().routing_key(request)
    }

    fn deserialize_input<'a>(
        &self,
        request: &'a RtRequest,
        input_schema: &Schema,
    ) -> Result<Box<dyn aws_smithy_schema::serde::ShapeDeserializer + 'a>, ProtocolError> {
        self.entry
            .protocol()
            .deserialize_input(request, input_schema)
    }

    fn serialize_output(
        &self,
        output: &dyn aws_smithy_schema::serde::SerializableStruct,
        output_schema: &Schema,
        operation_name: &str,
        success_status: u16,
    ) -> Result<RtResponse, ProtocolError> {
        let response = self.entry.protocol().serialize_output(
            output,
            output_schema,
            operation_name,
            success_status,
        )?;
        // The status and every other header are the protocol's: only an answer that carries
        // no content is emptied of whatever was rendered for it and states its length.
        Ok(without_content(response))
    }

    fn serialize_error(
        &self,
        error: &dyn aws_smithy_schema::serde::SerializableStruct,
        error_schema: &Schema,
        error_code: &str,
        http_status: u16,
    ) -> Result<RtResponse, ProtocolError> {
        let response = self
            .entry
            .protocol()
            .serialize_error(error, error_schema, error_code, http_status)?;
        // Every modelled failure of this service carries its error envelope at a 4xx or a
        // 5xx, so nothing here is emptied; the same call is made on both paths rather than
        // leaving one of them to answer differently.
        Ok(without_content(response))
    }

    fn serialize_event_stream_message(
        &self,
        event_type: &str,
        is_exception: bool,
        event: &dyn aws_smithy_schema::serde::SerializableStruct,
        event_schema: &Schema,
    ) -> Result<RtResponse, ProtocolError> {
        self.entry.protocol().serialize_event_stream_message(
            event_type,
            is_exception,
            event,
            event_schema,
        )
    }
}

/// `ServerProtocol` requires `Debug`; the generated entry is not `Debug`, so this names the
/// protocol being served rather than the service's internals.
impl<Eng: Send + Sync + 'static> std::fmt::Debug for EmulatedService<Eng> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmulatedService")
            .field("protocol", &self.entry.protocol().protocol_id())
            .finish()
    }
}

impl<Eng: Send + Sync + 'static> Service for EmulatedService<Eng> {
    fn definition(&self) -> &dyn smithy_server_runtime::ErasedServiceDefinition {
        // The model-derived half of this service — identity, protocol, routing
        // table, and the default error renderers — lives in the generated entry.
        // The router reads it through this one accessor. Do not edit the entry.
        &self.entry
    }

    fn can_handle(&self, parts: &http::request::Parts) -> bool {
        // Claim a request whose resolved route key is this service's signing
        // name. Edit this for anything the model does not express — a signing
        // name shared by several services, or access-key-id-based routing.
        if smithy_server_runtime::resolve_route_key(parts)
            .is_some_and(|key| key == self.entry.identity().signing_name())
        {
            return true;
        }
        // A request a client sends to an upload URL this service published is this
        // service's to answer: it is claimed by that path space as well as by the
        // credential it carries (a presigned URL's own credential names the service it
        // was signed for, which the route key above resolves), so a request to a
        // published path that carries no credential at all is refused by this service
        // rather than answered `UnknownService`. Every method is claimed, not only the
        // one that is served: a GET of a path this service publishes is this service's to
        // refuse as a method. See the module docs.
        crate::state::parse_upload_path(parts.uri.path()).is_some()
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // Serve the operation the generated routing table names, through the layer that
        // reports a failure's text in the body member this service's error shapes declare
        // (see [`error_message_member`], whose wrapper is
        // `service_common::restated_refusal`'s): the framework's own refusal renderer writes
        // that text under the synthetic `message` for every service, while this model
        // declares `Message` — and REQUIRES it on the `ValidationException` every refusal
        // about the request's own parameters is answered under. The routing decision itself
        // is NOT overridden — the key is resolved by the model's own protocol — and a request
        // the table cannot serve is declined here, so a request to a published upload URL
        // still reaches [`Service::override_routing_error`] exactly as it did.
        ::service_common::restated_refusal::routes(self.definition(), req).then_some(
            &error_message_member::SERVED_OPERATION_LAYER as &dyn ErasedOperation,
        )
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it. A request that omits a parameter the model requires, and one
        // whose value falls outside the form a member's modelled `@pattern` admits, are
        // stated as the one sentence this service states a fault of the request's own
        // parameters with — code and message together — and every other class keeps the
        // framework's wording; see [`boundary_refusal`]. The body member that sentence
        // reaches the caller in is [`error_message_member`]'s.
        boundary_refusal::stated_refusal(refusal)
    }

    fn override_protocol(&self) -> Option<&dyn smithy_server_runtime::ServerHttpProtocol> {
        // Every response a modelled operation of this service produces is serialized by the
        // protocol returned here. See the module docs: it is the model's own protocol, with
        // one correction — an answer that carries no content states `content-length: 0`
        // instead of leaving the framing header off.
        Some(self)
    }

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this when a request reached this service but named no
        // modeled operation — neither `override_operation` nor the generated
        // routing table resolved it. Returning `None` renders the protocol-correct
        // default for this service's envelope (query -> 400 InvalidAction text/xml,
        // awsJson -> 404, rpcv2Cbor -> 404, rest -> 501).
        //
        // A request to an upload URL this service handed out is exactly that case by
        // construction — the path is not in the model — so this is where such a URL is
        // served, and where a request presenting no authority to write to it is refused
        // (see [`upload_plane`]). Anything else keeps the framework's default.
        self.upload.serve(req)
    }

    fn override_framework_error(
        &self,
        error: &aws_smithy_schema_server::ProtocolError,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this on a transport-level failure it detects up front —
        // before (or instead of) naming an operation — such as a malformed
        // `aws-chunked` body. Returning `None` keeps the entry's protocol-correct
        // rendering. Return `Some(resp)` to reword that failure in your own
        // envelope. The error is borrowed, so the default renderer can still
        // consume it on `None`.
        let _ = error;
        None
    }
}

