// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-qconnect-wisdomservice` service: how it claims requests and how it words the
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
//! ## The content-upload plane
//!
//! `StartContentUpload` hands out a URL, and a URL is a promise that it can be
//! FOLLOWED. The URL it mints is SIGNED by this emulator
//! (`crate::state::sign_data_plane_url`) for the upload's own path
//! (`/knowledgeBases/<knowledgeBaseId>/uploads/<uploadId>`) — a path the model binds no
//! operation to, so it reaches this file twice:
//!
//! - [`Service::can_handle`] claims a request to an upload path naming an upload THIS
//!   store holds, so following the URL routes back here even when nothing else in the
//!   request names a service (a loopback endpoint host names no service at all).
//! - [`Service::override_operation`] names the operation that serves it (`data_plane`).
//!   That seam is resolved BEFORE the router authenticates the request, so the request is
//!   authenticated against the scheme that operation declares — which is what puts the
//!   plane behind the same signature verification a modelled operation is behind, and why
//!   the URL carries one.
//!
//! ## The message-template attachment plane
//!
//! `CreateMessageTemplateAttachment` answers with "a pre-signed Amazon S3 URL that can be
//! used to download the attachment file", which is the same promise: the URL it mints is
//! signed the same way, one segment deeper than the modelled route for the attachment
//! itself, and is claimed and served by the same two seams as the content-asset URL. A
//! `GET` answers the file the upload carried and changes nothing.
//!
//! ## The import-job plane
//!
//! `StartImportJob` answers with "the download link to the resource file that is uploaded
//! to the import job", and with the link to "the information of resource data that failed
//! to be imported" when some record could not be: the same promise again, minted,
//! claimed and served exactly as the attachment's file is, one segment deeper than the
//! modelled read of the job. A `GET` answers the file the job holds and changes nothing.
//!
//! The plane writes ONLY the upload the URL names — the bytes, bounded both per body
//! (`crate::state::MAX_CONTENT_UPLOAD_BYTES`) and across every written body this store
//! holds (`crate::state::MAX_PENDING_UPLOAD_BYTES`) — and refuses a `PUT` that is late
//! (the URL's `urlExpiry` has passed) or that does not carry the headers the start call
//! published. Nothing else about the service is reachable through it. The legacy Amazon
//! Connect Wisdom view of this same endpoint serves its own uploads the same way, out of
//! its own store.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use aws_smithy_types::body::SdkBody;
use smithy_server_runtime::{http, ErasedOperation, Refusal, Refused, Service, Violation};
use std::sync::Arc;

/// The data planes this service publishes URLs into, served behind the emulator's own
/// authentication.
mod data_plane;

/// The layer ahead of this endpoint's handlers that validates a request's JSON body, and
/// the table of operations served behind it.
pub mod body_door;

/// The layer that decides WHO is calling a content path before anything reads what the
/// call says.
pub mod content_route;

/// How long a signature over a request to this endpoint stays usable, and how a request
/// presented past that window is refused.
mod signature_window;

/// This service's HAND-AUTHORED type modules, declared from here because the generated
/// `ops/types/mod.rs` is rewritten by every model update and would drop their `mod`
/// lines. See `src/ops/types_local/mod.rs`.
#[path = "ops/types_local/mod.rs"]
pub mod types_local;

/// The value sets this endpoint LISTS for an enumerated type whose live set is not the one
/// the model snapshot declares, in the order the endpoint lists them
/// (`::service_common::validation_message::StatedEnumValueSets`: the model's values on the
/// left, the endpoint's own statement of them on the right).
///
/// `ImportJobType` is such a type: the snapshot declares `[QUICK_RESPONSES]`, and the
/// recorded refusal of a value outside the set names `[QUICK_RESPONSES, QUICK_REPLIES]` —
/// the live set includes the name quick responses carried before the API spelled them
/// `QUICK_RESPONSES` (`crate::state::knowledge_base_type_token` records the same rename on
/// the knowledge-base type), and it is not stated sorted. Which values the member ADMITS is
/// not decided here — that stays the enum the model targets — so this moves nothing but the
/// set a refusal lists. The legacy Amazon Connect Wisdom view of this same endpoint states
/// the set from its own copy of this row.
const STATED_ENUM_VALUE_SETS: &::service_common::validation_message::StatedEnumValueSets<'static> =
    &[(&["QUICK_RESPONSES"], &["QUICK_RESPONSES", "QUICK_REPLIES"])];

