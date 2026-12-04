// SPDX-License-Identifier: CC0-1.0

//! The ANNOTATION surface's own request arguments, judged before anything is written.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle, object-round-trip and annotation suites in this crate already own), so
//! what is pinned is the wire behaviour — status, error code, `<Message>`, the members of the
//! `<Error>` document, the bound response headers — and what a later read reports.
//!
//! The two rules under test:
//!
//! * `x-amz-object-if-match` is an ARGUMENT of the annotation operations rather than the
//!   standard HTTP precondition: the model binds `ObjectIfMatch` to that header on
//!   `PutObjectAnnotation` and on `DeleteObjectAnnotation`
//!   (`smithy_query(query="operation",operation="PutObjectAnnotation,DeleteObjectAnnotation")`),
//!   and what it asks is that "the object's ETag matches the provided value"
//!   (`PutObjectAnnotationRequest$ObjectIfMatch`) — ONE entity tag to compare. So a value
//!   that is not one entity tag (the wildcard the HTTP header's own members accept, a list, a
//!   weak tag, a value that is no tag at all) is refused `InvalidArgument` at HTTP 400,
//!   naming that header in the document's `<ArgumentName>`, with nothing written; and a value
//!   that IS one is compared BY VALUE, so the quoted and the bare spelling of the same tag
//!   both name the same object — a match is served and any other tag is the 412
//!   `PreconditionFailed` of a condition that did not hold.
//! * An annotation table is filled THROUGH the IAM role its configuration names for it — "if
//!   you include an `AnnotationTableConfiguration` with an IAM role, the role must have a
//!   trust policy that allows the Amazon S3 metadata service to assume it, and a permissions
//!   policy that grants the actions needed to read annotations from your bucket"
//!   (`CreateBucketMetadataConfiguration`'s own documentation) — so `Role` is required exactly
//!   when `ConfigurationState` is `ENABLED`, a requirement the model cannot express because
//!   that member is optional (`smithy_query(query="shape",shape="AnnotationTableConfiguration")`).
//!   A create that would leave the table enabled with no role is refused `InvalidRequest` at
//!   HTTP 400 and records NOTHING, which is what a read of the configuration then reports.
//! * A `MetadataConfiguration` member whose value is outside the set its own shape publishes
//!   names a state no configuration can be created in, so the request — not the document's
//!   shape — is what S3 refuses: `InvalidRequest` at HTTP 400 under that refusal's own terse
//!   sentence, with nothing recorded.
//!
//! The rows differ along what the rules generalise over: for the header, the FORM of the
//! value (the wildcard, a list, a weak tag, a blank value, a malformed digest, a digest one
//! character short, a multipart-shaped tag) and the SPELLING of an accepted one (quoted,
//! bare, padded with whitespace); for the role, the FORM the configuration leaves it in (no
//! member at all, a blank one, one of whitespace) against the configurations that are served;
//! and for the published sets, each enum member of the configuration document in turn, on a
//! value of its own (a state that is no state, one spelled in the wrong case, and an
//! encryption algorithm spelled in the wrong case). Nothing here sleeps or looks at the clock.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, Answer};
use super::bucket_metadata_configuration::{
    create_metadata_configuration, get_metadata_configuration, ANNOTATION_ROLE, XMLNS,
};
use super::object_and_tagging_roundtrip::{bucket, expected_etag, put_object, text};
use super::object_annotation_removal::delete_annotation;
use super::object_annotations::{get_annotation, put_annotation};

/// The code S3 answers a request field carrying a value it cannot accept with, and its
/// status: "InvalidArgument — Invalid Argument", HTTP 400 (Amazon S3 *Error responses*, list
/// of error codes).
const INVALID_ARGUMENT_CODE: &str = "InvalidArgument";
const INVALID_ARGUMENT_STATUS: u16 = 400;

/// The `<Message>` an annotation operation refuses an `x-amz-object-if-match` it cannot
/// accept with: the fixed text of that refusal class, spelled out here rather than read from
/// the code under test.
const OBJECT_IF_MATCH_NOT_ACCEPTED_MESSAGE: &str =
    "We don't accept the provided value of Object-If-Match header for this API";

