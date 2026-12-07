// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-ssm-amazonssm` service: how it claims requests and how it words the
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
//! ## What this service changes about a boundary refusal
//!
//! Two of the five seams are edited here, for one reason: a request this service refuses
//! before any handler runs is worded the way this service words one ([`refusal`], which
//! owns every sentence), and one part of that wording cannot be read off the violations
//! alone.
//!
//! * [`Service::override_refusal`] states the refusal from the violations the framework's
//!   own walk found — the accepted value set of an enumerated type, in the order this
//!   service lists it, with the value half dropped for the types that state none.
//! * [`StatedPerOperation`] states the SAME refusal one step earlier, with the REQUEST in
//!   hand, which is what the two halves of that wording no violation carries need: the
//!   clause stated at a COLLECTION member quotes the collection the caller submitted — the
//!   framework's walk renders a list as its size (`<n> items`), which is not a value any
//!   caller sent, so `service_common::validation` re-reads the request and renders it as the
//!   list it was (`[<element>, …]`) — and the constraint sets this service states beyond the
//!   ones this checkout's model declares are applied to the values the request carried.
//!   Every modelled operation is served behind it, because a constraint is a property of an
//!   INPUT SHAPE rather than of one operation.
//!
//! Both paths go through [`refusal::stated_refusal`], so the same request cannot be
//! answered with different words depending on which of them caught it.
//!
//! ## The patch snapshot plane
//!
//! `GetDeployablePatchSnapshotForInstance` hands out "a pre-signed Amazon Simple Storage
//! Service (Amazon S3) URL that can be used to download the patch snapshot". AWS serves that
//! object from a bucket of its own; this emulator serves no AWS bucket, so it publishes the
//! snapshot on its OWN endpoint, at the path that object is addressed by
//! (`crate::state::patch_snapshots::snapshot_object_path`) — a path space no modelled
//! operation of this `awsJson1_1` service uses, every one of which is addressed to `/`. Two
//! seams carry it: [`Service::can_handle`] also claims a request addressed to a snapshot
//! object, and [`Service::override_operation`] serves it through [`Snapshots`]. A download
//! only READS: the bytes are the ones the snapshot was taken as.
//!
//! ## What this service adds to an ANSWER
//!
//! [`StatedPerOperation`] is also where the members the live wire renders on every step
//! execution and on every OpsItem summary, and this checkout's model declares none of, are
//! written onto a success body
//! ([`recorded_response_members`]): a member the model does not declare cannot be a field of
//! a generated shape, so it cannot be written by the handler or by the shape's own
//! projection. Nothing else about an answer is touched here.
//!
//! ## Naming the request a response answers
//!
//! Every response AWS sends names the request it answered, in the response header this
//! protocol reports that id in (`x-amzn-RequestId`) — on a success and on a failure alike.
//! It is a property of the RESPONSE, not of any modelled shape: no output or error shape of
//! this model declares it, so no handler can set it.
//!
//! That rule is `service_common::query_error_envelope`'s for every emulated service, and
//! this file only chooses the report ([`reporting_the_request`]) and wires it at the layers
//! every response of this service passes through: [`StatedPerOperation`], which covers
//! everything an operation answers and every refusal this service words ahead of one;
//! [`RequestIdEnvelopeDefinition`], which covers a response NO operation produced (a routing
//! failure, a transport failure, a pre-dispatch refusal); and the two responses the snapshot
//! plane renders itself.
//!
//! ## The AUDIT leg
//!
//! Every call this service serves is a management event of `ssm.amazonaws.com`, recorded in
//! the account's event history where CloudTrail's `LookupEvents` reads it. That is a
//! property of SERVING a call rather than of any one operation, so it is not written per
//! handler: [`management_events`] holds what this service contributes to each record and the
//! table every modelled request is routed from, with the shared recorder INSIDE
//! [`StatedPerOperation`] so a record reports the operation's own input and outcome.

