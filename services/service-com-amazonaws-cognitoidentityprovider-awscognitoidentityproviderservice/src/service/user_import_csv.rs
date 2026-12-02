// SPDX-License-Identifier: CC0-1.0

//! The CSV upload target of a user import job: the one path of this endpoint a client
//! WRITES, and the operation that serves it.
//!
//! `UserImportJobType.PreSignedUrl` is "the pre-signed URL target for uploading the CSV
//! file", so the job's create hands out a query-presigned `PUT` address
//! ([`crate::state::user_import_csv_upload_url`]) and a client follows it with a plain
//! `PUT` of the file, presenting no credential of its own — the presigned query IS the
//! credential. That path binds no modelled operation, so the generated routing table
//! resolves none, and it is served HERE by one author-written [`ErasedOperation`] the
//! service names from
//! [`Service::override_operation`](smithy_server_runtime::Service::override_operation).
//!
//! That seam is what puts this write BEHIND the emulator's own authentication: the router
//! resolves the operation first and verifies the request against the schemes it declares
//! before running it, so the signature in the query of the URL this service handed out —
//! and its expiry, and the path and host it was minted for — is checked before one byte is
//! stored. [`UserImportCsvUpload::auth_schemes`] names this service's own SigV4 scheme,
//! because the routing key of such a request names no modelled operation to take the
//! schemes from. The upload therefore carries the header that signature binds
//! (`x-amz-content-sha256: UNSIGNED-PAYLOAD`, which the framework's signer lists as a
//! required header for a presigned write outside the S3 family).
//!
//! What the write may touch is the job the PATH names and nothing else, and how much it may
//! leave behind is bounded per file ([`crate::state::MAX_USER_IMPORT_CSV_BYTES`]) and per
//! pool ([`crate::state::MAX_USER_IMPORT_CSV_BYTES_PER_POOL`]).
//!
//! A REFUSAL on this plane is answered in the OBJECT STORE's envelope, not in this
//! service's: the address is a pre-signed upload target, so what follows it is an object
//! store's client — an SDK, or raw HTTP — and such a client reads a failure by parsing the
//! REST error document, an XML body whose root element is `<Error>` carrying `<Code>` and
//! `<Message>`. A JSON body leaves that client unable to tell one refusal from another,
//! however right the status is. Every answer this plane gives therefore goes out in that
//! document ([`store_error`]): the ones this module decides itself, and the ones the
//! EMULATOR'S OWN authentication layer decides in front of it — which arrive at
//! [`UploadPlaneRefusals`], the definition wrapper this service's `definition` hands the
//! router, because the layer that refuses a signature runs before any operation does.

use super::*;
use smithy_server_runtime::{ServiceIdentity, WireProtocol};

/// The upload target of a user import job's CSV file, as one operation the router can
/// authenticate and run.
///
/// Holds the SAME shared engine the generated entry threads into every operation, so the
/// file a client writes lands in the one store `StartUserImportJob` reads it from.
pub struct UserImportCsvUpload<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> UserImportCsvUpload<Eng> {
    /// Construct from the shared engine, like every operation in this crate.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }

    /// Whether `req` is a write to a published upload target, and so a request this
    /// operation serves rather than one the routing table resolves.
    ///
    /// The locator this service hands out describes a `PUT` of exactly one path
    /// ([`super::user_import_csv_route`], which reads the same route the locator is built
    /// from), so any other method and any other path is none of this plane's business.
    pub fn serves(req: &RtRequest) -> bool {
        addresses_upload_target(req)
    }