/// The `<ArgumentName>` that refusal names: the header the model binds the member from, which
/// is the field the caller has to change.
const OBJECT_IF_MATCH_ARGUMENT: &str = "x-amz-object-if-match";

/// The code and status S3 answers a condition that did not hold with: "PreconditionFailed —
/// At least one of the pre-conditions you specified did not hold", HTTP 412 (same list).
const PRECONDITION_FAILED_CODE: &str = "PreconditionFailed";
const PRECONDITION_FAILED_STATUS: u16 = 412;

/// The code and status of a request S3 cannot carry out: "InvalidRequest", HTTP 400 (same
/// list).
const INVALID_REQUEST_CODE: &str = "InvalidRequest";
const INVALID_REQUEST_STATUS: u16 = 400;

/// The `<Message>` S3 refuses a `MetadataConfiguration` member whose value is outside the set
/// its own shape publishes with: the terse fixed text of that refusal, spelled out here
/// rather than read from the code under test.
const METADATA_CONFIGURATION_INVALID_REQUEST_MESSAGE: &str = "Request invalid";

/// The `<Message>` S3 refuses an annotation table left `ENABLED` with no managing role with:
/// the fixed text of that condition, spelled out here rather than read from the code under
/// test.
const ANNOTATION_ROLE_REQUIRED_MESSAGE: &str =
    "When AnnotationTableConfiguration is set to ENABLED, Role must be specified. Specify a \
     valid Role ARN, and then try again.";

/// The code, status and `<Message>` a read of a bucket carrying no metadata configuration
/// answers.
const METADATA_CONFIGURATION_NOT_FOUND_CODE: &str = "MetadataConfigurationNotFound";
const METADATA_CONFIGURATION_NOT_FOUND_STATUS: u16 = 404;
const METADATA_CONFIGURATION_NOT_FOUND_MESSAGE: &str = "The metadata configuration was not found";

/// The annotation every object-conditional row writes, and what it holds.
const ANNOTATION_NAME: &str = "conditional-note";
const ANNOTATION_PAYLOAD: &[u8] = b"written only on a matching entity tag";

/// The object bytes every object-conditional row hangs its annotation on.
const OBJECT_BODY: &[u8] = b"the object this annotation hangs on";

/// An object stored for annotations to hang on, failing the test when the write was not
/// taken.
async fn object(router: &MultiServiceRouter, bucket_name: &str, key: &str, body: &[u8]) {
    let written = put_object(router, bucket_name, key, body, &[]).await;
    assert_eq!(
        written.status,
        200,
        "the object {key:?} must be stored first, got {} with body {:?}",
        written.status,
        text(&written)
    );
}

/// The entity tag of `body` without the double quotes HTTP's quoted-string syntax wraps it
/// in — the BARE spelling a client may send a tag back in.
fn bare_etag(body: &[u8]) -> String {
    expected_etag(body).trim_matches('"').to_string()
}

/// Every `x-amz-object-if-match` value this API does not accept, each with the case name the
/// assertions carry: the forms a value can take that are not ONE entity tag.
fn unacceptable_values() -> Vec<(&'static str, String)> {
    let tag = bare_etag(OBJECT_BODY);
    vec![
        // "`If-Match` does accept a string value of an '*' (asterisk) character to denote a
        // match of any ETag" (`DeleteObjectRequest$IfMatch`) — on the HTTP header's own
        // members; this one takes a tag to compare, so the wildcard is no value of it.
        ("the wildcard", "*".to_string()),
        ("the wildcard, quoted", "\"*\"".to_string()),
        // HTTP's `If-Match` may carry a LIST of tags and a WEAK tag (RFC 9110 §13.1.1); a
        // single-tag argument can compare neither.
        (
            "two tags, as HTTP's own list syntax",
            format!("\"{tag}\", \"{}\"", bare_etag(b"something else")),
        ),
        ("a weak tag", format!("W/\"{tag}\"")),
        ("a blank value", String::new()),
        ("a value that is no tag at all", "\"not-a-digest\"".to_string()),
        (
            "a digest one character short",
            format!("\"{}\"", &tag[..tag.len() - 1]),
        ),
        (
            "a digest carrying a character outside hexadecimal",
            format!("\"{}z\"", &tag[..tag.len() - 1]),
        ),
        (
            "a part count that is no number",
            format!("\"{tag}-many\""),
        ),
    ]
}