/// This front door's AUDIT leg, in `service/management_events.rs`: every call this service
/// serves is a management event of `ssm.amazonaws.com`, recorded in the account's event
/// history where CloudTrail's `LookupEvents` reads it. It owns the table every modelled
/// request below is routed from, so no such request can be served by a path that records
/// nothing.
pub mod management_events;
mod recorded_response_members;
/// The DATA CHANNEL a Session Manager session's stream is carried over, in
/// `service/session_data_channel.rs`: the socket the core lends this service for it serves the
/// `StreamUrl` a start announces, which the front door below cannot — it serves one buffered
/// request per call and refuses a protocol upgrade.
pub mod session_data_channel;
// `pub(crate)` for its `refusal::stated_constraints::quoted_pattern` alone: a clause a
// HANDLER words about a value no walk ahead of it reported quotes a `@pattern` through the
// same reading as one the walk reported, so the two halves of one shape's refusal cannot
// state two expressions.
pub(crate) mod refusal;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use aws_smithy_schema_server::constraints::Violation;
use aws_smithy_schema_server::ProtocolError;
use aws_smithy_types::body::SdkBody;
use service_common::audited_operation::{AuditedService, CallKind};
use service_common::query_error_envelope::{
    with_request_id_header, with_stated_request_id_header, RequestIdEnvelopeDefinition,
};
use smithy_server_runtime::{
    http, BoxFuture, ErasedOperation, ErasedServiceDefinition, Operation, OperationContext,
    OperationRoutingTable, Refusal, Refused, ServerHttpProtocol, Service,
};
use std::sync::Arc;

/// The `com-amazonaws-ssm-amazonssm` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    /// The generated entry, with its framework-level error renderers wrapped so a response
    /// no operation produced still names the request it answers ([`reporting_the_request`]).
    entry: RequestIdEnvelopeDefinition<crate::ServiceDefinition<Eng>>,
    /// The same modelled operations the generated table holds, each served behind the AUDIT
    /// recorder ([`management_events::audited_table`]) and, inside it, wrapped in
    /// [`StatedPerOperation`] so a refused request is worded the way this service words it.
    /// Keyed by the routing key the protocol resolves — the key the generated table uses —
    /// and built from the SAME shared engine, so a wrapped operation reads and writes the
    /// one store and its record lands in the one event history.
    stated: OperationRoutingTable,
    /// Serves the snapshot download URLs `GetDeployablePatchSnapshotForInstance` announces,
    /// from the bytes `crate::state` holds for each snapshot. Built from the SAME shared
    /// engine, so a download reads the one store.
    snapshots: Snapshots<Eng>,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    ///
    /// Mounting this service also records it as a publisher that owes `AWS/SSM-RunCommand`
    /// DATAPOINTS to the clock ([`crate::state::command_metrics`]): a command reaches its
    /// terminal status whether or not anybody called, and the client that reads those series
    /// reads them from the service that holds the metric store rather than from this one — so
    /// that service asks the register for them before it answers, instead of the series
    /// stopping at the last Systems Manager call.
    pub fn new(engine: Arc<Eng>) -> Self {
        crate::state::command_metrics::register_as_a_due_metric_publisher(&*engine);
        // EVERY modelled operation, each served behind the AUDIT recorder and, inside it,
        // behind [`StatedPerOperation`] — because a constraint is a property of the INPUT
        // SHAPE and this service's boundary refusal is the same `ValidationException`
        // whichever operation carried the value: an operation whose input declares no
        // constraint simply never has a violation to state, which the wrapper reads off
        // that operation's own input schema. A still-scaffolded operation is served the
        // same way — the framework refuses a bad request before any handler runs, so its
        // refusals are this service's words even while its success path is a 501. An
        // operation added later is added to that table as well, or it answers a refusal in
        // the framework's wording rather than this service's and its calls are recorded
        // nowhere; the test at the bottom of this file fails when one is missing.
        let stated = management_events::audited_table(&engine);
        Self {
            snapshots: Snapshots {
                engine: Arc::clone(&engine),
            },
            entry: RequestIdEnvelopeDefinition::reporting(
                crate::ServiceDefinition::new(engine),
                reporting_the_request,
            ),
            stated,
        }
    }
}

