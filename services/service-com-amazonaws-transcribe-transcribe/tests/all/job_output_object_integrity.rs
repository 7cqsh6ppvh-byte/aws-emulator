// SPDX-License-Identifier: CC0-1.0

//! What an object this service WRITES into the emulator's own Amazon S3 is served as:
//! the media type the service declared for it, and the whole-object checksum the object
//! store itself adds to a write that named no algorithm.
//!
//! THE RULE THESE ROWS ASSERT: a write this service makes states the properties of the
//! object it stores and nothing else, so a later read of that object reports exactly what
//! the SERVICE declared, plus what the STORE settled for whatever the write left unsaid.
//! An output document a finished job stores declares NO media type, so it is served under
//! the store's own default for an untyped object; the term file a vocabulary create builds
//! declares one, so it is served as that type. Neither declares a checksum algorithm, so
//! "if it was uploaded without a checksum (and Amazon S3 added the default checksum,
//! `CRC64NVME`, to the uploaded object)" (`PutObjectOutput$ChecksumCRC64NVME`) is what a
//! read asking for the checksum is answered ("To retrieve the checksum, this mode must be
//! enabled", `GetObjectRequest$ChecksumMode`), over exactly the bytes that read serves. No
//! OTHER algorithm's checksum may be reported for such an object: a value under one
//! algorithm is not a value under another, and a client that verifies the documented
//! default header against the body would find nothing to verify.
//!
//! The rows differ along what the rule generalises over: which family wrote the document
//! (all four job families, and the custom-vocabulary family, whose content is written by
//! a create rather than by a job finishing), which kind of document it is (a transcript,
//! a redacted transcript, a clinical note, a WebVTT file, a SubRip file, a vocabulary's
//! term file), where it was written (a bucket the request named, the service-managed
//! store) and how long the bytes are (a JSON envelope, a one-line file, an empty one).
//!
//! The emulator mounted here holds Amazon S3 beside Transcribe on ONE shared engine, as
//! the assembled router does, reusing the harness the media-resolution suite stands up
//! (`crate::media_object_resolution`) and the start requests and polling of the
//! job-output suite (`crate::job_output_objects`).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::job_output_objects::{
    finished_job, given_output_buckets, object_path, start_request, Family, Row, OUTPUT_BUCKET,
};
use crate::media_object_resolution::{call, emulator, given_staged_media, s3_response_with_headers};

/// The default algorithm every object stored by a write that named none carries — "Amazon
/// S3 added the default checksum, `CRC64NVME`, to the uploaded object"
/// (`PutObjectOutput$ChecksumCRC64NVME`) — and the header its value travels on
/// (`ChecksumCRC64NVME` is bound to `x-amz-checksum-crc64nvme`).
const DEFAULT_ALGORITHM: &str = "CRC64NVME";
const DEFAULT_CHECKSUM_HEADER: &str = "x-amz-checksum-crc64nvme";

/// Every header a checksum of a stored object could be reported on: one per value of the
/// S3 model's `ChecksumAlgorithm` enum (`smithy_query(query="shape",
/// shape="ChecksumAlgorithm")`: CRC32 | CRC32C | CRC64NVME | MD5 | SHA1 | SHA256 | SHA512
/// | XXHASH128 | XXHASH3 | XXHASH64), each on `x-amz-checksum-` followed by the algorithm
/// in lower case, which is the binding every `Checksum*` member of a read carries.
///
/// Listed in full so a row cannot pass while the object carries some OTHER algorithm's
/// checksum, which is exactly what a transport that picked one for the write would leave
/// behind.
const EVERY_CHECKSUM_HEADER: &[&str] = &[
    "x-amz-checksum-crc32",
    "x-amz-checksum-crc32c",
    "x-amz-checksum-crc64nvme",
    "x-amz-checksum-md5",
    "x-amz-checksum-sha1",
    "x-amz-checksum-sha256",
    "x-amz-checksum-sha512",
    "x-amz-checksum-xxhash128",
    "x-amz-checksum-xxhash3",
    "x-amz-checksum-xxhash64",
];

/// The mode a read asks for the stored checksum in (`GetObjectRequest$ChecksumMode`, one
/// of `ENABLED`), on the header that member is bound to.
const CHECKSUM_MODE_HEADER: &str = "x-amz-checksum-mode";
const CHECKSUM_MODE_ENABLED: &str = "ENABLED";

/// What an object stored by a write that declared no media type is served as: the object
/// store's own default for an untyped object, taken from the store itself
/// (`service_com_amazonaws_s3_amazons3::state::DEFAULT_CONTENT_TYPE`) rather than spelled
/// again here, so the two cannot disagree about what that default is. A row fails it the
/// moment a write of this service declares a media type for the document instead — which
/// is what the recording of a finished job's transcript established: the object AWS serves
/// there carries no declared type either.
const UNTYPED_MEDIA_TYPE: &str = service_com_amazonaws_s3_amazons3::state::DEFAULT_CONTENT_TYPE;

