// SPDX-License-Identifier: CC0-1.0

//! WHICH buckets the blocked-encryption-type setting of a default-encryption rule belongs to,
//! and what it decides on each kind.
//!
//! RULE: the `BlockedEncryptionTypes` a `GetBucketEncryption` rule is reported with is the set
//! that rule's configuration NAMED, or — where it named none — the set the bucket carries of
//! its own: the blocked set is "a bucket-level setting for Amazon S3 general purpose buckets
//! used to prevent the upload of new objects encrypted with the specified server-side
//! encryption type"
//! (`smithy_query(query="doc",shape="ServerSideEncryptionRule",member="BlockedEncryptionTypes")`),
//! and a general purpose bucket carries the customer-key type blocked until a put names a set
//! of its own, whichever algorithm or Bucket Key setting its configuration states. A DIRECTORY
//! bucket is not the kind of bucket the setting belongs to, so no rule of one is reported with
//! that member at all.
//!
//! What the KIND of bucket decides is what the setting then DOES: a general purpose bucket
//! whose set in force names the customer-key type refuses a write presenting such a key for
//! that setting, while a DIRECTORY bucket refuses that write for its own, differently worded
//! reason whatever its encryption configuration says.
//!
//! Why it matters: the set this read reports is the set the WRITE path refuses an upload for
//! (`state::Bucket::blocks_customer_key_encryption` reads the same rules in force), so a member
//! reported for a bucket whose writes nothing refuses would tell a compliance reader that the
//! bucket blocks an encryption type it in fact serves. Both sides are asserted below.
//!
//! The rows differ along what the rule generalises over: the KIND of bucket, whether the bucket
//! was configured at all, which algorithm its configuration names (SSE-S3, SSE-KMS and
//! dual-layer SSE-KMS), whether a KMS key or the S3 Bucket Key accompanies it, whether the rule
//! names a blocked set and which `EncryptionType` value it names, and how many rules the
//! configuration carries.

use service_com_amazonaws_s3_amazons3::state::DEFAULT_SSE_ALGORITHM;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_encryption::{
    default_rule, directory_default_rule, get_encryption, put_encryption, reported_rules, Rule,
    ENCRYPTION_TYPE_VALUES, SERVER_SIDE_ENCRYPTION_VALUES,
};
use super::bucket_lifecycle::{router, Answer};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};

/// The element a reported rule carries its blocked set in, which is what this suite is about
/// (the member's own name: the model puts no `xmlName` on it).
const BLOCKED_ELEMENT: &str = "BlockedEncryptionTypes";

/// The two `EncryptionType` values the enum publishes, read off the model-derived list this
/// crate's encryption suite re-derives (`ENCRYPTION_TYPE_VALUES` reports `[NONE, SSE-C]`): the
/// first blocks no upload at all, the second names server-side encryption with
/// customer-provided keys.
const PERMITTED_TYPE: &str = ENCRYPTION_TYPE_VALUES[0];
const CUSTOMER_KEY_TYPE: &str = ENCRYPTION_TYPE_VALUES[1];

/// The two SSE-KMS algorithms of the published `ServerSideEncryption` catalog
/// (`SERVER_SIDE_ENCRYPTION_VALUES` reports `[AES256, aws:fsx, aws:backup, aws:kms,
/// aws:kms:dsse]`), named by position so the rows cannot drift from that list.
const KMS_ALGORITHM: &str = SERVER_SIDE_ENCRYPTION_VALUES[3];
const DUAL_LAYER_KMS_ALGORITHM: &str = SERVER_SIDE_ENCRYPTION_VALUES[4];

/// A KMS key reference in one of the three forms `KMSMasterKeyID` documents ("you can specify
/// the key ID, key alias, or the Amazon Resource Name (ARN) of the KMS key"): the predefined
/// alias of this account's managed key for Amazon S3, which S3 stores and echoes verbatim.
const DECLARED_KEY_REFERENCE: &str = "alias/aws/s3";

