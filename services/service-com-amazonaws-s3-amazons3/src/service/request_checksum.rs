// SPDX-License-Identifier: CC0-1.0

//! The integrity value a request declares over ITS OWN PAYLOAD, and what a value that does
//! not describe that payload earns.
//!
//! # The rule
//!
//! An operation whose model carries `httpChecksum { requestAlgorithmMember }`
//! (`smithy_query(query="operation",operation="DeleteObjects")` reports it, and so does every
//! operation of [`REQUEST_CHECKSUM_OPERATIONS`]) takes the client's digest OF THE REQUEST
//! PAYLOAD: `x-amz-sdk-checksum-algorithm` names the algorithm, the value arrives in that
//! algorithm's own `x-amz-checksum-*` header or in the trailer a framed body declares, and
//! `Content-MD5` carries the same statement as the integrity check HTTP itself defines over a
//! body. So, for exactly those operations:
//!
//! * a declared value that is not the digest of the payload received says the bytes are not
//!   the bytes the client hashed, which is the `BadDigest` every declared checksum of this
//!   service that does not describe its bytes earns
//!   ([`crate::state::verify_declared_integrity`] holds that one comparison), and
//! * a request that NAMES an algorithm and supplies no value for it declares a check it
//!   never sent — "when you send this header, there must be a corresponding
//!   `x-amz-checksum` or `x-amz-trailer` header sent. Otherwise, Amazon S3 fails the request
//!   with the HTTP status code 400 Bad Request" (`PutObjectRequest$ChecksumAlgorithm`, and
//!   the same sentence on every operation that binds the member).
//!
//! Either way the request is refused before any handler runs, so nothing is deleted, stored,
//! restored or configured: a checksum is the only corruption signal a request body has, and a
//! batch delete or a restore carried out on bytes the client did not hash is exactly the
//! silent loss it exists to prevent.
//!
//! # Why a service seam
//!
//! Three of those operations bind the ten `Checksum*` members themselves — `PutObject`,
//! `UploadPart` and `PutObjectAnnotation` ([`CHECKSUM_VALUES_BOUND_TO_MEMBERS`]) — so their
//! handlers are handed the declared value beside the payload and compare the two there. For
//! every OTHER operation the model binds no such member: the value arrives on a header no
//! input carries, and the payload is a document the codec has already turned into a
//! structure by the time a handler runs. The one seam this service is handed the whole
//! request — headers and body together — is its routing seam
//! ([`super::EmulatedService::override_operation`]), which is where the request is judged and
//! the refusal below routed in place of the operation the address names, exactly as the
//! framing and trailer refusals of a streamed body are ([`super::chunked_upload`]).
//!
//! The framing is already decoded by then (the core strips `aws-chunked` before any operation
//! is reached), so the body this reads is the PAYLOAD the client hashed, whichever way it was
//! transferred.
//!
//! # The scope of this module
//!
//! What a request DECLARED, and nothing else. Whether an operation the model also marks
//! `requestChecksumRequired` may be served having declared NO integrity value at all is a
//! different question about a request that carries none of these headers, and no rule here
//! answers it: a request that declares nothing is handed to the operation it addressed exactly
//! as before.

use ::std::cell::RefCell;

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema_server::protocol::ServerProtocol;
use ::smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Service};

use super::wire::UnwrappedXmlRestXml;

/// The routing key the refusal below is held in the service's own table under — a key the
/// model's protocol never resolves, so no modelled request can reach it by name.
pub const REFUSE_REQUEST_CHECKSUM: &str = "@refuse-request-checksum";

/// The header a request names the algorithm of its request checksum in: the one every
/// `ChecksumAlgorithm` member that is an `httpChecksum` request-algorithm member binds
/// (`smithy_query(query="operation",operation="DeleteObjects,RestoreObject,PutObjectRetention")`
/// reports `ChecksumAlgorithm: {httpHeader: "x-amz-sdk-checksum-algorithm"}` on each).
///
/// Not the `x-amz-checksum-algorithm` the two copies and the multipart initiation bind: those
/// name the algorithm of an OBJECT's checksum and carry no request-payload checksum at all,
/// which is why neither operation is in [`REQUEST_CHECKSUM_OPERATIONS`].
const SDK_CHECKSUM_ALGORITHM_HEADER: &str = "x-amz-sdk-checksum-algorithm";

