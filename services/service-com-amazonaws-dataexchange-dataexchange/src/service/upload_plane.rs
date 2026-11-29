// SPDX-License-Identifier: CC0-1.0

//! Serves the uploads `CreateJob` announces presigned URLs for.
//!
//! A job that takes its content from an upload is created with a URL to PUT that content
//! to (`Details.ImportAssetFromSignedUrl.SignedUrl`,
//! `Details.ImportAssetFromApiGatewayApi.ApiSpecificationUploadUrl`). AWS answers an
//! Amazon S3 presigned URL there, whose query credential Amazon S3 verifies; this
//! emulator has no object store, so the URL is signed for the emulator's own base URL by
//! the framework's signer (`crate::ops::create_job`'s `UploadAddress`) and this plane
//! answers the PUT.
//!
//! WHAT AUTHORIZES THE WRITE is the URL itself. A presigned URL carries its own
//! authorization in its query and is unguessable, so holding it IS the authority it
//! confers — and this plane admits a request only when it presents the authenticator the
//! create call minted for that upload: `crate::state::upload_authenticator` reads it off
//! the request target, and
//! `crate::state::ComAmazonawsDataexchangeDataexchangeState::record_upload` checks it
//! against the one stored with the upload before it writes anything. A request that
//! presents none, or another upload's, is answered exactly as one addressing an upload
//! that does not exist, so the path alone is never authority to write and an
//! unauthorized PUT is not distinguishable from a nonexistent one.
//!
//! The model binds no operation to those paths — an upload is not an API call, it is the
//! location the API points at — so the plane is reached through
//! [`smithy_server_runtime::Service::override_routing_error`], which the router reaches
//! for a request naming no modelled operation. The bytes are then stored as the content
//! of the job whose URL it is, after judging them: a window the create call has already
//! announced the end of is an expired request, and bytes that are not the ones the job's
//! declared MD5 describes are refused — HTTP's own `Content-MD5`, if the client sent one,
//! is checked against the same digest. The job's own execution then reads those bytes
//! (`crate::ops::start_job`).

use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use aws_smithy_types::body::SdkBody;

/// The one method an upload URL serves: a presigned upload target takes the bytes by
/// `PUT`, which is also the method the create call's own documentation sends a client
/// to it with, and the method its URL is signed for.
const UPLOAD_METHOD: &str = "PUT";

/// The integrity header HTTP itself defines over a request body, which a client
/// uploading to a presigned target sends the content's Base64 MD5 in.
const CONTENT_MD5_HEADER: &str = "content-md5";

/// How many bytes an MD5 digest is, so a `Content-MD5` of another width is refused as
/// not being a digest rather than compared.
const MD5_DIGEST_BYTES: usize = 16;

/// The sentence for a `Content-MD5` that is not a Base64 128-bit digest at all.
const INVALID_DIGEST_MESSAGE: &str =
    "The Content-MD5 or checksum value that you specified is not valid.";

/// The sentence for bytes that are not the ones the declared digest describes —
/// whether the digest came in the request's own `Content-MD5` or was the one the job's
/// creation declared, because both are statements about these bytes.
const BAD_DIGEST_MESSAGE: &str = "The Content-MD5 you specified did not match what we received.";

/// The sentence for an upload to a URL whose announced window has closed.
const EXPIRED_MESSAGE: &str = "Request has expired";

/// The sentence for a path that is not an upload URL this service handed out — which is
/// also the answer to a request that presents no authority to write to one, so the two
/// are indistinguishable to a caller.
const NO_SUCH_UPLOAD_MESSAGE: &str =
    "The requested path is not an upload URL this service published";

/// The sentence for a request whose body this plane cannot read as bytes at all — a
/// streaming body the transport cannot replay. Such a request has uploaded nothing, so
/// it is refused rather than stored as empty content.
const UNREADABLE_BODY_MESSAGE: &str =
    "The upload body could not be read; send the content as a complete request body";

/// The sentence for a body larger than one upload retains
/// ([`crate::state::MAX_UPLOAD_BYTES`]).
const TOO_LARGE_MESSAGE: &str = "The uploaded content is larger than this emulator retains";

