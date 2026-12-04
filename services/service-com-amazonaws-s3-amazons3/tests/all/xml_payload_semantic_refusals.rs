// SPDX-License-Identifier: CC0-1.0

//! The refusal a value INSIDE a request's XML payload earns when the published schema admits
//! the document and the value breaks a rule of its own.
//!
//! What S3 publishes `MalformedXML` for is a document "not well-formed or [that] did not
//! validate against our published schema" — a shape fault. A document whose shape the schema
//! admits can still carry a value the service cannot act on: a closed enum's vocabulary, a key
//! whose shape bounds it at one character, a grant that is not a grant. Each of those has a
//! code and a fixed sentence of its own, per API family, and a client branches on the code to
//! decide whether to repair the request or give up on it:
//!
//! * a TAG whose key states nothing — `Tag$Key` targets `ObjectKey`, `length {min 1}` — is
//!   `InvalidTag` under the sentence that family publishes, with the key as sent in the
//!   refusal's own `<TagKey>` member for the two tag-set writes;
//! * a tag predicate of an S3 Intelligent-Tiering filter whose key states nothing is
//!   `InvalidTag` under THAT family's own sentence, which words the same fault differently
//!   from the analytics family;
//! * a batch delete `Object` whose key states nothing is `UserKeyMustBeSpecified`;
//! * a value outside a closed enum of the S3 Metadata configuration payloads is
//!   `InvalidRequest` under that family's terse sentence;
//! * an ACL `Grant` whose `Permission` or whose `Grantee` type is outside its published
//!   vocabulary is `MalformedACLError`, the code S3 publishes for an ACL that does not
//!   validate;
//! * and a document that really does not match the schema — a `Tag` naming no `Key` element at
//!   all, a `Tagging` naming no `TagSet` — keeps `MalformedXML` with that code's fixed
//!   sentence.
//!
//! Every one of them is HTTP 400, so the status says nothing: the code and the message are the
//! whole of what a caller reads.

use service_com_amazonaws_s3_amazons3::state::canonical_user_id;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_acl::{access_control_policy, put_acl, GrantXml};
use super::bucket_lifecycle::{create_bucket, router, send};
use super::bucket_metadata_configuration::XMLNS;
use super::bucket_ownership_controls::put_ownership_controls;
use super::bucket_tagging::{get_bucket_tagging, put_bucket_tagging, tag_set_of};
use super::object_and_tagging_roundtrip::{put_object, text};
use super::object_tagging::{get_object_tagging, put_object_tagging};

/// The code S3 publishes for a document that is not well-formed or does not validate against
/// the schema it publishes, and that code's own FIXED sentence (Amazon S3 API Reference, *Error
/// responses*). Spelled out here rather than read from the service's own constants, so this
/// suite pins the wire contract and not the implementation's spelling of it — as every code and
/// sentence below is.
const MALFORMED_XML: &str = "MalformedXML";
/// See [`MALFORMED_XML`].
const MALFORMED_XML_MESSAGE: &str =
    "The XML you provided was not well-formed or did not validate against our published schema";

/// The code S3 answers a tag that does not pass input validation: "InvalidTag - The tag
/// provided was not a valid tag" (`PutBucketTagging`'s own list of special errors).
const INVALID_TAG: &str = "InvalidTag";
/// The sentence the two TAG-SET writes state [`INVALID_TAG`] with for a key that is not valid:
/// which half of the tag it was and nothing else.
const INVALID_TAG_KEY_MESSAGE: &str = "The TagKey you have provided is invalid";
/// The sentence the ANALYTICS family states it with instead: the published bounds on a tag key
/// — the floor `Tag$Key` publishes (`length {min 1}`) and the 128-character ceiling the
/// published tag restrictions state — and nothing of the request.
const ANALYTICS_TAG_KEY_MESSAGE: &str = "Tag Key cannot be empty or longer than 128 chars.";
/// The sentence the S3 INTELLIGENT-TIERING family states it with: the two ways a key can state
/// nothing — the element left out of the predicate, or spelled out and left empty — and nothing
/// of the request. Each configuration family publishes its own wording for this one fault, which
/// is why this row cannot share the analytics sentence above.
const TIERING_TAG_KEY_MESSAGE: &str = "Tag Key cannot be null or empty.";