/// `refusal` with every enumerated type's value set listed as this endpoint lists it: the
/// order it STATES for a set it states one of ([`STATED_ENUM_VALUE_SETS`]), and otherwise
/// LEXICOGRAPHIC order. Any refusal that carries no violation is returned as it came.
///
/// A refusal of a value outside an enumerated type names the values that type admits, and
/// this endpoint states that set sorted: this model declares a type's members in an order of
/// its own (`smithy_query(query="shape",shape="MessageType")` reads `TEXT`,
/// `TOOL_USE_RESULT`, `DATA`), which is a fact about the model and not about the type. The
/// one exception is a set whose live values are not the snapshot's at all, which the
/// endpoint publishes in its own order; that set's row is the only thing chosen here. The
/// re-ordering happens BEFORE the clauses are rendered, so the envelope, the error count,
/// the member path, the echoed value and every requirement sentence still come from the one
/// place that writes them, and the order itself is the fleet's one home for it
/// (`service_common::validation_message::in_sorted_enum_order` and `in_stated_enum_order`).
///
/// The order is over the declared values themselves rather than over a table of enums here,
/// so every member targeting any enumerated type of this model — at any depth, carried in
/// the body or in the query string — is stated alike, and a type the model gains needs no
/// row anywhere. Which values a member ADMITS is never decided here: that stays the type the
/// member targets, and only the ORDER the admissible set is listed in moves.
///
/// The legacy Amazon Connect Wisdom view of this SAME endpoint
/// (`services/service-com-amazonaws-wisdom-wisdomservice/src/service.rs`) states its
/// constraint refusals identically, from its own copy of this function and of
/// `override_refusal`: the two are one endpoint, so a client must not get a different code
/// or sentence for the same input depending on which key it addressed. Change one and
/// change the other.
fn in_lexicographic_enum_order(refusal: &Refusal) -> Refusal {
    match refusal {
        Refusal::Invalid(violations) => {
            Refusal::Invalid(violations.iter().map(as_this_endpoint_lists_it).collect())
        }
        // An authentication refusal carries no violation to re-order.
        other => other.clone(),
    }
}

/// One violation with its value set as this endpoint lists it: the stated order when the
/// set is one this endpoint states, else sorted.
fn as_this_endpoint_lists_it(violation: &Violation) -> Violation {
    let stated = ::service_common::validation_message::in_stated_enum_order(
        violation,
        STATED_ENUM_VALUE_SETS,
    );
    if &stated != violation {
        return stated;
    }
    ::service_common::validation_message::in_sorted_enum_order(violation)
}

/// Every member of this model that declares `@timestampFormat("date-time")`, by the
/// absolute member id its generated schema carries.
///
/// The members are the message-template family's instants —
/// `smithy_query(query="shape",shape="MessageTemplateData,ExtendedMessageTemplateData,MessageTemplateSummary,MessageTemplateSearchResultData,MessageTemplateAttachment")`
/// reports `"timestampFormat": "date-time"` on each one. Every OTHER timestamp member of
/// this model declares `epoch-seconds` (the quick-response, import-job, content and
/// content-upload instants) or declares no format at all, and each of those keeps the form
/// the protocol gives it — which is why the correction is named per member here instead of
/// being applied to every format-less timestamp.
///
/// `tests/all/message_template_wire_form.rs` re-derives this list from the model file and
/// fails if a member is missing from it or named wrongly.
pub const DATE_TIME_MEMBERS: &[&str] = &[
    "com.amazonaws.qconnect#ExtendedMessageTemplateData$createdTime",
    "com.amazonaws.qconnect#ExtendedMessageTemplateData$lastModifiedTime",
    "com.amazonaws.qconnect#MessageTemplateAttachment$uploadedTime",
    "com.amazonaws.qconnect#MessageTemplateAttachment$urlExpiry",
    "com.amazonaws.qconnect#MessageTemplateData$createdTime",
    "com.amazonaws.qconnect#MessageTemplateData$lastModifiedTime",
    "com.amazonaws.qconnect#MessageTemplateSearchResultData$createdTime",
    "com.amazonaws.qconnect#MessageTemplateSearchResultData$lastModifiedTime",
    "com.amazonaws.qconnect#MessageTemplateSummary$createdTime",
    "com.amazonaws.qconnect#MessageTemplateSummary$lastModifiedTime",
];