/// How every response of this service names the request it answers: the header AWS reports
/// that id in, on a success and on a failure alike.
///
/// The rule is not stated here — `service_common::query_error_envelope` owns it for every
/// emulated service — and this service chooses two things about it: the report its protocol
/// takes (the header alone: `awsJson1_1` has no envelope element for the id), and WHICH id
/// that header names. A refusal this service words itself states the request it answers
/// INSIDE its message ([`crate::state::with_sdk_error_envelope`]), so a response carrying
/// such a message is reported under THAT id rather than under a second one: the id a client
/// reads out of the message and the id it correlates on are then one value for one call.
/// Every other response names a freshly minted id, because nothing else holds one.
///
/// Nothing else about a response changes: the status, the other headers and every byte of
/// the body stay as the renderer wrote them, and a response that already names its request
/// keeps the id it has.
fn reporting_the_request(resp: RtResponse) -> RtResponse {
    match stated_request_id(&resp) {
        Some(stated) => with_stated_request_id_header(resp, &stated),
        None => with_request_id_header(resp),
    }
}

/// The request id the response's own body already states, read out of the envelope this
/// service's self-worded refusals carry ([`crate::state::sdk_envelope_request_id`]).
///
/// `None` for every other answer — a success, a modelled error worded without that envelope,
/// a streamed body — which is what [`reporting_the_request`] mints an id for.
fn stated_request_id(resp: &RtResponse) -> Option<String> {
    // An error body is built in memory by its renderer, so the bytes are readable here.
    let text = std::str::from_utf8(resp.body().bytes()?).ok()?;
    crate::state::sdk_envelope_request_id(text).map(str::to_string)
}

/// One modelled operation, served so that a request refused before its handler runs is
/// stated the way this service states it: a collection as the collection it sent, and an
/// enumerated type's value set as this service lists it.
///
/// Nothing else is re-implemented. A request this wrapper does not refuse is handed to the
/// generated [`ErasedOperation::run`], which owns deserialize -> validate -> handle ->
/// serialize, telemetry and every modelled error. Every MODELLED constraint comes from the
/// framework's own machinery ([`stated_refusal`]), so this wrapper accepts no request that
/// walk would refuse; what it adds is the constraints the live service enforces that this
/// checkout's model does not declare (`refusal::stated_constraints`), which it refuses here
/// because no layer below it knows them. The cost is that a request it does not refuse is
/// read twice, once here and once in the operation's own sequence, because the
/// framework hands no already-built input to an operation; the structurally right place for
/// the collecting half is the frozen crate, which `services/common/src/validation.rs`
/// records as the core seam this re-read exists only until (its header names the filed gap:
/// `issues/things-that-do-not-work/20261022T133000Z-gap-smithy-schema-server-constraint-violation-stores-only-the-elided-rejected-value.md`).
///
/// It is also where a refusal it answers itself is RECORDED as the management event it is
/// ([`management_events::hold_refused_before_dispatch`]): such a request never reaches the
/// typed call the shared audit wrapper hangs off, and event history holds the calls an
/// account's API answered whatever each one answered — so the one layer that has the
/// operation and the words of its refusal in hand is the one that records it. The record is
/// HELD and written by the layer outside this one, which knows the id the caller was
/// answered under.
struct StatedPerOperation<O, S> {
    operation: O,
    /// What records the call: this service's own contribution to each record
    /// ([`management_events::SsmAudit`]), held as the shared audit table holds it.
    recorder: Arc<S>,
    /// The wrapped operation's own read/write kind, which a refused call is recorded with
    /// exactly as a served one is: `readOnly` is the OPERATION's property, not the
    /// outcome's.
    kind: CallKind,
}

impl<O, S> StatedPerOperation<O, S> {
    /// Wrap one operation, already constructed from the shared engine and already served
    /// behind the audit recorder.
    fn new(operation: O, recorder: Arc<S>, kind: CallKind) -> Self {
        Self {
            operation,
            recorder,
            kind,
        }
    }
}

