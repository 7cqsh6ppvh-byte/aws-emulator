// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-quicksight-quicksight-20180401` service: how it claims requests and how it words the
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
//!   generated routing table. Return `Some(op)` to route one yourself.
//! - `override_refusal` — how this service words a request the framework refused
//!   before any handler ran. This service words it itself, in one place for every
//!   constrained member of every operation: see [`validation`].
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
//! A sixth seam, `override_protocol`, is one this service also takes, for one thing the
//! generic renderer cannot express: a failure repeats the request id its error document
//! states in the `x-amzn-RequestId` response header. See [`wire`]. The other half of that
//! rule — which surfaces also state that id in the error DOCUMENT — needs the REQUEST,
//! which the codec seam is not handed, so it is taken in `override_operation`. See
//! [`error_document_request_id`].

use smithy_server_runtime::{http, ErasedOperation, Refusal, Refused, Service};
use std::sync::Arc;

pub mod asset_bundle_download;
pub mod error_document_request_id;
pub mod ingestion_identifier;
pub mod validation;
pub mod wire;

/// The `com-amazonaws-quicksight-quicksight-20180401` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// This service's wire protocol: the model's own `restJson1`, with the error answer
    /// of [`wire`]. Built once here because [`Service::override_protocol`] hands back a
    /// borrow of it.
    protocol: wire::RequestIdMirroredRestJson,
    /// The wrapper every request the generated routing table can serve is served through,
    /// which answers a request whose ingestion identifier lies outside its modelled grammar
    /// with the error those operations model for it (see [`ingestion_identifier`]) and
    /// otherwise states the request id in the error document of the refusals whose surface
    /// states it there (see [`error_document_request_id`]). Held rather than built per
    /// request: [`Service::override_operation`] hands back a borrow of it.
    request_id_document: ingestion_identifier::IngestionIdCheckedOperation<Eng>,
    /// The route serving the asset bundle of one export job, at the pre-signed address
    /// `DescribeAssetBundleExportJob` announced for it; [`Service::override_operation`]
    /// hands it that request (see [`asset_bundle_download`]). Held rather than built per
    /// request, for the same reason as the wrapper above.
    asset_bundle_download: asset_bundle_download::AssetBundleDownloadRoute<Eng>,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            entry: crate::ServiceDefinition::new(Arc::clone(&engine)),
            protocol: wire::RequestIdMirroredRestJson::new(),
            request_id_document: ingestion_identifier::IngestionIdCheckedOperation::new(),
            asset_bundle_download: asset_bundle_download::AssetBundleDownloadRoute::new(engine),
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
        //
        // This is also what admits the download of an export job's asset bundle, which is
        // served from a path space no modelled operation binds (see
        // [`asset_bundle_download`]): the URL `DescribeAssetBundleExportJob` signs for it
        // is a SigV4 query-presigned request, so its credential scope names this service
        // and the rule below resolves it exactly as it resolves a signed API call. A
        // request carrying no credential this service's front door can resolve is claimed
        // by nothing here, whatever its path.
        match smithy_server_runtime::resolve_route_key(parts) {
            Some(key) => key == self.entry.identity().signing_name(),
            None => false,
        }
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // The download of an export job's asset bundle, which is not an API call at all: it
        // is the artifact `DescribeAssetBundleExportJob` hands out a pre-signed URL for,
        // served by the route that owns it (see [`asset_bundle_download`]). Claimed first,
        // because such a request names no modelled operation for the routing table below to
        // resolve.
        if self.asset_bundle_download.claims(req).is_some() {
            return Some(&self.asset_bundle_download as &dyn ErasedOperation);
        }
        // Every request the generated routing table can serve is served through the
        // wrapper that owns this service's two pre-handler rules — the modelled refusal of
        // an ingestion identifier outside its grammar (see [`ingestion_identifier`]) and
        // the document half of the request-id rule (see [`error_document_request_id`]).
        // Every other request is delegated to that same table entry, so the
        // routing stays the model's and the framework still owns the whole
        // deserialize → validate → handle → serialize sequence. A request whose method and
        // path name no modelled operation is declined here, so the framework answers it as
        // the unroutable request it is.
        let routable = self
            .entry
            .protocol()
            .routing_key(req)
            .ok()
            .and_then(|key| self.entry.routing_table().get(key))
            .is_some();
        routable.then_some(&self.request_id_document as _)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this service
        // reword it. The wording is this service's own, in one place for every
        // constrained member of every operation: the AWS constraint envelope, with the
        // three renderings QuickSight's own refusals carry — see [`validation`], which
        // states the rules and the code that travels with the message.
        validation::refusal(refusal)
    }

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this when a request reached this service but named no
        // modeled operation — neither `override_operation` nor the generated
        // routing table resolved it. Returning `None` renders the protocol-correct
        // default for this service's envelope (query -> 400 InvalidAction text/xml,
        // awsJson -> 404, rpcv2Cbor -> 404, rest -> 501). Return `Some(resp)` to
        // word that routing failure in your own envelope instead.
        let _ = req;
        None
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
        // The model's own restJson1 codec, with the ONE addition the generic renderer
        // cannot express: a modelled failure repeats the request id its error document
        // carries in the `x-amzn-RequestId` response header (see `wire`). Borrowed from
        // the field built in `new`, never constructed per request.
        //
        // This seam drives the MODELLED sequence only. A refusal rendered before a
        // handler runs still renders in the generated entry's envelope, which is correct:
        // its synthetic shape has no request-id member to report anywhere.
        Some(&self.protocol)
    }
}