/// The code and the sentence S3 answers a batch-delete `Object` entry that identifies no object
/// with: the field the entry does not state, as fixed text naming no entry or position.
const USER_KEY_MUST_BE_SPECIFIED: &str = "UserKeyMustBeSpecified";
/// See [`USER_KEY_MUST_BE_SPECIFIED`].
const USER_KEY_MUST_BE_SPECIFIED_MESSAGE: &str = "User key must be specified.";

/// The code the S3 Metadata configuration APIs answer every semantic refusal of their payloads
/// with — a request they cannot carry out as given — and that refusal's own terse fixed
/// sentence.
const INVALID_REQUEST: &str = "InvalidRequest";
/// See [`INVALID_REQUEST`].
const INVALID_REQUEST_MESSAGE: &str = "Request invalid";

/// The code S3 publishes for an ACL that does not validate against the schema it publishes for
/// one, which is what a grant outside its published vocabulary is, and that code's own fixed
/// sentence — the same sentence [`MALFORMED_XML_MESSAGE`] states, since each code says WHICH
/// document did not validate rather than what was wrong with it.
const MALFORMED_ACL: &str = "MalformedACLError";
/// See [`MALFORMED_ACL`].
const MALFORMED_ACL_MESSAGE: &str =
    "The XML you provided was not well-formed or did not validate against our published schema";

/// The key the object the object-scoped rows address is stored at.
const KEY: &str = "reports/held.csv";

/// A value no closed enum of this model publishes, for the rows that send one where the model
/// declares a vocabulary: `TableSseAlgorithm` publishes [aws:kms, AES256],
/// `AnnotationConfigurationState`, `InventoryConfigurationState` and `ExpirationState` each
/// publish [ENABLED, DISABLED], `Permission` publishes [FULL_CONTROL, WRITE, WRITE_ACP, READ,
/// READ_ACP] and `Type` publishes [CanonicalUser, AmazonCustomerByEmail, Group]
/// (`smithy_query(query="shape",shape="TableSseAlgorithm,ExpirationState,Permission,Type")`).
const OUTSIDE_EVERY_VOCABULARY: &str = "NOT_A_PUBLISHED_VALUE";

/// One `Tag` whose key element is spelled EMPTY: the key the model's own floor refuses.
const EMPTY_KEY_TAG: &str = "<Tag><Key></Key><Value>held</Value></Tag>";

/// One `Tag` naming no key element at all: the tag the published schema does not admit, since
/// it declares that element required.
const KEYLESS_TAG: &str = "<Tag><Value>held</Value></Tag>";

/// One row of the refusal table: the case, the request, and the refusal it must earn.
struct Row {
    /// What the row sends, in words.
    case: &'static str,
    /// The request method.
    method: &'static str,
    /// The request URI, bucket and subresource included.
    uri: String,
    /// The XML payload.
    payload: String,
    /// The `<Code>` the refusal must carry.
    code: String,
    /// The `<Message>` it must carry.
    message: String,
}

/// A bucket to address, plus the object the object-scoped rows tag.
async fn bucket_with_an_object(router: &MultiServiceRouter, name: &str) {
    let created = create_bucket(router, name, None, None).await;
    assert_eq!(
        created.status, 200,
        "the bucket {name:?} must be created first, got {} with body {:?}",
        created.status,
        text(&created)
    );
    let written = put_object(router, name, KEY, b"payload", &[]).await;
    assert_eq!(
        written.status, 200,
        "the object {name}/{KEY} must be written first, got {} with body {:?}",
        written.status,
        text(&written)
    );
}

/// A `Tagging` container whose one tag is spelled `tag`, so a row can send a tag the payload
/// builders cannot express (one naming no `<Key>` element at all).
fn tagging(tag: &str) -> String {
    format!("<Tagging xmlns=\"{XMLNS}\"><TagSet>{tag}</TagSet></Tagging>")
}

