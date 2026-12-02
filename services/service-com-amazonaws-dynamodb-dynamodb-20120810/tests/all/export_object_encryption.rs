// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the server-side encryption the OBJECTS of a table export are stored
//! under, as Amazon S3 itself reports them.
//!
//! The rule pinned here:
//!
//! > an export writes its objects under the server-side encryption its request asked the
//! > destination for — "type of encryption used on the bucket where export data will be
//! > stored" (`ExportTableToPointInTime$S3SseAlgorithm`) and "the ID of the KMS managed key
//! > used to encrypt the S3 bucket where export data will be stored" (`$S3SseKmsKeyId`) —
//! > translated into the object store's own `ServerSideEncryption` value and with the key
//! > reference resolved to the key itself, so EVERY object the task left behind reports that
//! > encryption to a reader of the bucket; an export that asked for none inherits the
//! > destination bucket's own default encryption configuration, and a key KMS mints no data
//! > key under ends the task FAILED with nothing written.
//!
//! The rows differ along what the rule generalises over: which of the two values
//! `S3SseAlgorithm` declares the request named (and a request that named none), whether a KMS
//! key was named beside it, and what the destination bucket's own default encryption is — so
//! each case asserts where the encryption came from rather than one recorded combination.
//!
//! The S3-header spelling of that algorithm (`aws:kms`, `aws:kms:dsse`) is no value of the
//! DynamoDB enum, so a request stating it is refused before any export is recorded, which the
//! second test pins over every such spelling.
//!
//! Amazon S3 AND KMS are mounted beside DynamoDB over ONE shared engine, exactly as
//! `core/router` assembles them: the objects are that store's resources and the key is KMS's,
//! so each is read through the service that owns it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_dynamodb_dynamodb_20120810::ops::types::S3_SSE_ALGORITHM_VALUES;
use service_com_amazonaws_dynamodb_dynamodb_20120810::state;

use crate::emulator::{
    call, create_bucket, describe_when_active, emulator_with_s3_and_engine, error_code,
    export_arn, message, ok, ok_case, ok_kms, s3, POLL_INTERVAL, REGION,
};

/// The destination whose own default encryption is the S3-managed one every bucket starts
/// with, which is what an export that asks for nothing inherits.
const PLAIN_BUCKET: &str = "export-encryption-plain";

/// A destination whose default encryption configuration names SSE-KMS and a key, which is
/// what an export that asks for nothing inherits THERE.
const KMS_DEFAULT_BUCKET: &str = "export-encryption-kms-default";

/// How long a poll for the `IN_PROGRESS` -> terminal transition the clock owes a started
/// export may take before this suite calls it a hang.
///
/// Generous slack over the emulator's own transition span ([`state::STATUS_TRANSITION`]): a
/// loaded machine is not a defect, and what the bound is for is that the wait ENDS.
const SETTLED_DEADLINE: Duration = Duration::from_secs(30);

/// The `ServerSideEncryption` value the object store reports for an object stored under the
/// S3-managed keys — the spelling both services use for that encryption.
const SSE_S3: &str = "AES256";

/// The `ServerSideEncryption` value that store reports for an object sealed with a KMS key,
/// which is the S3-header spelling of this surface's `KMS`.
const SSE_KMS: &str = "aws:kms";

/// What key the objects of one row must be sealed with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SealedWith {
    /// No key at all: an object stored unencrypted or under the S3-managed keys reports none.
    Nothing,
    /// The customer managed key the row named, reported by its ARN.
    TheNamedKey,
    /// The key the destination bucket's own default configuration names.
    TheBucketsOwn,
    /// Some key of this endpoint, whichever one the destination service's managed key for the
    /// account is: the resolution a KMS write naming no key makes.
    AManagedOne,
}

