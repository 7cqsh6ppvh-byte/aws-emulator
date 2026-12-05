// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the `<Message>` of the two multipart NOT-FOUND refusals: the error
//! document S3 answers when the `uploadId` a request named reaches no multipart upload
//! (`NoSuchUpload`), and when it reaches one but the `partNumber` reaches no part of it
//! (`NoSuchPart`).
//!
//! Every assertion drives a real HTTP request through the router (the harness, the bucket
//! creates and the object writer are the ones [`super::bucket_lifecycle`],
//! [`super::directory_bucket_sessions_and_appends`] and
//! [`super::object_and_tagging_roundtrip`] already own), so what is pinned is the wire
//! behaviour — status, error code and message.
//!
//! The rule under test: an error shape of this service that declares no `message` member of
//! its own is answered with the sentence this service documents for that error class,
//! verbatim and with nothing of the request spliced into it — the value the request named
//! travels in the document's own member (`<UploadId>`) instead. The expected sentence is read
//! out of the service's own Smithy model ([`documented_sentence`]) rather than spelled a
//! second time here, so a row cannot pin a reworded sentence.
//!
//! The rows differ along what the rule generalises over:
//!
//! * the OPERATION that answers the refusal — every multipart operation that resolves an
//!   upload by its id ([`Operation::ALL`]);
//! * WHY the id reaches no upload — nothing ever minted it, it was minted for another key,
//!   it was minted in another bucket, a completion took its upload away, an abort did
//!   ([`Address::missing`]);
//! * the KIND of bucket the upload was initiated in — a general purpose bucket and a
//!   directory bucket; and
//! * the FORM of the key the upload is addressed by (a single character, a nested path, a
//!   name carrying a space).
//!
//! The upload id is minted by the service per initiation, so nothing here asserts a literal
//! id: what each row asserts is what the id the initiation answered stops addressing.

use service_com_amazonaws_s3_amazons3::scaffolded::documented_error_message;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, send, Answer};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::object_and_tagging_roundtrip::{bucket, put_object, text};
use super::object_annotations::modeled_documentation;
use super::object_listing_encoding::in_path;

/// The sentence this service's model states for the error shape `name`, as a client reads it:
/// the shape's `@documentation` — read from the model itself through this crate's one reader
/// of those traits ([`super::object_annotations::modeled_documentation`]), so the expected
/// text of every row below is the service's own contract rather than a transcription of it —
/// with the line wrapping the model file carries collapsed, since a sentence on the wire is
/// one line.
fn documented_sentence(name: &str) -> String {
    modeled_documentation(name)
        .split_whitespace()
        .collect::<Vec<&str>>()
        .join(" ")
}

/// `POST /<bucket>/<key>?uploads` — `CreateMultipartUpload`, answering the upload id the
/// service minted.
async fn initiate(router: &MultiServiceRouter, name: &str, key: &str) -> String {
    let initiated = send(
        router,
        "POST",
        &format!("/{name}/{}?uploads", in_path(key)),
        &[],
        "",
    )
    .await;
    assert_eq!(
        initiated.status,
        200,
        "case {key:?}: the upload must be initiated first, got {} with body {:?}",
        initiated.status,
        text(&initiated)
    );
    initiated
        .element("UploadId")
        .unwrap_or_else(|| panic!("an initiation of {key:?} must report an UploadId"))
}

/// `PUT /<bucket>/<key>?partNumber=1&uploadId=<id>` — `UploadPart`, answering the entity tag
/// the completion below has to repeat.
async fn upload_one_part(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    upload_id: &str,
) -> String {
    let stored = send(
        router,
        "PUT",
        &format!(
            "/{name}/{}?partNumber=1&uploadId={upload_id}&x-id=UploadPart",
            in_path(key)
        ),
        &[],
        "the only part",
    )
    .await;
    assert_eq!(
        stored.status,
        200,
        "case {key:?}: the part must be recorded first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );
    stored
        .header("etag")
        .unwrap_or_else(|| panic!("a part write of {key:?} must report an ETag"))
}

/// Every multipart operation that resolves an upload by the `uploadId` the request named, and
/// so answers `NoSuchUpload` when it reaches none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    ListParts,
    UploadPart,
    UploadPartCopy,
    CompleteMultipartUpload,
    AbortMultipartUpload,
    GetPart,
}

