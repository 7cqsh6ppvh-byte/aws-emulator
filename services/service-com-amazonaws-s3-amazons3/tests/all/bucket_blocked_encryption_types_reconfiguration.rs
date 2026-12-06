// SPDX-License-Identifier: CC0-1.0

//! The blocked encryption types a general purpose bucket has in force FOLLOW ITS
//! CONFIGURATION AS IT CHANGES: one bucket is reconfigured step by step, and at every step
//! both halves of the setting — what `GetBucketEncryption` reports and what an upload
//! presenting a customer-provided key is answered — are read again.
//!
//! RULE: `BlockedEncryptionTypes` is "a bucket-level setting for Amazon S3 general purpose
//! buckets used to prevent the upload of new objects encrypted with the specified server-side
//! encryption type", and "currently, this parameter only supports blocking or unblocking
//! server-side encryption with customer-provided keys (SSE-C)"
//! (`smithy_query(query="doc",shape="ServerSideEncryptionRule",member="BlockedEncryptionTypes")`)
//! — a SETTING of the bucket, so the set in force is the one the configuration in force names
//! and, where it names none at all, the one such a bucket carries of its own: the customer-key
//! type. Every rule a read reports carries that set, and the same set refuses every upload of a
//! new object that presents such a key, 403 `AccessDenied`, storing nothing.
//!
//! What this suite adds to the suites beside it, which each span a TABLE of buckets: nothing
//! about the set is latched when a bucket is created or first read. The steps differ along what
//! the rule generalises over — how the configuration in force came to be (the bucket as created,
//! a put naming no set, a put naming each published `EncryptionType` value, a put whose SET sits
//! on a rule that is not the first, a `DeleteBucketEncryption` withdrawing one, and a put that
//! restores a withdrawn one) — and the verdict each step's uploads get is DERIVED from the set
//! that step's read reported, never from what the step configured, so the read model and the
//! enforcement cannot drift apart at any point of the sequence.
//!
//! Each step drives all three uploads of a new object that can present such a key — `PutObject`,
//! `CreateMultipartUpload` and a `CopyObject` writing a destination under one — plus the writes
//! that present NO key (a plain one and one naming the S3-managed algorithm), which the setting
//! never refuses. Every assertion drives a real HTTP request through the router, so what is
//! pinned is the wire behaviour.

use service_com_amazonaws_s3_amazons3::state::caller_principal_arn;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_encryption::{
    default_rule, get_encryption, put_encryption, reported_rules, Rule, ENCRYPTION_TYPE_VALUES,
    SERVER_SIDE_ENCRYPTION_VALUES,
};
use super::bucket_encryption_delete::delete_encryption;
use super::bucket_lifecycle::{router, send, send_bytes, Answer};
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};
use super::object_copy::copy_object;
use super::object_customer_key_encryption::{borrowed, customer_key, presenting};

/// The two values the `EncryptionType` enum publishes, from the model-derived list the
/// encryption suite owns (`smithy_query(query="shape",shape="EncryptionType")` reports
/// `[NONE, SSE-C]`): the first names the set that blocks no upload at all, the second
/// server-side encryption with customer-provided keys.
const PERMITTED_TYPE: &str = ENCRYPTION_TYPE_VALUES[0];
const CUSTOMER_KEY_TYPE: &str = ENCRYPTION_TYPE_VALUES[1];

/// SSE-S3 as a `ServerSideEncryption` value, from the same parent list
/// (`smithy_query(query="shape",shape="ServerSideEncryption")` reports
/// `[AES256, aws:fsx, aws:backup, aws:kms, aws:kms:dsse]`): the algorithm a general purpose
/// bucket's default names, and the one a write may ask for by header without presenting a key
/// of its own.
const SSE_S3: &str = SERVER_SIDE_ENCRYPTION_VALUES[0];

/// What a bucket reports for the S3 Bucket Key while nothing has named it: "General purpose
/// buckets - By default, S3 Bucket Key is not enabled"
/// (`ServerSideEncryptionRule$BucketKeyEnabled`).
const BUCKET_KEY_OFF: bool = false;

/// The action an upload — one-shot, multipart initiation or copy — is authorized under.
const PUT_OBJECT_ACTION: &str = "s3:PutObject";

/// What an upload the bucket's setting refuses is answered with, and what a read of a key the
/// bucket does not hold is answered with, which is what such a refusal must leave behind.
const ACCESS_DENIED: &str = "AccessDenied";
const NO_SUCH_KEY: &str = "NoSuchKey";

