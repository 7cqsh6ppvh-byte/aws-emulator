// SPDX-License-Identifier: CC0-1.0

//! The media type this API's STORAGE reads label a stored file's bytes with.
//!
//! Two operations of this model answer with a stored file's bytes as the response's whole
//! `@httpPayload` rather than with a JSON document — the read set data read and the
//! reference data read, the two reads the model serves on its own `storage-` endpoint
//! ([`PAYLOAD_BODIED_READS`]) — and the streaming blob each of them binds there declares no
//! media type of its own. The framework's `restJson1` renderer therefore labels such an
//! answer from the payload member's TYPE: [`PAYLOAD_IMPLIED_MEDIA_TYPE`], the opaque
//! download a blob implies (`vendor/smithy-schema-server/src/http_binding.rs`).
//!
//! RECORDED behaviour: this service's storage endpoint labels a served file part
//! [`ANNOUNCED_MEDIA_TYPE`] — the media type it announces on its answers generally — rather
//! than deriving one from the payload shape. So a client that dispatches on the media type
//! reads the same value from a part read as from every other answer of this API, which is
//! what the recorded wire carries; the status, the bytes and every other header are the
//! renderer's.
//!
//! The re-announcement itself is the shared rule of
//! [`service_common::response_media_type`] — this service states only its own pair and
//! which of its responses that pair reaches. Every other answer keeps the media type its
//! own producer stamped: a modelled refusal of one of these two reads carries the error
//! document under the envelope's own media type and is left exactly as rendered, because
//! only the payload-implied value is replaced.
//!
//! Where this service takes it: `Service::override_operation`, which serves the modelled
//! operation the routing key names through
//! [`ResponseMediaTypeOperation`](service_common::response_media_type::ResponseMediaTypeOperation)
//! and announces the media type on what that walk answered. Nothing of the walk — the
//! deserialize/validate/handle/serialize sequence, this service's refusal wording, or its
//! date-time codec — is bypassed, and a request naming any other operation is not claimed
//! here at all.

use aws_smithy_schema::Schema;
use service_common::response_media_type::{ResponseMediaType, ResponseMediaTypeOperation};

/// The media type the `restJson1` renderer stamps on a response whose body is a blob
/// `@httpPayload` — Smithy's default for a blob, and the only value this module replaces.
const PAYLOAD_IMPLIED_MEDIA_TYPE: &str = "application/octet-stream";

/// The media type this API's storage endpoint labels a served file part with.
const ANNOUNCED_MEDIA_TYPE: &str = "application/json";

/// The pair a file-payload answer is re-announced across.
const MEDIA_TYPE: ResponseMediaType =
    ResponseMediaType::new(PAYLOAD_IMPLIED_MEDIA_TYPE, ANNOUNCED_MEDIA_TYPE);

/// The walk of one modelled operation, with this service's media type announced on the file
/// payload it answered. Held as a value because `Service::override_operation` hands back a
/// borrow of it.
pub(crate) const ANNOUNCED_FILE_PAYLOAD: ResponseMediaTypeOperation =
    ResponseMediaTypeOperation::new(MEDIA_TYPE);

/// Every operation of this model whose SUCCESS body is a stored file's bytes, carried as the
/// response's whole payload, beside the generated OUTPUT schema that binding is read from.
///
/// Source: the `payload` member of `GetReadSetResponse` / `GetReferenceResponse`, which
/// `smithy_query(query="operation", operation="GetReadSet,GetReference")` reports as
/// `{httpPayload: true, streaming: true, type: blob}`.
const PAYLOAD_BODIED_READS: &[(&str, &Schema)] = &[
    ("GetReadSet", crate::ops::types::GET_READ_SET_OUTPUT_SCHEMA),
    ("GetReference", crate::ops::types::GET_REFERENCE_OUTPUT_SCHEMA),
];

/// Whether `routing_key` names a read whose body is a stored file's bytes.
///
/// Confirmed against the generated schema rather than taken from the name alone: a key is
/// one of these reads only while the model still binds its output as the response's whole
/// payload, so an output that stopped carrying one would stop being announced here.
pub(crate) fn answers_with_a_file_payload(routing_key: &str) -> bool {
    PAYLOAD_BODIED_READS
        .iter()
        .any(|(operation, output)| *operation == routing_key && binds_the_body_as_a_payload(output))
}

/// Whether `output` binds one of its members as the response's whole `@httpPayload`.
fn binds_the_body_as_a_payload(output: &Schema) -> bool {
    output
        .members()
        .iter()
        .any(|member| member.http_payload().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The model binds a payload body on exactly the reads this module announces for: the
    /// claim the pair above rests on, read off the shipped schemas.
    #[test]
    fn the_announced_reads_are_the_ones_the_model_binds_a_payload_body_on() {
        for (operation, output) in PAYLOAD_BODIED_READS {
            assert!(
                binds_the_body_as_a_payload(output),
                "case {operation:?}: expected the model to bind this output as the response's \
                 whole payload, got members {:?}",
                output
                    .members()
                    .iter()
                    .map(|member| member.member_name())
                    .collect::<Vec<_>>()
            );
            assert!(
                answers_with_a_file_payload(operation),
                "case {operation:?}: expected this key to name a file-payload read"
            );
        }
    }

    /// An answer of this service that is NOT a stored file's bytes is none of this module's
    /// business: its key is not claimed, whatever it reads.
    #[test]
    fn a_read_whose_body_is_a_document_is_not_announced_here() {
        for operation in [
            "GetReadSetMetadata",
            "GetReferenceMetadata",
            "GetSequenceStore",
            "ListReadSets",
            "UploadReadSetPart",
        ] {
            assert!(
                !answers_with_a_file_payload(operation),
                "case {operation:?}: expected an operation answering a document to keep the \
                 media type its own producer stamped"
            );
        }
    }

    /// Only the payload-implied value is replaced: an answer already carrying the media type
    /// this service announces, or carrying any other, is handed back as its producer wrote
    /// it.
    #[test]
    fn only_the_payload_implied_media_type_is_replaced() {
        assert_eq!(
            MEDIA_TYPE.implied(),
            PAYLOAD_IMPLIED_MEDIA_TYPE,
            "expected the pair to replace only the media type a blob payload implies"
        );
        assert_eq!(
            MEDIA_TYPE.announced(),
            ANNOUNCED_MEDIA_TYPE,
            "expected the pair to announce the media type this storage endpoint labels a \
             file part with"
        );
    }
}