/// How this service states every constraint `req` breaks, for the operation `O`: the
/// violations the framework's own walk found, and the refusal [`refusal`] words them as.
/// `None` when the request breaks none — and for a failure that is NOT a refusal (a body the
/// codec cannot read at all, a member of the wrong type), which the framework's own walk
/// answers in its own envelope.
///
/// The collecting half is the tree's shared one,
/// `service_common::validation::refusing_violations_with_echoes`, reached through
/// [`refusal::refusing_violations`]: one read of the request
/// yields the framework's own violations (the protocol's deserializer for an absent
/// `@required` member, `constraints::validate` over the built input), each paired with how a
/// clause can state the value it is about — which for a COLLECTION member is the collection
/// itself, the one thing a violation does not carry; beside them travel the positions whose
/// modelled `@pattern` that walk's own engine does not apply, which that entry point adds.
/// The request is read once more for what
/// no violation carries at all ([`refusal::submitted_request`]): the values the request
/// submitted, which the constraint sets this service states beyond the model's are applied
/// to, and the collections a clause grouped at a collection member quotes. Nothing is
/// re-checked by hand here and no second copy of the framework's walk lives in this crate:
/// every half is bounded where those bounds are stated.
fn stated_refusal<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<(Vec<Violation>, Refused)> {
    let refused = refusal::refusing_violations::<O>(protocol, req);
    let violations: Vec<Violation> = refused
        .iter()
        .map(|(violation, _)| violation.clone())
        .collect();
    let submitted = refusal::submitted_request::<O>(protocol, req);
    let stated =
        refusal::validation_refusal_quoting_collections(O::NAME, refused, &submitted)?;
    Some((violations, stated))
}

/// Record a refusal answered above as the operation row the framework sequence would have
/// recorded, so a refused request is not a hole in the telemetry series: the same
/// classification (from this response's status and the error shape it names), the same
/// folded handle (this service's signing name and the operation's own name), and the same
/// already sanitized request metadata. Everything is gated on a client collecting, exactly
/// as the framework gates it.
fn record_refusal(
    ctx: &OperationContext<'_>,
    operation: &'static str,
    error_code: &str,
    response: &RtResponse,
    latency: std::time::Duration,
) {
    if !::emulator_telemetry::recording_active() {
        return;
    }
    let handle = ::emulator_telemetry::OperationHandle::folded(
        ctx.identity().signing_name_static(),
        operation,
    );
    ::emulator_telemetry::record_generated_operation_with_handle(
        &handle,
        latency,
        Some(::emulator_telemetry::OperationFailure::classify(
            response.status().as_u16(),
            error_code,
        )),
        smithy_server_runtime::RequestTelemetry::from_headers(&ctx.parts().headers)
            .into_metadata(),
    );
}

impl<O, S> ErasedOperation for StatedPerOperation<O, S>
where
    O: Operation + ErasedOperation,
    S: AuditedService,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let started = std::time::Instant::now();
            // The definition is read, used and dropped inside each statement:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding it across the await
            // below would make this future non-`Send`.
            let refused = stated_refusal::<O>(svc.definition().protocol(), req);
            if let Some((violations, stated)) = refused {
                let code = stated.code.clone();
                let message = stated.message.clone();
                // The SAME renderer the centralized walk would have reached — this
                // service's own pre-dispatch envelope and the status the protocol gives a
                // refusal — with this service's code and message in place of the
                // framework's.
                let response = svc
                    .definition()
                    .refusal_response(ProtocolError::Invalid(violations), Some(stated), req);
                record_refusal(ctx, O::NAME, &code, &response, started.elapsed());
                // The call this account's API answered, recorded with the fault it was
                // answered with, through the shared builder for a call refused before
                // dispatch. Nothing is awaited after it, which is what the hand-off to the
                // recording layer outside this one rests on.
                ::service_common::audited_operation::hold_refused_before_dispatch(
                    &*self.recorder,
                    ctx,
                    O::NAME,
                    self.kind,
                    &code,
                    &message,
                );
                return reporting_the_request(response);
            }
            // A read that reports STEP EXECUTIONS or OPSITEM SUMMARIES also carries the
            // member the live wire renders on each of them, which the model declares none of
            // (see [`recorded_response_members`]); every other answer passes through. An
            // OpsItem's ARN names the Region the call was addressed to, which is why the
            // Region is read here. Whatever the operation answered, the response names the
            // request it answered ([`reporting_the_request`]).
            reporting_the_request(recorded_response_members::with_served_success_body(
                O::NAME,
                &crate::state::request_region(ctx.parts()),
                self.operation.run(svc, req, ctx).await,
            ))
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not change
    /// which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

