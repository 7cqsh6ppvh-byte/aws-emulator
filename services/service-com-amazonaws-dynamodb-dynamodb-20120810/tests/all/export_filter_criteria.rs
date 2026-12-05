// SPDX-License-Identifier: CC0-1.0

//! The criteria a FILTERED export is taken with: which items it writes, which of their
//! attributes, and which criteria it refuses.
//!
//! RULE: a `FilterSpecification` states the criteria of an export in the languages a READ
//! of the same table states them in — "only items that match the key conditions and filter
//! expressions are exported", carrying "the attributes you want to retrieve"
//! (`ExportTableToPointInTime$FilterSpecification` and its members) — so the export writes
//! exactly the items those criteria select and exactly the attributes the projection names,
//! and criteria the read languages refuse are refused here with the same
//! `ValidationException`. "When you provide [a `KeyConditionExpression`],
//! `FilterExpression` can only reference non-key attributes"
//! (`FilterSpecification$KeyConditionExpression`), while a filtered export that states no
//! key condition "can also reference key attributes" (`$FilterExpression`).
//!
//! The rows differ along what the rule generalises over: which members the criteria state
//! (a key condition, a filter, a projection, substitution tokens, each combination of
//! them), what the condition compares (an equality, a range), how many items it selects
//! (one partition, one attribute value, all of them) — and, for the refusals, which rule of
//! the criteria the request broke and which key attribute it named.
//!
//! The items are read back where they were written: out of the data file Amazon S3 holds,
//! through that service's own client, because what an export writes is only written if that
//! service serves it.

use std::io::Read;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_dynamodb_dynamodb_20120810::state;

use crate::emulator::{
    call, create_bucket, describe_when_active, emulator_with_s3, error_code, export_arn, message,
    ok_case, s3, POLL_INTERVAL, REGION,
};

/// The destination bucket every row exports into.
const BUCKET: &str = "export-filter-criteria";

/// The table every row reads: a composite key schema, so the criteria can speak about a
/// partition key, a sort key and attributes that are neither.
const TABLE: &str = "FilteredExports";

/// How long a poll for the transition the clock owes a started export may take before this
/// suite calls it a hang — generous slack over the emulator's own span
/// ([`state::STATUS_TRANSITION`]), since a loaded machine is not a defect.
const SETTLED_DEADLINE: Duration = Duration::from_secs(30);

/// The items the table holds, as `(partition, sort, colour, size)`: two partitions, three
/// sort positions in the first and one colour shared across both, so a row's criteria can
/// select by key, by an ordinary attribute, or by both.
const ITEMS: [(&str, i64, &str, i64); 4] = [
    ("alpha", 1, "red", 10),
    ("alpha", 2, "blue", 20),
    ("alpha", 3, "red", 30),
    ("beta", 1, "red", 40),
];

/// One item of the table, as a `PutItem` item map.
fn item(partition: &str, sort: i64, colour: &str, size: i64) -> Value {
    json!({
        "Part": {"S": partition},
        "Sort": {"N": sort.to_string()},
        "Colour": {"S": colour},
        "Size": {"N": size.to_string()},
    })
}