/// Which kind of bucket a row stands up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    GeneralPurpose,
    Directory,
}

/// The zone a directory-bucket row places its bucket in; such a bucket's name states that same
/// zone (`<base>--<zone-id>--x-s3`).
const ZONE_ID: &str = "use1-az4";

/// One row: the case, the kind of bucket, the name it is created under, the configuration it
/// puts (none at all for `None`), and the rules the read must then report.
struct Row {
    case: &'static str,
    kind: Kind,
    base_name: &'static str,
    configured: Option<Vec<Rule>>,
    reported: Vec<Rule>,
}

/// Create the row's bucket and answer the name it was created under.
async fn stand_up(router: &MultiServiceRouter, row: &Row) -> String {
    match row.kind {
        Kind::GeneralPurpose => {
            bucket(router, row.base_name).await;
            row.base_name.to_string()
        }
        Kind::Directory => {
            let name = format!("{}--{ZONE_ID}--x-s3", row.base_name);
            directory_bucket(router, &name, ZONE_ID).await;
            name
        }
    }
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a general purpose bucket no put configured",
            kind: Kind::GeneralPurpose,
            base_name: "blockedkind-gp-unconfigured",
            configured: None,
            // The encryption suite's own reading of the rule a general purpose bucket with no
            // configuration of its own reports: the SSE-S3 default with the S3 Bucket Key off,
            // and the customer-key type blocked, the set such a bucket carries.
            reported: vec![default_rule()],
        },
        Row {
            case: "a general purpose bucket configured with a plain SSE-S3 rule",
            kind: Kind::GeneralPurpose,
            base_name: "blockedkind-gp-sse-s3",
            configured: Some(vec![Rule::by_default(DEFAULT_SSE_ALGORITHM)]),
            reported: vec![Rule::by_default(DEFAULT_SSE_ALGORITHM)
                .with_bucket_key(false)
                .blocking(&[CUSTOMER_KEY_TYPE])],
        },
        Row {
            case: "a general purpose bucket configured with an SSE-KMS rule naming a key",
            kind: Kind::GeneralPurpose,
            base_name: "blockedkind-gp-sse-kms",
            configured: Some(vec![
                Rule::by_default(KMS_ALGORITHM).with_key(DECLARED_KEY_REFERENCE)
            ]),
            reported: vec![Rule::by_default(KMS_ALGORITHM)
                .with_key(DECLARED_KEY_REFERENCE)
                .with_bucket_key(false)
                .blocking(&[CUSTOMER_KEY_TYPE])],
        },
        Row {
            case: "a general purpose bucket whose rule NAMES the set that blocks nothing",
            kind: Kind::GeneralPurpose,
            base_name: "blockedkind-gp-named",
            configured: Some(vec![
                Rule::by_default(DEFAULT_SSE_ALGORITHM).blocking(&[PERMITTED_TYPE])
            ]),
            reported: vec![Rule::by_default(DEFAULT_SSE_ALGORITHM)
                .with_bucket_key(false)
                .blocking(&[PERMITTED_TYPE])],
        },
        Row {
            case: "a general purpose bucket whose rule NAMES the customer-key type",
            kind: Kind::GeneralPurpose,
            base_name: "blockedkind-gp-named-customer-key",
            configured: Some(vec![
                Rule::by_default(DEFAULT_SSE_ALGORITHM).blocking(&[CUSTOMER_KEY_TYPE])
            ]),
            reported: vec![Rule::by_default(DEFAULT_SSE_ALGORITHM)
                .with_bucket_key(false)
                .blocking(&[CUSTOMER_KEY_TYPE])],
        },
        Row {
            case: "a directory bucket no put configured",
            kind: Kind::Directory,
            base_name: "blockedkind-dir-unconfigured",
            configured: None,
            reported: vec![directory_default_rule()],
        },
        Row {
            case: "a directory bucket configured with a plain SSE-S3 rule",
            kind: Kind::Directory,
            base_name: "blockedkind-dir-sse-s3",
            configured: Some(vec![Rule::by_default(DEFAULT_SSE_ALGORITHM)]),
            reported: vec![Rule::by_default(DEFAULT_SSE_ALGORITHM).with_bucket_key(false)],
        },
        Row {
            case: "a directory bucket configured with a dual-layer SSE-KMS rule naming a key",
            kind: Kind::Directory,
            base_name: "blockedkind-dir-dsse-kms",
            configured: Some(vec![Rule::by_default(DUAL_LAYER_KMS_ALGORITHM)
                .with_key(DECLARED_KEY_REFERENCE)
                .with_bucket_key(true)]),
            reported: vec![Rule::by_default(DUAL_LAYER_KMS_ALGORITHM)
                .with_key(DECLARED_KEY_REFERENCE)
                .with_bucket_key(true)],
        },
        Row {
            case: "a general purpose bucket whose configuration carries two rules",
            kind: Kind::GeneralPurpose,
            base_name: "blockedkind-gp-two-rules",
            configured: Some(vec![
                Rule::by_default(DEFAULT_SSE_ALGORITHM),
                Rule::bucket_key_only(true),
            ]),
            reported: vec![
                Rule::by_default(DEFAULT_SSE_ALGORITHM)
                    .with_bucket_key(false)
                    .blocking(&[CUSTOMER_KEY_TYPE]),
                Rule::bucket_key_only(true).blocking(&[CUSTOMER_KEY_TYPE]),
            ],
        },
    ]
}