/// Assert that `answer` is the `InvalidArgument` refusal of an unacceptable
/// `x-amz-object-if-match`, naming that header.
fn assert_refused_as_an_argument(case: &str, operation: &str, answer: &Answer) {
    assert_eq!(
        answer.status, INVALID_ARGUMENT_STATUS,
        "case {case:?}: expected HTTP {INVALID_ARGUMENT_STATUS} from {operation}, got {} with \
         body {:?}",
        answer.status,
        text(answer)
    );
    assert_eq!(
        answer.error_code(),
        INVALID_ARGUMENT_CODE,
        "case {case:?}: expected the error code {INVALID_ARGUMENT_CODE:?} from {operation}, got \
         {:?}",
        answer.error_code()
    );
    assert_eq!(
        answer.error_message(),
        OBJECT_IF_MATCH_NOT_ACCEPTED_MESSAGE,
        "case {case:?}: expected the fixed sentence of that class from {operation}, got {:?}",
        answer.error_message()
    );
    assert_eq!(
        answer.element("ArgumentName").as_deref(),
        Some(OBJECT_IF_MATCH_ARGUMENT),
        "case {case:?}: the document must name the refused header, got {:?} in {:?}",
        answer.element("ArgumentName"),
        text(answer)
    );
}

#[tokio::test]
async fn a_value_that_is_not_one_entity_tag_is_refused_as_an_argument_by_both_calls() {
    let router = router();
    let name = "annotation-if-match-arguments";
    bucket(&router, name).await;
    object(&router, name, "conditional.txt", OBJECT_BODY).await;

    // One annotation is there throughout, so every refusal below is judged against a write
    // that could have replaced it and a delete that could have taken it away.
    let written = put_annotation(
        &router,
        name,
        "conditional.txt",
        ANNOTATION_NAME,
        ANNOTATION_PAYLOAD,
        &[],
    )
    .await;
    assert_eq!(
        written.status,
        200,
        "the annotation must be written first, got {} with body {:?}",
        written.status,
        text(&written)
    );

    for (case, value) in unacceptable_values() {
        let refused_write = put_annotation(
            &router,
            name,
            "conditional.txt",
            ANNOTATION_NAME,
            b"a replacement no request may record",
            &[("x-amz-object-if-match", value.as_str())],
        )
        .await;
        assert_refused_as_an_argument(case, "PutObjectAnnotation", &refused_write);

        let refused_delete = delete_annotation(
            &router,
            name,
            "conditional.txt",
            ANNOTATION_NAME,
            "",
            &[("x-amz-object-if-match", value.as_str())],
        )
        .await;
        assert_refused_as_an_argument(case, "DeleteObjectAnnotation", &refused_delete);

        // Neither refusal touched the annotation: the read still serves exactly the payload
        // the first write recorded.
        let read = get_annotation(&router, name, "conditional.txt", ANNOTATION_NAME).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: a refused argument must leave the annotation there, got {} with \
             body {:?}",
            read.status,
            text(&read)
        );
        assert_eq!(
            read.body.as_ref(),
            ANNOTATION_PAYLOAD,
            "case {case:?}: expected the stored payload {:?}, got {:?}",
            String::from_utf8_lossy(ANNOTATION_PAYLOAD),
            text(&read)
        );
    }
}

/// One row of the accepted-spelling table: the case name and the `x-amz-object-if-match` the
/// request carries for a tag that MATCHES the object it addresses.
fn matching_spellings() -> Vec<(&'static str, String)> {
    let tag = bare_etag(OBJECT_BODY);
    vec![
        (
            "the tag inside the quotes S3 reports it in",
            expected_etag(OBJECT_BODY),
        ),
        ("the bare tag", tag.clone()),
        ("the bare tag, padded with spaces", format!("  {tag} ")),
        (
            "the quoted tag, padded with spaces",
            format!(" {} ", expected_etag(OBJECT_BODY)),
        ),
    ]
}