/// The media type a vocabulary's term file IS declared with by the create that builds it:
/// one term per line, which is plain text.
const TEXT_MEDIA_TYPE: &str = "text/plain";

/// The rows: one job per family, spanning every document kind a finished job stores and
/// both kinds of destination.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a transcription job whose OutputKey names the output file",
            family: Family::Transcription,
            name: "integrity-named-file",
            output: || {
                json!({"OutputBucketName": OUTPUT_BUCKET, "OutputKey": "integrity/named.json"})
            },
            buckets: &[OUTPUT_BUCKET],
            locations: 1,
        },
        Row {
            case: "a transcription job that named no bucket, so the service-managed \
                   location answers",
            family: Family::Transcription,
            name: "integrity-service-managed",
            output: || json!({}),
            buckets: &[],
            locations: 1,
        },
        Row {
            case: "a transcription job asking for both subtitle formats beside its \
                   transcript",
            family: Family::Transcription,
            name: "integrity-subtitled",
            output: || {
                json!({
                    "OutputBucketName": OUTPUT_BUCKET,
                    "OutputKey": "integrity/subtitled/",
                    "Subtitles": {"Formats": ["vtt", "srt"]},
                })
            },
            buckets: &[OUTPUT_BUCKET],
            locations: 3,
        },
        Row {
            case: "a transcription job asking for a redacted transcript beside the \
                   unredacted one",
            family: Family::Transcription,
            name: "integrity-redacted",
            output: || {
                json!({
                    "OutputBucketName": OUTPUT_BUCKET,
                    "OutputKey": "integrity/redacted/",
                    "ContentRedaction": {
                        "RedactionType": "PII",
                        "RedactionOutput": "redacted_and_unredacted",
                    },
                })
            },
            buckets: &[OUTPUT_BUCKET],
            locations: 2,
        },
        Row {
            case: "a medical transcription job, whose OutputBucketName is required",
            family: Family::Medical,
            name: "integrity-medical",
            output: || {
                json!({"OutputBucketName": OUTPUT_BUCKET, "OutputKey": "integrity/medical/"})
            },
            buckets: &[OUTPUT_BUCKET],
            locations: 1,
        },
        Row {
            case: "a Call Analytics job whose OutputLocation names a folder",
            family: Family::CallAnalytics,
            name: "integrity-analytics",
            output: || json!({"OutputLocation": format!("s3://{OUTPUT_BUCKET}/integrity-calls/")}),
            buckets: &[OUTPUT_BUCKET],
            locations: 1,
        },
        Row {
            case: "a Medical Scribe job, which reports a transcript and a clinical note",
            family: Family::Scribe,
            name: "integrity-scribe",
            output: || json!({"OutputBucketName": OUTPUT_BUCKET}),
            buckets: &[OUTPUT_BUCKET],
            locations: 2,
        },
    ]
}