#[tokio::test]
async fn the_blocked_set_a_rule_is_reported_with_is_the_one_in_force_on_its_bucket() {
    let router = router();

    for row in rows() {
        let Row {
            case,
            configured,
            reported: expected,
            ..
        } = &row;
        let name = stand_up(&router, &row).await;
        if let Some(rules) = configured {
            let put = put_encryption(&router, &name, rules).await;
            assert_eq!(
                put.status, 200,
                "case {case:?}: PutBucketEncryption({name:?}) must answer 200, got {} with \
                 body {:?}",
                put.status,
                text(&put)
            );
        }

        let read = get_encryption(&router, &name).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: GetBucketEncryption({name:?}) must answer 200, got {} with body {:?}",
            read.status,
            text(&read)
        );
        let answered = reported_rules(&read);
        assert_eq!(
            &answered, expected,
            "case {case:?}: {name:?} must report {expected:?}, got {answered:?} (body {:?})",
            text(&read)
        );

        // On the WIRE as well as in the parsed view: the container appears once per rule with a
        // set in force on it and not at all for a rule of a bucket the setting does not belong
        // to, which is what a client reading the element sees.
        let carrying_rules = expected
            .iter()
            .filter(|rule| rule.blocked_encryption_types.is_some())
            .count();
        let occurrences = text(&read).matches(&format!("<{BLOCKED_ELEMENT}>")).count();
        assert_eq!(
            occurrences, carrying_rules,
            "case {case:?}: {name:?} must carry {carrying_rules} <{BLOCKED_ELEMENT}> \
             element(s), got {occurrences} (body {:?})",
            text(&read)
        );
    }
}

/// The three headers a write presenting its own encryption key carries
/// (`PutObjectRequest$SSECustomerAlgorithm`, `$SSECustomerKey`, `$SSECustomerKeyMD5`), with the
/// key's digest computed from the key's own bytes: "the 128-bit MD5 digest of the encryption key
/// according to RFC 1321" (`PutObjectRequest$SSECustomerKeyMD5`), base64 encoded.
fn customer_key_headers() -> Vec<(&'static str, String)> {
    use ::base64::Engine;
    use ::md5::Digest;

    let material: Vec<u8> = (0..32_u8).map(|index| index.wrapping_mul(7)).collect();
    let key = ::base64::engine::general_purpose::STANDARD.encode(&material);
    let digest = ::base64::engine::general_purpose::STANDARD.encode(::md5::Md5::digest(&material));
    vec![
        (
            "x-amz-server-side-encryption-customer-algorithm",
            "AES256".to_string(),
        ),
        ("x-amz-server-side-encryption-customer-key", key),
        ("x-amz-server-side-encryption-customer-key-MD5", digest),
    ]
}