#[tokio::test]
async fn a_matching_tag_is_served_in_either_spelling_and_round_trips() {
    let router = router();
    let name = "annotation-if-match-spellings";
    bucket(&router, name).await;
    object(&router, name, "conditional.txt", OBJECT_BODY).await;

    for (case, value) in matching_spellings() {
        // The digest the write declares under the algorithm it names: "when you send this
        // header, there must be a corresponding `x-amz-checksum` or `x-amz-trailer` header
        // sent" (`PutObjectAnnotationRequest$ChecksumAlgorithm`).
        let declared = service_com_amazonaws_s3_amazons3::state::full_object_checksum(
            "CRC32",
            ANNOTATION_PAYLOAD,
        )
        .expect("the store must compute a CRC32 checksum");
        // The WRITE is served, and reports the entity tag of the payload it recorded, the
        // checksum the request asked for under the algorithm it named, and the encryption the
        // parent object carries ("annotations inherit the encryption of their parent object").
        let written = put_annotation(
            &router,
            name,
            "conditional.txt",
            ANNOTATION_NAME,
            ANNOTATION_PAYLOAD,
            &[
                ("x-amz-object-if-match", value.as_str()),
                ("x-amz-sdk-checksum-algorithm", "CRC32"),
                ("x-amz-checksum-crc32", declared.as_str()),
            ],
        )
        .await;
        assert_eq!(
            written.status,
            200,
            "case {case:?}: a matching tag must be accepted, got {} with body {:?}",
            written.status,
            text(&written)
        );
        assert_eq!(
            written.header("etag").as_deref(),
            Some(expected_etag(ANNOTATION_PAYLOAD).as_str()),
            "case {case:?}: expected the entity tag of the payload recorded, got {:?}",
            written.header("etag")
        );
        assert!(
            written
                .header("x-amz-checksum-crc32")
                .is_some_and(|value| !value.is_empty()),
            "case {case:?}: the write must report the checksum of the payload it recorded, got \
             {:?}",
            written.header("x-amz-checksum-crc32")
        );
        assert_eq!(
            written.header("x-amz-checksum-type").as_deref(),
            Some("FULL_OBJECT"),
            "case {case:?}: a payload is checksummed whole, got {:?}",
            written.header("x-amz-checksum-type")
        );
        assert_eq!(
            written.header("x-amz-server-side-encryption").as_deref(),
            Some("AES256"),
            "case {case:?}: the annotation inherits its object's encryption, got {:?}",
            written.header("x-amz-server-side-encryption")
        );

        // The READ serves exactly those bytes back.
        let read = get_annotation(&router, name, "conditional.txt", ANNOTATION_NAME).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: the conditionally written annotation must read back, got {} with \
             body {:?}",
            read.status,
            text(&read)
        );
        assert_eq!(
            read.body.as_ref(),
            ANNOTATION_PAYLOAD,
            "case {case:?}: expected the payload {:?}, got {:?}",
            String::from_utf8_lossy(ANNOTATION_PAYLOAD),
            text(&read)
        );

        // The DELETE, under the same spelling, answers the modelled 204 and takes it away.
        let deleted = delete_annotation(
            &router,
            name,
            "conditional.txt",
            ANNOTATION_NAME,
            "",
            &[("x-amz-object-if-match", value.as_str())],
        )
        .await;
        assert_eq!(
            deleted.status,
            204,
            "case {case:?}: a conditional delete on a matching tag answers 204, got {} with \
             body {:?}",
            deleted.status,
            text(&deleted)
        );
        let gone = get_annotation(&router, name, "conditional.txt", ANNOTATION_NAME).await;
        assert_eq!(
            gone.status,
            404,
            "case {case:?}: the deleted annotation must be gone, got {} with body {:?}",
            gone.status,
            text(&gone)
        );
    }
}

