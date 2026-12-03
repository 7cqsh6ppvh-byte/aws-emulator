// SPDX-License-Identifier: CC0-1.0

//! What a DELIVERED subscription record reports about the fields its filter's pattern carved
//! out of each event's message.
//!
//! RULE: a subscription filter whose `filterPattern` is a SPACE-DELIMITED field list declares
//! the positions of a message that carries no structure of its own, so every log event that
//! list selected is delivered carrying, beside its id, timestamp and message, an
//! `extractedFields` map of each declared position's name to the substring of that event's
//! message at that position; a pattern that carves nothing out of the message — the empty
//! pattern, an unstructured term list, or a JSON pattern, which selects members of a document
//! the event already carries — delivers the event with no such member at all.
//!
//! The recorded flow this was derived from writes one space-delimited event under a list of
//! five named tokens and reads the delivered gzip record off a Kinesis stream; that is one row
//! of the table below. The rows differ along what the rule generalises over: the NUMBER of
//! positions the list declares, whether it declares them from the start of the event or from
//! both ends (`...`), whether a declared position carries a condition, the FORM of the field
//! the event holds at a position (a bare run, a `[…]` group, a `"…"` group), and the three
//! other forms of pattern, which declare no position and so report nothing.
//!
//! Every row drives the real wire path and reads the delivered record where a consumer reads
//! it — off the shard of the Kinesis stream the filter delivers to — through the harness
//! `subscription_fan_out.rs` owns.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::harness::base_ms;
use crate::subscription_fan_out::{role_arn, stream_arn, Emulator, BY_LOG_STREAM};

/// The member a delivered log event reports the pattern's parse of its message under.
const EXTRACTED_FIELDS: &str = "extractedFields";

/// The log stream every row writes into: one name, because each row has a log group of its
/// own.
const LOG_STREAM: &str = "instance-one";

/// One row of the table: a log group with one filter, one written line, and what that line's
/// delivered event is expected to report.
struct Row {
    /// What the row is called in every assertion it makes, and the suffix of its log group.
    case: &'static str,
    /// The `filterPattern` the row's subscription filter is configured with.
    pattern: &'static str,
    /// The line the row writes, which its pattern selects.
    message: &'static str,
    /// The `extractedFields` the delivered event is expected to carry, or `None` where the
    /// pattern declares no position of the message and the member is expected to be absent.
    extracted: Option<Value>,
}

/// The table. The pattern forms are the ones the CloudWatch Logs filter-and-pattern syntax
/// defines and `PutSubscriptionFilter$filterPattern` references: `[ … ]` (space-delimited),
/// `{ … }` (JSON), anything else (unstructured terms) and the empty pattern.
fn rows() -> Vec<Row> {
    vec![
        // The recorded row: five named tokens over an access-log line.
        Row {
            case: "five named tokens",
            pattern: "[client, verb, path, status, size]",
            message: "192.0.2.11 GET /missing.png 404 0",
            extracted: Some(json!({
                "client": "192.0.2.11",
                "verb": "GET",
                "path": "/missing.png",
                "status": "404",
                "size": "0",
            })),
        },
        // Fewer positions than the event has fields: a list of N names the event's N leading
        // fields and says nothing about the rest, so only what it declared is reported.
        Row {
            case: "two named tokens over a five-field line",
            pattern: "[client, verb]",
            message: "192.0.2.11 GET /missing.png 404 0",
            extracted: Some(json!({"client": "192.0.2.11", "verb": "GET"})),
        },
        // One position only, so the count the rule generalises over reaches its smallest.
        Row {
            case: "a single named token",
            pattern: "[client]",
            message: "198.51.100.7 POST /orders 201 48",
            extracted: Some(json!({"client": "198.51.100.7"})),
        },
        // `...` stands for any number of fields, so the positions before it are counted from
        // the start of the event and the ones after it from its end.
        Row {
            case: "the wildcard counts the trailing tokens from the end",
            pattern: "[client, ..., status, size]",
            message: "203.0.113.5 PUT /inventory/42 500 17",
            extracted: Some(json!({
                "client": "203.0.113.5",
                "status": "500",
                "size": "17",
            })),
        },
        // A declared position may carry a CONDITION, which decides whether the event is
        // selected at all; the fields reported for a selected event are the same either way.
        Row {
            case: "a condition on one of the named tokens",
            pattern: "[client, verb, path, status = 404, size]",
            message: "192.0.2.44 GET /gone.html 404 0",
            extracted: Some(json!({
                "client": "192.0.2.44",
                "verb": "GET",
                "path": "/gone.html",
                "status": "404",
                "size": "0",
            })),
        },
        // A `[…]` or `"…"` group is ONE field of the event whose value excludes the
        // delimiters, which is where the substring reported differs from the run of
        // non-space characters the message spells.
        Row {
            case: "grouped fields keep their contents and drop their delimiters",
            pattern: "[client, stamp, request, status]",
            message: "192.0.2.80 [10/Oct/2000:13:55:36 -0700] \"GET /index.html HTTP/1.0\" 200",
            extracted: Some(json!({
                "client": "192.0.2.80",
                "stamp": "10/Oct/2000:13:55:36 -0700",
                "request": "GET /index.html HTTP/1.0",
                "status": "200",
            })),
        },
        // The three forms that declare no position of the message.
        Row {
            case: "an unstructured term",
            pattern: "ERROR",
            message: "ERROR disk full",
            extracted: None,
        },
        Row {
            case: "the empty pattern",
            pattern: "",
            message: "192.0.2.11 GET /missing.png 404 0",
            extracted: None,
        },
        Row {
            case: "a JSON pattern",
            pattern: "{$.status = 404}",
            message: r#"{"client":"192.0.2.11","status":404}"#,
            extracted: None,
        },
    ]
}