impl Operation {
    /// The operations this suite drives, from the model's own multipart surface
    /// (`smithy_query(query="digest")` binds `ListParts`, `UploadPart`, `UploadPartCopy`,
    /// `CompleteMultipartUpload` and `AbortMultipartUpload` under a `uploadId` query
    /// parameter, and `GetPart` under the same beside `?part`).
    const ALL: [Operation; 6] = [
        Operation::ListParts,
        Operation::UploadPart,
        Operation::UploadPartCopy,
        Operation::CompleteMultipartUpload,
        Operation::AbortMultipartUpload,
        Operation::GetPart,
    ];

    /// Drive this operation against `(bucket, key, upload_id)`, with `copy_source` the object
    /// a part copy reads from.
    async fn call(
        self,
        router: &MultiServiceRouter,
        name: &str,
        key: &str,
        upload_id: &str,
        copy_source: &str,
    ) -> Answer {
        let path = in_path(key);
        match self {
            Operation::ListParts => {
                send(
                    router,
                    "GET",
                    &format!("/{name}/{path}?uploadId={upload_id}&x-id=ListParts"),
                    &[],
                    "",
                )
                .await
            }
            Operation::UploadPart => {
                send(
                    router,
                    "PUT",
                    &format!("/{name}/{path}?partNumber=1&uploadId={upload_id}&x-id=UploadPart"),
                    &[],
                    "a part of nothing",
                )
                .await
            }
            Operation::UploadPartCopy => {
                send(
                    router,
                    "PUT",
                    &format!(
                        "/{name}/{path}?partNumber=1&uploadId={upload_id}&x-id=UploadPartCopy"
                    ),
                    &[("x-amz-copy-source", copy_source)],
                    "",
                )
                .await
            }
            Operation::CompleteMultipartUpload => {
                send(
                    router,
                    "POST",
                    &format!("/{name}/{path}?uploadId={upload_id}"),
                    &[],
                    "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber>\
                     <ETag>\"d41d8cd98f00b204e9800998ecf8427e\"</ETag></Part>\
                     </CompleteMultipartUpload>",
                )
                .await
            }
            Operation::AbortMultipartUpload => {
                send(
                    router,
                    "DELETE",
                    &format!("/{name}/{path}?uploadId={upload_id}&x-id=AbortMultipartUpload"),
                    &[],
                    "",
                )
                .await
            }
            Operation::GetPart => {
                send(
                    router,
                    "GET",
                    &format!("/{name}/{path}?part&partNumber=1&uploadId={upload_id}"),
                    &[],
                    "",
                )
                .await
            }
        }
    }
}

/// What the bucket once held at the address a row drives: nothing at all, an upload a
/// completion took away, or one an abort took away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    Never,
    Completed,
    Aborted,
}

/// One address that reaches no multipart upload in progress: the case name, the key and the
/// upload id a row drives, and what the bucket once held there.
struct Address {
    case: String,
    key: String,
    upload_id: String,
    held: Held,
}

impl Address {
    /// Whether `operation` answers `NoSuchUpload` at this address.
    ///
    /// Two operations answer something else at an address the bucket DID hold an upload under:
    /// an abort is idempotent there ("the storage consumed by any previously uploaded parts
    /// will be freed" is already true, so a second abort is a no-op answered 204), and
    /// `GetPart` still serves the parts of a COMPLETED upload ("COMPLETED — the part data is
    /// immutable, and the full object exists", `GetPart`'s own documentation). `GetPart` is
    /// also "only supported for Amazon S3 general purpose buckets", so a directory bucket
    /// answers it 501 whatever the address says.
    fn refuses(&self, operation: Operation, directory: bool) -> bool {
        match operation {
            Operation::AbortMultipartUpload => self.held == Held::Never,
            Operation::GetPart => !directory && self.held != Held::Completed,
            _ => true,
        }
    }