/// One row of the unmet table: an entity tag of the accepted FORM that is not the tag the
/// addressed object carries.
fn unmet_spellings() -> Vec<(&'static str, String)> {
    let other = bare_etag(b"something else");
    vec![
        (
            "the quoted tag of other bytes",
            format!("\"{other}\""),
        ),
        ("the bare tag of other bytes", other.clone()),
        (
            "a multipart-shaped tag of another object",
            format!("\"{other}-3\""),
        ),
    ]
}

#[tokio::test]
async fn an_accepted_tag_that_is_not_the_objects_is_the_condition_that_did_not_hold() {
    let router = router();
    let name = "annotation-if-match-unmet";
    bucket(&router, name).await;
    object(&router, name, "conditional.txt", OBJECT_BODY).await;
    let written = put_annotation(
        &router,
        name,
        "conditional.txt",
        ANNOTATION_NAME,
        ANNOTATION_PAYLOAD,
        &[],
    )
    .await;
    assert_eq!(
        written.status,
        200,
        "the annotation must be written first, got {} with body {:?}",
        written.status,
        text(&written)
    );

    for (case, value) in unmet_spellings() {
        for (operation, answer) in [
            (
                "PutObjectAnnotation",
                put_annotation(
                    &router,
                    name,
                    "conditional.txt",
                    ANNOTATION_NAME,
                    b"a replacement no request may record",
                    &[("x-amz-object-if-match", value.as_str())],
                )
                .await,
            ),
            (
                "DeleteObjectAnnotation",
                delete_annotation(
                    &router,
                    name,
                    "conditional.txt",
                    ANNOTATION_NAME,
                    "",
                    &[("x-amz-object-if-match", value.as_str())],
                )
                .await,
            ),
        ] {
            assert_eq!(
                answer.status, PRECONDITION_FAILED_STATUS,
                "case {case:?}: expected HTTP {PRECONDITION_FAILED_STATUS} from {operation}, got \
                 {} with body {:?}",
                answer.status,
                text(&answer)
            );
            assert_eq!(
                answer.error_code(),
                PRECONDITION_FAILED_CODE,
                "case {case:?}: expected the error code {PRECONDITION_FAILED_CODE:?} from \
                 {operation}, got {:?}",
                answer.error_code()
            );
            assert_eq!(
                answer.element("Condition").as_deref(),
                Some(OBJECT_IF_MATCH_ARGUMENT),
                "case {case:?}: the document must name the condition that did not hold, got {:?} \
                 in {:?}",
                answer.element("Condition"),
                text(&answer)
            );
        }

        // Neither call wrote anything: the annotation is still the one the first write
        // recorded.
        let read = get_annotation(&router, name, "conditional.txt", ANNOTATION_NAME).await;
        assert_eq!(
            read.body.as_ref(),
            ANNOTATION_PAYLOAD,
            "case {case:?}: expected the stored payload {:?}, got {:?}",
            String::from_utf8_lossy(ANNOTATION_PAYLOAD),
            text(&read)
        );
    }
}

/// The `MetadataConfiguration` a row creates: a journal table with its record expiration off,
/// and the `AnnotationTableConfiguration` named by its state and whatever `Role` member the
/// row leaves in it.
fn configuration(state: &str, role: Option<&str>) -> String {
    let role = role.map_or(String::new(), |role| format!("<Role>{role}</Role>"));
    format!(
        "<MetadataConfiguration xmlns=\"{XMLNS}\">\
         <JournalTableConfiguration><RecordExpiration>\
         <Expiration>DISABLED</Expiration>\
         </RecordExpiration></JournalTableConfiguration>\
         <AnnotationTableConfiguration>\
         <ConfigurationState>{state}</ConfigurationState>{role}\
         </AnnotationTableConfiguration>\
         </MetadataConfiguration>"
    )
}

/// One row of the role-requirement table: the case, the configuration the create carries, and
/// whether that create is served.
struct RoleRow {
    case: &'static str,
    bucket: &'static str,
    payload: String,
    served: bool,
}

