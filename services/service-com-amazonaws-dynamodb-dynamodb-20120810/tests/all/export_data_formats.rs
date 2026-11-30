// SPDX-License-Identifier: CC0-1.0

//! The data file one table export writes, in each format `ExportFormat` declares, and the
//! terminal status the export reaches.
//!
//! RULE: an accepted export runs to a terminal `ExportStatus` and leaves its objects under
//! the destination prefix; its data file carries one record per line — the exported item
//! under `Item` — in the rendering the format the request named uses, and both renderings
//! carry every `AttributeValue` type. "Valid values for `ExportFormat` are `DYNAMODB_JSON`
//! or `ION`" (`ExportTableToPointInTime$ExportFormat`), and a request naming none is taken
//! in the first of them, so neither format is a request this surface refuses.
//!
//! The rows differ along what the rule generalises over: which of the two formats the
//! request named (and a request that named none), so the data is read back through the
//! rendering that format uses — the Ion rows through Amazon's own Ion reader, which is what
//! makes "the exported objects encode every attribute type as Ion" an assertion about Ion
//! rather than about text this emulator wrote.
//!
//! Each case drives DynamoDB over the wire through the same `MultiServiceRouter` the
//! emulator's front doors use, with Amazon S3 mounted beside it on ONE engine and read
//! through its OWN client: the objects an export writes exist only if that service serves
//! them.

use std::io::Read;
use std::str::FromStr;
use std::time::{Duration, Instant};

use bigdecimal::BigDecimal;
use ion_rs::{Element, IonType, Value as IonValue};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_dynamodb_dynamodb_20120810::state;

use crate::emulator::{
    create_bucket, describe_when_active, emulator_with_s3, export_arn, ok_case, s3,
    with_sorted_sets, POLL_INTERVAL, REGION,
};

/// The destination bucket every row exports into; the export's own path keeps the rows
/// apart (`<S3Prefix>/AWSDynamoDB/<ExportId>/`).
const BUCKET: &str = "export-data-formats";

/// The prefix the requests name, so the objects are found under a path of the caller's
/// choosing rather than at the root of the bucket.
const PREFIX: &str = "formats";

/// How long a poll for the `IN_PROGRESS` -> terminal transition the clock owes a started
/// export may take before this suite calls it a hang.
///
/// Generous slack over the emulator's own transition span ([`state::STATUS_TRANSITION`]): a
/// loaded machine is not a defect, and what the bound is for is that the wait ENDS.
const SETTLED_DEADLINE: Duration = Duration::from_secs(30);

/// The annotation the Ion rendering marks each of the three SET types with: Ion has no set
/// type, so the members are a list and the annotation says which set it stands for.
const SET_ANNOTATIONS: [(&str, &str); 3] = [
    ("$dynamodb_SS", "SS"),
    ("$dynamodb_NS", "NS"),
    ("$dynamodb_BS", "BS"),
];

/// One row: the `ExportFormat` the request names, and what the data file it writes is.
struct Case {
    /// What this row is about, named in every assertion it raises.
    case: &'static str,
    /// The table the row exports, so each row's export is its own.
    table: &'static str,
    /// The `ExportFormat` member the request states, or `None` for a request that states
    /// none.
    requested: Option<&'static str>,
    /// The format the export is taken in, which is what its readers report.
    resolved: &'static str,
    /// The extension the data file carries, before the `.gz` every data file is compressed
    /// under.
    extension: &'static str,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "an export that names DYNAMODB_JSON",
            table: "FormatDynamodbJson",
            requested: Some("DYNAMODB_JSON"),
            resolved: "DYNAMODB_JSON",
            extension: ".json.gz",
        },
        Case {
            case: "an export that names no format",
            table: "FormatDefault",
            requested: None,
            resolved: "DYNAMODB_JSON",
            extension: ".json.gz",
        },
        Case {
            case: "an export that names ION",
            table: "FormatIon",
            requested: Some("ION"),
            resolved: "ION",
            extension: ".ion.gz",
        },
    ]
}