/// One row of the served table: the criteria the export states, and the items it writes.
struct Case {
    /// What this row is about, named in every assertion it raises.
    case: &'static str,
    /// The `FilterSpecification` the request states, or `None` for an export that states
    /// none — "if you don't include this parameter, all items and attributes are exported".
    filter: Option<Value>,
    /// The `(partition, sort)` pairs of the items the export writes, in key order.
    selects: Vec<(&'static str, i64)>,
    /// The attribute names each written item carries, or `None` where the export writes
    /// every attribute the item has.
    attributes: Option<Vec<&'static str>>,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "an export that states no criteria",
            filter: None,
            selects: vec![("alpha", 1), ("alpha", 2), ("alpha", 3), ("beta", 1)],
            attributes: None,
        },
        Case {
            case: "a key condition pinning the partition key",
            filter: Some(json!({
                "KeyConditionExpression": "Part = :p",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}},
            })),
            selects: vec![("alpha", 1), ("alpha", 2), ("alpha", 3)],
            attributes: None,
        },
        Case {
            case: "a key condition with a range over the sort key",
            filter: Some(json!({
                "KeyConditionExpression": "Part = :p AND Sort BETWEEN :low AND :high",
                "ExpressionAttributeValues": {
                    ":p": {"S": "alpha"},
                    ":low": {"N": "2"},
                    ":high": {"N": "3"},
                },
            })),
            selects: vec![("alpha", 2), ("alpha", 3)],
            attributes: None,
        },
        Case {
            case: "a filter on an ordinary attribute",
            filter: Some(json!({
                "FilterExpression": "Colour = :colour",
                "ExpressionAttributeValues": {":colour": {"S": "red"}},
            })),
            selects: vec![("alpha", 1), ("alpha", 3), ("beta", 1)],
            attributes: None,
        },
        Case {
            case: "a filter comparing an ordinary attribute with a range",
            filter: Some(json!({
                "FilterExpression": "#size > :size",
                "ExpressionAttributeNames": {"#size": "Size"},
                "ExpressionAttributeValues": {":size": {"N": "25"}},
            })),
            selects: vec![("alpha", 3), ("beta", 1)],
            attributes: None,
        },
        Case {
            // "If you don't provide KeyConditionExpression, this expression can also
            // reference key attributes" (`$FilterExpression`).
            case: "a filter on a key attribute with no key condition beside it",
            filter: Some(json!({
                "FilterExpression": "Sort = :sort",
                "ExpressionAttributeValues": {":sort": {"N": "1"}},
            })),
            selects: vec![("alpha", 1), ("beta", 1)],
            attributes: None,
        },
        Case {
            case: "a key condition and a filter on a non-key attribute",
            filter: Some(json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "Colour = :colour",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}, ":colour": {"S": "red"}},
            })),
            selects: vec![("alpha", 1), ("alpha", 3)],
            attributes: None,
        },
        Case {
            case: "criteria stated through substitution tokens",
            filter: Some(json!({
                "KeyConditionExpression": "#part = :p",
                "FilterExpression": "#colour = :colour",
                "ExpressionAttributeNames": {"#part": "Part", "#colour": "Colour"},
                "ExpressionAttributeValues": {":p": {"S": "alpha"}, ":colour": {"S": "blue"}},
            })),
            selects: vec![("alpha", 2)],
            attributes: None,
        },
        Case {
            case: "a projection naming the attributes the export writes",
            filter: Some(json!({
                "KeyConditionExpression": "Part = :p",
                "ProjectionExpression": "Part, Sort, Colour",
                "ExpressionAttributeValues": {":p": {"S": "beta"}},
            })),
            selects: vec![("beta", 1)],
            attributes: Some(vec!["Colour", "Part", "Sort"]),
        },
        Case {
            case: "a projection naming an attribute through a substitution token",
            filter: Some(json!({
                "ProjectionExpression": "Part, Sort, #size",
                "ExpressionAttributeNames": {"#size": "Size"},
            })),
            selects: vec![("alpha", 1), ("alpha", 2), ("alpha", 3), ("beta", 1)],
            attributes: Some(vec!["Part", "Size", "Sort"]),
        },
    ]
}

/// AWS's sentence for a filtered export whose `FilterExpression` references a key attribute
/// while a `KeyConditionExpression` selects by the key — the export surface's own wording,
/// which is not the one the reads of this service state over the same two members, ending in
/// the key attribute the filter named. Spelled out here rather than called, so a change to
/// that wording fails this suite instead of passing with it.
fn not_a_filter_attribute(attribute: &str) -> String {
    format!(
        "Invalid Request: Invalid FilterExpression: key attributes are not allowed in the \
         filter expression when a KeyConditionExpression is present: {attribute}"
    )
}

/// One row of the refused table: criteria no export can be taken with, and what the request
/// earns — the whole sentence where this surface words the refusal itself, and the class
/// alone where the sentence belongs to the key-condition LANGUAGE, whose own refusals are
/// pinned where that parser is tested (`tests/all/key_condition_defect_classes.rs`).
struct Refusal {
    case: &'static str,
    filter: Value,
    /// The whole message the row earns, or `None` to assert only the class and the status.
    stated: Option<String>,
}

fn refusals() -> Vec<Refusal> {
    vec![
        Refusal {
            case: "a filter on the partition key beside a key condition",
            filter: json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "Part = :p",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}},
            }),
            stated: Some(not_a_filter_attribute("Part")),
        },
        Refusal {
            case: "a filter on the sort key beside a key condition",
            filter: json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "Sort = :sort",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}, ":sort": {"N": "1"}},
            }),
            stated: Some(not_a_filter_attribute("Sort")),
        },
        Refusal {
            // The partition key comes first in the key schema, whichever order the filter
            // wrote the two.
            case: "a filter on both key attributes beside a key condition",
            filter: json!({
                "KeyConditionExpression": "Part = :p",
                "FilterExpression": "Sort = :sort AND Part = :p",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}, ":sort": {"N": "1"}},
            }),
            stated: Some(not_a_filter_attribute("Part")),
        },
        Refusal {
            case: "a key condition on an attribute that is no key of the table",
            filter: json!({
                "KeyConditionExpression": "Colour = :colour",
                "ExpressionAttributeValues": {":colour": {"S": "red"}},
            }),
            stated: None,
        },
        Refusal {
            case: "a key condition comparing the partition key with a range",
            filter: json!({
                "KeyConditionExpression": "Part > :p",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}},
            }),
            stated: None,
        },
        Refusal {
            case: "a key condition stating two conditions on one key",
            filter: json!({
                "KeyConditionExpression": "Part = :p AND Part = :other",
                "ExpressionAttributeValues": {":p": {"S": "alpha"}, ":other": {"S": "beta"}},
            }),
            stated: None,
        },
        Refusal {
            case: "a filter whose text no filter language can read",
            filter: json!({
                "FilterExpression": "Colour =",
                "ExpressionAttributeValues": {":colour": {"S": "red"}},
            }),
            stated: None,
        },
    ]
}

