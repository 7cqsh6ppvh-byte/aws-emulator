// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the WHOLE object set one export job leaves in its destination, and
//! the encryption each of those objects is stored under.
//!
//! The rule pinned here:
//!
//! > an export job writes its whole object set — the `_started` marker, the data file under
//! > `data/`, the manifest of data files and the summary manifest, each manifest beside the
//! > digest that covers it — into the destination under the encryption the request asked that
//! > destination for ("type of encryption used on the bucket where export data will be
//! > stored", `ExportTableToPointInTime$S3SseAlgorithm`, with "the ID of the KMS managed key
//! > used to encrypt the S3 bucket where export data will be stored" beside it,
//! > `$S3SseKmsKeyId`), so a reader of ANY object of that job reports that encryption and the
//! > key the reference resolved to, whichever spelling of the key the request took — while the
//! > export's own readers report the configuration as the request stated it.
//!
//! The rows differ along what decides a job's object SET and the form of its key reference:
//! the output format, which names the data file; whether the request states a destination
//! prefix; whether criteria select part of the table; whether the table holds any item at
//! all; and whether the key is named by its id, by its ARN or through an alias. So the rule
//! is asserted over the shapes a job comes in rather than over one recorded export.
//!
//! Amazon S3 and KMS are mounted beside DynamoDB over ONE shared engine, exactly as
//! `core/router` assembles them: the objects are that store's resources and the key is KMS's,
//! so each is read through the service that owns it.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_dynamodb_dynamodb_20120810::state;

use crate::emulator::{
    create_bucket, describe_when_active, emulator_with_s3_and_kms, export_arn, ok_case, ok_kms, s3,
    POLL_INTERVAL, REGION,
};

/// The destination every export of this suite writes into.
const BUCKET: &str = "export-job-object-sealing";

/// The `ServerSideEncryption` Amazon S3 reports for an object sealed with a KMS key, which is
/// that service's spelling of this surface's `KMS`.
const SSE_KMS: &str = "aws:kms";

/// The alias one row names its key through — "you can specify the key ID, key alias, or the
/// Amazon Resource Name (ARN) of the KMS key" are three spellings of one key.
const ALIAS: &str = "alias/export-job-object-sealing";

/// How long a poll for the `IN_PROGRESS` -> terminal transition the clock owes a started
/// export may take before this suite calls it a hang.
///
/// Generous slack over the emulator's own transition span: a loaded machine is not a defect,
/// and what the bound is for is that the wait ENDS.
const SETTLED_DEADLINE: Duration = Duration::from_secs(30);

/// Which spelling of the one key a row's request names it by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NamedBy {
    /// The key id KMS minted it under.
    Id,
    /// The key ARN.
    Arn,
    /// An alias pointing at it.
    Alias,
}

/// One row: the shape of the export job, and the spelling its key reference took.
struct Case {
    /// What this row is about, named in every assertion it raises.
    case: &'static str,
    /// The table the row exports, so each row's job is its own.
    table: &'static str,
    /// How many items the table holds when the export is taken.
    items: usize,
    /// The destination prefix the request states, or `None` for a request stating none.
    prefix: Option<&'static str>,
    /// The `ExportFormat` the request states, or `None` for the format the operation
    /// documents as its default.
    format: Option<&'static str>,
    /// The criteria the request states, for a job that writes part of the table.
    filter: Option<Value>,
    /// How the request spells the key it asks the destination to seal the objects with.
    named_by: NamedBy,
    /// The extension the data file carries before its `.gz`, which the format decides.
    extension: &'static str,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a full export in DynamoDB JSON under a prefix, the key named by its id",
            table: "SealedJson",
            items: 3,
            prefix: Some("sealed/json"),
            format: Some("DYNAMODB_JSON"),
            filter: None,
            named_by: NamedBy::Id,
            extension: "json",
        },
        Case {
            case: "a full export in Ion under a prefix, the key named by its ARN",
            table: "SealedIon",
            items: 3,
            prefix: Some("sealed/ion"),
            format: Some(state::EXPORT_FORMAT_ION),
            filter: None,
            named_by: NamedBy::Arn,
            extension: "ion",
        },
        Case {
            case: "an export stating no prefix and no format, the key named through an alias",
            table: "SealedNoPrefix",
            items: 2,
            prefix: None,
            format: None,
            filter: None,
            named_by: NamedBy::Alias,
            extension: "json",
        },
        Case {
            case: "a filtered export, writing part of the table",
            table: "SealedFiltered",
            items: 4,
            prefix: Some("sealed/filtered"),
            format: Some("DYNAMODB_JSON"),
            filter: Some(json!({
                "KeyConditionExpression": "Part = :part",
                "ExpressionAttributeValues": {":part": {"S": "item-0"}},
            })),
            named_by: NamedBy::Id,
            extension: "json",
        },
        Case {
            case: "an export of a table holding no item",
            table: "SealedEmpty",
            items: 0,
            prefix: Some("sealed/empty"),
            format: Some(state::EXPORT_FORMAT_ION),
            filter: None,
            named_by: NamedBy::Alias,
            extension: "ion",
        },
    ]
}

/// A fresh symmetric KMS key in [`REGION`], as its key id and its key ARN.
async fn kms_key(router: &MultiServiceRouter) -> (String, String) {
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
        "case \"the key the requests name\": KMS mints a key with an id and an ARN, got {key}"
    );
    (id, arn)
}