/// This model's OWN sdkId-derived key (`sdkId: QConnect`,
/// `smithy_query(query="service_info")`), beside the shared endpoint identity
/// [`crate::ROUTE_KEY`] names.
///
/// A client addressed at Amazon Q in Connect by its product name — a credential scope or
/// an endpoint host saying `qconnect` — reaches this service too, not only one signing
/// `wisdom`.
const OWN_SDK_ID_KEY: &str = "qconnect";

/// Whether the request these `parts` came from addresses THIS service: its route key is
/// the shared `wisdom` endpoint identity ([`crate::ROUTE_KEY`]) or this model's own
/// [`OWN_SDK_ID_KEY`], AND its first URI path segment is one this model publishes
/// (`crate::ROUTE_PATH_SEGMENTS`).
///
/// `emulator_server::can_handle_based_on_route_key_and_path` is the agent-immutable owner
/// of that rule, and it is CALLED here per key rather than re-implemented. It takes a
/// whole `http::Request` while [`Service::can_handle`] is handed only the request's
/// parts, so the two things it reads — the URI and the headers — are re-presented to it
/// as a bodiless request. It reads neither the body nor the method, so nothing it decides
/// on is missing. (`services/common`'s `claims_request` states the same rule over
/// `Parts`; it is not used here only because depending on it edits `Cargo.lock`, which
/// this repository's serialized squash merge refuses whenever another change lands
/// against it — migrating these two crates onto it is a one-line follow-up.)
fn claims_endpoint_traffic(parts: &http::request::Parts) -> bool {
    let Ok(mut request) = http::Request::builder()
        .uri(parts.uri.clone())
        .body(bytes::Bytes::new())
    else {
        return false;
    };
    *request.headers_mut() = parts.headers.clone();
    [crate::ROUTE_KEY, OWN_SDK_ID_KEY].iter().any(|key| {
        emulator_server::can_handle_based_on_route_key_and_path(
            &request,
            key,
            crate::ROUTE_PATH_SEGMENTS,
        )
    })
}