/// The items every row's table holds: one carrying an attribute of every type
/// `AttributeValue` declares (`smithy_query(query="shape", shape="AttributeValue")`: S, N,
/// B, SS, NS, BS, M, L, NULL, BOOL), so each rendering is read back over every type an item
/// may hold, and one of nothing but the key.
fn items() -> Vec<Value> {
    vec![
        json!({
            "Part": {"S": "every-type"},
            "Text": {"S": "a string, with a comma"},
            "Whole": {"N": "7"},
            "Fraction": {"N": "-3.5"},
            "Bytes": {"B": "ZXhwb3J0ZWQ="},
            "Strings": {"SS": ["beta", "alpha"]},
            "Numbers": {"NS": ["2", "1"]},
            "Blobs": {"BS": ["Zm9v", "YmFy"]},
            "Document": {"M": {"Inner": {"S": "nested"}, "Count": {"N": "2"}}},
            "List": {"L": [{"S": "first"}, {"N": "1"}, {"BOOL": false}]},
            "Nothing": {"NULL": true},
            "Flag": {"BOOL": true},
        }),
        json!({"Part": {"S": "plain"}}),
    ]
}

/// Create one on-demand table keyed on `Part`, turn continuous backups on — "the table must
/// have point in time recovery enabled" (the operation's doc) — and write the row's items.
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
    for item in items() {
        ok_case(
            router,
            case,
            "PutItem",
            json!({"TableName": table, "Item": item}),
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

/// The bytes Amazon S3 serves for one key of the destination bucket — the read a consumer of
/// an export makes, so an object the export did not write fails the case here.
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

/// One object's bytes as the GZIP-compressed text they are.
fn gunzipped(case: &str, data: &[u8]) -> String {
    let mut text = String::new();
    flate2::read::GzDecoder::new(data)
        .read_to_string(&mut text)
        .unwrap_or_else(|error| panic!("case {case:?}: the data file is GZIP, got {error:?}"));
    text
}

/// Every item one data file holds, read back through the rendering `format` writes.
fn items_in_data_file(case: &str, format: &str, text: &str) -> Vec<Value> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let record = if format == "ION" {
                ion_record(case, line)
            } else {
                serde_json::from_str(line).unwrap_or_else(|error| {
                    panic!("case {case:?}: every data-file line is JSON, got {line:?}: {error:?}")
                })
            };
            assert!(
                record["Item"].is_object(),
                "case {case:?}: a data-file line carries the item under Item, got {record}"
            );
            canonical(&record["Item"])
        })
        .collect()
}

/// One line of an ION data file as the record it carries, read by Amazon's own Ion reader
/// and carried over into the DynamoDB JSON form the same record takes in the other
/// rendering — so the two formats are compared as the one set of items they both carry.
fn ion_record(case: &str, line: &str) -> Value {
    let element = Element::read_one(line.as_bytes())
        .unwrap_or_else(|error| panic!("case {case:?}: every line is one Ion value: {error:?}"));
    let fields = element
        .as_struct()
        .unwrap_or_else(|| panic!("case {case:?}: an Ion record is a struct, got {element}"));
    let mut record = serde_json::Map::new();
    for (name, value) in fields.fields() {
        record.insert(
            name.text().unwrap_or_default().to_string(),
            item_from_ion(case, value),
        );
    }
    Value::Object(record)
}

/// One Ion struct as the attribute MAP it carries: the record's `Item` is the item itself, a
/// struct of attributes, so each field is read back as the attribute value it stands for.
fn item_from_ion(case: &str, element: &Element) -> Value {
    let fields = element
        .as_struct()
        .unwrap_or_else(|| panic!("case {case:?}: an exported item is a struct, got {element}"));
    let mut item = serde_json::Map::new();
    for (name, value) in fields.fields() {
        item.insert(
            name.text().unwrap_or_default().to_string(),
            attribute_from_ion(case, value),
        );
    }
    Value::Object(item)
}