/// The sentence for a store already holding as much content as it retains
/// ([`crate::state::MAX_CONTENT_BYTES`]).
const STORE_FULL_MESSAGE: &str =
    "This emulator is already retaining as many content bytes as it holds";

/// Serves one PUT to a published upload URL.
///
/// Owns the shared engine, as an operation does, because the bytes it stores are the
/// content of a stored job: nothing is held beside the job store, so an upload and a
/// read of the same job cannot disagree about what the job holds.
pub(super) struct UploadPlane<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> UploadPlane<Eng> {
    /// Build the plane from the shared engine, as the service's operations are built.
    pub(super) fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }

    /// Serve one request to a published upload URL, or `None` when the request addresses
    /// no path this service publishes uploads at.
    ///
    /// Every method of such a path is served here, not only the one that is accepted: a
    /// published path states which methods it serves rather than appearing absent.
    pub(super) fn serve(&self, req: &RtRequest) -> Option<RtResponse> {
        let target = crate::state::parse_upload_path(::service_common::request_path(req.uri()))?;
        let presented = crate::state::upload_authenticator(req.uri()).unwrap_or_default();
        Some(self.put(req, &target, &presented))
    }

    /// Store the bytes one PUT carried as the content of the job whose URL it is.
    ///
    /// An upload is a WRITE — that is what the URL was handed out for — and a second
    /// upload to the same URL replaces the first: a PUT is idempotent.
    ///
    /// The decision is made in this order: the method; the integrity value HTTP itself
    /// defines over the body, when the client sent one; and then the store, which judges
    /// the authenticator the request presented and the upload against the job that
    /// published it (see
    /// [`crate::state::ComAmazonawsDataexchangeDataexchangeState::record_upload`]).
    fn put(
        &self,
        req: &RtRequest,
        target: &crate::state::UploadTarget,
        presented: &str,
    ) -> RtResponse {
        if req.method() != UPLOAD_METHOD {
            return method_not_allowed();
        }
        // The authority to write here is the authenticator the announced URL carries, so
        // a request presenting none is answered as one addressing an upload that does not
        // exist, before the store is consulted or the body is read at all. The store
        // checks the value it did present against the one it minted
        // (`crate::state::...::record_upload`); this is the gate that keeps a request
        // presenting nothing from reaching it.
        if presented.is_empty() {
            return upload_error(404, "NotFound", NO_SUCH_UPLOAD_MESSAGE);
        }
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return upload_error(
                500,
                "InternalServerException",
                "the dataexchange store is unavailable",
            );
        };
        let Some(body) = req.body().bytes() else {
            // A body the transport cannot hand over as bytes is not an empty upload: it
            // is one this plane cannot judge. Treating it as empty would store no bytes
            // under a `200`, or refuse it for a digest it never computed over the
            // caller's content.
            return upload_error(400, "InvalidRequest", UNREADABLE_BODY_MESSAGE);
        };
        if body.len() > crate::state::MAX_UPLOAD_BYTES {
            return upload_error(413, "RequestEntityTooLarge", TOO_LARGE_MESSAGE);
        }
        let digest = crate::state::content_md5(body);
        if let Some(declared) = req.headers().get(CONTENT_MD5_HEADER) {
            // A value that is not a Base64 128-bit digest at all cannot be the digest
            // of anything, so it is refused before any comparison; one that is a digest
            // but not this body's is the mismatch. The comparison is between digests,
            // not between texts, so an equal digest written with different padding is
            // still equal.
            match ::aws_smithy_types::base64::decode(declared.trim()) {
                Ok(decoded) if decoded.len() == MD5_DIGEST_BYTES => {
                    if ::aws_smithy_types::base64::encode(&decoded) != digest {
                        return upload_error(400, "BadDigest", BAD_DIGEST_MESSAGE);
                    }
                }
                _ => return upload_error(400, "InvalidDigest", INVALID_DIGEST_MESSAGE),
            }
        }

        let mut store = state.lock();
        match store.record_upload(target, presented, &digest, body.to_vec(), crate::state::now()) {
            crate::state::UploadOutcome::Stored => stored_response(body),
            crate::state::UploadOutcome::NoSuchUpload => {
                upload_error(404, "NotFound", NO_SUCH_UPLOAD_MESSAGE)
            }
            crate::state::UploadOutcome::Expired => {
                upload_error(403, "AccessDenied", EXPIRED_MESSAGE)
            }
            crate::state::UploadOutcome::DigestMismatch => {
                upload_error(400, "BadDigest", BAD_DIGEST_MESSAGE)
            }
            crate::state::UploadOutcome::StoreFull => {
                upload_error(507, "InsufficientStorage", STORE_FULL_MESSAGE)
            }
        }
    }
}