fn role_rows() -> Vec<RoleRow> {
    vec![
        RoleRow {
            case: "enabled, with no Role member at all",
            bucket: "annotation-role-absent",
            payload: configuration("ENABLED", None),
            served: false,
        },
        RoleRow {
            case: "enabled, with a blank Role",
            bucket: "annotation-role-blank",
            payload: configuration("ENABLED", Some("")),
            served: false,
        },
        RoleRow {
            case: "enabled, with a Role of whitespace",
            bucket: "annotation-role-spaces",
            payload: configuration("ENABLED", Some("   ")),
            served: false,
        },
        RoleRow {
            case: "enabled, naming the role it is managed through",
            bucket: "annotation-role-named",
            payload: configuration("ENABLED", Some(ANNOTATION_ROLE)),
            served: true,
        },
        RoleRow {
            // A disabled table needs none: there is no table to read.
            case: "disabled, with no Role member at all",
            bucket: "annotation-role-disabled",
            payload: configuration("DISABLED", None),
            served: true,
        },
    ]
}

/// One row of the enum-value table: the case, and the `MetadataConfiguration` document whose
/// one named member carries a value outside the set its shape publishes.
struct EnumRow {
    case: &'static str,
    bucket: &'static str,
    payload: String,
}

/// Every enum member of a `MetadataConfiguration`, each with one value outside the set the
/// model publishes for it: `AnnotationConfigurationState` and `InventoryConfigurationState`
/// over [ENABLED, DISABLED], `ExpirationState` over the same two, and `TableSseAlgorithm`
/// over [aws:kms, AES256]
/// (`smithy_query(query="shape",shape="AnnotationConfigurationState,InventoryConfigurationState,ExpirationState,TableSseAlgorithm")`).
fn enum_rows() -> Vec<EnumRow> {
    let journal = "<JournalTableConfiguration><RecordExpiration>\
                   <Expiration>DISABLED</Expiration>\
                   </RecordExpiration></JournalTableConfiguration>";
    vec![
        EnumRow {
            case: "the annotation table's state, outside its enum",
            bucket: "metadata-enum-annotation",
            payload: format!(
                "<MetadataConfiguration xmlns=\"{XMLNS}\">{journal}\
                 <AnnotationTableConfiguration>\
                 <ConfigurationState>PAUSED</ConfigurationState>\
                 <Role>{ANNOTATION_ROLE}</Role>\
                 </AnnotationTableConfiguration></MetadataConfiguration>"
            ),
        },
        EnumRow {
            case: "the inventory table's state, outside its enum",
            bucket: "metadata-enum-inventory",
            payload: format!(
                "<MetadataConfiguration xmlns=\"{XMLNS}\">{journal}\
                 <InventoryTableConfiguration>\
                 <ConfigurationState>enabled</ConfigurationState>\
                 </InventoryTableConfiguration></MetadataConfiguration>"
            ),
        },
        EnumRow {
            case: "the journal record expiration's state, outside its enum",
            bucket: "metadata-enum-expiration",
            payload: format!(
                "<MetadataConfiguration xmlns=\"{XMLNS}\">\
                 <JournalTableConfiguration><RecordExpiration>\
                 <Expiration>FOREVER</Expiration>\
                 </RecordExpiration></JournalTableConfiguration>\
                 </MetadataConfiguration>"
            ),
        },
        EnumRow {
            case: "a table's encryption algorithm, outside its enum",
            bucket: "metadata-enum-encryption",
            payload: format!(
                "<MetadataConfiguration xmlns=\"{XMLNS}\">\
                 <JournalTableConfiguration><RecordExpiration>\
                 <Expiration>DISABLED</Expiration></RecordExpiration>\
                 <EncryptionConfiguration><SseAlgorithm>aes256</SseAlgorithm>\
                 </EncryptionConfiguration></JournalTableConfiguration>\
                 </MetadataConfiguration>"
            ),
        },
    ]
}