    /// Serve one write to a published upload target.
    ///
    /// The job the path names KEEPS the file, because `StartUserImportJob` imports the
    /// users it names. The router materialises a request before it dispatches one, so the
    /// body is already in memory here.
    fn serve(&self, req: &RtRequest) -> RtResponse {
        let Some((user_pool_id, job_id)) = super::user_import_csv_route(req.uri()) else {
            // Unreachable: the service names this operation only for a request
            // [`Self::serves`] admits, which is a path this reads.
            return upload_refusal(404, NO_SUCH_KEY, NO_SUCH_UPLOAD_TARGET.to_string());
        };
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return upload_refusal(500, INTERNAL_ERROR, STORE_UNAVAILABLE.to_string());
        };
        let Some(body) = req.body().bytes() else {
            return upload_refusal(400, INCOMPLETE_BODY, UNREADABLE_UPLOAD.to_string());
        };
        if body.len() > crate::state::MAX_USER_IMPORT_CSV_BYTES {
            return upload_refusal(
                400,
                ENTITY_TOO_LARGE,
                crate::state::csv_upload_too_large_message(),
            );
        }
        let now = ::std::time::SystemTime::now();
        // Whether the pool can hold this file at all, decided under the lock and BEFORE the
        // body is copied into the job, so nothing proportional to a refused upload is
        // retained.
        let mut guard = state.lock();
        let Some(pool) = guard.pool_mut(user_pool_id) else {
            // A pool this emulator does not hold is the resource the path names
            // first, so the refusal names the POOL rather than reporting the job as
            // the missing one.
            return upload_refusal(
                404,
                NO_SUCH_KEY,
                crate::state::user_pool_not_found_message(user_pool_id),
            );
        };
        // The file of a job the clock has expired is gone with the job's data
        // ([`crate::state::UserImportJob::release_expired_csv`]), so the bytes this pool
        // retains are those of the jobs a start can still read.
        for job in pool.user_import_jobs.values_mut() {
            job.release_expired_csv(now);
        }
        // A path naming no stored job names no upload: the locator is minted per job, so
        // such a write is one for a job this emulator no longer holds.
        if !pool.user_import_jobs.contains_key(job_id) {
            return upload_refusal(
                404,
                NO_SUCH_KEY,
                crate::state::import_job_not_found_message(job_id),
            );
        }
        // What the pool would retain once this upload replaced the file its own job holds:
        // the aggregate bound, so the bytes a pool holds are capped however many jobs it
        // has (`crate::state::MAX_USER_IMPORT_CSV_BYTES_PER_POOL`).
        let held_by_other_jobs: usize = pool
            .user_import_jobs
            .iter()
            .filter(|(held_job_id, _)| held_job_id.as_str() != job_id)
            .map(|(_, job)| job.csv.len())
            .sum();
        if held_by_other_jobs.saturating_add(body.len())
            > crate::state::MAX_USER_IMPORT_CSV_BYTES_PER_POOL
        {
            return upload_refusal(
                400,
                ENTITY_TOO_LARGE,
                crate::state::pool_csv_retention_exceeded_message(),
            );
        }
        let Some(job) = pool.user_import_jobs.get_mut(job_id) else {
            return upload_refusal(
                404,
                NO_SUCH_KEY,
                crate::state::import_job_not_found_message(job_id),
            );
        };
        job.record_csv_upload(body, now);
        drop(guard);
        accepted()
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for UserImportCsvUpload<Eng> {
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // A write to this path names no modelled operation, so the router has none to read
        // the schemes from and falls back to these: this service's own, as the model
        // declares them for every operation of it. Naming them is what makes the router
        // verify the request's signature — the one in the query of the pre-signed URL this
        // service handed out — before this operation stores anything.
        Some(&["aws.auth#sigv4"])
    }

    fn run<'r>(
        &'r self,
        _svc: &'r dyn Service,
        req: &'r RtRequest,
        _ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move { self.serve(req) })
    }
}

/// The sentence a write to a path that addresses no upload target of this endpoint is
/// refused with, which only a request this plane is named for despite not serving can earn.
const NO_SUCH_UPLOAD_TARGET: &str = "No user import job is addressed by this upload target";

