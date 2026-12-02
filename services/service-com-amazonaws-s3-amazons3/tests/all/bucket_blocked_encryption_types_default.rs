// SPDX-License-Identifier: CC0-1.0

//! The blocked encryption types a general purpose bucket carries OF ITS OWN: what a read of
//! the subresource reports for a configuration that named no set, and what a write supplying
//! its own encryption key is answered by such a bucket.
//!
//! RULE: `BlockedEncryptionTypes` is "a bucket-level setting for Amazon S3 general purpose
//! buckets used to prevent the upload of new objects encrypted with the specified server-side
//! encryption type", and "currently, this parameter only supports blocking or unblocking
//! server-side encryption with customer-provided keys (SSE-C)"
//! (`smithy_query(query="doc",shape="ServerSideEncryptionRule",member="BlockedEncryptionTypes")`)
//! — a SETTING, so a general purpose bucket carries it whether or not a `PutBucketEncryption`
//! named one: where the configuration in force names no set at all, every rule it reports
//! carries the customer-key type, exactly as a rule that named no `BucketKeyEnabled` is
//! reported with the Bucket Key off. The write path reads that same set, so an upload
//! presenting its own key into such a bucket is refused 403 `AccessDenied` with the sentence
//! naming the setting, and nothing is stored.
//!
//! The rows differ along what the rule generalises over: HOW the bucket came by the
//! configuration in force (nothing configured, an algorithm alone, an algorithm with the
//! Bucket Key on, an SSE-KMS algorithm naming a key, a configuration withdrawn by a reset) and
//! — for the two contrast rows — the set a configuration DOES name, which is what the report
//! and the write verdict then follow. Each row is also driven through both writes that present
//! such a key (`PutObject` and the multipart `CreateMultipartUpload`), both authorized under
//! the same `s3:PutObject` action.
//!
//! Every assertion drives a real HTTP request through the router, so what is pinned is the wire
//! behaviour; the payload writer, the reported-rule reader and the key headers are the ones the
//! encryption and customer-key suites beside this one own.

use service_com_amazonaws_s3_amazons3::state::caller_principal_arn;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_encryption::{
    get_encryption, put_encryption, reported_rules, Rule, ENCRYPTION_TYPE_VALUES,
};
use super::bucket_encryption_delete::delete_encryption;
use super::bucket_lifecycle::{router, send, send_bytes};
use super::object_and_tagging_roundtrip::{bucket, put_object, text};
use super::object_customer_key_encryption::{borrowed, customer_key, presenting};

/// The two published `EncryptionType` values, from the model-derived list the encryption suite
/// owns (`[NONE, SSE-C]`): the first blocks no upload at all, the second names server-side
/// encryption with customer-provided keys.
const PERMITTED_TYPE: &str = ENCRYPTION_TYPE_VALUES[0];
const CUSTOMER_KEY_TYPE: &str = ENCRYPTION_TYPE_VALUES[1];

/// The action a write — and a multipart initiation — is authorized under.
const PUT_OBJECT_ACTION: &str = "s3:PutObject";

/// What a write the bucket's setting refuses is answered with.
const ACCESS_DENIED: &str = "AccessDenied";

/// A KMS key in the ARN form `KMSMasterKeyID` documents.
const KEY_ARN: &str = "arn:aws:kms:us-east-1:111122223333:key/1234abcd-12ab-34cd-56ef-1234567890ab";

/// The bytes every probe write carries.
const PROBE_BODY: &[u8] = b"the bytes a customer-provided key would seal";

/// The sentence S3 answers a write that supplies its own key into a bucket whose setting blocks
/// that type with, for the object `key` in `bucket`.
///
/// Spelled out here rather than read from the crate, so the wording a client branches on has
/// something to be wrong about: its only variable parts are the principal the request signed
/// for and the ARN of the object the write addressed, both from the request.
fn blocked_message(bucket_name: &str, key: &str) -> String {
    format!(
        "User: {} is not authorized to perform: {PUT_OBJECT_ACTION} on resource: \
         \"arn:aws:s3:::{bucket_name}/{key}\" because this bucket has blocked upload requests \
         that specify Server Side Encryption with Customer provided keys (SSE-C). Please \
         specify a different server-side encryption type.",
        caller_principal_arn()
    )
}