/// An `AnalyticsConfiguration` whose `Filter` is `filter`, with the analysis every
/// configuration IS (`AnalyticsConfiguration$StorageClassAnalysis` is `@required`).
fn analytics_configuration(id: &str, filter: &str) -> String {
    format!(
        "<AnalyticsConfiguration xmlns=\"{XMLNS}\"><Id>{id}</Id><Filter>{filter}</Filter>\
         <StorageClassAnalysis><DataExport><OutputSchemaVersion>V_1</OutputSchemaVersion>\
         <Destination><S3BucketDestination><Format>CSV</Format>\
         <Bucket>arn:aws:s3:::analytics-reports</Bucket></S3BucketDestination></Destination>\
         </DataExport></StorageClassAnalysis></AnalyticsConfiguration>"
    )
}

/// An `IntelligentTieringConfiguration` whose `Filter` is `filter`, with the id and the one
/// tiering such a configuration is a plan of (`IntelligentTieringConfiguration$Id`, `$Status`
/// and `$Tierings` are each `@required`).
fn intelligent_tiering_configuration(id: &str, filter: &str) -> String {
    format!(
        "<IntelligentTieringConfiguration xmlns=\"{XMLNS}\"><Id>{id}</Id><Filter>{filter}</Filter>\
         <Status>Enabled</Status>\
         <Tiering><Days>90</Days><AccessTier>ARCHIVE_ACCESS</AccessTier></Tiering>\
         </IntelligentTieringConfiguration>"
    )
}

/// A `Delete` container whose entries are spelled `entries`.
fn delete_batch(entries: &str) -> String {
    format!("<Delete xmlns=\"{XMLNS}\">{entries}</Delete>")
}

/// A `MetadataConfiguration` whose journal table names `expiration` as its record-expiration
/// state and `algorithm` as its table encryption, when the row names one.
fn metadata_configuration(expiration: &str, algorithm: Option<&str>) -> String {
    let encryption = algorithm
        .map(|algorithm| {
            format!(
                "<EncryptionConfiguration><SseAlgorithm>{algorithm}</SseAlgorithm>\
                 </EncryptionConfiguration>"
            )
        })
        .unwrap_or_default();
    format!(
        "<MetadataConfiguration xmlns=\"{XMLNS}\"><JournalTableConfiguration>\
         <RecordExpiration><Expiration>{expiration}</Expiration></RecordExpiration>{encryption}\
         </JournalTableConfiguration></MetadataConfiguration>"
    )
}