/// Serves one patch snapshot from the bytes [`crate::state::patch_snapshots`] holds for it.
///
/// This is the data plane behind the URL `GetDeployablePatchSnapshotForInstance` announces. It
/// is NOT a modelled operation — AWS serves that object from a presigned S3 URL of its own
/// snapshot bucket, and this emulator serves it at the path it published in that URL, on its
/// OWN endpoint, because a URL it announces has to be one a node can reach. It only READS.
///
/// WHICH object a request addresses is decided by the key component this endpoint MINTED for
/// that snapshot and handed to the one caller it answered, not by the ids the path carries
/// (`crate::state::ComAmazonawsSsmAmazonssmState::addressed_patch_snapshot`): a request that
/// was never handed the URL addresses no object, however well it guesses the Region, the node
/// and the snapshot id, which is the reach a presigned URL's signature bounds on the real
/// bucket.
struct Snapshots<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> ErasedOperation for Snapshots<Eng> {
    fn run<'r>(
        &'r self,
        _svc: &'r dyn Service,
        req: &'r RtRequest,
        _ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // An object is READ, so `GET` carries it and `HEAD` reports its metadata without
            // the bytes; anything else is refused as the method it is.
            if !matches!(req.method(), "GET" | "HEAD") {
                return snapshot_error(405, "MethodNotAllowed", METHOD_NOT_ALLOWED_MESSAGE);
            }
            let Some(target) = snapshot_target(req) else {
                return snapshot_error(404, "NoSuchKey", NO_SUCH_KEY_MESSAGE);
            };
            let Some(state) = crate::state::service_state(&*self.engine) else {
                return snapshot_error(
                    500,
                    "InternalServerError",
                    "the patch snapshot store is unavailable",
                );
            };
            let held = {
                let store = state.lock();
                store
                    .addressed_patch_snapshot(&target)
                    .map(|snapshot| snapshot.document.clone())
            };
            // A request this store holds no such object for names none: a snapshot never
            // taken, one taken for another node than the path names, or a key component this
            // endpoint minted for no snapshot of that node — which is every request that was
            // not handed this URL.
            let Some(document) = held else {
                return snapshot_error(404, "NoSuchKey", NO_SUCH_KEY_MESSAGE);
            };
            snapshot_response(document.as_bytes(), req.method() == "GET")
        })
    }

    /// The schemes the FRAMEWORK applies, which for this plane is the one it applies to a
    /// request naming no modelled operation: `None`, so the signature the fetch carries is
    /// verified like every other request this emulator serves.
    ///
    /// The URL this plane answers is PRESIGNED, by the one signer that mints a URL leading
    /// back to this emulator and for the window the snapshot's download URL is valid for
    /// (`crate::ops::get_deployable_patch_snapshot_for_instance`), so the fetch carries SigV4
    /// in its query rather than in an `Authorization` header — which the verifier reads, and
    /// with it the signature's own expiry. Answering an empty scheme list here would tell the
    /// router this plane is served unsigned, which would make the announced URL a capability
    /// that never expires and admit a fetch that carries no credential at all; the real
    /// service refuses both, so neither is this plane's to allow.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        None
    }
}

/// What the snapshot plane says for an object it does not hold.
const NO_SUCH_KEY_MESSAGE: &str = "The specified key does not exist.";