/// The log group one row writes into.
fn group_of(row: &Row) -> String {
    format!(
        "/aws/emulator/extracted-fields/{}",
        row.case.replace(' ', "-")
    )
}

/// Every row's delivered record, read off the one stream they all deliver to, keyed by the log
/// group the envelope names — one envelope per row, because each row's group holds one filter.
async fn delivered_events(case: &str, emulator: &Emulator, stream: &str) -> BTreeMap<String, Value> {
    let mut by_group = BTreeMap::new();
    for (_key, envelope) in emulator.delivered(case, stream).await {
        let group = envelope["logGroup"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: an envelope names its log group, got {envelope}"))
            .to_string();
        let events = envelope["logEvents"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            events.len(),
            1,
            "case {case}: group {group} wrote one line, so its envelope carries one event, got \
             {envelope}"
        );
        let previous = by_group.insert(group.clone(), events[0].clone());
        assert!(
            previous.is_none(),
            "case {case}: group {group} holds one filter, so it owes one envelope, got {envelope}"
        );
    }
    by_group
}

/// A delivered event carries the fields its filter's pattern carved out of the message, and
/// carries no such member when the pattern carved nothing out.
#[tokio::test]
async fn a_delivered_event_reports_the_fields_its_pattern_declares() {
    let case = "extracted fields of a delivered subscription record";
    let emulator = Emulator::new();
    let stream = "extracted-fields";
    emulator.usable_stream(case, stream).await;

    let table = rows();
    let timestamp = base_ms();
    for row in &table {
        let group = group_of(row);
        emulator
            .logs(case, "CreateLogGroup", &json!({"logGroupName": group}))
            .await;
        emulator
            .logs(
                case,
                "CreateLogStream",
                &json!({"logGroupName": group, "logStreamName": LOG_STREAM}),
            )
            .await;
        emulator
            .logs(
                case,
                "PutSubscriptionFilter",
                &json!({
                    "logGroupName": group,
                    "filterName": "the-one-filter",
                    "filterPattern": row.pattern,
                    "destinationArn": stream_arn(stream),
                    "roleArn": role_arn(),
                    "distribution": BY_LOG_STREAM,
                }),
            )
            .await;
        emulator
            .logs(
                case,
                "PutLogEvents",
                &json!({
                    "logGroupName": group,
                    "logStreamName": LOG_STREAM,
                    "logEvents": [{"timestamp": timestamp, "message": row.message}],
                }),
            )
            .await;
    }

    let delivered = delivered_events(case, &emulator, stream).await;
    for row in &table {
        let group = group_of(row);
        let event = delivered.get(&group).unwrap_or_else(|| {
            panic!(
                "case {case}/{}: the filter selected the line, so its destination holds the \
                 envelope, got {delivered:?}",
                row.case
            )
        });
        assert_eq!(
            event["message"],
            json!(row.message),
            "case {case}/{}: the delivered event carries the ingested message, got {event}",
            row.case
        );
        match &row.extracted {
            Some(expected) => assert_eq!(
                event.get(EXTRACTED_FIELDS),
                Some(expected),
                "case {case}/{}: expected {EXTRACTED_FIELDS} {expected}, got {event}",
                row.case
            ),
            None => assert_eq!(
                event.get(EXTRACTED_FIELDS),
                None,
                "case {case}/{}: a pattern that declares no position of the message reports no \
                 {EXTRACTED_FIELDS} at all, got {event}",
                row.case
            ),
        }
    }
}

/// The same reading is what a HEALTH CHECK does not carry: the record
/// `PutSubscriptionFilter` writes to validate a destination is the service's own control
/// message rather than a reading of any event, so its one log event reports no extracted
/// field even for a filter whose pattern declares positions.
#[tokio::test]
async fn a_health_check_record_reports_no_extracted_fields() {
    let case = "the health check of a space-delimited filter";
    let emulator = Emulator::new();
    let stream = "extracted-fields-health";
    emulator.usable_stream(case, stream).await;
    let group = "/aws/emulator/extracted-fields-health";
    emulator
        .logs(case, "CreateLogGroup", &json!({"logGroupName": group}))
        .await;
    emulator
        .logs(
            case,
            "PutSubscriptionFilter",
            &json!({
                "logGroupName": group,
                "filterName": "the-one-filter",
                "filterPattern": "[client, verb, path, status, size]",
                "destinationArn": stream_arn(stream),
                "roleArn": role_arn(),
                "distribution": BY_LOG_STREAM,
            }),
        )
        .await;

    let checks = emulator.health_checks(case, stream).await;
    assert_eq!(
        checks.len(),
        1,
        "case {case}: the put writes one health-check record, got {checks:?}"
    );
    let events = checks[0].1["logEvents"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for event in &events {
        assert_eq!(
            event.get(EXTRACTED_FIELDS),
            None,
            "case {case}: a control message is no reading of an event, so it reports no \
             {EXTRACTED_FIELDS}, got {event}"
        );
    }
}