/// The sentence a write refused for a body this endpoint could not read carries.
const UNREADABLE_UPLOAD: &str = "The uploaded CSV file could not be read";

/// The sentence a write refused because this service cannot reach its store carries.
const STORE_UNAVAILABLE: &str = "The cognito-idp emulator could not reach its state store";

/// The answer a pre-signed `PUT` gives once the file is written: 200 with no body, which is
/// what a client following such an address reads as the upload having landed.
fn accepted() -> RtResponse {
    let mut response = RtResponse::new(status(200), ::aws_smithy_types::body::SdkBody::empty());
    if let Err(refused) = response
        .headers_mut()
        .try_insert("content-length", "0".to_string())
    {
        ::tracing::info!(error = %refused, "the upload answer carries no content-length");
    }
    response
}

/// A refused write, stated as the object store this plane stands in for states one: `status`
/// carrying the REST error document whose `<Code>` is `code` and whose `<Message>` is
/// `message` ([`store_error`]). This path is not a modelled operation, so it answers in
/// neither this service's `awsJson1_1` error envelope nor an operation's.
fn upload_refusal(status: u16, code: &'static str, message: String) -> RtResponse {
    store_error(&StoreRefusal {
        status,
        code,
        message,
    })
}

/// `code` as a status. The literals this module answers with are valid HTTP statuses, so the
/// expectation cannot be provoked by them.
fn status(code: u16) -> ::aws_smithy_runtime_api::http::StatusCode {
    ::aws_smithy_runtime_api::http::StatusCode::try_from(code).expect("a status of this module")
}

// ---------------------------------------------------------------------------
// The envelope every refusal of this plane is answered in
// ---------------------------------------------------------------------------

/// Whether `req` is a write to a published upload target of this endpoint.
///
/// The one reading of that question: the operation that serves such a write
/// ([`UserImportCsvUpload::serves`]) and the refusal envelope the plane answers in
/// ([`UploadPlaneRefusals`]) ask it of the same request, so a request this plane SERVES and
/// a request it answers a refusal FOR cannot drift apart. The locator this service hands out
/// describes a `PUT` of exactly one path ([`super::user_import_csv_route`], which reads the
/// same route the locator is built from), so any other method and any other path is none of
/// this plane's business.
pub fn addresses_upload_target(req: &RtRequest) -> bool {
    req.method() == "PUT" && super::user_import_csv_route(req.uri()).is_some()
}

/// One refusal of a write to this plane, in the vocabulary the object store a pre-signed
/// upload target belongs to answers a refused write in.
#[derive(Debug)]
struct StoreRefusal {
    /// The HTTP status it carries.
    status: u16,
    /// The `<Code>` a client branches on.
    code: &'static str,
    /// The `<Message>` it shows.
    message: String,
}

/// The `<Code>` of a write whose address names no upload target this emulator holds, which
/// is the class an object store answers a key it does not hold with.
const NO_SUCH_KEY: &str = "NoSuchKey";

/// The `<Code>` of a write whose body is past a bound this plane holds, which is the class an
/// object store answers an upload larger than it accepts with.
const ENTITY_TOO_LARGE: &str = "EntityTooLarge";

/// The `<Code>` of a write whose body could not be read at all.
const INCOMPLETE_BODY: &str = "IncompleteBody";

/// The `<Code>` of a failure of this plane rather than of the request.
const INTERNAL_ERROR: &str = "InternalError";

/// The `<Code>` of a request this plane could not read as a write at all — a transport-level
/// failure the framework detects in front of it.
const INVALID_REQUEST: &str = "InvalidRequest";

/// The `<Code>` a caller it declines to serve, presenting a credential this emulator could
/// not resolve or none at all, is refused with, and the fixed sentence it carries.
const ACCESS_DENIED: (&str, &str) = ("AccessDenied", "Access Denied");