/// Create the table, turn continuous backups on — "the table must have point in time
/// recovery enabled" (the operation's doc) — and write [`ITEMS`].
async fn seeded(router: &MultiServiceRouter) {
    ok_case(
        router,
        "seed the filtered table",
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [
                {"AttributeName": "Part", "KeyType": "HASH"},
                {"AttributeName": "Sort", "KeyType": "RANGE"},
            ],
            "AttributeDefinitions": [
                {"AttributeName": "Part", "AttributeType": "S"},
                {"AttributeName": "Sort", "AttributeType": "N"},
            ],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    describe_when_active(router, "seed the filtered table", TABLE).await;
    ok_case(
        router,
        "seed the filtered table",
        "UpdateContinuousBackups",
        json!({
            "TableName": TABLE,
            "PointInTimeRecoverySpecification": {"PointInTimeRecoveryEnabled": true},
        }),
    )
    .await;
    for (partition, sort, colour, size) in ITEMS {
        ok_case(
            router,
            "seed the filtered table",
            "PutItem",
            json!({"TableName": TABLE, "Item": item(partition, sort, colour, size)}),
        )
        .await;
    }
}

/// Poll `DescribeExport` until the export reports a status that is not `IN_PROGRESS`,
/// answering the description it reported then.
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

/// The bytes Amazon S3 serves for one key of the destination bucket.
async fn object_bytes(router: &MultiServiceRouter, case: &str, key: &str) -> Vec<u8> {
    let read = s3(router)
        .get_object()
        .bucket(BUCKET)
        .key(key)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: S3 serves {key:?}, got {error:?}"));
    read.body
        .collect()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: {key:?} is readable, got {error:?}"))
        .to_vec()
}

/// Every item a finished export wrote, read the way a consumer reads one: the description
/// names the summary manifest, the summary names the file list, the file list names each
/// GZIP-compressed DynamoDB JSON data file, and each line of one carries its item under
/// `Item`.
async fn exported_items(router: &MultiServiceRouter, case: &str, settled: &Value) -> Vec<Value> {
    let summary_key = settled["ExportManifest"].as_str().unwrap_or_default();
    assert!(
        !summary_key.is_empty(),
        "case {case:?}: a completed export names the manifest it wrote, got {settled}"
    );
    let summary: Value = serde_json::from_slice(&object_bytes(router, case, summary_key).await)
        .unwrap_or(Value::Null);
    let files_key = summary["manifestFilesS3Key"].as_str().unwrap_or_default();
    let listing = String::from_utf8(object_bytes(router, case, files_key).await)
        .unwrap_or_else(|error| panic!("case {case:?}: the file list is text, got {error:?}"));
    let mut written = Vec::new();
    for line in listing.lines().filter(|line| !line.trim().is_empty()) {
        let entry: Value = serde_json::from_str(line).unwrap_or_else(|error| {
            panic!("case {case:?}: every file-list line is JSON, got {line:?}: {error:?}")
        });
        let data_key = entry["dataFileS3Key"].as_str().unwrap_or_default();
        let compressed = object_bytes(router, case, data_key).await;
        let mut text = String::new();
        flate2::read::GzDecoder::new(compressed.as_slice())
            .read_to_string(&mut text)
            .unwrap_or_else(|error| panic!("case {case:?}: the data file is GZIP, got {error:?}"));
        for record in text.lines().filter(|line| !line.trim().is_empty()) {
            let parsed: Value = serde_json::from_str(record).unwrap_or_else(|error| {
                panic!("case {case:?}: every data-file line is JSON, got {record:?}: {error:?}")
            });
            assert!(
                parsed["Item"].is_object(),
                "case {case:?}: a data-file line carries the item under Item, got {parsed}"
            );
            written.push(parsed["Item"].clone());
        }
    }
    written
}

/// The `(partition, sort)` pairs of `items`, in key order — which items an export wrote,
/// read off the items themselves.
fn keys_of(items: &[Value]) -> Vec<(String, i64)> {
    let mut keys: Vec<(String, i64)> = items
        .iter()
        .map(|item| {
            (
                item["Part"]["S"].as_str().unwrap_or_default().to_string(),
                item["Sort"]["N"]
                    .as_str()
                    .and_then(|text| text.parse().ok())
                    .unwrap_or_default(),
            )
        })
        .collect();
    keys.sort();
    keys
}

/// The attribute names of one item, in name order.
fn names_of(item: &Value) -> Vec<String> {
    let mut names: Vec<String> = item
        .as_object()
        .map(|members| members.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names
}

#[tokio::test]
async fn a_filtered_export_writes_the_items_and_attributes_its_criteria_select() {
    let router = emulator_with_s3();
    create_bucket(&router, BUCKET).await;
    seeded(&router).await;

    let rows = cases();
    // Every export is started before any of them is waited on, so the span the clock owes a
    // started export is owed to all of them at once.
    let mut started = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        let mut request = json!({
            "TableArn": state::table_arn(REGION, TABLE),
            "S3Bucket": BUCKET,
            // One prefix per row, so each row's objects are its own.
            "S3Prefix": format!("filtered-{at}"),
            "ClientToken": format!("export-filter-criteria-{at}"),
        });
        if let Some(filter) = &row.filter {
            request["FilterSpecification"] = filter.clone();
        }
        let begun = ok_case(&router, row.case, "ExportTableToPointInTime", request).await;
        // The criteria the export was taken with are the record's own, so the response and
        // every reader of the catalogue report them back.
        assert_eq!(
            begun["ExportDescription"]["FilterSpecification"],
            row.filter.clone().unwrap_or(Value::Null),
            "case {:?}: expected the record to report the criteria stated, got {begun}",
            row.case
        );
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
        assert_eq!(
            settled["FilterSpecification"],
            row.filter.clone().unwrap_or(Value::Null),
            "case {case:?}: expected DescribeExport to report the criteria, got {settled}"
        );
        let written = exported_items(&router, case, &settled).await;
        let expected: Vec<(String, i64)> = {
            let mut keys: Vec<(String, i64)> = row
                .selects
                .iter()
                .map(|(partition, sort)| ((*partition).to_string(), *sort))
                .collect();
            keys.sort();
            keys
        };
        assert_eq!(
            keys_of(&written),
            expected,
            "case {case:?}: expected the criteria to select {expected:?}, got {written:?}"
        );
        // The figures the record reports count what the export really wrote.
        assert_eq!(
            settled["ItemCount"],
            json!(row.selects.len()),
            "case {case:?}: expected the record to count {} items, got {settled}",
            row.selects.len()
        );
        if let Some(attributes) = &row.attributes {
            for item in &written {
                assert_eq!(
                    names_of(item),
                    attributes
                        .iter()
                        .map(|name| (*name).to_string())
                        .collect::<Vec<String>>(),
                    "case {case:?}: expected the projection to write {attributes:?}, got {item}"
                );
            }
        } else {
            for item in &written {
                assert_eq!(
                    names_of(item),
                    vec![
                        "Colour".to_string(),
                        "Part".to_string(),
                        "Size".to_string(),
                        "Sort".to_string()
                    ],
                    "case {case:?}: expected the whole item, got {item}"
                );
            }
        }
    }
}

#[tokio::test]
async fn criteria_the_read_languages_refuse_take_no_export() {
    let router = emulator_with_s3();
    create_bucket(&router, BUCKET).await;
    seeded(&router).await;

    for (at, row) in refusals().into_iter().enumerate() {
        let case = row.case;
        let (status, body) = call(
            &router,
            "ExportTableToPointInTime",
            json!({
                "TableArn": state::table_arn(REGION, TABLE),
                "S3Bucket": BUCKET,
                "S3Prefix": format!("refused-{at}"),
                "FilterSpecification": row.filter,
                "ClientToken": format!("export-filter-refusal-{at}"),
            }),
        )
        .await;
        match row.stated.as_deref() {
            Some(stated) => assert_eq!(
                (status, error_code(&body).as_str(), message(&body).as_str()),
                (400, "ValidationException", stated),
                "case {case:?}: expected the refusal {stated:?}, got {status} with {body}"
            ),
            None => assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected criteria the read languages refuse to be the \
                 ValidationException such input is, got {status} with {body}"
            ),
        }
    }

    // A refused request takes no export: the catalogue holds nothing, so nothing was
    // recorded or written on the way to the refusal.
    let listed = ok_case(&router, "the refusals recorded nothing", "ListExports", json!({})).await;
    assert_eq!(
        listed["ExportSummaries"],
        json!([]),
        "case \"the refusals recorded nothing\": expected an empty catalogue, got {listed}"
    );
}