/// A write presenting its own encryption key into `name`.
async fn write_presenting_a_customer_key(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
) -> Answer {
    let headers = customer_key_headers();
    let borrowed: Vec<(&str, &str)> = headers
        .iter()
        .map(|(header, value)| (*header, value.as_str()))
        .collect();
    put_object(router, name, key, b"an object", &borrowed).await
}

/// A read of `key` presenting the same key material, so a served write can be shown to have
/// stored the object.
async fn read_presenting_a_customer_key(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
) -> Answer {
    let headers = customer_key_headers();
    let borrowed: Vec<(&str, &str)> = headers
        .iter()
        .map(|(header, value)| (*header, value.as_str()))
        .collect();
    get_object(router, name, key, "", &borrowed).await
}

/// The code and status an authorization refusal carries, which is the class a bucket SETTING
/// refuses a write in ("Access Denied", Amazon S3 "Error responses"), and the ones a directory
/// bucket names a feature it does not have in.
const ACCESS_DENIED: (&str, u16) = ("AccessDenied", 403);
const NOT_IMPLEMENTED: (&str, u16) = ("NotImplemented", 501);

/// The set a read reports blocked, flattened over the rules in force.
fn reported_block(answer: &Answer) -> Vec<String> {
    reported_rules(answer)
        .into_iter()
        .filter_map(|rule| rule.blocked_encryption_types)
        .flatten()
        .collect()
}

