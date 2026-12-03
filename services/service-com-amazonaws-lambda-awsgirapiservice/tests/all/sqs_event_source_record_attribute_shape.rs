// SPDX-License-Identifier: CC0-1.0

//! The SHAPE every `messageAttributes` entry of an `aws:sqs` record carries, asserted through
//! the run of a real handler: the function this suite deploys reads both list members of every
//! attribute it is handed by DIRECT indexing before it forwards the record, so a record that
//! reaches the sink is one a handler written against the documented record shape could read.
//!
//! RULE: a record an event source mapping hands a function reports each of the message's
//! attributes as the WHOLE `MessageAttributeValue` shape — the attribute's `dataType`, its value
//! under the member its type names, and both list members, `stringListValues` and
//! `binaryListValues`, always present and always empty — because the model documents each of
//! those two as "Not implemented. Reserved for future use."
//! (`smithy_query(query = "shape", shape = "MessageAttributeValue")`), so no send can put a
//! value in either one while every record still carries them.
//!
//! The rows differ along what the rule generalises over: the attribute's declared type (each of
//! the three logical types `SendMessage` publishes — "String, Number, and Binary" — and a custom
//! label on one of them), the carrier its value travels in (text or base64 bytes), and how many
//! attributes one message carries (one, three at once, and none at all, for which the record
//! carries no entry rather than an empty one).
//!
//! The harness — the router with Lambda and Amazon SQS on one engine, the queue fixture and the
//! function whose package runs — is the shared one in `event_source_mappings.rs`, so this suite
//! drives the same wire as every other over this surface.

use std::collections::BTreeMap;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{
    await_mapping_state, create_mapping, create_queue, create_running_function,
    forwarded_records, router_with_queues, send_attributed_message, RESULTS_QUEUE_URL,
    STATE_ENABLED,
};

/// The `VisibilityTimeout` the source queue hides a delivered batch for, and the `Timeout` of
/// the function it maps onto: a queue only maps onto a function it outlasts, so the two are the
/// same span.
const ATTEMPT_SECONDS: i64 = 10;

/// How long this suite waits for the forwarded records the clock owes — the mapping settling,
/// its pass polling, the handler running and its own send landing — before the test is a
/// failure.
const BUDGET: Duration = Duration::from_secs(60);

/// The member the handler below records what it read of each attribute's list members under.
/// It is the handler's own reading, not part of the record.
const INDEXED: &str = "indexedListLengths";

/// The handler every message below is delivered to: for each record it is handed it indexes
/// both list members of every message attribute — the way a typed event model and a
/// hand-written handler both read them, with no membership check — and forwards the record,
/// carrying what it read, to the queue its environment names. An attribute missing either
/// member raises `KeyError` here, the batch fails, and the record never reaches the sink.
const INDEXING_HANDLER: &str = r#"
import json
import os

import boto3

SINK_URL = os.environ["RESULTS_QUEUE_URL"]


def lambda_handler(event, context):
    client = boto3.client("sqs")
    for record in event["Records"]:
        record["indexedListLengths"] = {
            name: [len(value["stringListValues"]), len(value["binaryListValues"])]
            for name, value in record["messageAttributes"].items()
        }
        client.send_message(QueueUrl=SINK_URL, MessageBody=json.dumps(record))
    return {"forwarded": len(event["Records"])}
"#;

/// Which carrier one attribute's value travels in, and the value itself.
///
/// "For the Number data type, you must use StringValue" — so a `String` and a `Number` are both
/// carried as text and only a `Binary` is carried as bytes
/// (`smithy_query(query = "shape", shape = "MessageAttributeValue")`).
#[derive(Clone, Copy, Debug)]
enum Carried<'a> {
    /// The text a `String` or a `Number` attribute carries.
    Text(&'a str),
    /// The bytes a `Binary` attribute carries, which travel as base64 in both the Amazon SQS
    /// wire document and the JSON record.
    Bytes(&'a [u8]),
}

/// One message attribute a row sends: the name it travels under, the `DataType` it declares and
/// its value.
#[derive(Clone, Copy, Debug)]
struct Attribute<'a> {
    name: &'a str,
    data_type: &'a str,
    value: Carried<'a>,
}

impl Attribute<'_> {
    /// The attribute as a CLIENT writes it, under `MessageAttributes`.
    fn sent(&self) -> Value {
        match self.value {
            Carried::Text(text) => json!({ "DataType": self.data_type, "StringValue": text }),
            Carried::Bytes(bytes) => json!({
                "DataType": self.data_type,
                "BinaryValue": base64::engine::general_purpose::STANDARD.encode(bytes),
            }),
        }
    }

    /// The whole `messageAttributes` entry a RECORD must report this attribute as: its
    /// `dataType`, its value under the member its carrier names, and both list members empty.
    fn record_entry(&self) -> Value {
        let mut entry = json!({
            "dataType": self.data_type,
            "stringListValues": [],
            "binaryListValues": [],
        });
        match self.value {
            Carried::Text(text) => entry["stringValue"] = json!(text),
            Carried::Bytes(bytes) => {
                entry["binaryValue"] =
                    json!(base64::engine::general_purpose::STANDARD.encode(bytes));
            }
        }
        entry
    }
}

/// The bytes a binary row sends: a sequence that is not valid UTF-8, so a delivery that went
/// through text would not survive it.
const BINARY_BYTES: &[u8] = &[0x00, 0x01, 0xfe, 0xff, 0x80];

/// One row: the attributes one message carries. The body is the case, so a forwarded record is
/// matched to the row it belongs to by what was sent rather than by the order anything arrived
/// in.
struct Row {
    case: &'static str,
    attributes: &'static [Attribute<'static>],
}