/// The header a write names an S3-MANAGED encryption algorithm in
/// (`PutObjectRequest$ServerSideEncryption`), which presents no key of the caller's own.
const MANAGED_ENCRYPTION_HEADER: &str = "x-amz-server-side-encryption";

/// The bucket the whole sequence runs against, and the bytes every probe write carries.
const BUCKET: &str = "blocked-types-reconfigured";
const PROBE_BODY: &[u8] = b"the bytes a customer-provided key would have sealed";

/// The sentence S3 answers an upload that presents its own key into a bucket whose setting
/// blocks that type with, for the object `key` in `bucket_name`.
///
/// Spelled out here rather than read from the crate, so the wording a client branches on has
/// something to be wrong about: its only variable parts are the principal the request signed
/// for and the ARN of the object the upload addressed, both from the request.
fn blocked_message(bucket_name: &str, key: &str) -> String {
    format!(
        "User: {} is not authorized to perform: {PUT_OBJECT_ACTION} on resource: \
         \"arn:aws:s3:::{bucket_name}/{key}\" because this bucket has blocked upload requests \
         that specify Server Side Encryption with Customer provided keys (SSE-C). Please \
         specify a different server-side encryption type.",
        caller_principal_arn()
    )
}

/// What one step does to the bucket's default encryption configuration before it reads it
/// back.
#[derive(Debug)]
enum Change {
    /// Nothing: the bucket as `CreateBucket` left it, which no put has configured.
    AsCreated,
    /// `PutBucketEncryption` of this whole configuration, which replaces whatever was in force.
    Put(Vec<Rule>),
    /// `DeleteBucketEncryption`, which withdraws the bucket's configuration in full.
    Reset,
}

/// One step of the sequence: what it changes, what the read must then report, and the object
/// name slot and key material its uploads use — a slot of its own, so each step addresses
/// objects no earlier step wrote.
struct Step {
    case: &'static str,
    change: Change,
    reported: Vec<Rule>,
    slot: &'static str,
    key_seed: u8,
}

fn steps() -> Vec<Step> {
    vec![
        Step {
            case: "the bucket as created, which no put has configured",
            change: Change::AsCreated,
            reported: vec![default_rule()],
            slot: "as-created",
            key_seed: 2,
        },
        Step {
            case: "a configuration naming the published set that blocks nothing",
            change: Change::Put(vec![Rule::by_default(SSE_S3).blocking(&[PERMITTED_TYPE])]),
            reported: vec![Rule::by_default(SSE_S3)
                .with_bucket_key(BUCKET_KEY_OFF)
                .blocking(&[PERMITTED_TYPE])],
            slot: "permitting",
            key_seed: 3,
        },
        Step {
            case: "that configuration replaced by one naming no set at all",
            change: Change::Put(vec![Rule::by_default(SSE_S3)]),
            reported: vec![default_rule()],
            slot: "no-set",
            key_seed: 5,
        },
        Step {
            case: "a configuration naming the customer-key type itself",
            change: Change::Put(vec![Rule::by_default(SSE_S3).blocking(&[CUSTOMER_KEY_TYPE])]),
            reported: vec![Rule::by_default(SSE_S3)
                .with_bucket_key(BUCKET_KEY_OFF)
                .blocking(&[CUSTOMER_KEY_TYPE])],
            slot: "blocking",
            key_seed: 7,
        },
        Step {
            case: "two rules, the SECOND of which names the set that blocks nothing",
            change: Change::Put(vec![
                Rule::bucket_key_only(true),
                Rule::by_default(SSE_S3).blocking(&[PERMITTED_TYPE]),
            ]),
            reported: vec![
                Rule::bucket_key_only(true),
                Rule::by_default(SSE_S3)
                    .with_bucket_key(BUCKET_KEY_OFF)
                    .blocking(&[PERMITTED_TYPE]),
            ],
            slot: "set-on-second-rule",
            key_seed: 11,
        },
        Step {
            case: "that configuration withdrawn by a reset",
            change: Change::Reset,
            reported: vec![default_rule()],
            slot: "reset",
            key_seed: 13,
        },
        Step {
            case: "the permitting configuration put again after the reset",
            change: Change::Put(vec![Rule::by_default(SSE_S3).blocking(&[PERMITTED_TYPE])]),
            reported: vec![Rule::by_default(SSE_S3)
                .with_bucket_key(BUCKET_KEY_OFF)
                .blocking(&[PERMITTED_TYPE])],
            slot: "permitting-again",
            key_seed: 17,
        },
    ]
}