/// One Ion value as the attribute value it stands for, in the DynamoDB JSON form: the
/// inverse of the rendering the export wrote, so every type is asserted to have survived
/// the round trip through Ion.
fn attribute_from_ion(case: &str, element: &Element) -> Value {
    if element.is_null() {
        return json!({"NULL": true});
    }
    // A set is the annotated list its members sit in ([`SET_ANNOTATIONS`]), so the
    // annotation decides which attribute type a list stands for before the list itself does.
    let annotated = SET_ANNOTATIONS.iter().find(|(annotation, _)| {
        element
            .annotations()
            .iter()
            .any(|carried| carried.text() == Some(*annotation))
    });
    match element.value() {
        IonValue::String(text) => json!({"S": text.text()}),
        IonValue::Decimal(decimal) => json!({"N": number_text(&decimal.to_string())}),
        IonValue::Int(integer) => json!({"N": number_text(&integer.to_string())}),
        IonValue::Bool(flag) => json!({"BOOL": flag}),
        IonValue::Blob(bytes) => {
            json!({"B": aws_smithy_types::base64::encode(bytes.as_ref())})
        }
        IonValue::List(members) => {
            let rendered: Vec<Value> = members
                .elements()
                .map(|member| attribute_from_ion(case, member))
                .collect();
            match annotated {
                // A set's members carry the one type the set holds, so each is read back out
                // of the attribute value it stands for on its own.
                Some((_, "SS")) => json!({"SS": member_values(&rendered, "S")}),
                Some((_, "NS")) => json!({"NS": member_values(&rendered, "N")}),
                Some((_, "BS")) => json!({"BS": member_values(&rendered, "B")}),
                _ => json!({"L": rendered}),
            }
        }
        IonValue::Struct(fields) => {
            let mut members = serde_json::Map::new();
            for (name, value) in fields.fields() {
                members.insert(
                    name.text().unwrap_or_default().to_string(),
                    attribute_from_ion(case, value),
                );
            }
            json!({"M": Value::Object(members)})
        }
        other => panic!("case {case:?}: no attribute type is written as {other:?}"),
    }
}

/// The members of a rendered set, each read out of the attribute value its own type names.
fn member_values(members: &[Value], datatype: &str) -> Vec<Value> {
    members
        .iter()
        .map(|member| member[datatype].clone())
        .collect()
}

/// One number as DynamoDB carries it, from the text the rendering wrote it in: Ion marks a
/// decimal's exponent with `d` and writes a whole number's empty fraction, so the text is
/// read as the decimal it is and written back in the form the attribute carried.
fn number_text(written: &str) -> String {
    let cleaned = written.replace(['d', 'D'], "e");
    let cleaned = cleaned.trim_end_matches('.');
    BigDecimal::from_str(cleaned)
        .map(|number| number.normalized().to_string())
        .unwrap_or_else(|_| cleaned.to_string())
}

/// One item in a canonical form: every set's members sorted ([`with_sorted_sets`], since
/// "Amazon DynamoDB does not preserve the order of the members of a set"), every attribute
/// name in name order, because an item is a MAP of attributes, and every number in the one
/// decimal form it stands for.
fn canonical(item: &Value) -> Value {
    with_names_in_order(&with_sorted_sets(&with_canonical_numbers(item)))
}

/// The same value with every number read back as the decimal it is ([`number_text`]), so two
/// renderings of one number compare equal whichever syntax each wrote it in.
fn with_canonical_numbers(value: &Value) -> Value {
    match value {
        Value::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(name, inner)| match (name.as_str(), inner) {
                    ("N", Value::String(text)) => (name.clone(), json!(number_text(text))),
                    ("NS", Value::Array(members)) => (
                        name.clone(),
                        Value::Array(
                            members
                                .iter()
                                .map(|member| match member {
                                    Value::String(text) => json!(number_text(text)),
                                    other => other.clone(),
                                })
                                .collect(),
                        ),
                    ),
                    _ => (name.clone(), with_canonical_numbers(inner)),
                })
                .collect(),
        ),
        Value::Array(members) => Value::Array(members.iter().map(with_canonical_numbers).collect()),
        other => other.clone(),
    }
}

