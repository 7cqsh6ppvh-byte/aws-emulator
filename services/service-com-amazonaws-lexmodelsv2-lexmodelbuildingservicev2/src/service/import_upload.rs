// SPDX-License-Identifier: CC0-1.0

//! Takes the zip archive an import reads, at the pre-signed URL `CreateUploadUrl` hands out
//! for it.
//!
//! `CreateUploadUrl` reports `uploadUrl`, "a pre-signed S3 write URL. Upload the zip archive
//! file that contains the definition of your bot or bot locale", and the location this
//! emulator keeps such an archive at is this emulator itself: the call signs a URL
//! addressing the path [`crate::state::import_upload_path`] gives the `importId` it issued,
//! so the URL leads back here and verifies, and this route answers a `PUT` on that address
//! by holding the body against that issued id — which is the archive `StartImport` then
//! reads.
//!
//! # What authorizes the write
//!
//! The model binds no operation to those paths — an upload is not an API call, it is the
//! archive the API points at — so the route is claimed through
//! [`smithy_server_runtime::Service::override_operation`], and the path space it lives in
//! through [`smithy_server_runtime::Service::can_handle`], rather than through the generated
//! routing table. Naming it from `override_operation` is what puts the write BEHIND the
//! emulator's own request authentication: the router verifies the SigV4 query signature over
//! this method, this path and this query, inside the window the URL was signed for, before
//! this route runs — exactly as it does for the download plane behind an export's archive.
//! The path is not the credential: the signature is, and this route adds only that nothing
//! which is not a pre-signed request is served from these paths at all
//! ([`is_presigned`]). WHICH issued upload the address reaches is then decided by the stored
//! uploads, so an address naming an id this store no longer holds reaches nothing.
//!
//! A pre-signed request to a service outside the Amazon S3 family is signed with the payload
//! left OUT of the signature, so the caller sends the archive with the unsigned-payload
//! marker the framework's signer requires of it
//! (`smithy_server_runtime::SignedUrl::required_headers`); a request without it does not
//! verify, and the emulator's authentication refuses it before this route is reached.
//!
//! What is READ is bounded: a `PUT` declaring or carrying more than
//! [`crate::state::IMPORT_UPLOAD_MAX_BYTES`] is refused rather than held, and the archives
//! the issued uploads hold together are capped besides
//! ([`crate::state::IMPORT_UPLOAD_ARCHIVES_HELD_BYTES`]), so no caller can grow this store
//! by uploading.
//!
//! This plane is plain HTTP rather than a modelled operation, so its answers are a status
//! with a one-line reason rather than one of this service's modelled error shapes, which
//! belong to the modelled operations. Every reason is a constant of this module and carries
//! nothing from the request, so a caller cannot probe for the addresses it was not handed.

use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use aws_smithy_types::body::SdkBody;
use smithy_server_runtime::{http, BoxFuture, ErasedOperation, OperationContext, Service};

/// The media type every answer of this route is served as: a pre-signed upload URL is
/// written to by a plain HTTP client rather than by an AWS SDK, so the answer is the status
/// itself with a one-line reason, and no API error envelope.
const PLAIN_MEDIA_TYPE: &str = "text/plain; charset=utf-8";

/// What this route answers an address that names no issued upload this emulator holds — an
/// id this service never issued, one whose window has closed, and one a `StartImport` has
/// already consumed are all that.
const NO_UPLOAD: &str = "no import upload at this location\n";

/// What this route answers an archive past the bytes one upload accepts.
const TOO_LARGE: &str = "the uploaded archive is larger than this import accepts\n";

/// What this route answers when the body could not be read at all. The framework
/// materialises a request before it dispatches one, so a body it cannot hand back in memory
/// is a failure of the server rather than a caller's malformed upload.
const UNREADABLE: &str = "the uploaded archive could not be read\n";

/// What this route answers when this service's store is not reachable.
const STORE_UNAVAILABLE: &str = "the Lex Models V2 store is unavailable\n";

/// What this route answers a method the published URL does not describe: the address is a
/// WRITE URL, and answering a read on it would serve an archive the URL grants no read of.
const METHOD_NOT_ALLOWED: &str = "this import upload is written with PUT\n";

/// Takes the upload of one import's archive.
///
/// Owns the shared engine, as an operation does, because the archive it takes is the one the
/// issued upload holds: nothing is held beside the issued uploads, so an upload and the
/// import that reads it cannot disagree about which archive was uploaded.
pub struct ImportUploadRoute<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> ImportUploadRoute<Eng> {
    /// Build the route from the shared engine, as this service's operations are built.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }

    /// The issued `importId` whose archive `req` writes, or `None` when the request is not
    /// an upload this route serves.
    ///
    /// Two things make it one: the path, read back by the same rule the address is built
    /// from ([`crate::state::import_upload_id`]), and the SigV4 query authentication of a
    /// pre-signed request ([`is_presigned`]), whose signature and window the framework
    /// verifies before this route runs. Whether the store HOLDS an issued upload under that
    /// id is not decided here but where those records are (see [`Self::store_archive`]), so
    /// an address for an id this service no longer holds is answered exactly as one naming
    /// an id it never issued.
    pub fn claims(&self, req: &RtRequest) -> Option<String> {
        if !is_presigned(req.uri()) {
            return None;
        }
        crate::state::import_upload_id(service_common::request_path(req.uri()))
    }