/// The `<Code>` a caller whose SIGNATURE did not verify under the secret of the credential it
/// presented is refused with, and the fixed sentence the signing layer words that one
/// condition with — it names the half of the credential pair that is wrong rather than
/// anything about the request, so it interpolates nothing.
const SIGNATURE_DOES_NOT_MATCH: (&str, &str) = (
    "SignatureDoesNotMatch",
    "The request signature we calculated does not match the signature you provided. Check \
     your key and signing method.",
);

/// The `<Code>` a request whose signing instant is outside the window this endpoint accepts
/// around its own clock is refused with, and its fixed sentence.
const REQUEST_TIME_TOO_SKEWED: (&str, &str) = (
    "RequestTimeTooSkewed",
    "The difference between the request time and the current time is too large.",
);

/// The `<Code>` a request whose SECURITY TOKEN is not one this emulator issued is refused
/// with, and its fixed sentence.
const INVALID_TOKEN: (&str, &str) = (
    "InvalidToken",
    "The provided token is malformed or otherwise invalid.",
);

/// The code the emulator's authentication layer reports for a signature that did not verify
/// under the secret of a credential that DID resolve.
const REPORTED_SIGNATURE_MISMATCH: &str = "SignatureDoesNotMatch";

/// The code it reports for a request whose signing instant is too far from this clock.
const REPORTED_CLOCK_SKEW: &str = "RequestTimeTooSkewed";

/// The code it reports for a security token that is not the one issued for the credential
/// presenting it.
const REPORTED_INVALID_SECURITY_TOKEN: &str = "InvalidClientTokenId";

/// The status every refusal of the CALLER carries, which is the status the framework's own
/// authentication channel renders them with.
const UNAUTHENTICATED_STATUS: u16 = 403;

/// The status a request this plane could not read as a write at all carries.
const UNREADABLE_REQUEST_STATUS: u16 = 400;

/// How the object store this plane stands in for states the framework-level refusal `error`:
/// the class it names and the fixed sentence that class carries, neither built from the
/// request.
///
/// The emulator's authentication layer has already decided WHICH condition refused the
/// caller — it is the code it reports — so each is restated in the class that store publishes
/// for it, and a verdict it words in some other way keeps the status and the words it came
/// with rather than being mapped to a class it is not.
fn store_refusal_of(error: &ProtocolError) -> StoreRefusal {
    let (status, (code, message)) = match error {
        ProtocolError::Unauthenticated { code, .. } => (
            UNAUTHENTICATED_STATUS,
            match *code {
                REPORTED_SIGNATURE_MISMATCH => SIGNATURE_DOES_NOT_MATCH,
                REPORTED_CLOCK_SKEW => REQUEST_TIME_TOO_SKEWED,
                REPORTED_INVALID_SECURITY_TOKEN => INVALID_TOKEN,
                // Every other verdict of that layer is a caller it declined to resolve: a
                // request presenting no credential this plane can read, one signed for
                // another service, and one whose window has closed.
                _ => ACCESS_DENIED,
            },
        ),
        // A transport-level failure the framework detected in front of this plane — a body
        // whose declared framing could not be decoded, say. The store's class for a request
        // it could not read as a write, under the framework's own account of what was wrong
        // with it.
        unreadable => {
            return StoreRefusal {
                status: UNREADABLE_REQUEST_STATUS,
                code: INVALID_REQUEST,
                message: unreadable.to_string(),
            }
        }
    };
    StoreRefusal {
        status,
        code,
        message: message.to_string(),
    }
}