/// One row: what the request asks the destination for, and the encryption the objects it
/// wrote then carry.
struct Case {
    /// What this row is about, named in every assertion it raises.
    case: &'static str,
    /// The table the row exports, so each row's export is its own.
    table: &'static str,
    /// The destination bucket, which is what decides the default an export inheriting one
    /// lands under.
    bucket: &'static str,
    /// The `S3SseAlgorithm` the request states, or `None` for a request that states none.
    algorithm: Option<&'static str>,
    /// Whether the request states the customer managed key beside it.
    names_the_key: bool,
    /// The `ServerSideEncryption` every object of this export must report.
    stored_under: &'static str,
    /// The key those objects must be sealed with.
    sealed_with: SealedWith,
    /// The `S3SseAlgorithm` the export's own readers report, in this surface's values.
    reported: &'static str,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "an export that asks for the S3-managed keys",
            table: "EncryptionAes",
            bucket: PLAIN_BUCKET,
            algorithm: Some("AES256"),
            names_the_key: false,
            stored_under: SSE_S3,
            sealed_with: SealedWith::Nothing,
            reported: "AES256",
        },
        Case {
            case: "an export that asks for KMS and names the key",
            table: "EncryptionKmsKey",
            bucket: PLAIN_BUCKET,
            algorithm: Some("KMS"),
            names_the_key: true,
            stored_under: SSE_KMS,
            sealed_with: SealedWith::TheNamedKey,
            reported: "KMS",
        },
        Case {
            case: "an export that asks for KMS and names no key",
            table: "EncryptionKmsManaged",
            bucket: PLAIN_BUCKET,
            algorithm: Some("KMS"),
            names_the_key: false,
            stored_under: SSE_KMS,
            sealed_with: SealedWith::AManagedOne,
            reported: "KMS",
        },
        Case {
            case: "an export that names a key and no algorithm",
            table: "EncryptionKeyOnly",
            bucket: PLAIN_BUCKET,
            algorithm: None,
            names_the_key: true,
            stored_under: SSE_KMS,
            sealed_with: SealedWith::TheNamedKey,
            reported: "KMS",
        },
        Case {
            case: "an export that asks for nothing, into a bucket with no configuration",
            table: "EncryptionInherited",
            bucket: PLAIN_BUCKET,
            algorithm: None,
            names_the_key: false,
            stored_under: SSE_S3,
            sealed_with: SealedWith::Nothing,
            reported: "AES256",
        },
        Case {
            case: "an export that asks for nothing, into a bucket whose default is SSE-KMS",
            table: "EncryptionBucketDefault",
            bucket: KMS_DEFAULT_BUCKET,
            algorithm: None,
            names_the_key: false,
            stored_under: SSE_KMS,
            sealed_with: SealedWith::TheBucketsOwn,
            reported: "AES256",
        },
    ]
}

