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

use super::*;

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
        req.method() == "PUT" && super::user_import_csv_route(req.uri()).is_some()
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
            return upload_refusal(404, NO_SUCH_UPLOAD_TARGET.to_string());
        };
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return upload_refusal(500, STORE_UNAVAILABLE.to_string());
        };
        let Some(body) = req.body().bytes() else {
            return upload_refusal(400, UNREADABLE_UPLOAD.to_string());
        };
        if body.len() > crate::state::MAX_USER_IMPORT_CSV_BYTES {
            return upload_refusal(400, crate::state::csv_upload_too_large_message());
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
            return upload_refusal(404, crate::state::import_job_not_found_message(job_id));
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
            return upload_refusal(400, crate::state::pool_csv_retention_exceeded_message());
        }
        let Some(job) = pool.user_import_jobs.get_mut(job_id) else {
            return upload_refusal(404, crate::state::import_job_not_found_message(job_id));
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

/// A refused write, in the small JSON envelope this non-modelled path answers in: the
/// status and the sentence stating what was refused. This path is not a modelled operation,
/// so it answers in neither this service's `awsJson1_1` error envelope nor an operation's.
///
/// A refusal whose envelope could not be rendered at all stays a FAILURE — it answers the
/// server fault with no body rather than the success a stored upload answers with, so
/// nothing a client reads says the file landed when it did not.
fn upload_refusal(code: u16, message: String) -> RtResponse {
    let body = ::serde_json::json!({ "message": message }).to_string();
    super::json_response(code, &body)
        .unwrap_or_else(|| RtResponse::new(status(500), ::aws_smithy_types::body::SdkBody::empty()))
}

/// `code` as a status. The three literals this module answers with are valid HTTP statuses,
/// so the expectation cannot be provoked by them.
fn status(code: u16) -> ::aws_smithy_runtime_api::http::StatusCode {
    ::aws_smithy_runtime_api::http::StatusCode::try_from(code).expect("a status of this module")
}