/// The catalog. The three logical types are the ones `SendMessage` publishes ("Amazon SQS
/// supports the following logical data types: String, Number, and Binary"), with the custom
/// label the same paragraph allows ("You can also append custom labels").
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one String attribute",
            attributes: &[Attribute {
                name: "kind",
                data_type: "String",
                value: Carried::Text("order-placed"),
            }],
        },
        Row {
            case: "one Number attribute",
            attributes: &[Attribute {
                name: "count",
                data_type: "Number",
                value: Carried::Text("17"),
            }],
        },
        Row {
            case: "one Binary attribute of bytes that are not text",
            attributes: &[Attribute {
                name: "payload",
                data_type: "Binary",
                value: Carried::Bytes(BINARY_BYTES),
            }],
        },
        Row {
            case: "one String attribute carrying a custom label",
            attributes: &[Attribute {
                name: "shade",
                data_type: "String.colour",
                value: Carried::Text("crimson"),
            }],
        },
        Row {
            case: "three attributes of three types at once",
            attributes: &[
                Attribute {
                    name: "kind",
                    data_type: "String",
                    value: Carried::Text("refund"),
                },
                Attribute {
                    name: "count",
                    data_type: "Number",
                    value: Carried::Text("42.5"),
                },
                Attribute {
                    name: "payload",
                    data_type: "Binary",
                    value: Carried::Bytes(&[0xff]),
                },
            ],
        },
        Row {
            case: "no attributes at all",
            attributes: &[],
        },
    ]
}

/// The body a row's message carries.
fn body_of(row: &Row) -> String {
    format!("record for {}", row.case)
}

/// The `MessageAttributes` map a row sends.
fn sent_attributes(row: &Row) -> Value {
    let mut sent = Map::new();
    for attribute in row.attributes {
        sent.insert(attribute.name.to_string(), attribute.sent());
    }
    Value::Object(sent)
}

/// The `messageAttributes` map a row's record must report, keyed by name. Every row's values
/// are written in the form the queue holds them in — a `Number` is spelled canonically — so
/// what this states is the SHAPE of each entry rather than any re-spelling the delivery makes.
fn delivered_attributes(row: &Row) -> BTreeMap<String, Value> {
    row.attributes
        .iter()
        .map(|attribute| (attribute.name.to_string(), attribute.record_entry()))
        .collect()
}

#[tokio::test]
async fn every_record_attribute_carries_the_whole_attribute_shape() {
    let case = "a queue whose messages carry attributes of every type";
    let router: MultiServiceRouter = router_with_queues();
    let rows = rows();

    let (sink_url, _) = create_queue(&router, case, "esm-shape-sink", &json!({})).await;
    let (source_url, source_arn) = create_queue(
        &router,
        case,
        "esm-shape-source",
        &json!({ "VisibilityTimeout": ATTEMPT_SECONDS.to_string() }),
    )
    .await;
    create_running_function(
        &router,
        case,
        "esm-shape-fn",
        INDEXING_HANDLER,
        ATTEMPT_SECONDS,
        &json!({ RESULTS_QUEUE_URL: sink_url }),
    )
    .await;
    let created = create_mapping(
        &router,
        &json!({
            "FunctionName": "esm-shape-fn",
            "EventSourceArn": source_arn,
            "BatchSize": 10,
            "Enabled": true,
        }),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "case {case:?}: CreateEventSourceMapping answered {} {}",
        created.status,
        created.text()
    );
    let uuid = created
        .string("UUID")
        .unwrap_or_else(|| panic!("case {case:?}: no UUID in {}", created.text()));
    await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;

    for row in &rows {
        send_attributed_message(
            &router,
            row.case,
            &source_url,
            &body_of(row),
            &sent_attributes(row),
        )
        .await;
    }

    let records = forwarded_records(&router, &sink_url, rows.len(), BUDGET).await;
    assert_eq!(
        records.len(),
        rows.len(),
        "case {case:?}: every message must reach the handler as a record it could read, got {} \
         of {} ({:?})",
        records.len(),
        rows.len(),
        records.keys().collect::<Vec<_>>()
    );

    for row in &rows {
        let case = row.case;
        let body = body_of(row);
        let record = records
            .get(&body)
            .unwrap_or_else(|| panic!("case {case:?}: no record for the body {body:?}"));
        let delivered = delivered_attributes(row);

        let reported = record["messageAttributes"].as_object().unwrap_or_else(|| {
            panic!("case {case:?}: the record must report a messageAttributes map, got {record}")
        });
        assert_eq!(
            reported.keys().cloned().collect::<Vec<String>>(),
            delivered.keys().cloned().collect::<Vec<String>>(),
            "case {case:?}: the record must report exactly the attributes the message carried, \
             got {record}"
        );
        for (name, expected) in &delivered {
            let entry = record["messageAttributes"][name].clone();
            assert_eq!(
                &entry, expected,
                "case {case:?}: expected the attribute {name:?} to be reported as {expected}, \
                 got {entry} in {record}"
            );
        }

        // What the HANDLER read of those members by indexing them: a length for each, which it
        // could only report because both were there.
        let indexed = record[INDEXED].as_object().unwrap_or_else(|| {
            panic!("case {case:?}: the handler must report what it indexed, got {record}")
        });
        for name in delivered.keys() {
            let lengths = indexed.get(name).cloned().unwrap_or(Value::Null);
            assert_eq!(
                lengths,
                json!([0, 0]),
                "case {case:?}: the handler must read both list members of {name:?} as empty, \
                 got {lengths} in {record}"
            );
        }
        assert_eq!(
            indexed.len(),
            delivered.len(),
            "case {case:?}: the handler indexed {} attribute(s) where the message carried {}, \
             got {record}",
            indexed.len(),
            delivered.len()
        );
    }
}