/// One emulator holding DynamoDB, Amazon S3 and KMS over ONE shared engine.
fn emulator_with_s3_and_kms() -> MultiServiceRouter {
    let (mut router, engine) = emulator_with_s3_and_engine();
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// A fresh symmetric KMS key in [`REGION`], as its key id and its key ARN.
async fn kms_key(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let key = ok_kms(router, "CreateKey", json!({})).await;
    let id = key["KeyMetadata"]["KeyId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let arn = key["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !id.is_empty() && !arn.is_empty(),
        "case {case:?}: KMS mints a key with an id and an ARN, got {key}"
    );
    (id, arn)
}

/// Create one on-demand table keyed on `Part`, turn continuous backups on — "the table must
/// have point in time recovery enabled" (the operation's doc) — and write two items, so the
/// export has data to seal.
async fn seeded(router: &MultiServiceRouter, case: &str, table: &str) {
    ok_case(
        router,
        case,
        "CreateTable",
        json!({
            "TableName": table,
            "KeySchema": [{"AttributeName": "Part", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "Part", "AttributeType": "S"}],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    describe_when_active(router, case, table).await;
    ok_case(
        router,
        case,
        "UpdateContinuousBackups",
        json!({
            "TableName": table,
            "PointInTimeRecoverySpecification": {"PointInTimeRecoveryEnabled": true},
        }),
    )
    .await;
    for part in ["first", "second"] {
        ok_case(
            router,
            case,
            "PutItem",
            json!({"TableName": table, "Item": {"Part": {"S": part}, "Size": {"N": "1"}}}),
        )
        .await;
    }
}

/// Poll `DescribeExport` until the export reports a status that is not `IN_PROGRESS`,
/// answering the description it reported then — the loop a client runs after starting an
/// export, bounded by [`SETTLED_DEADLINE`] so an export that never settles fails naming its
/// last description rather than hanging.
async fn export_when_settled(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let deadline = Instant::now() + SETTLED_DEADLINE;
    let mut last = Value::Null;
    while Instant::now() < deadline {
        let described = ok_case(router, case, "DescribeExport", json!({"ExportArn": arn})).await;
        last = described["ExportDescription"].clone();
        if last["ExportStatus"] != json!("IN_PROGRESS") {
            return last;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the export never left IN_PROGRESS, last description {last}");
}

/// The keys Amazon S3 holds under `prefix` of `bucket` — the listing a consumer of an export
/// makes, so an object the task did not write is not among them.
async fn keys_under(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    prefix: &str,
) -> Vec<String> {
    let listed = s3(router)
        .list_objects_v2()
        .bucket(bucket)
        .prefix(prefix)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: S3 lists {bucket:?}, got {error:?}"));
    listed
        .contents()
        .iter()
        .filter_map(|object| object.key().map(str::to_string))
        .collect()
}

/// The encryption Amazon S3 reports for one object: its `ServerSideEncryption` and the key it
/// is sealed with, as `HeadObject` answers them.
async fn reported_encryption(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    key: &str,
) -> (Option<String>, Option<String>) {
    let read = s3(router)
        .head_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: S3 serves {key:?}, got {error:?}"));
    (
        read.server_side_encryption()
            .map(|algorithm| algorithm.as_str().to_string()),
        read.ssekms_key_id().map(str::to_string),
    )
}

#[tokio::test]
async fn every_exported_object_is_stored_under_the_encryption_the_request_asked_for() {
    let router = emulator_with_s3_and_kms();
    create_bucket(&router, PLAIN_BUCKET).await;
    create_bucket(&router, KMS_DEFAULT_BUCKET).await;

    // The key the rows that NAME one point at, and the key one destination's own default
    // encryption configuration names — two keys, so an object sealed under the one the
    // request named cannot be mistaken for one sealed under the bucket's.
    let (named_key_id, named_key_arn) = kms_key(&router, "the key the requests name").await;
    let (_, bucket_key_arn) = kms_key(&router, "the key the bucket's configuration names").await;
    s3(&router)
        .put_bucket_encryption()
        .bucket(KMS_DEFAULT_BUCKET)
        .server_side_encryption_configuration(
            aws_sdk_s3::types::ServerSideEncryptionConfiguration::builder()
                .rules(
                    aws_sdk_s3::types::ServerSideEncryptionRule::builder()
                        .apply_server_side_encryption_by_default(
                            aws_sdk_s3::types::ServerSideEncryptionByDefault::builder()
                                .sse_algorithm(aws_sdk_s3::types::ServerSideEncryption::AwsKms)
                                .kms_master_key_id(bucket_key_arn.clone())
                                .build()
                                .expect("the default encryption rule names an algorithm"),
                        )
                        .build(),
                )
                .build()
                .expect("the configuration carries its rules"),
        )
        .send()
        .await
        .expect("S3 records the bucket's default encryption configuration");

    let rows = cases();
    for row in &rows {
        seeded(&router, row.case, row.table).await;
    }

    // Every export is started before any of them is waited on, so the span the clock owes a
    // started export is owed to all of them at once rather than one after another.
    let mut started = Vec::new();
    for row in &rows {
        let mut request = json!({
            "TableArn": state::table_arn(REGION, row.table),
            "S3Bucket": row.bucket,
            "S3Prefix": row.table,
            "ClientToken": format!("export-encryption-{}", row.table),
        });
        if let Some(algorithm) = row.algorithm {
            request["S3SseAlgorithm"] = json!(algorithm);
        }
        if row.names_the_key {
            request["S3SseKmsKeyId"] = json!(named_key_id);
        }
        let begun = ok_case(&router, row.case, "ExportTableToPointInTime", request).await;
        started.push(export_arn(&begun));
    }

    for (row, arn) in rows.iter().zip(started.iter()) {
        let case = row.case;
        let settled = export_when_settled(&router, case, arn).await;
        assert_eq!(
            settled["ExportStatus"],
            json!("COMPLETED"),
            "case {case:?}: the export had somewhere to write, got {settled}"
        );
        // The record's own member stays in THIS surface's values, whatever the destination
        // spells the same encryption.
        assert_eq!(
            settled["S3SseAlgorithm"],
            json!(row.reported),
            "case {case:?}: expected the record to report {}, got {settled}",
            row.reported
        );

        // Every object the task left behind, as the store that holds them reports it: the
        // encryption is the objects' own rather than a member the export echoed.
        let keys = keys_under(&router, case, row.bucket, row.table).await;
        assert!(
            keys.len() >= 2,
            "case {case:?}: expected the export's objects under {:?}, got {keys:?}",
            row.table
        );
        for key in &keys {
            let (algorithm, sealed) = reported_encryption(&router, case, row.bucket, key).await;
            assert_eq!(
                algorithm.as_deref(),
                Some(row.stored_under),
                "case {case:?}: expected {key:?} stored under {}, got {algorithm:?}",
                row.stored_under
            );
            match row.sealed_with {
                SealedWith::Nothing => assert_eq!(
                    sealed, None,
                    "case {case:?}: an object under the S3-managed keys names no key, got \
                     {sealed:?}"
                ),
                SealedWith::TheNamedKey => assert_eq!(
                    sealed.as_deref(),
                    Some(named_key_arn.as_str()),
                    "case {case:?}: expected {key:?} sealed under the key the request named, got \
                     {sealed:?}"
                ),
                SealedWith::TheBucketsOwn => assert_eq!(
                    sealed.as_deref(),
                    Some(bucket_key_arn.as_str()),
                    "case {case:?}: expected {key:?} sealed under the key the bucket's \
                     configuration names, got {sealed:?}"
                ),
                SealedWith::AManagedOne => assert!(
                    sealed
                        .as_deref()
                        .is_some_and(|key| key.starts_with(&format!("arn:aws:kms:{REGION}:"))),
                    "case {case:?}: expected {key:?} sealed under a key of this endpoint, got \
                     {sealed:?}"
                ),
            }
        }
    }
}

#[tokio::test]
async fn an_export_under_a_key_kms_will_not_use_fails_and_writes_nothing() {
    let router = emulator_with_s3_and_kms();
    create_bucket(&router, PLAIN_BUCKET).await;
    let case = "an export under a disabled key";
    let table = "EncryptionDisabledKey";
    seeded(&router, case, table).await;
    let (key_id, _) = kms_key(&router, case).await;
    // A key KMS will not perform a cryptographic operation under mints no data key, so there
    // is nothing for the task to seal its objects with.
    ok_kms(&router, "DisableKey", json!({"KeyId": key_id.clone()})).await;

    let begun = ok_case(
        &router,
        case,
        "ExportTableToPointInTime",
        json!({
            "TableArn": state::table_arn(REGION, table),
            "S3Bucket": PLAIN_BUCKET,
            "S3Prefix": table,
            "S3SseAlgorithm": "KMS",
            "S3SseKmsKeyId": key_id,
            "ClientToken": "export-encryption-disabled-key",
        }),
    )
    .await;
    let settled = export_when_settled(&router, case, &export_arn(&begun)).await;
    assert_eq!(
        settled["ExportStatus"],
        json!("FAILED"),
        "case {case:?}: an export that cannot seal its objects does not complete, got {settled}"
    );
    assert!(
        settled["FailureCode"]
            .as_str()
            .is_some_and(|code| code.contains("Disabled")),
        "case {case:?}: the record states the reason KMS raised, got {settled}"
    );
    assert!(
        settled["ExportManifest"].is_null(),
        "case {case:?}: a failed export wrote no manifest, got {settled}"
    );
    let keys = keys_under(&router, case, PLAIN_BUCKET, table).await;
    assert!(
        keys.is_empty(),
        "case {case:?}: a write the task could not make leaves the prefix empty, got {keys:?}"
    );
}

#[tokio::test]
async fn the_s3_header_spelling_of_the_algorithm_is_refused_before_any_export_is_recorded() {
    let router = emulator_with_s3_and_kms();
    create_bucket(&router, PLAIN_BUCKET).await;
    let table = "EncryptionSpelling";
    seeded(&router, "the spellings S3 uses", table).await;
    let table_arn = state::table_arn(REGION, table);

    // Rows differ in which spelling of the encryption the request states: each is a value of
    // the destination service's own `ServerSideEncryption` header
    // (`::service_com_amazonaws_s3_amazons3::state::KMS_SSE_ALGORITHMS`) and none of them is a
    // value of this surface's `S3SseAlgorithm`, whose set is the model's own
    // (`smithy_query(query="shape", shape="S3SseAlgorithm")`, which
    // `ops::types::S3_SSE_ALGORITHM_VALUES` carries) — plus the lower-cased spelling of a
    // value that IS in the set, since the set is the values themselves.
    let mut spellings: Vec<String> = service_com_amazonaws_s3_amazons3::state::KMS_SSE_ALGORITHMS
        .iter()
        .map(|algorithm| (*algorithm).to_string())
        .collect();
    spellings.push("aes256".to_string());

    for spelling in spellings {
        let case = format!("S3SseAlgorithm stated as {spelling:?}");
        assert!(
            !S3_SSE_ALGORITHM_VALUES.contains(&spelling.as_str()),
            "case {case:?}: the row is about a spelling outside the member's value set, which \
             holds {S3_SSE_ALGORITHM_VALUES:?}"
        );
        let (status, answered) = call(
            &router,
            "ExportTableToPointInTime",
            json!({
                "TableArn": table_arn,
                "S3Bucket": PLAIN_BUCKET,
                "S3SseAlgorithm": spelling,
                "ClientToken": format!("export-encryption-spelling-{spelling}"),
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "ValidationException",
            "case {case:?}: a value outside the member's set is refused, got {answered}"
        );
        assert!(
            message(&answered).contains(&S3_SSE_ALGORITHM_VALUES.join(", ")),
            "case {case:?}: the refusal states the value set the member is held to, got {}",
            message(&answered)
        );
    }

    // And no export was recorded for any of them: the refusal lands before the job starts.
    let listed = ok(&router, "ListExports", json!({"TableArn": table_arn})).await;
    assert_eq!(
        listed["ExportSummaries"],
        json!([]),
        "case the refused spellings: expected no export of {table:?} to have been started, got \
         {listed}"
    );
}
