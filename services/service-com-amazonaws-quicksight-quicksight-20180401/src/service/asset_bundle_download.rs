// SPDX-License-Identifier: CC0-1.0

//! Serves an export job's asset bundle at the pre-signed URL `DescribeAssetBundleExportJob`
//! hands out for it, and the file an import job was started from at the one
//! `DescribeAssetBundleImportJob` hands out.
//!
//! The model documents the export's read as reporting a `DownloadUrl` "that contains the
//! exported assets", and the import's as reporting, for a job given the bytes of a file, "an
//! HTTPS download URL for the provided asset bundle". The location this emulator keeps both
//! of those files at is this emulator itself: the read signs a URL addressing the path the
//! state module gives that file ([`crate::state::asset_bundle_path`],
//! [`crate::state::asset_bundle_import_source_path`]), so the URL leads back here and
//! verifies, and this route answers a `GET` on that address with the bytes the job holds.
//!
//! The model binds no operation to those paths — a bundle is not an API call, it is the
//! artifact the API points at — so the route is claimed through
//! [`smithy_server_runtime::Service::override_operation`] rather than through the generated
//! routing table. The service's own front door is unchanged and still admits the request:
//! the URL the read signs is a SigV4 query-presigned request, so its credential scope names
//! this service and `can_handle` resolves it exactly as it resolves a signed API call — a
//! fetch carrying no credential reaches no route here.
//!
//! Admission to this route is narrower still: only a `GET` carrying the SigV4 query
//! authentication of a pre-signed request is claimed ([`is_presigned`]), and the framework's
//! own request authentication VERIFIES that material — the signature over this method, this
//! path and this query, and the expiry window the signer wrote — before any route runs, so a
//! tampered, retargeted or expired URL is refused there and never reaches this code. WHICH
//! bundle the address reaches is then decided by the stored jobs, so an address naming a job
//! this store no longer holds, or one that has not reached the status in which its bundle is
//! ready, reaches no bundle.
//!
//! It only READS: a download neither records nor settles anything beyond the status
//! transitions the clock already owed the stored jobs.

use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use aws_smithy_types::body::SdkBody;
use smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Service};

/// The method a bundle is fetched on, which is the method its address was signed for.
const DOWNLOAD_METHOD: &str = "GET";

/// The media type the one answer of this route that is not a bundle is served as.
const PLAIN_MEDIA_TYPE: &str = "text/plain; charset=utf-8";

/// What this route answers an address that names no bundle this emulator holds: a
/// pre-signed download URL is fetched by a plain HTTP client rather than by an AWS SDK, so
/// the answer is the status itself with a one-line reason, and no API error envelope.
const NO_BUNDLE: &str = "no asset bundle at this location\n";

/// Serves the download of one job's asset bundle: the bundle an export job assembled, or the
/// file an import job was started from.
///
/// Owns the shared engine, as an operation does, because the bundle it serves is the one the
/// stored job carries: nothing is held beside the jobs, so a download and a read of the same
/// job cannot disagree about what that job's file is.
pub struct AssetBundleDownloadRoute<Eng> {
    engine: Arc<Eng>,
}

/// Which job's file one address reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetBundleFile {
    /// The bundle the export job `(account, job id)` assembled.
    Export(String, String),
    /// The file the import job `(account, job id)` was started from.
    ImportSource(String, String),
}