/// The REST error document an object store answers a refused request with: the `<Error>`
/// root carrying the `<Code>` a client branches on, the `<Message>` it shows and the id of
/// the request it refused, under the XML media type such a document travels in.
///
/// Every value is output-encoded on the way into the document, through the one XML escape
/// this tree's response encoders use, so a sentence stating a submitted id cannot carry
/// markup into the body.
fn store_error(refused: &StoreRefusal) -> RtResponse {
    let escape = ::aws_smithy_schema_server::xml_escape;
    let request_id = store_request_id();
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Error><Code>{}</Code>\
         <Message>{}</Message><RequestId>{}</RequestId></Error>",
        escape(refused.code),
        escape(&refused.message),
        escape(&request_id),
    );
    let mut response = RtResponse::new(
        status(refused.status),
        ::aws_smithy_types::body::SdkBody::from(body),
    );
    let headers = response.headers_mut();
    headers.insert("content-type", STORE_ERROR_MEDIA_TYPE);
    if let Err(unwritable) = headers.try_insert(STORE_REQUEST_ID_HEADER, request_id) {
        ::tracing::info!(error = %unwritable, "the upload refusal names no request");
    }
    response
}

/// The media type a REST error document of an object store travels in.
const STORE_ERROR_MEDIA_TYPE: &str = "application/xml";

/// The header such a store names the request a response answers in, beside the `<RequestId>`
/// of the document itself.
const STORE_REQUEST_ID_HEADER: &str = "x-amz-request-id";

/// How many characters that id carries: the fixed width of an object store's own.
const STORE_REQUEST_ID_CHARS: usize = 16;

/// A fresh id naming ONE refused request — an opaque, fixed-width token of digits and
/// uppercase letters, which is all of such an id a client reads.
///
/// A per-request correlation value and not a secret: it is drawn from the same minted
/// randomness every other value of this service draws on ([`crate::state::new_uuid`]), so
/// nothing here is a hand-rolled generator, and it is derived from nothing about the request.
fn store_request_id() -> String {
    crate::state::new_uuid()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|digit| digit.to_ascii_uppercase())
        .take(STORE_REQUEST_ID_CHARS)
        .collect()
}

/// This service's model-derived half with every framework-level refusal of a write to a
/// published upload target answered in that plane's own envelope ([`store_error`]).
///
/// The write is served as an operation precisely so that the router VERIFIES the pre-signed
/// URL's signature before anything is stored (see the module docs), and that verdict is
/// reached before any operation runs: the router renders it through the service's
/// DEFINITION. So this is where the plane's envelope has to be chosen for it — the
/// `override_refusal` seam is handed the structural refusal alone and can choose only the
/// words, never the document they are stated in.
///
/// Identity, the routing table, the protocol and every other rendering come from the wrapped
/// definition untouched: a request that addresses no upload target is answered exactly as it
/// was before. Generic over that definition rather than over an engine, so this names no
/// generated type.
pub struct UploadPlaneRefusals<D> {
    inner: D,
}

impl<D: ErasedServiceDefinition> UploadPlaneRefusals<D> {
    /// Wrap `inner`, answering a refusal of this plane in the plane's own envelope.
    pub fn new(inner: D) -> Self {
        Self { inner }
    }
}

impl<D: ErasedServiceDefinition> ErasedServiceDefinition for UploadPlaneRefusals<D> {
    fn identity(&self) -> &ServiceIdentity {
        self.inner.identity()
    }

    fn protocol(&self) -> &dyn ServerHttpProtocol {
        self.inner.protocol()
    }

    fn routing_table(&self) -> &OperationRoutingTable {
        self.inner.routing_table()
    }

    fn routing_error_response(&self, req: &RtRequest) -> RtResponse {
        // Not this plane's: a write to a published upload target always names the operation
        // that serves it (`EmulatedService::override_operation`), so a request reaching the
        // routing failure named no route of this endpoint at all.
        self.inner.routing_error_response(req)
    }

    fn framework_error_response(&self, error: ProtocolError, req: &RtRequest) -> RtResponse {
        if addresses_upload_target(req) {
            return store_error(&store_refusal_of(&error));
        }
        self.inner.framework_error_response(error, req)
    }