/// Create one on-demand table keyed on `Part`, turn continuous backups on — "the table must
/// have point in time recovery enabled" (the operation's own doc) — and write `items` items,
/// so the job has the data it writes.
async fn seeded(router: &MultiServiceRouter, case: &str, table: &str, items: usize) {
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
    for index in 0..items {
        ok_case(
            router,
            case,
            "PutItem",
            json!({
                "TableName": table,
                "Item": {
                    "Part": {"S": format!("item-{index}")},
                    "Size": {"N": index.to_string()},
                },
            }),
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

/// The keys Amazon S3 holds under `prefix` — the listing a consumer of an export makes.
async fn keys_under(router: &MultiServiceRouter, case: &str, prefix: &str) -> BTreeSet<String> {
    let listed = s3(router)
        .list_objects_v2()
        .bucket(BUCKET)
        .prefix(prefix)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: S3 lists {BUCKET:?}, got {error:?}"));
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
    key: &str,
) -> (Option<String>, Option<String>) {
    let read = s3(router)
        .head_object()
        .bucket(BUCKET)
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
async fn every_object_of_an_export_job_is_sealed_with_the_key_the_request_named() {
    let router = emulator_with_s3_and_kms();
    create_bucket(&router, BUCKET).await;
    let (key_id, key_arn) = kms_key(&router).await;
    ok_kms(
        &router,
        "CreateAlias",
        json!({"AliasName": ALIAS, "TargetKeyId": key_id}),
    )
    .await;

    let rows = cases();
    for row in &rows {
        seeded(&router, row.case, row.table, row.items).await;
    }

    // Every export is started before any of them is waited on, so the span the clock owes a
    // started export is owed to all of them at once rather than one after another.
    let mut started = Vec::new();
    for row in &rows {
        let reference = match row.named_by {
            NamedBy::Id => key_id.clone(),
            NamedBy::Arn => key_arn.clone(),
            NamedBy::Alias => ALIAS.to_string(),
        };
        let mut request = json!({
            "TableArn": state::table_arn(REGION, row.table),
            "S3Bucket": BUCKET,
            "ClientToken": format!("export-job-object-sealing-{}", row.table),
            "S3SseAlgorithm": "KMS",
            "S3SseKmsKeyId": reference,
        });
        if let Some(prefix) = row.prefix {
            request["S3Prefix"] = json!(prefix);
        }
        if let Some(format) = row.format {
            request["ExportFormat"] = json!(format);
        }
        if let Some(filter) = &row.filter {
            request["FilterSpecification"] = filter.clone();
        }
        let begun = ok_case(&router, row.case, "ExportTableToPointInTime", request).await;
        started.push((export_arn(&begun), reference));
    }

    for (row, (arn, reference)) in rows.iter().zip(started.iter()) {
        let case = row.case;
        let settled = export_when_settled(&router, case, arn).await;
        assert_eq!(
            settled["ExportStatus"],
            json!("COMPLETED"),
            "case {case:?}: the export had a destination and a key to seal with, got {settled}"
        );
        // The export's own readers report the configuration AS STATED: this surface's value
        // for the encryption, and the key reference the request carried.
        assert_eq!(
            (
                settled["S3SseAlgorithm"].clone(),
                settled["S3SseKmsKeyId"].clone()
            ),
            (json!("KMS"), json!(reference)),
            "case {case:?}: expected the record to report KMS and {reference:?}, got {settled}"
        );

        // The object set of the job, under the path every object of one export is written
        // below ([`state::export_object_prefix`]): the marker, the data file the format
        // names, and each manifest beside its digest.
        let export_id = arn.rsplit('/').next().unwrap_or_default().to_string();
        let folder = state::export_object_prefix(row.prefix, &export_id);
        let expected: BTreeSet<String> = [
            format!("{folder}_started"),
            format!("{folder}data/{export_id}.{}.gz", row.extension),
            format!("{folder}manifest-files.json"),
            format!("{folder}manifest-files.json.md5"),
            format!("{folder}manifest-summary.json"),
            format!("{folder}manifest-summary.json.md5"),
        ]
        .into_iter()
        .collect();
        let listed = keys_under(&router, case, &folder).await;
        assert_eq!(
            listed, expected,
            "case {case:?}: expected the job's whole object set under {folder:?}, got {listed:?}"
        );

        // And every one of them is stored under the encryption the request asked for, sealed
        // with the key the reference resolved to rather than with the reference itself.
        for key in &listed {
            let (algorithm, sealed) = reported_encryption(&router, case, key).await;
            assert_eq!(
                (algorithm.as_deref(), sealed.as_deref()),
                (Some(SSE_KMS), Some(key_arn.as_str())),
                "case {case:?}: expected {key:?} stored under {SSE_KMS} sealed with the key \
                 named as {reference:?}, got {algorithm:?} and {sealed:?}"
            );
        }

        // A consumer that READS one of those objects is answered the same encryption, so what
        // the bytes come back under is the key the export was asked for.
        let summary = format!("{folder}manifest-summary.json");
        let read = s3(&router)
            .get_object()
            .bucket(BUCKET)
            .key(&summary)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: S3 serves the bytes of {summary:?}, got {error:?}")
            });
        assert_eq!(
            (
                read.server_side_encryption()
                    .map(|algorithm| algorithm.as_str()),
                read.ssekms_key_id()
            ),
            (Some(SSE_KMS), Some(key_arn.as_str())),
            "case {case:?}: expected a read of {summary:?} to report the key the objects are \
             sealed with, got {read:?}"
        );
    }
}