/// Every row of the refusal table.
///
/// The rows differ along the API FAMILY the payload belongs to (the two tag-set writes, the
/// analytics filter, the intelligent-tiering filter, the batch delete, the S3 Metadata create and
/// each of its three table
/// updates), along WHICH rule the value breaks (a key below its length floor, a value outside a
/// closed enum, a document the schema does not match), along WHERE in the document the value
/// sits (a filter's own tag and the one inside its conjunction, the first entry of a batch and a
/// later one), and along which enum of one payload carries the value.
fn rows(bucket: &str) -> Vec<Row> {
    vec![
        Row {
            case: "an object tag whose key element is spelled empty",
            method: "PUT",
            uri: format!("/{bucket}/{KEY}?tagging"),
            payload: tagging(EMPTY_KEY_TAG),
            code: INVALID_TAG.to_string(),
            message: INVALID_TAG_KEY_MESSAGE.to_string(),
        },
        Row {
            case: "an object tag naming no key element at all",
            method: "PUT",
            uri: format!("/{bucket}/{KEY}?tagging"),
            payload: tagging(KEYLESS_TAG),
            code: MALFORMED_XML.to_string(),
            message: MALFORMED_XML_MESSAGE.to_string(),
        },
        Row {
            case: "a bucket tag whose key element is spelled empty",
            method: "PUT",
            uri: format!("/{bucket}?tagging"),
            payload: tagging(EMPTY_KEY_TAG),
            code: INVALID_TAG.to_string(),
            message: INVALID_TAG_KEY_MESSAGE.to_string(),
        },
        Row {
            case: "a bucket tag naming no key element at all",
            method: "PUT",
            uri: format!("/{bucket}?tagging"),
            payload: tagging(KEYLESS_TAG),
            code: MALFORMED_XML.to_string(),
            message: MALFORMED_XML_MESSAGE.to_string(),
        },
        Row {
            case: "a tagging container naming no tag set at all",
            method: "PUT",
            uri: format!("/{bucket}?tagging"),
            payload: format!("<Tagging xmlns=\"{XMLNS}\"></Tagging>"),
            code: MALFORMED_XML.to_string(),
            message: MALFORMED_XML_MESSAGE.to_string(),
        },
        Row {
            case: "an analytics filter whose own tag states no key",
            method: "PUT",
            uri: format!("/{bucket}?analytics&id=filter-tag"),
            payload: analytics_configuration("filter-tag", EMPTY_KEY_TAG),
            code: INVALID_TAG.to_string(),
            message: ANALYTICS_TAG_KEY_MESSAGE.to_string(),
        },
        Row {
            case: "an analytics conjunction one of whose tags states no key",
            method: "PUT",
            uri: format!("/{bucket}?analytics&id=and-tag"),
            payload: analytics_configuration(
                "and-tag",
                &format!("<And><Prefix>logs/</Prefix>{EMPTY_KEY_TAG}</And>"),
            ),
            code: INVALID_TAG.to_string(),
            message: ANALYTICS_TAG_KEY_MESSAGE.to_string(),
        },
        Row {
            case: "an intelligent-tiering filter whose own tag states no key",
            method: "PUT",
            uri: format!("/{bucket}?intelligent-tiering&id=filter-tag"),
            payload: intelligent_tiering_configuration("filter-tag", EMPTY_KEY_TAG),
            code: INVALID_TAG.to_string(),
            message: TIERING_TAG_KEY_MESSAGE.to_string(),
        },
        Row {
            case: "an intelligent-tiering filter whose own tag names no key element at all",
            method: "PUT",
            uri: format!("/{bucket}?intelligent-tiering&id=filter-keyless"),
            payload: intelligent_tiering_configuration("filter-keyless", KEYLESS_TAG),
            code: INVALID_TAG.to_string(),
            message: TIERING_TAG_KEY_MESSAGE.to_string(),
        },
        Row {
            case: "an intelligent-tiering conjunction one of whose tags states no key",
            method: "PUT",
            uri: format!("/{bucket}?intelligent-tiering&id=and-tag"),
            payload: intelligent_tiering_configuration(
                "and-tag",
                &format!("<And><Prefix>logs/</Prefix>{EMPTY_KEY_TAG}</And>"),
            ),
            code: INVALID_TAG.to_string(),
            message: TIERING_TAG_KEY_MESSAGE.to_string(),
        },
        Row {
            case: "a batch delete whose only entry states no key",
            method: "POST",
            uri: format!("/{bucket}?delete"),
            payload: delete_batch("<Object><Key></Key></Object>"),
            code: USER_KEY_MUST_BE_SPECIFIED.to_string(),
            message: USER_KEY_MUST_BE_SPECIFIED_MESSAGE.to_string(),
        },
        Row {
            case: "a batch delete whose SECOND entry states no key",
            method: "POST",
            uri: format!("/{bucket}?delete"),
            payload: delete_batch(&format!(
                "<Object><Key>{KEY}</Key></Object><Object><Key></Key></Object>"
            )),
            code: USER_KEY_MUST_BE_SPECIFIED.to_string(),
            message: USER_KEY_MUST_BE_SPECIFIED_MESSAGE.to_string(),
        },
        Row {
            case: "a batch delete entry naming no key element at all",
            method: "POST",
            uri: format!("/{bucket}?delete"),
            payload: delete_batch("<Object><VersionId>null</VersionId></Object>"),
            code: MALFORMED_XML.to_string(),
            message: MALFORMED_XML_MESSAGE.to_string(),
        },
        Row {
            case: "a metadata configuration whose journal expiration is outside its enum",
            method: "POST",
            uri: format!("/{bucket}?metadataConfiguration"),
            payload: metadata_configuration(OUTSIDE_EVERY_VOCABULARY, None),
            code: INVALID_REQUEST.to_string(),
            message: INVALID_REQUEST_MESSAGE.to_string(),
        },
        Row {
            case: "a metadata configuration whose table encryption is outside its enum",
            method: "POST",
            uri: format!("/{bucket}?metadataConfiguration"),
            payload: metadata_configuration("DISABLED", Some(OUTSIDE_EVERY_VOCABULARY)),
            code: INVALID_REQUEST.to_string(),
            message: INVALID_REQUEST_MESSAGE.to_string(),
        },
        Row {
            case: "an annotation-table update whose encryption is outside its enum",
            method: "PUT",
            uri: format!("/{bucket}?metadataAnnotationTable"),
            payload: format!(
                "<AnnotationTableConfiguration xmlns=\"{XMLNS}\">\
                 <ConfigurationState>ENABLED</ConfigurationState><EncryptionConfiguration>\
                 <SseAlgorithm>{OUTSIDE_EVERY_VOCABULARY}</SseAlgorithm>\
                 </EncryptionConfiguration></AnnotationTableConfiguration>"
            ),
            code: INVALID_REQUEST.to_string(),
            message: INVALID_REQUEST_MESSAGE.to_string(),
        },
        Row {
            case: "an annotation-table update whose state is outside its enum",
            method: "PUT",
            uri: format!("/{bucket}?metadataAnnotationTable"),
            payload: format!(
                "<AnnotationTableConfiguration xmlns=\"{XMLNS}\">\
                 <ConfigurationState>{OUTSIDE_EVERY_VOCABULARY}</ConfigurationState>\
                 </AnnotationTableConfiguration>"
            ),
            code: INVALID_REQUEST.to_string(),
            message: INVALID_REQUEST_MESSAGE.to_string(),
        },
        Row {
            case: "an inventory-table update whose state is outside its enum",
            method: "PUT",
            uri: format!("/{bucket}?metadataInventoryTable"),
            payload: format!(
                "<InventoryTableConfiguration xmlns=\"{XMLNS}\">\
                 <ConfigurationState>{OUTSIDE_EVERY_VOCABULARY}</ConfigurationState>\
                 </InventoryTableConfiguration>"
            ),
            code: INVALID_REQUEST.to_string(),
            message: INVALID_REQUEST_MESSAGE.to_string(),
        },
        Row {
            case: "a journal-table update whose record expiration is outside its enum",
            method: "PUT",
            uri: format!("/{bucket}?metadataJournalTable"),
            payload: format!(
                "<JournalTableConfiguration xmlns=\"{XMLNS}\"><RecordExpiration>\
                 <Expiration>{OUTSIDE_EVERY_VOCABULARY}</Expiration></RecordExpiration>\
                 </JournalTableConfiguration>"
            ),
            code: INVALID_REQUEST.to_string(),
            message: INVALID_REQUEST_MESSAGE.to_string(),
        },
    ]
}