/// The `com-amazonaws-qconnect-wisdomservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: data_plane::DataPlaneRefusal<
        signature_window::SignatureExpiryDefinition<crate::ServiceDefinition<Eng>>,
    >,
    /// The refusal of a request whose SIGNING WINDOW has passed, as the one author-written
    /// operation that answers it — see [`Service::override_operation`] below and
    /// `signature_window`. Held here for the same reason the two below are: that seam hands
    /// back a borrowed operation, so the one it may name has to live as long as the service.
    signature_expired: signature_window::SignatureExpired,
    /// `CreateSession`'s authorization decision, which is made BEFORE the framework
    /// walk validates the request — see [`Service::override_operation`] below and the
    /// type's own docs in `crate::ops::create_session`. Held here because
    /// `override_operation` hands back a borrowed operation, so the one it may name has
    /// to live as long as the service.
    create_session_authorization: crate::ops::create_session::CreateSessionAuthorization<Eng>,
    /// The data planes this service publishes URLs into — the content-upload slot, a
    /// content's asset, a message-template attachment's file and an import job's own files
    /// — as the one author-written operation that serves them. Held here for the same
    /// reason `create_session_authorization` is: [`Service::override_operation`] hands back
    /// a borrowed operation, so the one it may name has to live as long as the service.
    content_data_plane: data_plane::ContentDataPlane<Eng>,
    /// This service's wire protocol: `restJson1`, with the timestamp members this model
    /// declares `@timestampFormat("date-time")` on ([`DATE_TIME_MEMBERS`]) carried in that
    /// declared form.
    ///
    /// The JSON codec resolves a timestamp's wire form from the member schema alone and the
    /// generated schemas carry no member-level format, so the declared one is supplied at
    /// this seam — the workspace's one place that correction lives
    /// (`service_common::date_time_json`). Held here because
    /// [`Service::override_protocol`] hands back a borrow, so the protocol is built once,
    /// at construction, and never per request.
    protocol: ::service_common::date_time_json::DateTimeRestJson,
    /// The SAME shared engine the generated entry threads into every operation.
    ///
    /// Held here because [`Service::can_handle`] decides whether this view holds the
    /// upload, content or attachment a request's path names, and that seam is not an
    /// operation with a `self.engine` of its own; it must read the one store
    /// `StartContentUpload` writes, not a second copy.
    engine: Arc<Eng>,
    /// The same modelled operations the generated table holds, each served behind the layer
    /// that validates a request's BODY against the operation's input schema ([`body_door`]),
    /// so a body outside a modelled `@length` or enumerated set is refused by that layer, in
    /// its words, before the operation runs.
    ///
    /// Keyed by the routing key the protocol resolves — the key the generated table uses —
    /// and built from the SAME shared engine, so a wrapped operation reads and writes the one
    /// store.
    body_door: ::smithy_server_runtime::OperationRoutingTable,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            create_session_authorization:
                crate::ops::create_session::CreateSessionAuthorization::new(Arc::clone(&engine)),
            content_data_plane: data_plane::ContentDataPlane::new(Arc::clone(&engine)),
            protocol: ::service_common::date_time_json::DateTimeRestJson::for_members(
                DATE_TIME_MEMBERS,
            ),
            entry: data_plane::DataPlaneRefusal::new(
                signature_window::SignatureExpiryDefinition::new(crate::ServiceDefinition::new(
                    Arc::clone(&engine),
                )),
            ),
            signature_expired: signature_window::SignatureExpired,
            body_door: body_door::table(&engine),
            engine,
        }
    }

    /// Whether this request FOLLOWS an upload URL this service handed out: its path is
    /// one the upload plane publishes and it names an upload THIS store holds.
    ///
    /// The id in the path is what makes the CLAIM unambiguous: it was minted by this
    /// store, so the legacy Amazon Connect Wisdom view of this one endpoint — which mints
    /// its upload ids into its own store — claims only the URLs it handed out, and exactly
    /// the view that handed a URL out claims a request following it, whatever endpoint host
    /// or credential scope that request carries. What ADMITS the request is the signature
    /// in the URL's own query, which the router verifies before the plane runs (see
    /// `data_plane`); this decides only which service answers. Claiming every path of
    /// this shape instead would make both views claim it and the router refuse the
    /// request as `500 AmbiguousService`; the cost is that an upload URL this emulator
    /// never handed out is claimed by nobody and gets the router's own unknown-endpoint
    /// refusal.
    fn holds_content_upload(&self, target: &crate::state::ContentUploadTarget) -> bool {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return false;
        };
        let store = state.lock();
        store.content_upload(&target.upload_id).is_some()
    }

    /// Whether this request FOLLOWS an attachment URL this service handed out: its path is
    /// one the attachment plane publishes and it names an attachment THIS store holds — on
    /// the template's working copy or in a version it published, which is every record a
    /// locator this service handed out can still address.
    ///
    /// The same rule as [`Self::holds_content_upload`], and for the same reason: the
    /// minted attachment id in the path was minted by THIS store, so exactly the view that
    /// handed the URL out claims a request following it.
    fn holds_message_template_attachment(
        &self,
        target: &crate::state::MessageTemplateAttachmentTarget,
    ) -> bool {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return false;
        };
        let store = state.lock();
        let knowledge_base_id = crate::state::resolve_id(&target.knowledge_base_label);
        let message_template_id = crate::state::resolve_id(&target.message_template_label);
        store
            .stored_message_template_attachment(
                knowledge_base_id,
                message_template_id,
                &target.attachment_id,
            )
            .is_some()
    }

    /// Whether this request FOLLOWS a content-asset URL this service handed out: its path
    /// is one the asset plane publishes and it names a content THIS store holds.
    ///
    /// The same rule as [`Self::holds_content_upload`], and for the same reason: the id in
    /// the path was minted by THIS store, so exactly the view that handed the URL out
    /// claims a request following it.
    fn holds_content(&self, target: &crate::state::ContentAssetTarget) -> bool {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return false;
        };
        let store = state.lock();
        let knowledge_base_id = crate::state::resolve_id(&target.knowledge_base_label);
        store.content(knowledge_base_id, &target.content_id).is_some()
    }

    /// Whether this request FOLLOWS an import job's download URL this service handed out:
    /// its path is one the import plane publishes and it names an import job THIS store
    /// holds.
    ///
    /// The same rule as [`Self::holds_content_upload`], and for the same reason: the id in
    /// the path was minted by THIS store, so exactly the view that handed the URL out
    /// claims a request following it.
    fn holds_import_job(&self, target: &crate::state::ImportJobAssetTarget) -> bool {
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return false;
        };
        let store = state.lock();
        let knowledge_base_id = crate::state::resolve_id(&target.knowledge_base_label);
        store
            .import_job(knowledge_base_id, &target.import_job_id)
            .is_some()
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
        // This model is Amazon Q in Connect, and the endpoint identity it publishes is
        // NOT its own name: `smithy_query(query="service_info")` gives it sdkId
        // `QConnect` but sigv4Name/arnNamespace `wisdom` and the endpoint templates
        // `https://wisdom.{Region}.{dnsSuffix}` — AWS serves Q in Connect on Amazon
        // Connect Wisdom's endpoint and signing name. The repo carries that endpoint's
        // other model too, `services/service-com-amazonaws-wisdom-wisdomservice` (sdkId
        // `Wisdom`, the same service shape `WisdomService` 2020-10-19, the same
        // `restJson1` protocol, the same signing name), whose 41 operations are a strict
        // SUBSET of this model's 94 AT THE IDENTICAL METHOD+URI ROUTES. No signal in a
        // request can tell the two apart, and restJson1 carries no `X-Amz-Target`, so the
        // `wisdom` key has to be served by exactly ONE of them or the router refuses
        // every request to the endpoint as `500 AmbiguousService` — a code that exists in
        // no AWS model.
        //
        // It is served HERE: this model is the endpoint's current API and the superset,
        // so a client signing `wisdom` loses no operation (the legacy model's 41 routes
        // are all bound here), while serving it from the subset model would leave this
        // model's other 53 routes — every AI agent, AI prompt, AI guardrail, message
        // template, content association and session message operation — answerable by
        // nobody. The legacy crate answers under its own registration key instead and
        // contends for nothing. See `claims_endpoint_traffic`.
        //
        // A request that FOLLOWS an upload URL this service handed out is claimed by the
        // store that minted it, whatever else the request carries: its credential travels
        // in the URL's own query rather than in a header, and its endpoint host may name
        // no service at all, so the route key cannot route it. The upload path binds no
        // modelled operation, so nothing modelled is diverted here. See
        // [`Self::holds_content_upload`].
        if let Some(target) = crate::state::parse_content_upload_path(parts.uri.path()) {
            return self.holds_content_upload(&target);
        }
        // A request that follows a content-asset URL this service handed out is claimed
        // the same way, by the store that minted the content id in its path. That path
        // binds no modelled operation either — it is one segment deeper than the modelled
        // read of the content — so nothing modelled is diverted here.
        if let Some(target) = crate::state::parse_content_asset_path(parts.uri.path()) {
            return self.holds_content(&target);
        }
        // And so is one that follows a message-template attachment URL, by the store that
        // minted the attachment id in its path. That path is one segment deeper than the
        // modelled route for the attachment, so nothing modelled is diverted here.
        if let Some(target) =
            crate::state::parse_message_template_attachment_path(parts.uri.path())
        {
            return self.holds_message_template_attachment(&target);
        }
        // And so is one that follows an import job's download URL, by the store that minted
        // the import job id in its path. That path is one segment deeper than the modelled
        // read of the job, so nothing modelled is diverted here.
        if let Some(target) = crate::state::parse_import_job_asset_path(parts.uri.path()) {
            return self.holds_import_job(&target);
        }
        claims_endpoint_traffic(parts)
    }

    fn override_protocol(&self) -> Option<&dyn smithy_server_runtime::ServerHttpProtocol> {
        // The model's own `restJson1`, with one correction: a timestamp member this model
        // declares `@timestampFormat("date-time")` on reaches the wire as the RFC 3339
        // STRING that format names rather than as the protocol's default epoch-seconds
        // number. Every other timestamp member keeps the protocol's own form, which for
        // this model's `epoch-seconds` members is the form they declare. See
        // [`DATE_TIME_MEMBERS`] and the field this borrows.
        Some(&self.protocol)
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {        // Return `Some(op)` to serve a request the model's routing key cannot name
        // correctly; `None` (the default) lets the generated routing table resolve
        // it. `req` is the whole request, so a decision that depends on the body —
        // the `Action` form field on a query protocol, say — is reachable here.
        //
        // This seam is ALSO the only point in front of the framework walk, which is
        // deserialize → validate → `handle`: an operation whose answer must not depend
        // on whether the request's members validate has to be decided here, because by
        // the time a handler runs the walk has already refused a request the model's
        // constraints reject with 400 `ValidationException`.
        //
        // ONE class needs that: an AUTHORIZATION refusal. A caller this service cannot
        // authorize for the resource a request's path names is refused for permissions
        // whatever else that request carries — a path label outside its `@pattern`, a
        // body member outside a `@length`, an absent `@required` member — so the
        // authorization decision is evaluated before member validation and its modelled
        // error is what the caller sees. `CreateSession` is the one operation this
        // service decides authorization for (it is the only one that answers the
        // modelled `UnauthorizedException`, against the parent assistant a session lives
        // in); every other operation resolves its resource instead and answers
        // `ResourceNotFoundException`, which is a resource decision and stays BEHIND
        // validation, so nothing else is routed here.
        //
        // The routing key is resolved through the generated table's own protocol, so
        // this names no route pattern of its own.
        //
        // The data planes are named here too, and for a different reason: a request that
        // FOLLOWS one of the URLs this service hands out binds no modelled operation, so
        // the routing table resolves nothing for it. Naming the plane operation here —
        // rather than answering the request from `override_routing_error`, which the
        // router serves BEFORE it authenticates — is what puts those paths behind the
        // emulator's own signature verification. See `data_plane`.
        let path = request_path(req.uri());
        // A request presented after its signature's window has passed is refused for that,
        // whichever operation it addressed: the window is a property of the request's own
        // signing instant and not of the operation, so it is judged here, ahead of
        // everything else this seam decides. See `signature_window`.
        if signature_window::SignatureExpired::refuses(req) {
            return Some(&self.signature_expired as &dyn ErasedOperation);
        }
        if data_plane::serves(path) {
            return Some(&self.content_data_plane as &dyn ErasedOperation);
        }
        let routing_key = self.definition().protocol().routing_key(req).ok()?;
        if self.create_session_authorization.refuses(routing_key, req) {
            return Some(&self.create_session_authorization as &dyn ErasedOperation);
        }
        // NOT a re-route: the key is the one the generated table's own protocol resolves,
        // and the operation it names is the one served — behind the layer that validates the
        // request's BODY ([`body_door`]), which is the only place that layer's rule can live
        // (the refusal seam is handed the violations with no operation, so it cannot tell a
        // body member from one bound to the URI). A key this model does not name resolves to
        // `None` here exactly as it does in the generated table, so the router's
        // routing-error path is unchanged.
        self.body_door.get(routing_key)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) to let this service
        // reword it; `None` keeps the framework's default (400 `ValidationException`,
        // which is also what this service's model declares for a constraint it
        // validates itself).
        //
        // Every constraint refusal that reaches HERE is refused the one way: 400 with the
        // error code the operation declares for input it will not accept
        // (`ValidationException` — every operation of this model declares it and none
        // declares any other code for a constraint violation), carrying AWS's
        // constraint-violation sentence, which names the violation count, the member the
        // request carried the offending value at and the requirement that value broke. That
        // holds whichever constraint was broken (a `@length` bound, a `@range`, a
        // `@pattern`, an enumerated type's value set, an absent `@required` member) and
        // wherever the value travelled (the body, a path label or the query string): the
        // member path and the requirement are properties of the model, not of which part of
        // the request carried the value.
        //
        // What does NOT reach here is the body this endpoint refuses AHEAD of the service: a
        // value the request carries in its BODY that is outside a `@length` bound or an
        // enumerated type's value set is answered by the layer in front of the handlers,
        // with the code and the fixed sentence that layer states ([`body_door`]). This seam
        // is handed the violations alone, with no operation, so it could not place such a
        // value in the body in the first place.
        //
        // The sentence is stated by the workspace's ONE renderer of an AWS constraint
        // refusal, `service_common::aws_validation_refusal`: it keeps the framework's
        // envelope, its member paths, its error count and every other requirement, and
        // restates only the two renderings that are AWS's rather than the framework's — a
        // `@pattern` quoted without the whole-value anchors a model wraps the service's
        // expression in, and a collection's `@length` clause stated without a value half. A
        // member this model marks `@sensitive` states no value either, which the framework
        // itself drops from the clause (the generated schemas carry that trait), so a
        // refused query, prompt or message never travels back in an error body.
        //
        // The one thing chosen here is the ORDER an enumerated type's admissible set is
        // listed in — see [`in_lexicographic_enum_order`].
        ::service_common::aws_validation_refusal(&in_lexicographic_enum_order(refusal))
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
        // The data planes are NOT served here, although they name no modelled operation
        // either: the router answers this seam BEFORE it authenticates a request, so a
        // plane served from here would serve stored bytes to a request carrying no
        // credential. They are named from `override_operation` instead, which the router
        // resolves before it authenticates. See `data_plane`.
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
}