/// The header the integrity check HTTP itself defines over a body arrives on.
const CONTENT_MD5_HEADER: &str = "content-md5";

/// Every operation of this model whose `x-amz-checksum-*` / `Content-MD5` value describes the
/// REQUEST PAYLOAD — the ones the model marks `httpChecksum { requestAlgorithmMember:
/// ChecksumAlgorithm }`, whether or not it also marks `requestChecksumRequired` (which says a
/// value has to be THERE, a condition this module does not judge — see its header).
///
/// Read off the model operation by operation
/// (`smithy_query(query="operation",operation="<Operation>",
/// model_path="services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json")`
/// reports the trait for each of these and for no other operation of the service): a
/// catalogue rather than a reading of the request, because the SAME header means something
/// else on an operation the trait does not mark — `CompleteMultipartUpload` carries the
/// completed OBJECT's checksum in `x-amz-checksum-*` and the two copies the algorithm an
/// object is to be stored under, neither of which is a digest of the request body.
pub const REQUEST_CHECKSUM_OPERATIONS: [&str; 32] = [
    "CreateBucketMetadataConfiguration",
    "CreateBucketMetadataTableConfiguration",
    "DeleteObjects",
    "PutBucketAbac",
    "PutBucketAccelerateConfiguration",
    "PutBucketAcl",
    "PutBucketCors",
    "PutBucketDefaultStorageClass",
    "PutBucketEncryption",
    "PutBucketLifecycleConfiguration",
    "PutBucketLogging",
    "PutBucketOwnershipControls",
    "PutBucketPolicy",
    "PutBucketReplication",
    "PutBucketRequestPayment",
    "PutBucketTagging",
    "PutBucketVersioning",
    "PutBucketWebsite",
    "PutObject",
    "PutObjectAcl",
    "PutObjectAnnotation",
    "PutObjectLegalHold",
    "PutObjectLockConfiguration",
    "PutObjectRetention",
    "PutObjectTagging",
    "PutPublicAccessBlock",
    "RestoreObject",
    "UpdateBucketMetadataAnnotationTableConfiguration",
    "UpdateBucketMetadataInventoryTableConfiguration",
    "UpdateBucketMetadataJournalTableConfiguration",
    "UpdateObjectEncryption",
    "UploadPart",
];

/// The operations of [`REQUEST_CHECKSUM_OPERATIONS`] whose model binds the ten `Checksum*`
/// members and the `Content-MD5` of the payload as INPUT MEMBERS, so the handler that stores
/// the payload is handed the declared value and compares it there
/// (`crate::state::verify_declared_integrity`, the same comparison this module makes).
///
/// Their VALUES are therefore not compared here — one request is judged once — while the
/// algorithm they declare is, because that condition is a property of the request's headers
/// alone and holds for every operation the trait marks.
pub const CHECKSUM_VALUES_BOUND_TO_MEMBERS: [&str; 3] =
    ["PutObject", "PutObjectAnnotation", "UploadPart"];

/// Whether `req` declares any request-payload integrity value at all — a `Content-MD5`, an
/// `x-amz-checksum-*` digest, or the algorithm of one.
///
/// The cheap question, asked first for every request this service serves: a request that
/// declares none has nothing to be held to, so neither the operation it addresses nor its
/// body is read ([`super::EmulatedService::override_operation`] asks this before resolving
/// either).
pub(super) fn declares_an_integrity_value(req: &RtRequest) -> bool {
    let prefix = crate::state::CHECKSUM_HEADER_PREFIX;
    req.headers().iter().any(|(name, _)| {
        name.eq_ignore_ascii_case(CONTENT_MD5_HEADER)
            || name.eq_ignore_ascii_case(SDK_CHECKSUM_ALGORITHM_HEADER)
            // `get` rather than a slice: the name is caller text, and a prefix taken by
            // index would be a panic on any value that is not the ASCII it is expected to
            // be. The family's other two headers (`-mode`, `-type`) match it too, which
            // costs one operation lookup and no judgement: neither carries a value this
            // module reads.
            || name
                .get(..prefix.len())
                .is_some_and(|candidate| candidate.eq_ignore_ascii_case(prefix))
    })
}

