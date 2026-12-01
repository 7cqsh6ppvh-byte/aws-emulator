// SPDX-License-Identifier: CC0-1.0

//! WHICH buckets carry the blocked-encryption-type setting a default-encryption rule is
//! reported in force with.
//!
//! RULE: the `BlockedEncryptionTypes` a `GetBucketEncryption` rule is reported with is the set
//! the BUCKET carries — "a bucket-level setting for Amazon S3 general purpose buckets used to
//! prevent the upload of new objects encrypted with the specified server-side encryption type"
//! (`smithy_query(query="doc",shape="ServerSideEncryptionRule",member="BlockedEncryptionTypes")`)
//! — so a general purpose bucket is reported with the set it carries whether a configuration
//! named one or not, a configuration that NAMED a set is reported with that set, and a DIRECTORY
//! bucket, which is not the kind of bucket the setting belongs to, is reported with no such
//! member at all.
//!
//! Why it matters: the set this read reports is the set the WRITE path refuses an upload for
//! (`state::Bucket::blocks_customer_key_encryption` reads the same rules in force), so a member
//! reported for a bucket whose writes nothing refuses would tell a compliance reader that the
//! bucket blocks an encryption type it in fact serves. Both sides are asserted below: the kind
//! of bucket reported WITH the block is the kind whose write presenting its own key is refused
//! for that setting, and the kind reported without it is refused for its own, differently
//! worded reason instead.
//!
//! The rows differ along what the rule generalises over: the KIND of bucket, whether the bucket
//! was configured at all, which algorithm its configuration names (SSE-S3, SSE-KMS and
//! dual-layer SSE-KMS), whether a KMS key accompanies it, whether the rule names a blocked set
//! and which `EncryptionType` value it names, and how many rules the configuration carries.

use service_com_amazonaws_s3_amazons3::state::{DEFAULT_BUCKET_KEY_ENABLED, DEFAULT_SSE_ALGORITHM};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_encryption::{
    get_encryption, put_encryption, reported_rules, Rule, ENCRYPTION_TYPE_VALUES,
    SERVER_SIDE_ENCRYPTION_VALUES,
};
use super::bucket_lifecycle::{router, Answer};
use super::directory_bucket_sessions_and_appends::directory_bucket;
use super::object_and_tagging_roundtrip::{bucket, put_object, text};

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

/// The rule a bucket of `kind` that no `PutBucketEncryption` has configured reports: the SSE-S3
/// default with the S3 Bucket Key off, carrying the blocked set its kind of bucket carries.
fn unconfigured_rule(kind: Kind) -> Rule {
    carrying(
        kind,
        Rule::by_default(DEFAULT_SSE_ALGORITHM).with_bucket_key(DEFAULT_BUCKET_KEY_ENABLED),
    )
}

/// `rule` as a bucket of `kind` reports it when the rule itself names no blocked set: a general
/// purpose bucket carries the customer-key type blocked, and a directory bucket carries no such
/// setting, so there is no member to report.
fn carrying(kind: Kind, rule: Rule) -> Rule {
    match kind {
        Kind::GeneralPurpose => rule.blocking(&[CUSTOMER_KEY_TYPE]),
        Kind::Directory => rule,
    }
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
            reported: vec![unconfigured_rule(Kind::GeneralPurpose)],
        },
        Row {
            case: "a general purpose bucket configured with a plain SSE-S3 rule",
            kind: Kind::GeneralPurpose,
            base_name: "blockedkind-gp-sse-s3",
            configured: Some(vec![Rule::by_default(DEFAULT_SSE_ALGORITHM)]),
            reported: vec![carrying(
                Kind::GeneralPurpose,
                Rule::by_default(DEFAULT_SSE_ALGORITHM).with_bucket_key(false),
            )],
        },
        Row {
            case: "a general purpose bucket configured with an SSE-KMS rule naming a key",
            kind: Kind::GeneralPurpose,
            base_name: "blockedkind-gp-sse-kms",
            configured: Some(vec![
                Rule::by_default(KMS_ALGORITHM).with_key(DECLARED_KEY_REFERENCE)
            ]),
            reported: vec![carrying(
                Kind::GeneralPurpose,
                Rule::by_default(KMS_ALGORITHM)
                    .with_key(DECLARED_KEY_REFERENCE)
                    .with_bucket_key(false),
            )],
        },
        Row {
            case: "a general purpose bucket whose rule NAMES the set it blocks",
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
            case: "a directory bucket no put configured",
            kind: Kind::Directory,
            base_name: "blockedkind-dir-unconfigured",
            configured: None,
            reported: vec![unconfigured_rule(Kind::Directory)],
        },
        Row {
            case: "a directory bucket configured with a plain SSE-S3 rule",
            kind: Kind::Directory,
            base_name: "blockedkind-dir-sse-s3",
            configured: Some(vec![Rule::by_default(DEFAULT_SSE_ALGORITHM)]),
            reported: vec![carrying(
                Kind::Directory,
                Rule::by_default(DEFAULT_SSE_ALGORITHM).with_bucket_key(false),
            )],
        },
        Row {
            case: "a directory bucket configured with a dual-layer SSE-KMS rule naming a key",
            kind: Kind::Directory,
            base_name: "blockedkind-dir-dsse-kms",
            configured: Some(vec![Rule::by_default(DUAL_LAYER_KMS_ALGORITHM)
                .with_key(DECLARED_KEY_REFERENCE)
                .with_bucket_key(true)]),
            reported: vec![carrying(
                Kind::Directory,
                Rule::by_default(DUAL_LAYER_KMS_ALGORITHM)
                    .with_key(DECLARED_KEY_REFERENCE)
                    .with_bucket_key(true),
            )],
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
                carrying(
                    Kind::GeneralPurpose,
                    Rule::by_default(DEFAULT_SSE_ALGORITHM).with_bucket_key(false),
                ),
                carrying(Kind::GeneralPurpose, Rule::bucket_key_only(true)),
            ],
        },
    ]
}