/// The body of an upload-plane refusal that found no upload: one sentence carrying
/// nothing from the request, so a caller cannot probe for uploads it was not handed.
const UPLOAD_NOT_FOUND_MESSAGE: &str = "The requested upload does not exist";

/// The body of an asset-plane refusal that found no content: the same rule as
/// [`UPLOAD_NOT_FOUND_MESSAGE`].
const ASSET_NOT_FOUND_MESSAGE: &str = "The requested content does not exist";

/// The body of an attachment-plane refusal that found no attachment: the same rule as
/// [`UPLOAD_NOT_FOUND_MESSAGE`].
const ATTACHMENT_NOT_FOUND_MESSAGE: &str = "The requested attachment does not exist";

/// The body of an import-plane refusal that found no file of an import job — no such job,
/// or a job every record of which was imported, so it holds no failed-record report: the
/// same rule as [`UPLOAD_NOT_FOUND_MESSAGE`].
const IMPORT_JOB_FILE_NOT_FOUND_MESSAGE: &str = "The requested import job file does not exist";

/// The presentation the attachment plane serves a file under when the stored
/// `contentDisposition` is not text a header may carry: the lowercase form of the one
/// value the model's `ContentDisposition` declares. A constant of this module, so the
/// fallback is STATICALLY a legal header value and cannot unwind the request serving it.
const ATTACHMENT_DISPOSITION: &str = "attachment";