/// Why the integrity value `req` declared cannot be accepted when it addressed `operation`,
/// or `None` when the request may be served.
///
/// `None` for every operation the model does not mark with the request-checksum trait
/// ([`REQUEST_CHECKSUM_OPERATIONS`]): on such an operation these headers say nothing about
/// the request body, so no judgement of them would be a true statement.
///
/// The one reading of a request this module makes: a rejection it answers is REMEMBERED for
/// the length of that request ([`remember`]) and rendered from the note
/// ([`RefuseRequestChecksum`]), so the answer a caller gets is the verdict this reading
/// reached and the payload is digested once.
pub(super) fn refusal_of(
    operation: &str,
    req: &RtRequest,
) -> Option<crate::state::IntegrityRejection> {
    if !REQUEST_CHECKSUM_OPERATIONS.contains(&operation) {
        return None;
    }
    let rejection = rejection(
        req,
        !CHECKSUM_VALUES_BOUND_TO_MEMBERS.contains(&operation),
    );
    remember(rejection.clone());
    rejection
}

thread_local! {
    /// Why the integrity value of the request this thread is serving cannot be accepted, or
    /// `None` for a request whose declared value describes its payload — which is every
    /// request that declares none.
    ///
    /// Not state: a request-scoped note under the discipline its sibling keeps
    /// (`super::chunked_upload`), and here it is written in the one place that routes the
    /// refusal below ([`refusal_of`]) and read in the one place that renders it, within the
    /// same dispatch and on the thread that dispatch is running on. A request the routing seam
    /// does not refuse never reaches the reader, so it can never be answered another request's
    /// verdict.
    static VERDICT: RefCell<Option<crate::state::IntegrityRejection>> =
        const { RefCell::new(None) };
}

/// Record `rejection` as the verdict the request this thread is serving earned.
fn remember(rejection: Option<crate::state::IntegrityRejection>) {
    VERDICT.with(|verdict| *verdict.borrow_mut() = rejection);
}

/// The verdict the request this thread is serving earned, or `None` when it earned none.
fn verdict() -> Option<crate::state::IntegrityRejection> {
    VERDICT.with(|verdict| verdict.borrow().clone())
}

/// The rejection the integrity values of `req` earn, judging the VALUES against the payload
/// only when `compare_values` says no handler of this service already does
/// ([`CHECKSUM_VALUES_BOUND_TO_MEMBERS`]).
///
/// The two conditions in the order S3 reads them: a request that declares an algorithm and no
/// value for it carries nothing to compare, so it is refused before the payload is digested.
fn rejection(req: &RtRequest, compare_values: bool) -> Option<crate::state::IntegrityRejection> {
    let declared = declared_checksums(req);
    // "When you send this header, there must be a corresponding `x-amz-checksum` or
    // `x-amz-trailer` header sent" — a request that named an algorithm this service computes
    // and carried neither declares a check it never supplied. An algorithm OUTSIDE the
    // published set is left alone: that value is refused for being outside the modelled enum
    // (`crate::state::unsupported_checksum_algorithm_message`), which is a statement about the
    // header rather than about a missing value.
    //
    // A value declared under ANOTHER algorithm satisfies it, because the value is what counts:
    // "if you provide an individual checksum, Amazon S3 ignores any provided ChecksumAlgorithm
    // parameter" (`PutObjectRequest$ChecksumAlgorithm`).
    if names_an_algorithm(req)
        && declared.declared_count() == 0
        && !declares_a_trailing_checksum(req)
    {
        return Some(crate::state::IntegrityRejection::DeclaredAlgorithmWithoutChecksum);
    }
    if !compare_values {
        return None;
    }
    // The PAYLOAD as it was received, which is what the declared digest is a statement about.
    // A body this process could not buffer is left unjudged: no comparison is possible, so
    // neither answer would be a true statement about the value.
    let body = req.body().bytes()?;
    crate::state::verify_declared_integrity(content_md5(req), &declared, body).err()
}