#[tokio::test]
async fn the_blocked_set_a_rule_is_reported_with_is_the_one_its_kind_of_bucket_carries() {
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

        // On the WIRE as well as in the parsed view: the container appears once per rule
        // reported with a blocked set and not at all for a bucket that carries none, which is
        // what a client reading the element sees.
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

/// The code and status an authorization refusal carries, which is the class a bucket SETTING
/// refuses a write in ("Access Denied", Amazon S3 "Error responses"), and the ones a directory
/// bucket names a feature it does not have in.
const ACCESS_DENIED: (&str, u16) = ("AccessDenied", 403);
const NOT_IMPLEMENTED: (&str, u16) = ("NotImplemented", 501);

/// RULE, the other side of it: the kind of bucket whose rule is reported WITH the customer-key
/// type blocked is the kind whose write presenting such a key is refused for that setting, and
/// the kind reported without the member is refused for its own reason instead — so what the read
/// says about the bucket is what the write path does.
#[tokio::test]
async fn the_reported_block_is_the_one_the_write_path_refuses_a_customer_key_for() {
    let router = router();

    let general_purpose = "blockedkind-enforced-gp";
    bucket(&router, general_purpose).await;
    let directory = format!("blockedkind-enforced--{ZONE_ID}--x-s3");
    directory_bucket(&router, &directory, ZONE_ID).await;

    // What each bucket REPORTS, read before anything is written, so the refusal below is
    // compared against the setting a client was told about.
    let reported = |answer: &Answer| {
        reported_rules(answer)
            .into_iter()
            .filter_map(|rule| rule.blocked_encryption_types)
            .flatten()
            .collect::<Vec<String>>()
    };
    let gp_read = get_encryption(&router, general_purpose).await;
    let directory_read = get_encryption(&router, &directory).await;
    assert_eq!(
        reported(&gp_read),
        vec![CUSTOMER_KEY_TYPE.to_string()],
        "case \"a general purpose bucket\": the read must report the blocked set the bucket \
         carries, got {:?}",
        text(&gp_read)
    );
    assert!(
        reported(&directory_read).is_empty(),
        "case \"a directory bucket\": the read must report no blocked set, got {:?}",
        text(&directory_read)
    );

    // And the write path answers each one accordingly.
    let refused = write_presenting_a_customer_key(&router, general_purpose, "blocked.bin").await;
    assert_eq!(
        (refused.error_code().as_str(), refused.status),
        ACCESS_DENIED,
        "case \"a general purpose bucket\": a write presenting its own key must be refused for \
         the bucket's setting, got {} with body {:?}",
        refused.status,
        text(&refused)
    );
    assert!(
        refused.error_message().contains("Customer provided keys"),
        "case \"a general purpose bucket\": the refusal must name the setting that refused it, \
         got {:?}",
        refused.error_message()
    );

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
}