/// RULE: a value a request's XML payload carries that the published schema ADMITS and that
/// breaks a rule of its own is refused 400 with the code and the fixed sentence S3 publishes
/// for that rule on the payload's own API family; `MalformedXML` and its own fixed sentence are
/// left for a document that does not match the schema.
#[tokio::test]
async fn a_value_the_schema_admits_that_breaks_its_own_rule_states_that_rules_refusal() {
    let router = router();
    let name = "payload-semantic-refusals";
    bucket_with_an_object(&router, name).await;

    for row in rows(name) {
        let Row {
            case,
            method,
            uri,
            payload,
            code,
            message,
        } = row;
        let refused = send(&router, method, &uri, &[], &payload).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            code,
            "case {case:?}: expected the code {code:?}, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.error_message(),
            message,
            "case {case:?}: expected the message {message:?}, got {:?}",
            refused.error_message()
        );
    }
}

/// RULE: the refusal of a tag whose key states nothing names the TAG it is about, carrying the
/// key as the request sent it in a `<TagKey>` member of the error document — the only thing
/// that says which tag of the set the caller must change, since the sentence names none.
#[tokio::test]
async fn a_refused_tag_key_travels_in_the_refusals_own_member() {
    let router = router();
    let name = "payload-refusal-tag-member";
    bucket_with_an_object(&router, name).await;

    for (case, uri) in [
        ("the bucket's tag set", format!("/{name}?tagging")),
        ("the object's tag set", format!("/{name}/{KEY}?tagging")),
    ] {
        let refused = send(&router, "PUT", &uri, &[], &tagging(EMPTY_KEY_TAG)).await;
        assert_eq!(
            refused.element("TagKey").as_deref(),
            Some(""),
            "case {case:?}: the refusal must name the key as sent, got body {:?}",
            text(&refused)
        );
    }
}

