// SPDX-License-Identifier: CC0-1.0

//! Blocking an encryption type is an OPT-IN: what a bucket reports blocked, and what it
//! refuses, is what a `PutBucketEncryption` NAMED.
//!
//! RULE: a bucket-level block on an encryption type exists only where the configuration in
//! force named one — "you can also block encryption types using this operation"
//! (`smithy_query(query="doc",shape="PutBucketEncryption")`), and
//! `BlockedEncryptionTypes$EncryptionType` is "the object encryption type that you want to
//! block or unblock" (`smithy_query(query="shape",shape="BlockedEncryptionTypes")`), while the
//! configuration a bucket carries until a put configures one is the algorithm default alone
//! ("by default, all buckets have a default encryption configuration that uses server-side
//! encryption with Amazon S3 managed keys (SSE-S3)", same documentation). So a rule that named
//! no set is reported WITHOUT a `BlockedEncryptionTypes` member, and a write presenting its own
//! encryption key into such a bucket is served.
//!
//! Two consequences this suite pins, which the suites beside it do not:
//!
//! * the reported configuration ROUND-TRIPS: a client that hands the rules it was given back
//!   to `PutBucketEncryption` (Get → Put → Get) gets the same rules again and the same verdict
//!   on a write supplying its own key — a report carrying a block the bucket never had would
//!   turn that round-trip into a hardening the caller never asked for; and
//! * a bucket nothing has configured SERVES a write that supplies its own encryption key, and
//!   serves it back to a read presenting the same key.
//!
//! The rows differ along what the rule generalises over: whether the bucket was configured at
//! all, WHICH algorithm the configuration names and whether a KMS key or the S3 Bucket Key
//! accompanies it, whether a rule names a blocked set and WHICH published `EncryptionType`
//! values it names, how MANY rules the configuration carries and which of them name a set,
//! and whether a later configuration or a reset withdrew one that named a set — and, for the
//! served write, the key material, the FORM of the object key and the size of the payload.

use smithy_server_runtime::MultiServiceRouter;

use super::bucket_encryption::{
    as_reported, default_rule, get_encryption, put_encryption, reported_rules, Rule,
    ENCRYPTION_TYPE_VALUES, SERVER_SIDE_ENCRYPTION_VALUES,
};
use super::bucket_encryption_delete::delete_encryption;
use super::bucket_lifecycle::router;
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};
use super::object_customer_key_encryption::{
    borrowed, customer_key, key_digest, presenting, KEY_MD5_HEADER,
};

/// The element a rule carries a blocked set in — the member's own name, since the model puts
/// no `xmlName` on it (`smithy_query(query="shape",shape="ServerSideEncryptionRule")`).
const BLOCKED_ELEMENT: &str = "BlockedEncryptionTypes";

/// The two published `EncryptionType` values, from the model-derived list the encryption suite
/// owns: the first blocks no upload, the second names server-side encryption with
/// customer-provided keys.
const PERMITTED_TYPE: &str = ENCRYPTION_TYPE_VALUES[0];
const CUSTOMER_KEY_TYPE: &str = ENCRYPTION_TYPE_VALUES[1];

/// SSE-S3 and the two SSE-KMS algorithms, from the same published list — a `KMSMasterKeyID` is
/// "allowed if and only if `SSEAlgorithm` is set to `aws:kms` or `aws:kms:dsse`"
/// (`ServerSideEncryptionByDefault$KMSMasterKeyID`).
const SSE_S3: &str = SERVER_SIDE_ENCRYPTION_VALUES[0];
const SSE_KMS: &str = SERVER_SIDE_ENCRYPTION_VALUES[3];
const DUAL_LAYER_SSE_KMS: &str = SERVER_SIDE_ENCRYPTION_VALUES[4];

/// A KMS key in the ARN form `KMSMasterKeyID` documents ("you can specify the key ID, key
/// alias, or the Amazon Resource Name (ARN) of the KMS key").
const KEY_ARN: &str = "arn:aws:kms:us-east-1:111122223333:key/1234abcd-12ab-34cd-56ef-1234567890ab";

/// The bytes each probe write carries.
const PROBE_BODY: &[u8] = b"the bytes a customer-provided key would seal";

/// What a write refused by a bucket's blocked set is answered with.
const ACCESS_DENIED: &str = "AccessDenied";