    /// Every address in `name` that reaches no upload in progress, built by driving the real
    /// operations: an id nothing minted, an id minted for another key, an id minted in
    /// `sibling`, an id a completion took away and an id an abort took away.
    async fn missing(
        router: &MultiServiceRouter,
        name: &str,
        sibling: &str,
        prefix: &str,
    ) -> Vec<Address> {
        let mut rows = Vec::new();

        // An id nothing ever minted, under a single-character key.
        rows.push(Address {
            case: format!("{prefix}: an id nothing ever minted"),
            key: "k".to_string(),
            upload_id: "this-id-was-never-minted".to_string(),
            held: Held::Never,
        });

        // An id minted in this bucket for ANOTHER key: an upload is addressed by its id and
        // the key it was initiated for, so the id reaches no upload under any other key.
        let other_key = "nested/path/to/another.bin";
        let other = initiate(router, name, other_key).await;
        rows.push(Address {
            case: format!("{prefix}: an id minted for another key of the same bucket"),
            key: "misaddressed with a space.bin".to_string(),
            upload_id: other,
            held: Held::Never,
        });

        // An id minted in another bucket, presented against this one.
        let borrowed_key = "borrowed/elsewhere.bin";
        let borrowed = initiate(router, sibling, borrowed_key).await;
        rows.push(Address {
            case: format!("{prefix}: an id minted in another bucket"),
            key: borrowed_key.to_string(),
            upload_id: borrowed,
            held: Held::Never,
        });

        // An id a COMPLETION took away: the upload is no longer in progress once its object
        // exists.
        let completed_key = "settled/completed.bin";
        let completed = initiate(router, name, completed_key).await;
        let etag = upload_one_part(router, name, completed_key, &completed).await;
        let finished = send(
            router,
            "POST",
            &format!(
                "/{name}/{}?uploadId={completed}",
                in_path(completed_key)
            ),
            &[],
            &format!(
                "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber>\
                 <ETag>{etag}</ETag></Part></CompleteMultipartUpload>"
            ),
        )
        .await;
        assert_eq!(
            finished.status,
            200,
            "{prefix}: the completion must succeed, got {} with body {:?}",
            finished.status,
            text(&finished)
        );
        rows.push(Address {
            case: format!("{prefix}: an id whose upload a completion took away"),
            key: completed_key.to_string(),
            upload_id: completed,
            held: Held::Completed,
        });

        // And an id an ABORT took away.
        let aborted_key = "settled/aborted.bin";
        let aborted = initiate(router, name, aborted_key).await;
        upload_one_part(router, name, aborted_key, &aborted).await;
        let discarded = send(
            router,
            "DELETE",
            &format!(
                "/{name}/{}?uploadId={aborted}&x-id=AbortMultipartUpload",
                in_path(aborted_key)
            ),
            &[],
            "",
        )
        .await;
        assert_eq!(
            discarded.status,
            204,
            "{prefix}: the abort must succeed, got {} with body {:?}",
            discarded.status,
            text(&discarded)
        );
        rows.push(Address {
            case: format!("{prefix}: an id whose upload an abort took away"),
            key: aborted_key.to_string(),
            upload_id: aborted,
            held: Held::Aborted,
        });

        rows
    }
}

#[tokio::test]
async fn an_upload_id_that_reaches_no_upload_is_refused_with_the_documented_sentence() {
    let router = router();
    let expected = documented_sentence("NoSuchUpload");

    // The two kinds of bucket a multipart upload lives in, each with a sibling to mint an id
    // that belongs to another bucket and a source object for a part copy. A directory bucket
    // is one created in a zone ("the location type is Availability Zone or Local Zone",
    // `LocationInfo`), which its name states (`<base>--<zone-id>--x-s3`).
    let general_purpose = "nosuchupload-general-purpose";
    let general_purpose_sibling = "nosuchupload-sibling";
    let zonal = "nosuchupload--use1-az4--x-s3";
    let zonal_sibling = "nosuchuploadsibling--use1-az4--x-s3";
    bucket(&router, general_purpose).await;
    bucket(&router, general_purpose_sibling).await;
    directory_bucket(&router, zonal, "use1-az4").await;
    directory_bucket(&router, zonal_sibling, "use1-az4").await;

    // (the bucket, its sibling, whether it is a directory bucket)
    let kinds: [(&str, &str, bool); 2] = [
        (general_purpose, general_purpose_sibling, false),
        (zonal, zonal_sibling, true),
    ];
    for (name, sibling, directory) in kinds {
        let source_key = "copy-source.bin";
        let written = put_object(&router, name, source_key, b"the source bytes", &[]).await;
        assert_eq!(
            written.status,
            200,
            "the copy source of {name:?} must be written, got {} with body {:?}",
            written.status,
            text(&written)
        );
        let copy_source = format!("/{name}/{source_key}");

        let prefix = match directory {
            true => "a directory bucket",
            false => "a general purpose bucket",
        };
        for address in Address::missing(&router, name, sibling, prefix).await {
            for operation in Operation::ALL {
                if !address.refuses(operation, directory) {
                    continue;
                }
                let answer = operation
                    .call(
                        &router,
                        name,
                        &address.key,
                        &address.upload_id,
                        &copy_source,
                    )
                    .await;
                let case = &address.case;
                assert_eq!(
                    answer.status,
                    404,
                    "case {case:?}/{operation:?}: expected HTTP 404, got {} with body {:?}",
                    answer.status,
                    text(&answer)
                );
                assert_eq!(
                    answer.error_code(),
                    "NoSuchUpload",
                    "case {case:?}/{operation:?}: expected NoSuchUpload, got {:?}",
                    text(&answer)
                );
                assert_eq!(
                    answer.error_message(),
                    expected,
                    "case {case:?}/{operation:?}: expected the documented sentence, got {:?}",
                    answer.error_message()
                );
                // The id the request named is the document's own member, which is why the
                // sentence above carries nothing of the request.
                assert_eq!(
                    answer.element("UploadId").as_deref(),
                    Some(address.upload_id.as_str()),
                    "case {case:?}/{operation:?}: expected the addressed upload id, got {:?}",
                    text(&answer)
                );
            }
        }
    }
}