    fn refusal_response(
        &self,
        error: ProtocolError,
        chosen: Option<Refused>,
        req: &RtRequest,
    ) -> RtResponse {
        if addresses_upload_target(req) {
            // The words a refusal of THIS plane carries are the store's own for the class
            // the authentication layer named, so a wording chosen for this service's JSON
            // envelope is not stated in an XML document that has no place for it.
            return store_error(&store_refusal_of(&error));
        }
        self.inner.refusal_response(error, chosen, req)
    }

    fn wire_protocol(&self, req: &RtRequest) -> WireProtocol<'_> {
        self.inner.wire_protocol(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every verdict the emulator's authentication layer can report for a write to this
    /// plane, and the transport failures the framework can report in front of it, are each
    /// stated in the class the object store publishes for that condition, with that class's
    /// own sentence — so a client branching on `<Code>` reads the condition rather than one
    /// collapsed denial.
    ///
    /// The rows span the layer's whole vocabulary: a signature that did not verify, a signing
    /// instant outside the accepted window, a security token that resolved to nothing, every
    /// other verdict of that layer, and a request it could not read as a write at all.
    #[test]
    fn each_refusal_of_the_plane_is_stated_in_the_stores_own_class() {
        let rows: [(&str, ProtocolError, u16, &str, &str); 5] = [
            (
                "a signature that did not verify",
                ProtocolError::Unauthenticated {
                    code: REPORTED_SIGNATURE_MISMATCH,
                    message: "the layer's own wording",
                },
                403,
                SIGNATURE_DOES_NOT_MATCH.0,
                SIGNATURE_DOES_NOT_MATCH.1,
            ),
            (
                "a signing instant outside the accepted window",
                ProtocolError::Unauthenticated {
                    code: REPORTED_CLOCK_SKEW,
                    message: "the layer's own wording",
                },
                403,
                REQUEST_TIME_TOO_SKEWED.0,
                REQUEST_TIME_TOO_SKEWED.1,
            ),
            (
                "a security token that resolved to no session",
                ProtocolError::Unauthenticated {
                    code: REPORTED_INVALID_SECURITY_TOKEN,
                    message: "the layer's own wording",
                },
                403,
                INVALID_TOKEN.0,
                INVALID_TOKEN.1,
            ),
            (
                "a caller the layer resolved nothing for",
                ProtocolError::Unauthenticated {
                    code: "AccessDenied",
                    message: "the layer's own wording",
                },
                403,
                ACCESS_DENIED.0,
                ACCESS_DENIED.1,
            ),
            (
                "a body whose declared framing could not be read",
                ProtocolError::Malformed("the aws-chunked body ended early".to_string()),
                400,
                INVALID_REQUEST,
                "malformed request: the aws-chunked body ended early",
            ),
        ];
        for (case, error, status, code, message) in rows {
            let stated = store_refusal_of(&error);
            assert_eq!(
                (stated.status, stated.code, stated.message.as_str()),
                (status, code, message),
                "case {case:?}: expected HTTP {status} <Code>{code}</Code> {message:?}, got \
                 {stated:?}"
            );
        }
    }

    /// The id a refusal names its request by has the form such a store's own has: a token of
    /// exactly [`STORE_REQUEST_ID_CHARS`] digits and uppercase letters, and a fresh one per
    /// refusal, because an id "uniquely identifies the request".
    #[test]
    fn each_refusal_names_its_own_request_by_a_fixed_width_token() {
        let minted: Vec<String> = (0..8).map(|_| store_request_id()).collect();
        for id in &minted {
            assert_eq!(
                id.chars().count(),
                STORE_REQUEST_ID_CHARS,
                "the id {id:?} carries {STORE_REQUEST_ID_CHARS} characters"
            );
            assert!(
                id.chars()
                    .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase()),
                "the id {id:?} is written in digits and uppercase letters"
            );
        }
        let mut distinct = minted.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(
            distinct.len(),
            minted.len(),
            "each id names one request, got {minted:?}"
        );
    }
}