impl<Eng: Send + Sync + 'static> AssetBundleDownloadRoute<Eng> {
    /// Build the route from the shared engine, as this service's operations are built.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }

    /// The job whose file `req` asks for — which kind of job, its account and its id — or
    /// `None` when the request is not a download this route serves.
    ///
    /// Two things make it one: the path, read back by the same rule each address is built
    /// from ([`crate::state::asset_bundle_address`],
    /// [`crate::state::asset_bundle_import_source_address`]), and the SigV4 query
    /// authentication of a pre-signed request ([`is_presigned`]) — which the framework has
    /// already verified by the time this runs. Whether a job is HELD at that address is not
    /// decided here but where the jobs are (see [`Self::stored_bundle`]), so an address for a
    /// job this store has dropped is answered exactly as one naming a job that never existed.
    pub fn claims(&self, req: &RtRequest) -> Option<AssetBundleFile> {
        if req.method() != DOWNLOAD_METHOD || !is_presigned(req.uri()) {
            return None;
        }
        let path = service_common::request_path(req.uri());
        if let Some((aws_account_id, job_id)) = crate::state::asset_bundle_address(path) {
            return Some(AssetBundleFile::Export(aws_account_id, job_id));
        }
        crate::state::asset_bundle_import_source_address(path)
            .map(|(aws_account_id, job_id)| AssetBundleFile::ImportSource(aws_account_id, job_id))
    }

    /// The bytes the address `file` reaches and their media type, or `None` when this store
    /// serves nothing there: it holds no job under that id — one it never recorded, or one it
    /// no longer keeps — or the job holds no file to serve.
    ///
    /// An export job's bundle is served only once that job has reached the status in which it
    /// is ready, read as of now, so a bundle is downloadable here exactly when
    /// `DescribeAssetBundleExportJob` reports an address for it. An import job's own file was
    /// given to it by the call that started it, so it is served from that instant on — which
    /// is likewise exactly when `DescribeAssetBundleImportJob` reports an address for it.
    fn stored_bundle(&self, file: &AssetBundleFile) -> Option<(&'static str, ::bytes::Bytes)> {
        let state = crate::state::service_state(&*self.engine)?;
        let store = state.lock();
        match file {
            AssetBundleFile::Export(aws_account_id, job_id) => {
                let record = store.asset_bundle_export_job(aws_account_id, job_id)?;
                // The bytes are refcounted, so what is taken out of the critical section is a
                // handle on the job's own bundle rather than a copy of it.
                record
                    .downloadable_at(std::time::SystemTime::now())
                    .then(|| (record.bundle_media_type(), record.bundle.clone()))
            }
            AssetBundleFile::ImportSource(aws_account_id, job_id) => store
                .asset_bundle_import_source_bytes(aws_account_id, job_id)
                .map(|bundle| (crate::state::ASSET_BUNDLE_ARCHIVE_MEDIA_TYPE, bundle)),
        }
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for AssetBundleDownloadRoute<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        _ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        // The context is not consulted, because a PRE-SIGNED fetch carries no caller
        // identity for it to hold: what the framework verified before this route ran is a
        // signature over this method, this path and this query. WHICH bundle the address
        // reaches is decided by the stored jobs alone.
        let answer = match self.claims(req) {
            Some(file) => match self.stored_bundle(&file) {
                Some((media_type, bundle)) => download_response(200, media_type, bundle),
                None => download_response(
                    404,
                    PLAIN_MEDIA_TYPE,
                    ::bytes::Bytes::from_static(NO_BUNDLE.as_bytes()),
                ),
            },
            // Unreachable through an `override_operation` that hands this route only the
            // requests it claims; answered as the framework answers a request that named no
            // operation rather than guessed at.
            None => svc.definition().routing_error_response(req),
        };
        Box::pin(async move { answer })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // `None` keeps the framework's own decision for this service: the URL this route
        // serves is SigV4 query-signed, and nothing here may weaken that.
        None
    }
}

/// One download response: the bytes, their media type and their length.
fn download_response(status: u16, media_type: &str, body: ::bytes::Bytes) -> RtResponse {
    let length = body.len();
    let mut response = RtResponse::new(download_status(status), SdkBody::from(body));
    response
        .headers_mut()
        .insert("content-type", media_type.to_string());
    response
        .headers_mut()
        .insert("content-length", length.to_string());
    response
}

/// A status this route answers with. Every call site passes a constant, so the conversion
/// cannot fail.
fn download_status(code: u16) -> StatusCode {
    StatusCode::try_from(code).expect("an asset bundle download answers constant statuses")
}

/// Whether `uri` carries the SigV4 query authentication of a pre-signed request: the
/// algorithm, the credential scope and the signature
/// [`smithy_server_runtime::UrlSigner`] puts on a URL it signs.
///
/// Presence is all this reads, and all it has to: the framework's own request authentication
/// is what VERIFIES such a request before any route runs — the signature over the method,
/// the path and the query, and the `X-Amz-Expires` window the signer wrote, a URL past which
/// is refused. What this test adds is that nothing which is not a pre-signed request is
/// served from these paths at all, so a bundle's only address is a URL this service signed
/// for it.
fn is_presigned(uri: &str) -> bool {
    const PRESIGNED_FIELDS: [&str; 3] = ["X-Amz-Algorithm", "X-Amz-Credential", "X-Amz-Signature"];
    let query = uri.split_once('?').map(|(_, query)| query).unwrap_or("");
    PRESIGNED_FIELDS.iter().all(|field| {
        query.split('&').any(|pair| {
            pair.split_once('=')
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case(field))
        })
    })
}