/// One row: how the bucket came to carry the configuration it carries.
///
/// What it must REPORT and whether it must refuse a write supplying its own key are DERIVED
/// from that history ([`in_force`] and [`blocks_customer_keys`]) rather than stated beside it,
/// so a row states only what it did.
struct Row {
    case: &'static str,
    bucket_name: &'static str,
    /// Each `PutBucketEncryption` the row makes, in order; empty for a bucket no put has
    /// configured.
    puts: Vec<Vec<Rule>>,
    /// Whether a `DeleteBucketEncryption` follows those puts.
    reset: bool,
    /// The key material the row's writes present, as a seed, so every row presents a
    /// different key.
    key_seed: u8,
}

/// The rules `row` must report: the last configuration it put, as a read reports one, or the
/// rule a bucket with no configuration of its own reports ([`default_rule`], the encryption
/// suite's own reading of the documented default) where it put none or reset the one it put.
fn in_force(row: &Row) -> Vec<Rule> {
    match row.puts.last() {
        Some(rules) if !row.reset => as_reported(rules),
        _ => vec![default_rule()],
    }
}

/// Whether `rules` name the customer-key type among the types they block — the one type the
/// setting supports today ("currently, this parameter only supports blocking or unblocking
/// server-side encryption with customer-provided keys (SSE-C)",
/// `ServerSideEncryptionRule$BlockedEncryptionTypes`).
fn blocks_customer_keys(rules: &[Rule]) -> bool {
    rules.iter().any(|rule| {
        rule.blocked_encryption_types
            .as_deref()
            .is_some_and(|blocked| blocked.iter().any(|kind| kind == CUSTOMER_KEY_TYPE))
    })
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a bucket no put has configured",
            bucket_name: "opt-in-unconfigured",
            puts: Vec::new(),
            reset: false,
            key_seed: 13,
        },
        Row {
            case: "an SSE-KMS default naming no key, as a toolkit staging bucket declares",
            bucket_name: "opt-in-kms-no-key",
            puts: vec![vec![Rule::by_default(SSE_KMS)]],
            reset: false,
            key_seed: 17,
        },
        Row {
            case: "an SSE-KMS default naming a key ARN, with the Bucket Key on",
            bucket_name: "opt-in-kms-keyed",
            puts: vec![vec![Rule::by_default(SSE_KMS)
                .with_key(KEY_ARN)
                .with_bucket_key(true)]],
            reset: false,
            key_seed: 19,
        },
        Row {
            case: "a dual-layer SSE-KMS default",
            bucket_name: "opt-in-dsse-kms",
            puts: vec![vec![Rule::by_default(DUAL_LAYER_SSE_KMS)]],
            reset: false,
            key_seed: 23,
        },
        Row {
            case: "a rule naming only the Bucket Key",
            bucket_name: "opt-in-bucket-key-only",
            puts: vec![vec![Rule::bucket_key_only(true)]],
            reset: false,
            key_seed: 29,
        },
        Row {
            case: "a rule naming the published value that blocks nothing",
            bucket_name: "opt-in-permitting",
            puts: vec![vec![Rule::by_default(SSE_S3).blocking(&[PERMITTED_TYPE])]],
            reset: false,
            key_seed: 31,
        },
        Row {
            case: "a rule naming the customer-key type",
            bucket_name: "opt-in-blocking",
            puts: vec![vec![Rule::by_default(SSE_S3).blocking(&[CUSTOMER_KEY_TYPE])]],
            reset: false,
            key_seed: 37,
        },
        Row {
            case: "a rule naming both published types",
            bucket_name: "opt-in-blocking-both",
            puts: vec![vec![
                Rule::by_default(SSE_KMS).blocking(&ENCRYPTION_TYPE_VALUES)
            ]],
            reset: false,
            key_seed: 41,
        },
        Row {
            case: "two rules, only the second of which names a set",
            bucket_name: "opt-in-two-rules",
            puts: vec![vec![
                Rule::by_default(SSE_KMS).with_key(KEY_ARN),
                Rule::bucket_key_only(true).blocking(&[CUSTOMER_KEY_TYPE]),
            ]],
            reset: false,
            key_seed: 43,
        },
        Row {
            case: "a configuration naming no set replacing one that blocked the customer-key \
                   type",
            bucket_name: "opt-in-withdrawn",
            puts: vec![
                vec![Rule::by_default(SSE_S3).blocking(&[CUSTOMER_KEY_TYPE])],
                vec![Rule::by_default(SSE_KMS)],
            ],
            reset: false,
            key_seed: 47,
        },
        Row {
            case: "a blocking configuration withdrawn by a reset",
            bucket_name: "opt-in-reset",
            puts: vec![vec![Rule::by_default(SSE_S3).blocking(&[CUSTOMER_KEY_TYPE])]],
            reset: true,
            key_seed: 53,
        },
    ]
}