/// One response header, as the text it travels as.
fn header(headers: &::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

/// Assert the object at `path` is served as `media_type`, and that the checksum a read
/// asking for one is answered is the default algorithm's over exactly the bytes served —
/// and that no other algorithm's is reported, at either setting of the mode.
async fn assert_served_with_its_type_and_checksum(
    router: &MultiServiceRouter,
    case: &str,
    path: &str,
    media_type: &str,
) {
    let (status, headers, body) = s3_response_with_headers(
        router,
        "GET",
        path,
        &[],
        &[(CHECKSUM_MODE_HEADER, CHECKSUM_MODE_ENABLED)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {path} must serve its document, got HTTP {status} with body {:?}",
        String::from_utf8_lossy(&body)
    );
    assert_eq!(
        header(&headers, "content-type").as_deref(),
        Some(media_type),
        "case {case:?}: {path} must be served as the {media_type} it was written as, got \
         {:?}",
        header(&headers, "content-type")
    );

    let expected = service_com_amazonaws_s3_amazons3::state::full_object_checksum(
        DEFAULT_ALGORITHM,
        body.as_ref(),
    )
    .unwrap_or_else(|| panic!("case {case:?}: {DEFAULT_ALGORITHM} is an implemented algorithm"));
    assert_eq!(
        header(&headers, DEFAULT_CHECKSUM_HEADER),
        Some(expected.clone()),
        "case {case:?}: a read of {path} that asked for the checksum must be answered the \
         {DEFAULT_ALGORITHM} checksum {expected:?} of the {} bytes it served, got {:?}",
        body.len(),
        header(&headers, DEFAULT_CHECKSUM_HEADER)
    );
    for name in EVERY_CHECKSUM_HEADER
        .iter()
        .filter(|name| **name != DEFAULT_CHECKSUM_HEADER)
    {
        assert_eq!(
            header(&headers, name),
            None,
            "case {case:?}: {path} was stored under no algorithm of its own, so a read of \
             it must report no {name}, got {:?}",
            header(&headers, name)
        );
    }

    // And the other setting of the same member: a read that did NOT ask for the checksum
    // is answered none at all, whatever the object carries.
    let (status, headers, _) = s3_response_with_headers(router, "GET", path, &[], &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {path} must serve its document to a read that asked for no \
         checksum, got HTTP {status}"
    );
    for name in EVERY_CHECKSUM_HEADER {
        assert_eq!(
            header(&headers, name),
            None,
            "case {case:?}: a read of {path} that did not enable the checksum mode must be \
             answered no {name}, got {:?}",
            header(&headers, name)
        );
    }
}

/// Every document a finished job stores at a location it reports is served as the type
/// the service declared for it, under the store's own default checksum over its bytes.
#[tokio::test]
async fn every_stored_job_document_carries_its_type_and_the_stores_default_checksum() {
    let router = emulator();
    given_staged_media(&router).await;

    for row in &rows() {
        given_output_buckets(&router, row).await;
        call(&router, row.family.start(), start_request(row))
            .await
            .ok(row.case);
        let job = finished_job(&router, row).await;

        let locations = row.family.reported_locations(&job);
        assert_eq!(
            locations.len(),
            row.locations,
            "case {:?}: expected {} reported output location(s), got {locations:?}",
            row.case,
            row.locations
        );
        for location in &locations {
            let path = object_path(row.case, location);
            assert_served_with_its_type_and_checksum(&router, row.case, &path, UNTYPED_MEDIA_TYPE)
                .await;
        }
    }
}

/// The other half of the same rule, over the other write this service makes: the term
/// file a custom vocabulary filter's `DownloadUri` serves IS declared plain text by the
/// create that builds it, so that is what it is served as — and, naming no checksum
/// algorithm either, it carries the store's own default checksum too.
#[tokio::test]
async fn the_vocabulary_term_file_carries_its_type_and_the_stores_default_checksum() {
    let router = emulator();
    let case = "a vocabulary filter built from inline terms";
    let name = "integrity-filter";

    call(
        &router,
        "CreateVocabularyFilter",
        json!({
            "VocabularyFilterName": name,
            "LanguageCode": "en-US",
            "Words": ["aardvark", "zebra"],
        }),
    )
    .await
    .ok(case);

    let read = call(
        &router,
        "GetVocabularyFilter",
        json!({"VocabularyFilterName": name}),
    )
    .await;
    let uri = read.ok(case)["DownloadUri"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a built filter reports a DownloadUri"))
        .to_string();

    let path = object_path(case, &uri);
    assert_served_with_its_type_and_checksum(&router, case, &path, TEXT_MEDIA_TYPE).await;

    // The file really is the terms the create supplied, so the checksum above is over the
    // content and not over an empty object.
    let (_, _, body) = s3_response_with_headers(&router, "GET", &path, &[], &[]).await;
    let served = String::from_utf8_lossy(&body);
    assert_eq!(
        served.lines().collect::<Vec<_>>(),
        vec!["aardvark", "zebra"],
        "case {case:?}: the location must serve the terms the create supplied, got \
         {served:?}"
    );
}

/// A finished job's transcript document carries every member of a `results` object, each
/// present and empty rather than absent: a client walks `items` and `audio_segments` to
/// read word timings and segments, and an empty result is an empty list, not a missing
/// one.
#[tokio::test]
async fn a_transcript_document_carries_every_result_member() {
    let router = emulator();
    given_staged_media(&router).await;

    let row = Row {
        case: "a transcription job whose transcript a client walks",
        family: Family::Transcription,
        name: "integrity-walked",
        output: || json!({"OutputBucketName": OUTPUT_BUCKET, "OutputKey": "integrity/walked.json"}),
        buckets: &[OUTPUT_BUCKET],
        locations: 1,
    };
    given_output_buckets(&router, &row).await;
    call(&router, row.family.start(), start_request(&row))
        .await
        .ok(row.case);
    finished_job(&router, &row).await;

    let path = format!("/{OUTPUT_BUCKET}/integrity/walked.json");
    let (status, _, body) = s3_response_with_headers(&router, "GET", &path, &[], &[]).await;
    assert_eq!(
        status, 200,
        "case {:?}: the transcript must be served, got HTTP {status}",
        row.case
    );
    let document: Value = serde_json::from_slice(body.as_ref()).unwrap_or_else(|error| {
        panic!(
            "case {:?}: the transcript is JSON ({error}), got {:?}",
            row.case,
            String::from_utf8_lossy(&body)
        )
    });
    for member in ["items", "audio_segments"] {
        assert_eq!(
            document["results"][member].as_array().map(Vec::len),
            Some(0),
            "case {:?}: results.{member} is an empty list a client can walk, got {:?}",
            row.case,
            document["results"][member]
        );
    }
    assert!(
        document["results"]["transcripts"]
            .as_array()
            .is_some_and(|transcripts| transcripts.len() == 1),
        "case {:?}: results.transcripts carries the one transcript of the job, got {:?}",
        row.case,
        document["results"]
    );
}