/// One row: the case, the bucket it stands up, the configurations it puts in order, whether a
/// reset follows them, the blocked set the read must then report, and the key material its
/// writes present.
struct Row {
    case: &'static str,
    bucket_name: &'static str,
    puts: Vec<Vec<Rule>>,
    reset: bool,
    reported_block: Vec<&'static str>,
    key_seed: u8,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a bucket no put has configured",
            bucket_name: "default-block-unconfigured",
            puts: Vec::new(),
            reset: false,
            reported_block: vec![CUSTOMER_KEY_TYPE],
            key_seed: 3,
        },
        Row {
            case: "a configuration naming the SSE-S3 algorithm alone",
            bucket_name: "default-block-sse-s3",
            puts: vec![vec![Rule::by_default("AES256")]],
            reset: false,
            reported_block: vec![CUSTOMER_KEY_TYPE],
            key_seed: 5,
        },
        Row {
            case: "a configuration naming the algorithm with the Bucket Key on",
            bucket_name: "default-block-bucket-key",
            puts: vec![vec![Rule::by_default("AES256").with_bucket_key(true)]],
            reset: false,
            reported_block: vec![CUSTOMER_KEY_TYPE],
            key_seed: 7,
        },
        Row {
            case: "a configuration naming an SSE-KMS algorithm and a key",
            bucket_name: "default-block-sse-kms",
            puts: vec![vec![Rule::by_default("aws:kms").with_key(KEY_ARN)]],
            reset: false,
            reported_block: vec![CUSTOMER_KEY_TYPE],
            key_seed: 11,
        },
        Row {
            case: "a configuration that named a set, withdrawn by a reset",
            bucket_name: "default-block-reset",
            puts: vec![vec![
                Rule::by_default("AES256").blocking(&[PERMITTED_TYPE])
            ]],
            reset: true,
            reported_block: vec![CUSTOMER_KEY_TYPE],
            key_seed: 13,
        },
        Row {
            case: "a configuration naming the published value that blocks nothing",
            bucket_name: "default-block-permitting",
            puts: vec![vec![
                Rule::by_default("AES256").blocking(&[PERMITTED_TYPE])
            ]],
            reset: false,
            reported_block: vec![PERMITTED_TYPE],
            key_seed: 17,
        },
        Row {
            case: "a configuration naming the customer-key type itself",
            bucket_name: "default-block-explicit",
            puts: vec![vec![
                Rule::by_default("AES256").blocking(&[CUSTOMER_KEY_TYPE])
            ]],
            reset: false,
            reported_block: vec![CUSTOMER_KEY_TYPE],
            key_seed: 19,
        },
    ]
}

#[test]
fn the_values_this_suite_names_are_the_ones_the_model_publishes() {
    assert_eq!(
        (PERMITTED_TYPE, CUSTOMER_KEY_TYPE),
        ("NONE", "SSE-C"),
        "the `EncryptionType` values this suite names must be the published ones, got {:?}",
        (PERMITTED_TYPE, CUSTOMER_KEY_TYPE)
    );
}

/// Stand `row`'s bucket up: create it, make each of its puts, and reset it where it asks.
async fn stand_up(router: &MultiServiceRouter, row: &Row) {
    let case = row.case;
    bucket(router, row.bucket_name).await;
    for configuration in &row.puts {
        let put = put_encryption(router, row.bucket_name, configuration).await;
        assert_eq!(
            put.status, 200,
            "case {case:?}: PutBucketEncryption({configuration:?}) must answer 200, got {} with \
             body {:?}",
            put.status,
            text(&put)
        );
    }
    if row.reset {
        let deleted = delete_encryption(router, row.bucket_name, &[]).await;
        assert_eq!(
            deleted.status, 204,
            "case {case:?}: DeleteBucketEncryption must answer the modelled 204, got {} with \
             body {:?}",
            deleted.status,
            text(&deleted)
        );
    }
}