/// RULE, the other side of it: a general purpose bucket refuses a write presenting its own
/// encryption key exactly where the set IN FORCE on it names that type — so the bucket refuses
/// the write while it carries its default set and serves it once a configuration names the
/// value that blocks nothing — while a directory bucket, which the setting does not belong to,
/// refuses that write for its own reason and reports no blocked set at all.
#[tokio::test]
async fn the_reported_block_is_the_one_the_write_path_refuses_a_customer_key_for() {
    let router = router();

    let general_purpose = "blockedkind-enforced-gp";
    bucket(&router, general_purpose).await;
    let directory = format!("blockedkind-enforced--{ZONE_ID}--x-s3");
    directory_bucket(&router, &directory, ZONE_ID).await;

    // Nothing configured: the general purpose bucket reports the set it carries and the
    // directory bucket reports none, read before anything is written so each refusal below is
    // compared against what a client was told.
    let unconfigured = get_encryption(&router, general_purpose).await;
    assert_eq!(
        reported_block(&unconfigured),
        vec![CUSTOMER_KEY_TYPE.to_string()],
        "case \"a general purpose bucket no put configured\": the read must report the set the \
         bucket carries, got {:?}",
        text(&unconfigured)
    );
    let directory_read = get_encryption(&router, &directory).await;
    assert!(
        reported_block(&directory_read).is_empty(),
        "case \"a directory bucket\": the read must report no blocked set, got {:?}",
        text(&directory_read)
    );

    // So the general purpose bucket REFUSES the write for that setting, and nothing is stored.
    let refused_by_default =
        write_presenting_a_customer_key(&router, general_purpose, "refused.bin").await;
    assert_eq!(
        (
            refused_by_default.error_code().as_str(),
            refused_by_default.status
        ),
        ACCESS_DENIED,
        "case \"a general purpose bucket no put configured\": the set it carries blocks the \
         type, so the write must be refused, got {} with body {:?}",
        refused_by_default.status,
        text(&refused_by_default)
    );

    // Once its configuration names the value that blocks nothing, the same write is served and
    // the object is there under that key.
    let permitting = put_encryption(
        &router,
        general_purpose,
        &[Rule::by_default(DEFAULT_SSE_ALGORITHM).blocking(&[PERMITTED_TYPE])],
    )
    .await;
    assert_eq!(
        permitting.status, 200,
        "case \"a general purpose bucket configured to block nothing\": the put must answer \
         200, got {} with body {:?}",
        permitting.status,
        text(&permitting)
    );
    let served = write_presenting_a_customer_key(&router, general_purpose, "served.bin").await;
    assert_eq!(
        served.status, 200,
        "case \"a general purpose bucket configured to block nothing\": nothing blocks the \
         type, so the write must be served, got {} with body {:?}",
        served.status,
        text(&served)
    );
    let read_back = read_presenting_a_customer_key(&router, general_purpose, "served.bin").await;
    assert_eq!(
        (read_back.status, read_back.body.as_ref()),
        (200, b"an object".as_slice()),
        "case \"a general purpose bucket configured to block nothing\": the served object must \
         read back, got {} with body {:?}",
        read_back.status,
        text(&read_back)
    );

    // While the directory bucket refuses it for the feature that kind of bucket does not have,
    // which is not the bucket-setting refusal.
    let directory_refused = write_presenting_a_customer_key(&router, &directory, "own.bin").await;
    assert_eq!(
        (
            directory_refused.error_code().as_str(),
            directory_refused.status
        ),
        NOT_IMPLEMENTED,
        "case \"a directory bucket\": a write presenting its own key must be refused for the \
         feature that kind of bucket does not have, got {} with body {:?}",
        directory_refused.status,
        text(&directory_refused)
    );
    assert_eq!(
        directory_refused.error_message(),
        "This bucket does not support server side encryption with a customer provided key.",
        "case \"a directory bucket\": the refusal must name the unsupported feature, got {:?}",
        directory_refused.error_message()
    );

    // Now the general purpose bucket's configuration NAMES the customer-key type: the read
    // reports it, and the same write is refused for that setting.
    let blocking = put_encryption(
        &router,
        general_purpose,
        &[Rule::by_default(DEFAULT_SSE_ALGORITHM).blocking(&[CUSTOMER_KEY_TYPE])],
    )
    .await;
    assert_eq!(
        blocking.status, 200,
        "case \"a general purpose bucket configured to block the type\": the put must answer \
         200, got {} with body {:?}",
        blocking.status,
        text(&blocking)
    );
    let configured = get_encryption(&router, general_purpose).await;
    assert_eq!(
        reported_block(&configured),
        vec![CUSTOMER_KEY_TYPE.to_string()],
        "case \"a general purpose bucket configured to block the type\": the read must report \
         the set its configuration named, got {:?}",
        text(&configured)
    );
    let refused = write_presenting_a_customer_key(&router, general_purpose, "blocked.bin").await;
    assert_eq!(
        (refused.error_code().as_str(), refused.status),
        ACCESS_DENIED,
        "case \"a general purpose bucket configured to block the type\": a write presenting its \
         own key must be refused for the bucket's setting, got {} with body {:?}",
        refused.status,
        text(&refused)
    );
    assert!(
        refused.error_message().contains("Customer provided keys"),
        "case \"a general purpose bucket configured to block the type\": the refusal must name \
         the setting that refused it, got {:?}",
        refused.error_message()
    );

    // And the directory bucket is unmoved by the setting either way: it still answers its own
    // refusal, because the setting is not one that kind of bucket carries.
    let directory_again = write_presenting_a_customer_key(&router, &directory, "own-again.bin").await;
    assert_eq!(
        (
            directory_again.error_code().as_str(),
            directory_again.status
        ),
        NOT_IMPLEMENTED,
        "case \"a directory bucket\": the refusal must not change with another bucket's \
         configuration, got {} with body {:?}",
        directory_again.status,
        text(&directory_again)
    );
}
