// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-grafana-awsgrafanacontrolplane` service: how it claims requests and how it words the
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
//! Six opt-in seams are yours to change; every one defaults to the framework's
//! own behaviour, so an unedited service still routes and answers correctly:
//!
//! - `can_handle` — which requests this service claims. The default matches the
//!   request's resolved route key against this service's signing name. Edit it
//!   for anything the model does not express: a signing name shared by several
//!   services, or routing that keys on the access-key id.
//! - `override_operation` — serve a request the model's routing key cannot name
//!   correctly. This service serves every modelled operation behind the shared front
//!   door, which is where a refusal of the request BODY is worded (see
//!   [`body_door`]); every other request resolves through the generated routing table.
//! - `override_refusal` — how this service words a request the framework refused
//!   before any handler ran. This service returns `None`: the one refusal it words
//!   itself cannot be placed from the violations alone, so it is worded at the door
//!   each operation is served behind. See [`body_door`].
//! - `override_routing_error` — how this service words a request that reached it
//!   but named no modeled operation. The default returns `None`, so the entry
//!   renders the protocol-correct default (query -> 400 InvalidAction, awsJson ->
//!   404, …). Return `Some(resp)` to answer in your own envelope if desired.
//! - `override_framework_error` — how this service words a transport-level
//!   failure the orchestrator detects up front (e.g. a malformed `aws-chunked`
//!   body). The default returns `None`, keeping the entry's protocol-correct
//!   rendering. Return `Some(resp)` to reword it if desired.
//! - `override_protocol` — the wire protocol this service serves. The default
//!   returns `None`, so the generated entry's own protocol renders every request
//!   and response. This service returns its model's `restJson1` with one framing
//!   correction, see [`no_content_framing`].
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.
//!
//! ## The workspace data plane: the native Grafana HTTP API
//!
//! `WorkspaceDescription$endpoint` is "The URL that users can use to access the
//! Grafana console in the workspace", so it is a promise that a caller can follow it:
//! reading the field and calling Grafana's own REST API under it is what a client that
//! minted a workspace API key or a service-account token does with it. That API is not
//! in the Smithy model, so it is claimed by the ADDRESS the request names and the
//! CREDENTIAL it presents — this emulator's own announced endpoint with a bearer key that
//! names the workspace, the announced endpoint's workspace path, or the host the real
//! service publishes for a workspace — and served from the two seams below;
//! [`workspace_api`] is the module that answers it.
//!
//! ## How a refusal of a request this service would not read is worded
//!
//! This service's control plane sits behind a request validator that reads the request
//! BODY, and refuses a body that breaks the operation's schema in its own words, while a
//! value the request carried outside that body keeps the modelled refusal the service
//! raises. WHICH half a violated member belongs to is a fact about the OPERATION, so it is
//! decided at the door each modelled operation is served behind rather than at
//! `override_refusal`, which is handed the violations alone: [`body_door`] is that door's
//! per-service half and states the whole rule.

use smithy_server_runtime::{
    http, ErasedOperation, OperationRoutingTable, Refusal, Refused, Service,
};
use std::sync::Arc;

pub mod authorization;
pub mod body_door;
pub mod no_content_framing;
pub mod workspace_api;

use no_content_framing::NoContentRestJson;