#[tokio::test]
async fn a_part_number_that_reaches_no_part_is_refused_with_its_own_documented_sentence() {
    let router = router();
    let expected = documented_sentence("NoSuchPart");

    let name = "nosuchpart-bucket";
    bucket(&router, name).await;
    let key = "parted/object.bin";
    let upload_id = initiate(&router, name, key).await;
    let etag = upload_one_part(&router, name, key, &upload_id).await;

    // The sibling refusal of the same class: the upload the id names IS there, so the part
    // number is what reaches nothing — "either the part has not been uploaded, or the part
    // number exceeds the number of parts in the completed object" — asserted in both upload
    // states, and over part numbers inside the published 1..=10,000 range that the upload
    // holds no part at ("part numbers can be any number from 1 to 10,000, inclusive",
    // `GetPart`'s own documentation).
    for state in ["in progress", "completed"] {
        if state == "completed" {
            let finished = send(
                &router,
                "POST",
                &format!("/{name}/{}?uploadId={upload_id}", in_path(key)),
                &[],
                &format!(
                    "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber>\
                     <ETag>{etag}</ETag></Part></CompleteMultipartUpload>"
                ),
            )
            .await;
            assert_eq!(
                finished.status,
                200,
                "the completion must succeed, got {} with body {:?}",
                finished.status,
                text(&finished)
            );
        }
        for part_number in ["2", "7", "10000"] {
            let answer = send(
                &router,
                "GET",
                &format!(
                    "/{name}/{}?part&partNumber={part_number}&uploadId={upload_id}",
                    in_path(key)
                ),
                &[],
                "",
            )
            .await;
            assert_eq!(
                answer.status,
                404,
                "case {state}/{part_number}: expected HTTP 404, got {} with body {:?}",
                answer.status,
                text(&answer)
            );
            assert_eq!(
                answer.error_code(),
                "NoSuchPart",
                "case {state}/{part_number}: expected NoSuchPart, got {:?}",
                text(&answer)
            );
            assert_eq!(
                answer.error_message(),
                expected,
                "case {state}/{part_number}: expected the documented sentence, got {:?}",
                answer.error_message()
            );
        }
    }
}

#[test]
fn the_catalog_carries_the_documented_sentence_of_each_multipart_not_found_code() {
    // The catalog the error document's `<Message>` is written from must hold the sentence the
    // model documents for the shape, verbatim: these two shapes declare no `message` member
    // of their own, so the documented sentence is the whole contract a client reads.
    for name in ["NoSuchUpload", "NoSuchPart"] {
        let documented = documented_error_message(name)
            .unwrap_or_else(|| panic!("case {name:?}: the catalog must document a message"));
        assert_eq!(
            documented,
            documented_sentence(name),
            "case {name:?}: expected the sentence the model documents, got {documented:?}"
        );
    }
}