/// Whether a stored value can be written into a header: the visible-ASCII text a header
/// value carries, and neither of the two characters that would end the quoted string a
/// `filename` parameter is written in.
fn header_safe_text(value: &str) -> bool {
    value
        .chars()
        .all(|character| matches!(character, ' '..='~') && !matches!(character, '"' | '\\'))
}

/// The media type an asset is served as when the content's own stored media type is not
/// a string a header may carry: the generic binary type, which says only "these are
/// bytes" rather than claiming a type the asset is not.
const GENERIC_ASSET_CONTENT_TYPE: &str = "application/octet-stream";

/// The body of an upload-plane refusal of a write after the URL's `urlExpiry`.
const UPLOAD_EXPIRED_MESSAGE: &str = "Request has expired";

/// The code and the fixed sentence a presigned upload URL refuses a write that does not
/// carry the headers the start call published in `headersToInclude` with.
///
/// Those headers are SIGNED into the URL, so a write that leaves one out or contradicts it
/// does not match the signature the URL carries: the object store this plane stands in for
/// states that as `SignatureDoesNotMatch` with this one sentence, which carries no part of
/// the request — not the headers it was missing, not the ones it sent.
const SIGNATURE_MISMATCH_CODE: &str = "SignatureDoesNotMatch";
const SIGNATURE_MISMATCH_MESSAGE: &str = "The request signature we calculated does not \
     match the signature you provided. Check your key and signing method.";