/// RULE: a payload refused for one of its values writes nothing — the tag set the resource
/// carried before the call is the one a read reports after it.
#[tokio::test]
async fn a_payload_refused_for_one_of_its_values_stores_nothing() {
    let router = router();
    let name = "payload-refusal-stores-nothing";
    bucket_with_an_object(&router, name).await;

    let held: Vec<(String, String)> = vec![("team".to_string(), "analytics".to_string())];
    let empty_key: Vec<(String, String)> = vec![(String::new(), "held".to_string())];

    // `PutBucketTagging` answers 204 and `PutObjectTagging` 200 — the success status each one's
    // model declares — so each write is asserted against its own.
    let stored = put_bucket_tagging(&router, name, &held).await;
    assert_eq!(
        stored.status, 204,
        "the bucket's tag set must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );
    let refused = put_bucket_tagging(&router, name, &empty_key).await;
    assert_eq!(
        refused.error_code(),
        INVALID_TAG,
        "case \"the bucket's tag set\": a key below its published floor is an InvalidTag, got \
         {:?}",
        text(&refused)
    );
    assert_eq!(
        tag_set_of(&get_bucket_tagging(&router, name).await),
        held,
        "case \"the bucket's tag set\": the refused write must leave the stored tag set exactly \
         as it was"
    );

    let stored = put_object_tagging(&router, name, KEY, &held).await;
    assert_eq!(
        stored.status, 200,
        "the object's tag set must be stored first, got {} with body {:?}",
        stored.status,
        text(&stored)
    );
    let refused = put_object_tagging(&router, name, KEY, &empty_key).await;
    assert_eq!(
        refused.error_code(),
        INVALID_TAG,
        "case \"the object's tag set\": a key below its published floor is an InvalidTag, got \
         {:?}",
        text(&refused)
    );
    assert_eq!(
        tag_set_of(&get_object_tagging(&router, name, KEY, "").await),
        held,
        "case \"the object's tag set\": the refused write must leave the stored tag set exactly \
         as it was"
    );
}

/// RULE: an ACL `Grant` naming a `Permission` or a `Grantee` type outside the vocabulary its
/// own enum publishes is no grant S3 can hold, which it refuses as an ACL that does not
/// validate rather than as a payload whose shape is wrong.
#[tokio::test]
async fn an_acl_grant_outside_its_published_vocabulary_is_refused_as_an_acl() {
    let router = router();
    let name = "payload-refusal-acl";
    let created = create_bucket(&router, name, None, None).await;
    assert_eq!(
        created.status, 200,
        "the bucket must be created first, got {} with body {:?}",
        created.status,
        text(&created)
    );
    // ACLs are disabled on a fresh bucket ("by default, `ObjectOwnership` is set to
    // `BucketOwnerEnforced` and ACLs are disabled"), so the bucket is switched to the setting
    // under which an ACL write is a write of an ACL at all.
    let enabled = put_ownership_controls(&router, name, &["ObjectWriter"]).await;
    assert_eq!(
        enabled.status, 200,
        "the bucket must take the ObjectWriter ownership setting, got {} with body {:?}",
        enabled.status,
        text(&enabled)
    );

    let owner = canonical_user_id();
    for (case, grant) in [
        (
            "a grant whose Permission is outside the published set",
            GrantXml::user(&owner, OUTSIDE_EVERY_VOCABULARY),
        ),
        (
            "a grant whose Grantee type is outside the published set",
            GrantXml {
                grantee_type: OUTSIDE_EVERY_VOCABULARY,
                named_by: Some(("ID", &owner)),
                permission: Some("READ"),
            },
        ),
    ] {
        let refused = put_acl(
            &router,
            name,
            &[],
            &access_control_policy(Some(&owner), &[grant]),
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with body {:?}",
            refused.status,
            text(&refused)
        );
        assert_eq!(
            refused.error_code(),
            MALFORMED_ACL,
            "case {case:?}: expected {MALFORMED_ACL}, got {:?}",
            refused.error_code()
        );
        assert_eq!(
            refused.error_message(),
            MALFORMED_ACL_MESSAGE,
            "case {case:?}: expected the sentence that code publishes, got {:?}",
            refused.error_message()
        );
    }
}