#[tokio::test]
async fn a_configuration_member_outside_its_published_set_is_a_request_s3_cannot_carry_out() {
    let router = router();

    for row in enum_rows() {
        let EnumRow {
            case,
            bucket: name,
            payload,
        } = row;
        bucket(&router, name).await;

        let refused = create_metadata_configuration(&router, name, &[], &payload).await;
        assert_eq!(
            refused.status, INVALID_REQUEST_STATUS,
            "case {case:?}: expected HTTP {INVALID_REQUEST_STATUS}, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            INVALID_REQUEST_CODE,
            "case {case:?}: expected the error code {INVALID_REQUEST_CODE:?}, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.error_message(),
            METADATA_CONFIGURATION_INVALID_REQUEST_MESSAGE,
            "case {case:?}: expected the fixed sentence of that class, got {:?}",
            refused.error_message()
        );

        // Nothing was created, which is what the read of the configuration reports.
        let read = get_metadata_configuration(&router, name, &[]).await;
        assert_eq!(
            read.error_code(),
            METADATA_CONFIGURATION_NOT_FOUND_CODE,
            "case {case:?}: the refused create must have recorded nothing, got {} with body {:?}",
            read.status,
            text(&read)
        );
    }
}

#[tokio::test]
async fn an_enabled_annotation_table_with_no_role_is_refused_and_records_nothing() {
    let router = router();

    for row in role_rows() {
        let RoleRow {
            case,
            bucket: name,
            payload,
            served,
        } = row;
        bucket(&router, name).await;

        let created = create_metadata_configuration(&router, name, &[], &payload).await;
        if served {
            assert_eq!(
                created.status, 200,
                "case {case:?}: the create must be served, got {} with body {:?}",
                created.status,
                text(&created)
            );
            let read = get_metadata_configuration(&router, name, &[]).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: the recorded configuration must read back, got {} with body {:?}",
                read.status,
                text(&read)
            );
            continue;
        }

        assert_eq!(
            created.status, INVALID_REQUEST_STATUS,
            "case {case:?}: expected HTTP {INVALID_REQUEST_STATUS}, got {} with body {:?}",
            created.status,
            text(&created)
        );
        assert_eq!(
            created.error_code(),
            INVALID_REQUEST_CODE,
            "case {case:?}: expected the error code {INVALID_REQUEST_CODE:?}, got {:?}",
            created.error_code()
        );
        assert_eq!(
            created.error_message(),
            ANNOTATION_ROLE_REQUIRED_MESSAGE,
            "case {case:?}: expected the fixed sentence of that condition, got {:?}",
            created.error_message()
        );

        // NOTHING was created, which is what the read of the configuration reports — the
        // refusal names the bucket it is about.
        let read = get_metadata_configuration(&router, name, &[]).await;
        assert_eq!(
            read.status, METADATA_CONFIGURATION_NOT_FOUND_STATUS,
            "case {case:?}: expected HTTP {METADATA_CONFIGURATION_NOT_FOUND_STATUS} reading a \
             configuration that was never created, got {} with body {:?}",
            read.status,
            text(&read)
        );
        assert_eq!(
            read.error_code(),
            METADATA_CONFIGURATION_NOT_FOUND_CODE,
            "case {case:?}: expected the error code {METADATA_CONFIGURATION_NOT_FOUND_CODE:?}, \
             got {:?}",
            read.error_code()
        );
        assert_eq!(
            read.error_message(),
            METADATA_CONFIGURATION_NOT_FOUND_MESSAGE,
            "case {case:?}: expected the published sentence, got {:?}",
            read.error_message()
        );
        assert_eq!(
            read.element("BucketName").as_deref(),
            Some(name),
            "case {case:?}: the document must name the bucket as addressed, got {:?} in {:?}",
            read.element("BucketName"),
            text(&read)
        );

        // The same configuration naming a role IS served, so what the row pins is the missing
        // role and not the enable.
        let accepted = create_metadata_configuration(
            &router,
            name,
            &[],
            &configuration("ENABLED", Some(ANNOTATION_ROLE)),
        )
        .await;
        assert_eq!(
            accepted.status, 200,
            "case {case:?}: the same configuration naming a role must be served, got {} with \
             body {:?}",
            accepted.status,
            text(&accepted)
        );
    }
}