#[test]
fn the_values_this_suite_names_are_the_ones_the_model_publishes() {
    // The values picked out of each published list, so an index that drifted is a failure
    // here rather than a row that tests something else.
    assert_eq!(
        (PERMITTED_TYPE, CUSTOMER_KEY_TYPE),
        ("NONE", "SSE-C"),
        "the `EncryptionType` values this suite names must be the published ones, got {:?}",
        (PERMITTED_TYPE, CUSTOMER_KEY_TYPE)
    );
    assert_eq!(
        (SSE_S3, SSE_KMS, DUAL_LAYER_SSE_KMS),
        ("AES256", "aws:kms", "aws:kms:dsse"),
        "the `ServerSideEncryption` values this suite names must be the published ones, got \
         {:?}",
        (SSE_S3, SSE_KMS, DUAL_LAYER_SSE_KMS)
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

/// Read the configuration back and assert it is `expected`, in the parsed view and on the
/// bytes: the blocked container appears once per rule that named a set, and not at all for a
/// rule that named none.
async fn assert_reports(
    router: &MultiServiceRouter,
    bucket_name: &str,
    case: &str,
    expected: &[Rule],
) -> Vec<Rule> {
    let read = get_encryption(router, bucket_name).await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: GetBucketEncryption({bucket_name:?}) must answer 200, got {} with body \
         {:?}",
        read.status,
        text(&read)
    );
    let reported = reported_rules(&read);
    assert_eq!(
        reported, expected,
        "case {case:?}: {bucket_name:?} must report {expected:?}, got {reported:?} (body {:?})",
        text(&read)
    );
    let naming_a_set = expected
        .iter()
        .filter(|rule| rule.blocked_encryption_types.is_some())
        .count();
    let occurrences = text(&read).matches(&format!("<{BLOCKED_ELEMENT}>")).count();
    assert_eq!(
        occurrences, naming_a_set,
        "case {case:?}: {bucket_name:?} must carry {naming_a_set} <{BLOCKED_ELEMENT}> \
         element(s), got {occurrences} (body {:?})",
        text(&read)
    );
    reported
}

/// RULE: a rule is reported with a blocked set exactly where the configuration in force named
/// one, so a bucket nothing has blocked on reports no such member at all.
#[tokio::test]
async fn a_blocked_set_is_reported_only_where_a_configuration_named_one() {
    let router = router();
    for row in rows() {
        let expected = in_force(&row);
        stand_up(&router, &row).await;
        assert_reports(&router, row.bucket_name, row.case, &expected).await;

        // Reading reports, it does not configure: a second read answers exactly what the
        // first did, so no member appeared because the bucket was read.
        assert_reports(&router, row.bucket_name, row.case, &expected).await;
    }
}

/// What a probe write was answered: its status, and the error code where it was refused.
type Verdict = (u16, String);

/// Write one object presenting a customer-provided key derived from `seed`, and answer the
/// verdict the bucket gave it.
async fn probe_customer_key_write(
    router: &MultiServiceRouter,
    bucket_name: &str,
    object_key: &str,
    seed: u8,
) -> (Verdict, Option<String>) {
    let key = customer_key(seed);
    let headers = presenting(&key);
    let written = put_object(
        router,
        bucket_name,
        object_key,
        PROBE_BODY,
        &borrowed(&headers),
    )
    .await;
    let verdict = if written.status == 200 {
        (written.status, String::new())
    } else {
        (written.status, written.error_code())
    };
    (verdict, written.header(KEY_MD5_HEADER))
}

/// The verdict a bucket owes a write presenting its own key, given the rules it reports.
fn owed_verdict(reported: &[Rule]) -> Verdict {
    if blocks_customer_keys(reported) {
        (403, ACCESS_DENIED.to_string())
    } else {
        (200, String::new())
    }
}

/// RULE (invariant, round trip): the rules `GetBucketEncryption` reports are rules
/// `PutBucketEncryption` accepts, and putting them back leaves the bucket exactly where it was
/// — the same rules reported again, and the same verdict on a write that supplies its own
/// encryption key. A report carrying a block the bucket never had would make that round-trip a
/// hardening the caller never asked for.
#[tokio::test]
async fn the_reported_rules_round_trip_through_a_put_unchanged() {
    let router = router();
    for row in rows() {
        let case = row.case;
        let name = row.bucket_name;
        stand_up(&router, &row).await;

        // What the bucket reports, and what it does, BEFORE the round trip.
        let before = assert_reports(&router, name, case, &in_force(&row)).await;
        let (verdict_before, digest_before) =
            probe_customer_key_write(&router, name, "probe/before.bin", row.key_seed).await;
        assert_eq!(
            verdict_before,
            owed_verdict(&before),
            "case {case:?}: the rules {before:?} owe the write {:?}, got {verdict_before:?}",
            owed_verdict(&before)
        );

        // The reported rules handed straight back to the put that configures them.
        let returned = put_encryption(&router, name, &before).await;
        assert_eq!(
            returned.status, 200,
            "case {case:?}: PutBucketEncryption of the rules the bucket reported ({before:?}) \
             must answer 200, got {} with body {:?}",
            returned.status,
            text(&returned)
        );

        // And nothing moved: the same rules, and the same verdict on the same write.
        let after = assert_reports(&router, name, case, &before).await;
        let (verdict_after, digest_after) =
            probe_customer_key_write(&router, name, "probe/after.bin", row.key_seed).await;
        assert_eq!(
            verdict_after, verdict_before,
            "case {case:?}: the round trip must leave the write answered as it was \
             ({verdict_before:?}), got {verdict_after:?} with the rules {after:?}"
        );
        assert_eq!(
            digest_after, digest_before,
            "case {case:?}: the round trip must leave the write reporting the same key digest \
             ({digest_before:?}), got {digest_after:?}"
        );
    }
}

/// One row of the served-write table: the case, the object key it writes and the bytes it
/// writes there.
struct Served {
    case: &'static str,
    object_key: &'static str,
    key_seed: u8,
    body: Vec<u8>,
}

/// RULE: a bucket no `PutBucketEncryption` has configured blocks no encryption type, so a
/// write that supplies its OWN encryption key is served and the object is served back to a
/// read presenting the same key.
///
/// The rows differ along the key material, the FORM of the object key and the size of the
/// payload — none of which the rule depends on.
#[tokio::test]
async fn a_bucket_no_put_has_configured_serves_a_write_supplying_its_own_key() {
    let router = router();
    let name = "opt-in-default-permits";
    bucket(&router, name).await;

    let rows = [
        Served {
            case: "a plain key name",
            object_key: "secret.bin",
            key_seed: 59,
            body: b"the bytes a customer key sealed".to_vec(),
        },
        Served {
            case: "a key with / separators",
            object_key: "deep/dir/secret.bin",
            key_seed: 61,
            body: vec![0x5A; 4_096],
        },
        Served {
            case: "an empty object",
            object_key: "empty.bin",
            key_seed: 67,
            body: Vec::new(),
        },
    ];

    for Served {
        case,
        object_key,
        key_seed,
        body,
    } in &rows
    {
        let key = customer_key(*key_seed);
        let digest = key_digest(&key);
        let headers = presenting(&key);
        let written = put_object(&router, name, object_key, body, &borrowed(&headers)).await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: a bucket no put has configured blocks nothing, so the write must be \
             served, got {} with body {:?}",
            written.status,
            text(&written)
        );
        assert_eq!(
            written.header(KEY_MD5_HEADER).as_deref(),
            Some(digest.as_str()),
            "case {case:?}: the write must report the digest of the key it was given, got {:?}",
            written.header(KEY_MD5_HEADER)
        );

        let served = get_object(&router, name, object_key, "", &borrowed(&headers)).await;
        assert_eq!(
            served.status, 200,
            "case {case:?}: a read presenting the same key must be served, got {} with body {:?}",
            served.status,
            text(&served)
        );
        assert_eq!(
            served.body.as_ref(),
            body.as_slice(),
            "case {case:?}: the read must serve the stored bytes, got {} bytes",
            served.body.len()
        );
    }

    // And the bucket still reports what it always did: serving such a write configures
    // nothing.
    let read = get_encryption(&router, name).await;
    let reported = reported_rules(&read);
    assert_eq!(
        reported,
        vec![default_rule()],
        "the bucket must still report {:?}, got {reported:?} (body {:?})",
        vec![default_rule()],
        text(&read)
    );
}