/// The refusal the upload plane answers a method it does not serve with. RFC 9110
/// requires a `405` to state which methods the target does support, so the refusal
/// names it in the `Allow` header as well as in its message.
fn method_not_allowed() -> RtResponse {
    let mut response = upload_error(405, "MethodNotAllowed", "An upload URL is served by PUT");
    response.headers_mut().insert("allow", UPLOAD_METHOD);
    response
}

/// The answer to an upload that was stored: the status a presigned upload target
/// answers, with the stored content's own entity tag and no body.
fn stored_response(content: &[u8]) -> RtResponse {
    let mut response = RtResponse::new(status(200), SdkBody::empty());
    response
        .headers_mut()
        .insert("etag", crate::state::content_etag(content));
    response.headers_mut().insert("content-length", "0");
    response
}

/// One upload-plane error response: the status, the code in `x-amzn-errortype`, and a
/// JSON body carrying the reason.
///
/// The upload plane is plain HTTPS rather than a modelled operation, so it answers in
/// its own small envelope instead of this service's restJson1 one. The message is built
/// from constants, never from the request.
fn upload_error(status_code: u16, code: &str, message: &str) -> RtResponse {
    let body = ::serde_json::json!({ "message": message, "code": code }).to_string();
    let mut response = RtResponse::new(status(status_code), SdkBody::from(body));
    response
        .headers_mut()
        .insert("content-type", "application/json");
    response
        .headers_mut()
        .insert("x-amzn-errortype", code.to_string());
    response
}

/// A status this plane answers with. Every call site passes a constant of this module,
/// so the conversion cannot fail.
fn status(code: u16) -> StatusCode {
    StatusCode::try_from(code).expect("the upload plane's statuses are valid constants")
}

#[cfg(test)]
mod tests {
    /// RULE: the authenticator a request presents is the signature of the presigned URL
    /// it is following, read off the request target — and a target carrying no signature
    /// presents none.
    #[test]
    fn the_presented_authenticator_is_the_urls_own_signature() {
        // The rows span what the rule generalises over: where the field sits among the
        // others, a whole minted URL versus the request target alone, a field whose name
        // only resembles it, an empty value, and a target with no query at all.
        let rows = [
            (
                "a minted URL, as the signer writes it",
                "https://emulator.invalid/v1/jobs/j/asset?X-Amz-Algorithm=AWS4-HMAC-SHA256\
                 &X-Amz-Credential=AKID%2Fscope&X-Amz-Date=20240101T000000Z&X-Amz-Expires=3600\
                 &X-Amz-SignedHeaders=host&X-Amz-Signature=deadbeef",
                Some("deadbeef"),
            ),
            (
                "the request target alone, the signature first",
                "/v1/jobs/j/asset?X-Amz-Signature=abc123&X-Amz-Credential=AKID%2Fscope",
                Some("abc123"),
            ),
            (
                "a field whose name only resembles it",
                "/v1/jobs/j/asset?X-Amz-SignatureVersion=4",
                None,
            ),
            ("an empty signature", "/v1/jobs/j/asset?X-Amz-Signature=", None),
            ("no query at all", "/v1/jobs/j/asset", None),
        ];
        for (case, target, expected) in rows {
            let presented = crate::state::upload_authenticator(target);
            assert_eq!(
                presented.as_deref(),
                expected,
                "case {case:?}: expected {expected:?}, got {presented:?}"
            );
        }
    }
}