/// What it says for a method a download does not answer.
const METHOD_NOT_ALLOWED_MESSAGE: &str =
    "The specified method is not allowed against this resource.";

/// The snapshot a request to that plane names, or `None` when it names none.
///
/// The PATH is what says which snapshot is addressed, and `crate::state::patch_snapshots` reads
/// it back from the same parts it builds the announced URL out of, so the URL this service
/// mints and the request it serves cannot disagree about either. The path is taken by
/// `service_common`'s one reader of a request URI, so this plane and every other service's
/// claim read a URI the same way.
fn snapshot_target(req: &RtRequest) -> Option<crate::state::patch_snapshots::SnapshotTarget> {
    crate::state::patch_snapshots::parse_snapshot_target(::service_common::request_path(req.uri()))
}

/// Whether the request addresses an object of a published snapshot bucket.
fn addresses_snapshot_object(req: &RtRequest) -> bool {
    crate::state::patch_snapshots::addresses_snapshot_store(::service_common::request_path(
        req.uri(),
    ))
}

/// [`addresses_snapshot_object`] for the buffered request `can_handle` is handed, read by the
/// same rule, so the claim and the serving seam cannot disagree about which requests belong to
/// this plane.
fn claims_snapshot_object(parts: &http::request::Parts) -> bool {
    crate::state::patch_snapshots::addresses_snapshot_store(parts.uri.path())
}

/// Serve one held snapshot: its own bytes, under its own length.
///
/// `with_body` is false for a `HEAD`, which reports the object's metadata without its bytes.
fn snapshot_response(bytes: &[u8], with_body: bool) -> RtResponse {
    let body = if with_body {
        SdkBody::from(bytes.to_vec())
    } else {
        SdkBody::empty()
    };
    let mut response = RtResponse::new(snapshot_status(200), body);
    // A snapshot is the JSON document the snapshot was taken as
    // (`crate::state::patch_snapshots::snapshot_document`).
    response
        .headers_mut()
        .insert("content-type", "application/json");
    response
        .headers_mut()
        .insert("content-length", bytes.len().to_string());
    // Rendered by this file rather than by a protocol renderer, so it names the request it
    // answers here (see [`reporting_the_request`]).
    reporting_the_request(response)
}

/// One refusal of a snapshot request, in this service's own JSON error envelope: the path is
/// not a modelled operation, so there is no modelled error to render.
fn snapshot_error(code: u16, error_code: &str, message: &str) -> RtResponse {
    let body = ::serde_json::json!({ "__type": error_code, "message": message }).to_string();
    let mut response = RtResponse::new(snapshot_status(code), SdkBody::from(body));
    response
        .headers_mut()
        .insert("content-type", "application/json");
    response
        .headers_mut()
        .insert("x-amzn-errortype", error_code.to_string());
    // Rendered by this file, so it names the request it answers here too.
    reporting_the_request(response)
}