#[test]
fn the_values_this_suite_names_are_the_ones_the_model_publishes() {
    // The names picked out of each published list, so an index that drifted is a failure here
    // rather than a step that tests something else.
    assert_eq!(
        (PERMITTED_TYPE, CUSTOMER_KEY_TYPE),
        ("NONE", "SSE-C"),
        "the `EncryptionType` values this suite names must be the published ones, got {:?}",
        (PERMITTED_TYPE, CUSTOMER_KEY_TYPE)
    );
    assert_eq!(
        SSE_S3, "AES256",
        "the `ServerSideEncryption` value this suite names must be the published one, got \
         {SSE_S3:?}"
    );
}

/// RULE: at every step of a bucket's reconfiguration, the set `GetBucketEncryption` reports is
/// the set in force — the configuration's own, or the bucket's own where it names none — and
/// that very set decides every upload presenting a customer-provided key.
#[tokio::test]
async fn the_blocked_set_in_force_follows_the_configuration_at_every_step() {
    let router = router();
    bucket(&router, BUCKET).await;

    for step in steps() {
        let case = step.case;
        apply(&router, &step).await;

        // What the bucket REPORTS now: every rule with the set in force on it.
        let read = get_encryption(&router, BUCKET).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: GetBucketEncryption must answer 200, got {} with body {:?}",
            read.status,
            text(&read)
        );
        let reported = reported_rules(&read);
        assert_eq!(
            reported, step.reported,
            "case {case:?}: expected the rules {:?}, got {reported:?} from body {:?}",
            step.reported,
            text(&read)
        );

        // And what it ENFORCES, decided by the set it just reported rather than by what this
        // step configured.
        let blocked = blocks_customer_key(&reported);
        assert_uploads_agree(&router, &step, blocked).await;
    }
}

/// Make this step's change to the bucket's default encryption configuration.
async fn apply(router: &MultiServiceRouter, step: &Step) {
    let case = step.case;
    match &step.change {
        Change::AsCreated => {}
        Change::Put(rules) => {
            let put = put_encryption(router, BUCKET, rules).await;
            assert_eq!(
                put.status, 200,
                "case {case:?}: PutBucketEncryption({rules:?}) must answer 200, got {} with \
                 body {:?}",
                put.status,
                text(&put)
            );
        }
        Change::Reset => {
            let deleted = delete_encryption(router, BUCKET, &[]).await;
            assert_eq!(
                deleted.status, 204,
                "case {case:?}: DeleteBucketEncryption must answer the modelled 204, got {} \
                 with body {:?}",
                deleted.status,
                text(&deleted)
            );
        }
    }
}

/// Whether `rules` — the rules as the bucket REPORTED them — name the customer-key type among
/// the types they block, which is the one type the setting supports today.
fn blocks_customer_key(rules: &[Rule]) -> bool {
    rules.iter().any(|rule| {
        rule.blocked_encryption_types
            .as_deref()
            .is_some_and(|blocked| blocked.iter().any(|kind| kind == CUSTOMER_KEY_TYPE))
    })
}