/// The `ChecksumAlgorithm` value `req` named in [`SDK_CHECKSUM_ALGORITHM_HEADER`], or `None`
/// when it named none — and for a value naming no algorithm this model publishes
/// (`crate::ops::types::CHECKSUM_ALGORITHM_VALUES`), which is refused for the HEADER instead.
///
/// Matched without regard to ASCII case, the spelling AWS's own clients send the member in.
fn names_an_algorithm(req: &RtRequest) -> bool {
    let Some(named) = header(req, SDK_CHECKSUM_ALGORITHM_HEADER) else {
        return false;
    };
    crate::ops::types::CHECKSUM_ALGORITHM_VALUES
        .iter()
        .any(|algorithm| algorithm.eq_ignore_ascii_case(named))
}

/// Whether `req` declares that its checksum travels in the TRAILER of a framed body, which
/// satisfies the model's "there must be a corresponding `x-amz-checksum` or `x-amz-trailer`
/// header sent" exactly as an up-front value does — the trailing value is judged where the
/// body is still framed ([`super::chunked_upload`]).
fn declares_a_trailing_checksum(req: &RtRequest) -> bool {
    header(req, super::chunked_upload::TRAILER_HEADER).is_some()
}

/// The `Content-MD5` `req` declared, when it declared one.
fn content_md5(req: &RtRequest) -> Option<&str> {
    header(req, CONTENT_MD5_HEADER)
}

/// The ten `x-amz-checksum-*` values `req` declared, as the store's one mapping from
/// algorithm to member reads them ([`crate::state::DeclaredChecksums`]) — the same structure
/// the three operations that bind those members hand over, so one request is judged by one
/// rule whether the value arrived on a bound member or on a bare header.
fn declared_checksums(req: &RtRequest) -> crate::state::DeclaredChecksums<'_> {
    let value = |algorithm: &str| header(req, &crate::state::checksum_header_name(algorithm));
    crate::state::DeclaredChecksums {
        crc32: value("CRC32"),
        crc32c: value("CRC32C"),
        crc64nvme: value("CRC64NVME"),
        sha1: value("SHA1"),
        sha256: value("SHA256"),
        sha512: value("SHA512"),
        md5: value("MD5"),
        xxhash64: value("XXHASH64"),
        xxhash3: value("XXHASH3"),
        xxhash128: value("XXHASH128"),
    }
}

/// The value of one header of `req`, trimmed, and `None` for a header the request did not
/// send or sent empty — an empty header declares no value at all.
fn header<'r>(req: &'r RtRequest, name: &str) -> Option<&'r str> {
    req.headers()
        .get(name)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// The operation that answers the refusal: the code, status and sentence the integrity values
/// of the request being served earned, rendered in this service's own envelope exactly as the
/// framing and trailer refusals of a streamed body are
/// ([`super::chunked_upload::RefuseMalformedTrailer`]).
pub struct RefuseRequestChecksum {
    /// This service's own protocol: the envelope every refusal of this service goes out in.
    protocol: UnwrappedXmlRestXml,
}

impl RefuseRequestChecksum {
    /// Build the refusal operation. INFALLIBLE, and it holds no state: WHAT it answers is the
    /// request-scoped verdict the request being served earned ([`refusal_of`]).
    pub fn new() -> Self {
        Self {
            protocol: UnwrappedXmlRestXml::new(),
        }
    }

    /// The envelope for `rejection`.
    fn refusal(&self, rejection: &crate::state::IntegrityRejection) -> Option<RtResponse> {
        let rendered = crate::scaffolded::Unmodeled {
            code: rejection.code(),
            status: rejection.status(),
            message: rejection.to_string(),
        };
        self.protocol
            .serialize_error(
                &rendered,
                &crate::scaffolded::UNMODELED_SCHEMA,
                rejection.code(),
                rejection.status(),
            )
            .ok()
    }
}

impl Default for RefuseRequestChecksum {
    fn default() -> Self {
        Self::new()
    }
}

impl ErasedOperation for RefuseRequestChecksum {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let _ = ctx;
            // The verdict the routing seam reached for THIS request ([`refusal_of`]), rather
            // than a second reading of the same bytes: one request is judged once, so what is
            // answered cannot differ from what routed it here and the payload is digested once.
            let rendered = verdict().and_then(|rejection| self.refusal(&rejection));
            match rendered {
                Some(response) => response,
                // Reached only if the note is gone or the serializer failed on a published code
                // and a published sentence; the request keeps the framework's own answer rather
                // than panicking in the request path.
                None => svc.definition().routing_error_response(req),
            }
        })
    }
}