/// The same value with the names of every object in it in name order.
fn with_names_in_order(value: &Value) -> Value {
    match value {
        Value::Object(entries) => {
            let mut names: Vec<String> = entries.keys().cloned().collect();
            names.sort();
            Value::Object(
                names
                    .into_iter()
                    .map(|name| {
                        let inner = entries.get(&name).map(with_names_in_order);
                        (name, inner.unwrap_or(Value::Null))
                    })
                    .collect(),
            )
        }
        Value::Array(members) => Value::Array(members.iter().map(with_names_in_order).collect()),
        other => other.clone(),
    }
}

/// The items of `items`, each as one canonical string, sorted — two renderings of one set of
/// items compared as SETS, since neither the data file's line order nor an item's attribute
/// order is part of what was exported.
fn comparable(items: &[Value]) -> Vec<String> {
    let mut rendered: Vec<String> = items.iter().map(|item| canonical(item).to_string()).collect();
    rendered.sort();
    rendered
}

#[tokio::test]
async fn an_export_settles_and_writes_its_data_in_the_format_it_was_taken_in() {
    let router = emulator_with_s3();
    create_bucket(&router, BUCKET).await;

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
            "S3Bucket": BUCKET,
            "S3Prefix": PREFIX,
            // "Type of encryption used on the bucket where export data will be stored"
            // (`$S3SseAlgorithm`): the S3-managed keys the data lands under.
            "S3SseAlgorithm": "AES256",
            "ClientToken": format!("export-data-formats-{}", row.table),
        });
        if let Some(format) = row.requested {
            request["ExportFormat"] = json!(format);
        }
        let begun = ok_case(&router, row.case, "ExportTableToPointInTime", request).await;
        assert_eq!(
            begun["ExportDescription"]["ExportFormat"],
            json!(row.resolved),
            "case {:?}: expected the export to be taken in {}, got {begun}",
            row.case,
            row.resolved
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
            settled["ExportFormat"],
            json!(row.resolved),
            "case {case:?}: expected the record to report {}, got {settled}",
            row.resolved
        );

        // The consumer's path: the description names the summary, the summary names the file
        // list, the file list names each data file. No key is built here.
        let summary_key = settled["ExportManifest"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            !summary_key.is_empty(),
            "case {case:?}: a completed export names the manifest it wrote, got {settled}"
        );
        let summary: Value = serde_json::from_slice(&object_bytes(&router, case, &summary_key).await)
            .unwrap_or(Value::Null);
        assert_eq!(
            summary["outputFormat"],
            json!(row.resolved),
            "case {case:?}: expected the manifest to state the format written, got {summary}"
        );
        let files_key = summary["manifestFilesS3Key"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let listing = String::from_utf8(object_bytes(&router, case, &files_key).await)
            .unwrap_or_else(|error| panic!("case {case:?}: the file list is text, got {error:?}"));

        let mut exported = Vec::new();
        for line in listing.lines().filter(|line| !line.trim().is_empty()) {
            let entry: Value = serde_json::from_str(line).unwrap_or_else(|error| {
                panic!("case {case:?}: every file-list line is JSON, got {line:?}: {error:?}")
            });
            let data_key = entry["dataFileS3Key"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            assert!(
                data_key.ends_with(row.extension),
                "case {case:?}: expected a {} data file, got {data_key:?}",
                row.extension
            );
            let text = gunzipped(case, &object_bytes(&router, case, &data_key).await);
            exported.extend(items_in_data_file(case, row.resolved, &text));
        }

        // And the data is the table's own: exactly the items that were written, read back
        // through the rendering the format uses.
        assert_eq!(
            comparable(&exported),
            comparable(&items()),
            "case {case:?}: expected the data file to hold the items written, got {exported:?}"
        );
    }
}