    /// Whether `parts` addresses the upload path space at all — the claim
    /// [`smithy_server_runtime::Service::can_handle`] makes, so a URL this service handed
    /// out is not answered as a request naming no operation.
    pub fn claims_path(&self, parts: &http::request::Parts) -> bool {
        crate::state::addresses_import_upload(parts.uri.path())
    }

    /// Hold `archive` against the issued upload `import_id` names, and answer whether this
    /// store holds such an issued id — `None` when this service's store is not reachable at
    /// all.
    fn store_archive(&self, import_id: &str, archive: ::bytes::Bytes) -> Option<bool> {
        let state = crate::state::service_state(&*self.engine)?;
        let mut store = state.lock();
        Some(store.store_import_archive(import_id, archive))
    }

    /// Serve one request the framework has already authenticated as a pre-signed write to
    /// `import_id`'s address.
    fn serve(&self, req: &RtRequest, import_id: &str) -> RtResponse {
        if req.method() != crate::state::IMPORT_UPLOAD_METHOD {
            return answer(405, METHOD_NOT_ALLOWED);
        }
        // The DECLARED length is judged first, so an archive stating a size past the bound
        // is refused from the headers, before anything proportional to it runs.
        if declared_length(req).is_some_and(|declared| declared > upload_max_bytes()) {
            return answer(413, TOO_LARGE);
        }
        let Some(body) = req.body().bytes() else {
            return answer(500, UNREADABLE);
        };
        // And the same bound on what actually ARRIVED, which is the authority: a
        // declaration is only a claim, and this is the length of the archive the store
        // would hold.
        if u64::try_from(body.len()).unwrap_or(u64::MAX) > upload_max_bytes() {
            return answer(413, TOO_LARGE);
        }
        match self.store_archive(import_id, ::bytes::Bytes::copy_from_slice(body)) {
            // The archive is held against the issued id; there is nothing to report back
            // here, exactly as a write to an object's URL reports nothing — what the archive
            // becomes is `StartImport`'s answer.
            Some(true) => stored(),
            Some(false) => answer(404, NO_UPLOAD),
            None => answer(500, STORE_UNAVAILABLE),
        }
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for ImportUploadRoute<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        _ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        // The context is not consulted, because a PRE-SIGNED write carries no caller
        // identity for it to hold: what the framework verified before this route ran is a
        // signature over this method, this path and this query, inside the window the URL
        // was signed for.
        let answered = match self.claims(req) {
            Some(import_id) => self.serve(req, &import_id),
            // Unreachable through an `override_operation` that hands this route only the
            // requests it claims; answered as the framework answers a request that named no
            // operation rather than guessed at.
            None => svc.definition().routing_error_response(req),
        };
        Box::pin(async move { answered })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // `None` keeps the framework's own decision for this service: the URL this route
        // serves is SigV4 query-signed, and nothing here may weaken that.
        None
    }
}

/// How many bytes one upload accepts, as the byte count a declared length is judged
/// against: the same bound the read of an archive is charged against
/// ([`crate::state::IMPORT_ARCHIVE_MAX_BYTES`]), so an archive this store holds is one an
/// import can read.
fn upload_max_bytes() -> u64 {
    u64::try_from(crate::state::IMPORT_UPLOAD_MAX_BYTES).unwrap_or(u64::MAX)
}

/// The length the request declares for the archive, when it declares one this route can read
/// as a byte count.
fn declared_length(req: &RtRequest) -> Option<u64> {
    req.headers()
        .get(::http::header::CONTENT_LENGTH.as_str())
        .and_then(|value| value.trim().parse::<u64>().ok())
}

/// The answer to an archive this route took: it is held against the issued id, and there is
/// nothing to report back.
fn stored() -> RtResponse {
    let mut response = RtResponse::new(upload_status(200), SdkBody::empty());
    response.headers_mut().insert("content-length", "0");
    response
}

/// One answer of this route that is not a success: the status and its one-line reason.
fn answer(status: u16, reason: &'static str) -> RtResponse {
    let mut response = RtResponse::new(upload_status(status), SdkBody::from(reason));
    response
        .headers_mut()
        .insert("content-type", PLAIN_MEDIA_TYPE);
    response
        .headers_mut()
        .insert("content-length", reason.len().to_string());
    response
}

/// A status this route answers with. Every call site passes a constant, so the conversion
/// cannot fail.
fn upload_status(code: u16) -> StatusCode {
    StatusCode::try_from(code).expect("an import upload answers constant statuses")
}

/// Whether `uri` carries the SigV4 query authentication of a pre-signed request: the
/// credential scope and the signature [`smithy_server_runtime::UrlSigner`] puts on a URL it
/// signs.
///
/// Presence is all this reads, and all it has to: the framework's own request authentication
/// is what VERIFIES such a request before any route runs — the signature over the method,
/// the path and the query, and the `X-Amz-Expires` window the signer wrote, a URL past which
/// is refused. What this test adds is that nothing which is not a pre-signed request is
/// served from these paths at all, so an upload's only address is a URL this service signed
/// for it.
fn is_presigned(uri: &str) -> bool {
    const PRESIGNED_FIELDS: [&str; 2] = ["X-Amz-Credential", "X-Amz-Signature"];
    let query = uri.split_once('?').map(|(_, query)| query).unwrap_or("");
    PRESIGNED_FIELDS.iter().all(|field| {
        query.split('&').any(|pair| {
            pair.split_once('=')
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case(field))
        })
    })
}