/// Drive this step's uploads and assert each agrees with `blocked`: the writes that present NO
/// key of the caller's own are always served, and each of the three that present one is refused
/// 403 `AccessDenied` with the sentence naming the setting — storing nothing and registering no
/// upload — exactly when the reported set blocks that type.
async fn assert_uploads_agree(router: &MultiServiceRouter, step: &Step, blocked: bool) {
    let case = step.case;

    // A write presenting no key of its own is served whatever the setting blocks: the setting
    // prevents one encryption type, not the bucket's writes. It is also this step's copy source.
    let plain_key = format!("plain/{}.bin", step.slot);
    let written = put_object(router, BUCKET, &plain_key, PROBE_BODY, &[]).await;
    assert_eq!(
        written.status, 200,
        "case {case:?}: a write presenting no customer-provided key must be served, got {} with \
         body {:?}",
        written.status,
        text(&written)
    );
    let served = get_object(router, BUCKET, &plain_key, "", &[]).await;
    assert_eq!(
        served.status, 200,
        "case {case:?}: the object just written must be served back, got {} with body {:?}",
        served.status,
        text(&served)
    );
    assert_eq!(
        served.body.as_ref(),
        PROBE_BODY,
        "case {case:?}: the read must serve the stored bytes, got {} bytes",
        served.body.len()
    );

    // Nor is a write that asks for the S3-MANAGED algorithm by header refused: it presents no
    // key of the caller's own either.
    let managed_key = format!("managed/{}.bin", step.slot);
    let managed = put_object(
        router,
        BUCKET,
        &managed_key,
        PROBE_BODY,
        &[(MANAGED_ENCRYPTION_HEADER, SSE_S3)],
    )
    .await;
    assert_eq!(
        managed.status, 200,
        "case {case:?}: a write naming the S3-managed algorithm must be served, got {} with body \
         {:?}",
        managed.status,
        text(&managed)
    );

    // The three uploads of a NEW object that present a customer-provided key.
    let key_material = customer_key(step.key_seed);
    let presented = presenting(&key_material);
    let headers = borrowed(&presented);

    let one_shot_key = format!("customer-key/{}.bin", step.slot);
    let one_shot = put_object(router, BUCKET, &one_shot_key, PROBE_BODY, &headers).await;
    assert_upload_answer(case, "PutObject", &one_shot, blocked, &one_shot_key);
    assert_object_presence(router, case, "PutObject", &one_shot_key, &headers, blocked).await;

    let upload_key = format!("customer-key-multipart/{}.bin", step.slot);
    let initiated = send_bytes(
        router,
        "POST",
        &format!("/{BUCKET}/{upload_key}?uploads"),
        &headers,
        b"",
    )
    .await;
    assert_upload_answer(case, "CreateMultipartUpload", &initiated, blocked, &upload_key);
    let uploads = send(router, "GET", &format!("/{BUCKET}?uploads"), &[], "").await;
    assert_eq!(
        uploads.elements("Key").contains(&upload_key),
        !blocked,
        "case {case:?}: a refused initiation must register no upload for {upload_key:?} and a \
         served one must register one, got {:?}",
        text(&uploads)
    );

    let copy_key = format!("customer-key-copy/{}.bin", step.slot);
    let copied = copy_object(
        router,
        BUCKET,
        &copy_key,
        &format!("{BUCKET}/{plain_key}"),
        &headers,
    )
    .await;
    assert_upload_answer(case, "CopyObject", &copied, blocked, &copy_key);
    assert_object_presence(router, case, "CopyObject", &copy_key, &headers, blocked).await;
}

/// Assert how one upload presenting a customer-provided key was answered: refused 403
/// `AccessDenied` with the sentence naming the setting where the bucket blocks that type,
/// served otherwise.
fn assert_upload_answer(
    case: &str,
    upload: &str,
    answered: &Answer,
    blocked: bool,
    object_key: &str,
) {
    if blocked {
        assert_eq!(
            (answered.status, answered.error_code()),
            (403, ACCESS_DENIED.to_string()),
            "case {case:?}: the set in force blocks the type, so {upload} must be refused 403 \
             {ACCESS_DENIED:?}, got {} with body {:?}",
            answered.status,
            text(answered)
        );
        assert_eq!(
            answered.error_message(),
            blocked_message(BUCKET, object_key),
            "case {case:?}: the {upload} refusal must state the sentence naming the setting, got \
             {:?}",
            answered.error_message()
        );
    } else {
        assert_eq!(
            answered.status, 200,
            "case {case:?}: the set in force blocks that type nowhere, so {upload} must be \
             served, got {} with body {:?}",
            answered.status,
            text(answered)
        );
    }
}

/// Assert what the upload left behind at `object_key`: nothing at all where it was refused, and
/// the object under the key it presented where it was served.
async fn assert_object_presence(
    router: &MultiServiceRouter,
    case: &str,
    upload: &str,
    object_key: &str,
    headers: &[(&str, &str)],
    blocked: bool,
) {
    let read = get_object(router, BUCKET, object_key, "", headers).await;
    if blocked {
        assert_eq!(
            (read.status, read.error_code()),
            (404, NO_SUCH_KEY.to_string()),
            "case {case:?}: the refused {upload} must have stored nothing, got {} with body {:?}",
            read.status,
            text(&read)
        );
        return;
    }
    assert_eq!(
        read.status, 200,
        "case {case:?}: the object the served {upload} stored must be served to the key it \
         presented, got {} with body {:?}",
        read.status,
        text(&read)
    );
    assert_eq!(
        read.body.as_ref(),
        PROBE_BODY,
        "case {case:?}: the read of the object the served {upload} stored must serve the stored \
         bytes, got {} bytes",
        read.body.len()
    );
}