#[tokio::test]
async fn an_exported_object_is_server_side_encrypted_where_s3_holds_it() {
    let router = emulator_with_s3();
    create_bucket(&router, BUCKET).await;
    let case = "an export with S3SseAlgorithm AES256";
    let table = "FormatEncrypted";
    seeded(&router, case, table).await;

    let begun = ok_case(
        &router,
        case,
        "ExportTableToPointInTime",
        json!({
            "TableArn": state::table_arn(REGION, table),
            "S3Bucket": BUCKET,
            "S3Prefix": PREFIX,
            "ExportFormat": "DYNAMODB_JSON",
            "S3SseAlgorithm": "AES256",
            "ClientToken": "export-data-formats-encrypted",
        }),
    )
    .await;
    let settled = export_when_settled(&router, case, &export_arn(&begun)).await;
    assert_eq!(
        settled["ExportStatus"],
        json!("COMPLETED"),
        "case {case:?}: the export had somewhere to write, got {settled}"
    );
    assert_eq!(
        settled["S3SseAlgorithm"],
        json!("AES256"),
        "case {case:?}: expected the encryption the data landed under, got {settled}"
    );

    // The object the manifest names, as Amazon S3 reports it: an exported object is stored
    // server-side encrypted, which is what the request asked the destination for.
    let summary_key = settled["ExportManifest"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let read = s3(&router)
        .head_object()
        .bucket(BUCKET)
        .key(&summary_key)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: S3 serves {summary_key:?}, got {error:?}"));
    assert_eq!(
        read.server_side_encryption().map(|algorithm| algorithm.as_str()),
        Some("AES256"),
        "case {case:?}: expected the exported object to be SSE-S3 encrypted, got {read:?}"
    );
}

/// The Ion rendering is Ion whatever the item holds: every line of an ION export's data file
/// reads back as one Ion value, and a value with no annotation is no set.
#[tokio::test]
async fn an_ion_data_file_reads_back_through_an_ion_reader() {
    let router = emulator_with_s3();
    create_bucket(&router, BUCKET).await;
    let case = "an ION export read by an Ion reader";
    let table = "FormatIonReader";
    seeded(&router, case, table).await;

    let begun = ok_case(
        &router,
        case,
        "ExportTableToPointInTime",
        json!({
            "TableArn": state::table_arn(REGION, table),
            "S3Bucket": BUCKET,
            "S3Prefix": PREFIX,
            "ExportFormat": "ION",
            "ClientToken": "export-data-formats-ion-reader",
        }),
    )
    .await;
    let settled = export_when_settled(&router, case, &export_arn(&begun)).await;
    assert_eq!(
        settled["ExportStatus"],
        json!("COMPLETED"),
        "case {case:?}: the export had somewhere to write, got {settled}"
    );
    let summary: Value = serde_json::from_slice(
        &object_bytes(
            &router,
            case,
            settled["ExportManifest"].as_str().unwrap_or_default(),
        )
        .await,
    )
    .unwrap_or(Value::Null);
    let listing = String::from_utf8(
        object_bytes(
            &router,
            case,
            summary["manifestFilesS3Key"].as_str().unwrap_or_default(),
        )
        .await,
    )
    .unwrap_or_default();
    let entry: Value = serde_json::from_str(listing.lines().next().unwrap_or_default())
        .unwrap_or(Value::Null);
    let text = gunzipped(
        case,
        &object_bytes(
            &router,
            case,
            entry["dataFileS3Key"].as_str().unwrap_or_default(),
        )
        .await,
    );

    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    assert_eq!(
        lines.len(),
        items().len(),
        "case {case:?}: expected one line per exported item, got {lines:?}"
    );
    for line in lines {
        let element = Element::read_one(line.as_bytes()).unwrap_or_else(|error| {
            panic!("case {case:?}: every line is one Ion value, got {line:?}: {error:?}")
        });
        assert_eq!(
            element.ion_type(),
            IonType::Struct,
            "case {case:?}: an exported record is an Ion struct, got {element}"
        );
        let item = element
            .as_struct()
            .and_then(|fields| fields.get("Item"))
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the record carries the item under Item"));
        assert_eq!(
            item.ion_type(),
            IonType::Struct,
            "case {case:?}: an exported item is an Ion struct, got {item}"
        );
        let typed: Vec<IonType> = item
            .as_struct()
            .map(|fields| fields.fields().map(|(_, value)| value.ion_type()).collect())
            .unwrap_or_default();
        assert!(
            typed.iter().all(|kind| *kind != IonType::Symbol),
            "case {case:?}: an attribute value is written as the Ion type that holds it, \
             got {typed:?}"
        );
    }
}