/// RULE: the set a general purpose bucket reports blocked is the one its configuration named,
/// or the setting it carries of its own where the configuration named none.
#[tokio::test]
async fn a_bucket_reports_the_blocked_set_in_force_on_it() {
    let router = router();
    for row in rows() {
        stand_up(&router, &row).await;

        // Read twice: reading REPORTS, so the second read answers exactly what the first did
        // and no member appeared because the bucket was read.
        for round in 1..=2 {
            let read = get_encryption(&router, row.bucket_name).await;
            assert_eq!(
                read.status, 200,
                "case {:?} (round {round}): GetBucketEncryption must answer 200, got {} with \
                 body {:?}",
                row.case,
                read.status,
                text(&read)
            );
            let blocked: Vec<String> = reported_rules(&read)
                .into_iter()
                .filter_map(|rule| rule.blocked_encryption_types)
                .flatten()
                .collect();
            assert_eq!(
                blocked,
                row.reported_block
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<String>>(),
                "case {:?} (round {round}): the read must report {:?}, got {blocked:?} (body \
                 {:?})",
                row.case,
                row.reported_block,
                text(&read)
            );
        }
    }
}

/// RULE, the other half: the set the read reports is the set a write presenting its own
/// encryption key is judged by — refused 403 `AccessDenied` with the sentence naming the
/// setting, and storing nothing, wherever that set names the customer-key type, and served
/// where it does not. Asserted for BOTH writes that present such a key.
#[tokio::test]
async fn the_reported_set_decides_every_write_that_presents_its_own_key() {
    let router = router();
    for row in rows() {
        stand_up(&router, &row).await;
        let blocks = row.reported_block.contains(&CUSTOMER_KEY_TYPE);
        let headers = presenting(&customer_key(row.key_seed));
        let name = row.bucket_name;

        for (write, object_key) in [
            ("PutObject", "probe/one-shot.bin"),
            ("CreateMultipartUpload", "probe/multipart.bin"),
        ] {
            let case = format!("{:?} through {write}", row.case);
            let answered = if write == "PutObject" {
                put_object(&router, name, object_key, PROBE_BODY, &borrowed(&headers)).await
            } else {
                send_bytes(
                    &router,
                    "POST",
                    &format!("/{name}/{object_key}?uploads"),
                    &borrowed(&headers),
                    b"",
                )
                .await
            };

            if blocks {
                assert_eq!(
                    (answered.status, answered.error_code()),
                    (403, ACCESS_DENIED.to_string()),
                    "case {case}: the set in force blocks the type, so the write must be \
                     refused, got {} with body {:?}",
                    answered.status,
                    text(&answered)
                );
                assert_eq!(
                    answered.error_message(),
                    blocked_message(name, object_key),
                    "case {case}: the refusal must state the sentence naming the setting, got \
                     {:?}",
                    answered.error_message()
                );
            } else {
                assert_eq!(
                    answered.status, 200,
                    "case {case}: the set in force blocks the type nowhere, so the write must \
                     be served, got {} with body {:?}",
                    answered.status,
                    text(&answered)
                );
            }
        }

        // And a refused write left nothing behind: no object and no upload. A served one is
        // the contrast row, which holds both.
        let listed = send(&router, "GET", &format!("/{name}?list-type=2"), &[], "").await;
        assert_eq!(
            listed.elements("Key").is_empty(),
            blocks,
            "case {:?}: a refused write must store nothing and a served one must store \
             something, got {:?}",
            row.case,
            text(&listed)
        );
        let uploads = send(&router, "GET", &format!("/{name}?uploads"), &[], "").await;
        assert_eq!(
            uploads.elements("UploadId").is_empty(),
            blocks,
            "case {:?}: a refused initiation must register no upload and a served one must \
             register one, got {:?}",
            row.case,
            text(&uploads)
        );
    }
}