/// The body of an upload-plane refusal of a body larger than this emulator stores
/// (`crate::state::MAX_CONTENT_UPLOAD_BYTES`).
const UPLOAD_TOO_LARGE_MESSAGE: &str = "The upload is larger than this endpoint accepts";

/// The body of an upload-plane refusal of a write the store has no room for: the written
/// bodies it holds are bounded in aggregate as well as one by one
/// (`crate::state::MAX_PENDING_UPLOAD_BYTES`). It names no figure of the store and
/// carries nothing from the request, and it says what the caller can do about it.
const UPLOAD_STORE_FULL_MESSAGE: &str =
    "This endpoint is holding as many written upload bytes as it accepts; retry once an \
     upload has been consumed or has expired";

/// One data-plane error response: the status, the code in `x-amzn-errortype`, and the
/// `<Error>` document the object store these planes stand in for answers a refused request
/// with — its `<Code>` and its `<Message>`.
///
/// Each plane is a presigned object request rather than a modelled operation, so it answers
/// in that store's own envelope instead of this service's restJson1 one: every client of a
/// presigned URL (the SDKs, the CLI, any S3-style uploader) reads a refusal as XML. Every
/// code and message is a constant of this module, never built from the request, and each
/// value is still output-encoded on the way into the document, through the one XML escape
/// this tree's response encoders use.
fn upload_error(status: u16, code: &str, message: &str) -> RtResponse {
    let escape = ::aws_smithy_schema_server::xml_escape;
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>{}</Code>\
         <Message>{}</Message></Error>",
        escape(code),
        escape(message),
    );
    let mut resp = RtResponse::new(
        StatusCode::try_from(status).expect("the status is a constant of this module"),
        SdkBody::from(body),
    );
    resp.headers_mut().insert("content-type", "application/xml");
    resp.headers_mut()
        .insert("x-amzn-errortype", code.to_string());
    resp
}

/// The path component of a request URI, with any scheme, authority and query removed.
fn request_path(uri: &str) -> &str {
    // The query is dropped FIRST: a query VALUE may carry `://`, which a scheme scan over
    // the whole URI would mistake for the authority.
    let without_query = uri.split('?').next().unwrap_or(uri);
    match without_query.split_once("://") {
        Some((_scheme, authority_and_path)) => match authority_and_path.find('/') {
            Some(path_start) => &authority_and_path[path_start..],
            // Authority only, no path at all.
            None => "/",
        },
        None => without_query,
    }
}
