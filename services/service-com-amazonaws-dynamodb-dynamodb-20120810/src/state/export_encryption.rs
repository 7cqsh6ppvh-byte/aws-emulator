// SPDX-License-Identifier: CC0-1.0

//! The server-side encryption one table export's objects are STORED under.
//!
//! "Type of encryption used on the bucket where export data will be stored. Valid values for
//! S3SseAlgorithm are: AES256 - server-side encryption with Amazon S3 managed keys, KMS -
//! server-side encryption with KMS managed keys"
//! (`ExportTableToPointInTime$S3SseAlgorithm`), with "the ID of the KMS managed key used to
//! encrypt the S3 bucket where export data will be stored (if applicable)" beside it
//! (`$S3SseKmsKeyId`) — so an export's write ASKS the destination for an encryption, and the
//! objects it leaves behind are the ones the object store sealed under what it asked for.
//! That is what every reader of those objects then reports, `HeadObject` and `GetObject`
//! included. A request that asked for NO encryption leaves it to the destination bucket's own
//! default encryption configuration, like every other write into that bucket.
//!
//! The two services spell one encryption differently — this surface's `KMS` is the
//! `ServerSideEncryption` value `aws:kms` of the store the objects land in — so the value the
//! request asked for is translated ONCE, here, rather than echoed into another service's
//! record of an object.
//!
//! The KEY an SSE-KMS write is performed under is resolved against KMS exactly as a client's
//! own object write resolves it ([`write_key`]): the reference names one key whichever of its
//! spellings it took, so what the object records — and every reader of it reports — is that
//! key. A reference KMS mints no data key under is a write the export task cannot make at
//! all, so it fails the task ([`ExportFailure`]) rather than leaving objects recorded as
//! sealed under a key that does not exist.

use ::service_com_amazonaws_s3_amazons3::state::sse_kms::{write_key, WriteKey};
use ::service_com_amazonaws_s3_amazons3::state::{
    service_state as object_store, written_object_encryption, ObjectEncryption,
    DEFAULT_SSE_ALGORITHM, KMS_SSE_ALGORITHMS,
};

use super::*;

/// What `export` ASKED the destination to encrypt its objects with, in the object store's own
/// `ServerSideEncryption` values — `None` for an export that asked for no encryption at all,
/// whose objects are stored under the destination bucket's default encryption configuration.
///
/// Which of this surface's two values the data lands under is the record's own resolution
/// ([`Export::s3_sse_algorithm`]), so the encryption the objects carry and the one the export
/// readers report cannot drift apart: an export that named a KMS key and no algorithm landed
/// under KMS-managed encryption, and that is what both answer.
pub fn requested_export_encryption(export: &Export) -> Option<ObjectEncryption> {
    if export.request.s3_sse_algorithm.is_none() && export.request.s3_sse_kms_key_id.is_none() {
        return None;
    }
    if export.s3_sse_algorithm() == S3_SSE_ALGORITHM_KMS {
        return Some(ObjectEncryption {
            // The single-layer KMS value of the store the objects land in, named from that
            // service rather than spelled again here.
            sse_algorithm: Some(KMS_SSE_ALGORITHMS[0].to_string()),
            // "The ID of the KMS managed key used to encrypt the S3 bucket where export data
            // will be stored" (`$S3SseKmsKeyId`), as the request stated it — resolved to the
            // key itself by [`export_object_encryption`]. An export that named none is sealed
            // under the managed key for the destination service, which is the same resolution
            // an object write naming no key makes.
            kms_key_id: export.request.s3_sse_kms_key_id.clone(),
            // An export supplies no encryption context, no S3 Bucket Key and no
            // customer-provided key: the two members above are all this surface carries.
            ..ObjectEncryption::default()
        });
    }
    Some(ObjectEncryption {
        // "AES256 - server-side encryption with Amazon S3 managed keys" is the object store's
        // own value for that encryption, which is why it needs no translation.
        sse_algorithm: Some(DEFAULT_SSE_ALGORITHM.to_string()),
        ..ObjectEncryption::default()
    })
}

/// The encryption this export's objects are STORED under, resolved against the destination
/// and against KMS — or why the write cannot be performed at all.
///
/// Three resolutions, in the order a write of the same objects by a client would make them:
///
/// * an export that asked for an encryption is stored under what it asked for
///   ([`requested_export_encryption`]);
/// * one that asked for none inherits the destination bucket's default encryption
///   configuration, which is the rule every writer into that store settles by
///   ([`written_object_encryption`]);
/// * and an SSE-KMS write's key reference is resolved to the key itself through KMS
///   ([`write_key`]), which is also where a key KMS mints no data key under refuses the write
///   — reported as the task's own failure, under the code and the sentence KMS raised.
///
/// Settled BEFORE the objects are rendered, because the entity tag the manifest reports for
/// the data file is the tag the object store records for an object sealed this way
/// ([`exported_objects`]).
///
/// LOCKING: the object store's guard is released before KMS is asked, so no request holds the
/// two in opposite orders.
pub fn export_object_encryption<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    export: &Export,
) -> Result<ObjectEncryption, ExportFailure> {
    let asked = match requested_export_encryption(export) {
        Some(asked) => asked,
        None => bucket_default_encryption(engine, &export.request.s3_bucket),
    };
    match write_key(engine, region, &asked) {
        WriteKey::Resolved(key) => Ok(ObjectEncryption {
            kms_key_id: Some(key),
            ..asked
        }),
        // Nothing was asked of KMS: the write is not SSE-KMS, or there is no KMS store on
        // this engine to resolve the reference against, so the objects are stored under what
        // the request asked for, unresolved.
        WriteKey::Unasked => Ok(asked),
        WriteKey::Refused(relay) => Err(ExportFailure {
            code: relay.code.to_string(),
            message: relay.message,
        }),
    }
}

/// The default encryption configuration of the bucket an export writes into, as the object
/// store holds it — and no encryption at all where that store holds no such bucket, which is
/// a destination the task fails against anyway ([`EXPORT_FAILURE_NO_SUCH_BUCKET`]).
///
/// The guard is taken and released here, so the caller asks KMS with no lock of either store
/// held.
fn bucket_default_encryption<Eng: Send + Sync + 'static>(
    engine: &Eng,
    bucket: &str,
) -> ObjectEncryption {
    let Some(state) = object_store(engine) else {
        return ObjectEncryption::default();
    };
    let store = state.lock();
    written_object_encryption(&store, bucket, None)
}