/// The `com-amazonaws-grafana-awsgrafanacontrolplane` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// The same shared engine the generated entry constructs each operation from.
    ///
    /// A workspace's own Grafana HTTP API ([`workspace_api`]) is not a modelled
    /// operation — the model describes the control plane only — so it is served
    /// from `override_routing_error` below, which is handed the request but no
    /// operation. It reaches this service's store through this handle, exactly as
    /// a handler reaches it through its own `self.engine`.
    engine: Arc<Eng>,
    /// The same modelled operations the generated table holds, each served behind this
    /// service's front door so a refusal is worded by WHERE the request carried the value
    /// it refused (see [`body_door`]). Keyed by the routing key the protocol resolves —
    /// the key the generated table uses — and built from the SAME shared engine, so a
    /// wrapped operation reads and writes the one store. Held on the service because
    /// [`Service::override_operation`] hands back a borrow of `self`.
    body_door: OperationRoutingTable,
    /// This service's wire protocol, built ONCE here because
    /// [`Service::override_protocol`] hands back a borrow of it: the model's own
    /// `restJson1`, with the framing a tag mutation's no-content answer needs (see
    /// [`no_content_framing`]).
    protocol: NoContentRestJson,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: crate::ServiceDefinition::new(Arc::clone(&engine)),
            body_door: body_door::table(&engine),
            engine,
            protocol: NoContentRestJson::new(),
        }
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
        let route_key = smithy_server_runtime::resolve_route_key(parts);
        if route_key
            .as_deref()
            .is_some_and(|key| key == self.entry.identity().signing_name())
        {
            return true;
        }
        // And a request to a workspace's own Grafana HTTP API, which is claimed by
        // the ADDRESS it names and the CREDENTIAL it presents, because that is all
        // that identifies it: a client holding a workspace API key or a
        // service-account token presents it as a bearer token, with no SigV4
        // credential and no `X-Amz-Target`, and addresses the endpoint the control
        // plane announced for the workspace (this emulator's own authority, where the
        // credential names the workspace), the workspace's path beneath that
        // authority, or the host the real service publishes for it. Without this the
        // router answers `UnknownService` for an endpoint this service handed out.
        let host = workspace_api::addressed_host(
            parts
                .headers
                .get(::http::header::HOST)
                .and_then(|host| host.to_str().ok()),
            parts.uri.authority().map(::http::uri::Authority::as_str),
        );
        // `http::Uri::path` already strips the scheme, the authority and the
        // query, for an origin-form request line and an absolute-form one alike.
        workspace_api::route(&workspace_api::Dialled {
            method: parts.method.as_str(),
            host,
            path: parts.uri.path(),
            authorization: parts
                .headers
                .get(::http::header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok()),
            this_service: self.entry.identity().signing_name(),
        })
        .is_some()
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // NOT a re-route: the key is the one the generated table's own protocol resolves,
        // and the operation it names is the one served — behind this service's front door,
        // so a refusal is worded by WHERE the request carried the value it refused (see
        // [`body_door`]). A key the model does not name resolves to `None` here exactly as
        // it does in the generated table, so a request to a workspace's own Grafana HTTP
        // API still reaches `override_routing_error` below. The door declares the wrapped
        // operation's own auth schemes, so wrapping cannot change which schemes sign it.
        let key = self.entry.protocol().routing_key(req).ok()?;
        self.body_door.get(key)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this
        // service reword it.
        //
        // Nothing is reworded here. The one refusal this service words itself — the
        // request validator's answer to a BODY it would not read — depends on WHERE the
        // request carried the value that failed, which this seam cannot tell: it is handed
        // the violations alone, with no operation, and one member name is a body member on
        // one operation of this model and a path label on another. It is worded at the door
        // each operation is served behind ([`body_door`]), which answers before this seam
        // is reached; what reaches it is a refusal that door left to the service, which
        // keeps the modelled `ValidationException` and the framework's clause naming the
        // member and the requirement it broke.
        let _ = refusal;
        None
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
        // A request to a workspace's own Grafana HTTP API is exactly such a
        // request and is served here: that API is not in the Smithy model, so it
        // names no modelled operation and no routing key, and it carries no SigV4
        // signature for the framework to verify (its caller authenticates with a
        // workspace API key or a service-account token, presented as a bearer
        // token). It is answered in the Grafana API's own JSON envelope rather
        // than in an AWS error envelope, because a Grafana client is what reads
        // it.
        let path = workspace_api::uri_path(req.uri());
        let parsed = req.uri().parse::<::http::Uri>().ok();
        let host = workspace_api::addressed_host(
            req.headers().get("host"),
            parsed
                .as_ref()
                .and_then(::http::Uri::authority)
                .map(::http::uri::Authority::as_str),
        );
        let authorization = req.headers().get("authorization");
        let request = workspace_api::route(&workspace_api::Dialled {
            method: req.method(),
            host,
            path: &path,
            authorization,
            this_service: self.entry.identity().signing_name(),
        })?;
        let now = ::std::time::SystemTime::now();
        let response = match crate::state::service_state(&*self.engine) {
            Some(state) => {
                workspace_api::serve(&mut state.lock(), &request, authorization, now)
            }
            // The store was not mounted, so nothing can be said about the
            // workspace or the key presented; a server fault is the only honest
            // answer.
            None => workspace_api::Response {
                status: 500,
                body: br#"{"message":"the grafana workspace store is unavailable"}"#.to_vec(),
            },
        };
        let mut rendered = aws_smithy_runtime_api::http::Response::new(
            aws_smithy_runtime_api::http::StatusCode::try_from(response.status).unwrap_or_else(
                |_| {
                    aws_smithy_runtime_api::http::StatusCode::try_from(500u16)
                        .expect("500 is a status")
                },
            ),
            aws_smithy_types::body::SdkBody::from(response.body),
        );
        rendered
            .headers_mut()
            .insert("content-type", workspace_api::CONTENT_TYPE);
        // What a key authenticates is a snapshot the next control-plane call may
        // move (a delete revokes it), so no answer here may be cached.
        rendered.headers_mut().insert("cache-control", "no-store");
        Some(rendered)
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

    fn override_protocol(&self) -> Option<&dyn smithy_server_runtime::ServerHttpProtocol> {
        // The model's own `restJson1`, with one framing correction on the way out: a
        // tag mutation's success carries no content, so it carries no body rather
        // than the empty JSON object the renderer writes for a members-less output
        // structure (see [`no_content_framing`]). Every answer that does carry
        // content is left exactly as rendered.
        Some(&self.protocol)
    }
}