/// A status that plane answers with. Every call site passes a constant, so the conversion
/// cannot fail.
fn snapshot_status(code: u16) -> StatusCode {
    StatusCode::try_from(code).expect("the snapshot plane's statuses are valid constants")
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
        // And claim a fetch of a snapshot this service announced a URL for: that URL is
        // signed for this emulator's own endpoint, so such a request arrives here with this
        // service's signing name in its presigned credential scope — but a fetch of one made
        // with no scope at all is still this service's, which is why the PATH claims it too.
        match smithy_server_runtime::resolve_route_key(parts) {
            Some(key) => key == self.entry.identity().signing_name(),
            None => claims_snapshot_object(parts),
        }
    }

    fn override_operation(&self, req: &RtRequest) -> Option<&dyn ErasedOperation> {
        // The snapshot plane is the one request of this service that names no modelled
        // operation: a fetch of a URL this service handed out, addressed by PATH where every
        // modelled operation of this `awsJson1_1` service is addressed to `/` with an
        // `X-Amz-Target`. It decides the method itself, so a write to a snapshot's path is
        // answered as the method it is rather than as a request naming no operation.
        if addresses_snapshot_object(req) {
            return Some(&self.snapshots as &dyn ErasedOperation);
        }
        // NOT a re-route: the key is the one the generated table's own protocol resolves,
        // and the operation it names is the one served — wrapped in `StatedPerOperation` so
        // a refused request is worded the way this service words it. A key the model does
        // not name resolves to `None` here exactly as it does in the generated table, so the
        // router's routing-error path is unchanged.
        let key = self.entry.protocol().routing_key(req).ok()?;
        self.stated.get(key)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent required
        // member, or a value outside a declared bound) to let this service reword it. The
        // code is the one the framework's own default picks for a broken constraint
        // (`ValidationException`, 400) and travels with the message, so a client branches on
        // the same code either way.
        //
        // A refusal of a request that named a modelled operation is answered by
        // `StatedPerOperation` before this walk is reached, with the REQUEST in hand. What
        // still arrives here is a refusal with no modelled operation to read the request
        // against; it is worded by the same module, so the two paths cannot state one
        // request differently — this one just has only the violations to state from, so a
        // clause stated at a collection member quotes the framework's own size summary.
        refusal::stated_refusal(refusal)
    }

    fn override_routing_error(&self, req: &RtRequest) -> Option<RtResponse> {
        // The router calls this when a request reached this service but named no
        // modeled operation — neither `override_operation` nor the generated
        // routing table resolved it. Returning `None` renders the protocol-correct
        // default for this service's envelope (query -> 400 InvalidAction text/xml,
        // awsJson -> 404, rpcv2Cbor -> 404, rest -> 501). Return `Some(resp)` to
        // word that routing failure in your own envelope instead.
        let _ = req;
        None
    }

    fn override_framework_error(&self, error: &ProtocolError) -> Option<RtResponse> {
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

#[cfg(test)]
mod tests {
    //! The one thing about the wiring above that a wire test cannot see: that the
    //! hand-maintained [`management_events::audited_table`] list is the WHOLE surface.

    use super::*;

    /// This service's Smithy model, as it ships beside this crate. Read at test time rather
    /// than embedded: it is megabytes of JSON that no non-test build needs.
    const MODEL_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/com-amazonaws-ssm-amazonssm.json"
    );

    /// RULE applied to the whole surface: every operation the model declares is served
    /// behind [`StatedPerOperation`] and the audit recorder, under the same key the
    /// generated routing table is keyed by.
    ///
    /// The names come from the MODEL rather than from a second hand list, so an operation
    /// added to the model and not to [`management_events::audited_table`] fails here instead
    /// of silently answering a refusal in the framework's wording and recording none of its
    /// calls — and a key spelled differently from the generated table's fails here instead
    /// of silently never being reached by `override_operation`.
    #[test]
    fn every_modelled_operation_is_served_with_this_services_refusal_wording() {
        let model = std::fs::read_to_string(MODEL_PATH)
            .expect("the model that generated this crate ships beside it");
        let model: serde_json::Value =
            serde_json::from_str(&model).expect("the model that generated this crate is JSON");
        let shapes = model["shapes"]
            .as_object()
            .expect("a Smithy model declares shapes");
        let operations: Vec<&str> = shapes
            .iter()
            .filter(|(_, shape)| shape["type"] == "operation")
            .filter_map(|(id, _)| id.rsplit('#').next())
            .collect();
        assert!(
            operations.len() > 100,
            "case the model's surface: expected this service's whole operation list, got \
             {operations:?}"
        );

        let service = EmulatedService::new(Arc::new(engine::InMemoryEngine::new()));
        for operation in operations {
            assert!(
                service.entry.routing_table().get(operation).is_some(),
                "case {operation}: the generated table keys an operation by its shape name; \
                 this one resolved to nothing, so the wrapper's key spelling is wrong"
            );
            assert!(
                service.stated.get(operation).is_some(),
                "case {operation}: every modelled operation is served behind the audit \
                 recorder and StatedPerOperation; this one is missing from audited_table, so \
                 it answers a refusal in the framework's wording instead of this service's \
                 and its calls reach no event history"
            );
        }
    }
}
