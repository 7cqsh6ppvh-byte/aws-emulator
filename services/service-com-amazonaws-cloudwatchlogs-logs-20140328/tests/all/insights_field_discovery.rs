// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the FIELDS a log event is queryable by — the discovery stage every
//! Insights surface reads an event's fields through.
//!
//! The rules under test:
//!
//! * the keys of the JSON object a log event carries are discovered whether the message IS
//!   that object or EMBEDS it in text around it, and it is the FIRST embedded object that is
//!   discovered — a second fragment is reachable only by a query that parses it for itself;
//! * the platform lines written around one invocation of a function name their own fields:
//!   `@type` and `@requestId` on each, and on the report the `@duration`, `@billedDuration`,
//!   `@memorySize` and `@maxMemoryUsed` it states (plus `@initDuration` for a run that paid an
//!   initialization), with the memory figures carried in bytes;
//! * `GetLogGroupFields` reports exactly the fields a query of the same events can read, each
//!   at the percentage of searched events that carried it.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a field no
//! handler actually discovers cannot pass.
//!
//! The tables span what the rules generalise over rather than one log line: where the object
//! sits in the message, what frames it, how many objects the message holds, which platform
//! line the event is, and which separator that line lays its figures out with.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{json, Value};

use service_com_amazonaws_cloudwatchlogs_logs_20140328::state::QUERY_STATUS_COMPLETE;

use crate::harness::{base_ms, batch, now_ms, Logs};

/// The operations under test.
const START: &str = "StartQuery";
const RESULTS: &str = "GetQueryResults";
const GROUP_FIELDS: &str = "GetLogGroupFields";

/// The log group every case queries, and the stream its events are written to.
const GROUP: &str = "/insights/discovery";
const STREAM: &str = "stream-one";

/// How often, and how many times, a case polls for the status a started query settles at. The
/// product is far past the spans a start arms, so a settled query is never missed and no case
/// waits for a fixed duration instead of for the status itself.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLL_ATTEMPTS: usize = 400;

/// The memory figures of a platform report are stated in whole megabytes and discovered as the
/// bytes they are, a million per megabyte, which is why a query over them divides by a million
/// to report megabytes.
const BYTES_PER_MEGABYTE: i64 = 1_000_000;

/// The messages every case queries, as `(offset from the base instant, message)` pairs.
///
/// The rows span where the object sits in the message and what frames it: a message that is the
/// object itself, one a managed runtime framed with tab-separated fields around it, one with
/// prose in front of it, one holding TWO objects, one that is plain text, and the three lines a
/// function's platform writes around an invocation — the report in both the tab-separated and
/// the space-separated layout.
const EVENTS: [(i64, &str); 8] = [
    (1_000, r#"{"orderId":"o-1","amount":5}"#),
    (
        2_000,
        "2026-11-27T15:57:21.123Z\treq-1\tINFO\t{\"orderId\":\"o-2\",\"amount\":7.5}",
    ),
    (3_000, r#"handled order {"orderId":"o-3","amount":2.25}"#),
    (
        4_000,
        r#"{"orderId":"o-4","amount":1} and then {"orderId":"second-fragment","amount":1000}"#,
    ),
    (5_000, "boot ok"),
    (
        6_000,
        "REPORT RequestId: req-1\tDuration: 12.35 ms\tBilled Duration: 13 ms\tMemory Size: 128 \
         MB\tMax Memory Used: 54 MB\tInit Duration: 102.50 ms\t",
    ),
    (
        7_000,
        "REPORT RequestId: req-2 Duration: 3.00 ms Billed Duration: 3 ms Memory Size: 512 MB \
         Max Memory Used: 70 MB",
    ),
    (8_000, "START RequestId: req-3 Version: $LATEST"),
];

/// How many of [`EVENTS`] carry an `orderId`, and what their `amount`s add up to: the FIRST
/// object of the two-fragment row contributes, the second does not.
const ORDER_EVENTS: usize = 4;
const ORDER_TOTAL: &str = "15.75";

/// A log group holding [`EVENTS`], the instant they are stamped from in epoch SECONDS, and the
/// window a query of it is started with in the epoch SECONDS `StartQuery` documents for its
/// range.
async fn group_with_events(logs: &Logs) -> (i64, (i64, i64)) {
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    logs.ok(
        "CreateLogStream",
        &json!({"logGroupName": GROUP, "logStreamName": STREAM}),
    )
    .await;
    // Aligned on a whole second, because a query's window is stated in whole SECONDS.
    let base = base_ms() / 1_000 * 1_000;
    let events: Vec<(i64, &str)> = EVENTS
        .iter()
        .map(|(offset, message)| (base + offset, *message))
        .collect();
    logs.ok(
        "PutLogEvents",
        &json!({
            "logGroupName": GROUP,
            "logStreamName": STREAM,
            "logEvents": batch(&events),
        }),
    )
    .await;
    (base / 1_000, (base / 1_000 - 60, now_ms() / 1_000 + 600))
}

/// Start `query_string` over [`GROUP`], poll for the status it settles at the way a client does
/// ("If you see a value of Scheduled or Running for the status, you can retry the operation
/// later to see the final results") and answer the rows it produced.
async fn query(
    logs: &Logs,
    case: &str,
    window: (i64, i64),
    query_string: &str,
) -> Vec<BTreeMap<String, String>> {
    let started = logs
        .ok(
            START,
            &json!({
                "logGroupName": GROUP,
                "startTime": window.0,
                "endTime": window.1,
                "queryString": query_string,
            }),
        )
        .await;
    let query_id = started["queryId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: StartQuery answers a queryId, got {started}"))
        .to_string();
    for _ in 0..POLL_ATTEMPTS {
        let answer = logs.ok(RESULTS, &json!({"queryId": query_id})).await;
        if answer["status"].as_str() == Some(QUERY_STATUS_COMPLETE) {
            return rows(case, &answer);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the query must reach {QUERY_STATUS_COMPLETE} within the polls allowed")
}

/// The rows of a `GetQueryResults` answer, each as the field/value pairs it carries.
fn rows(case: &str, answer: &Value) -> Vec<BTreeMap<String, String>> {
    answer["results"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the results are a list, got {answer}"))
        .iter()
        .map(|row| {
            row.as_array()
                .unwrap_or_else(|| panic!("case {case:?}: a row is a list of fields, got {row}"))
                .iter()
                .map(|pair| {
                    (
                        pair["field"].as_str().unwrap_or_default().to_string(),
                        pair["value"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .collect()
}

/// The value one row carries under `field`, or the empty string when it carries none.
fn value(row: &BTreeMap<String, String>, field: &str) -> String {
    row.get(field).cloned().unwrap_or_default()
}

/// One row of the discovery table: the case, the query string it starts, and the rows it must
/// produce as the `(field, value)` pairs each row carries.
type DiscoveryCase<'a> = (&'a str, &'a str, Vec<Vec<(&'a str, String)>>);

/// An aggregation over a field EMBEDDED in a log line reads every event that carries one,
/// wherever the object sits in the message — and reads the first embedded object only.
#[tokio::test]
async fn an_object_embedded_in_a_log_line_names_queryable_fields() {
    let logs = Logs::new();
    let (_, window) = group_with_events(&logs).await;

    // (case, the query string, the rows it must produce as `(field, value)` pairs)
    let cases: Vec<DiscoveryCase<'_>> = vec![
        (
            "every embedded object's keys are summed together",
            "filter ispresent(orderId) | stats sum(amount) as total, count(*) as n",
            vec![vec![
                ("total", ORDER_TOTAL.to_string()),
                ("n", ORDER_EVENTS.to_string()),
            ]],
        ),
        (
            "the object a message is, read by its key",
            r#"filter orderId = "o-1" | fields amount"#,
            vec![vec![("amount", "5".to_string())]],
        ),
        (
            "the object a runtime's tab-framed line carries",
            r#"filter orderId = "o-2" | fields amount"#,
            vec![vec![("amount", "7.5".to_string())]],
        ),
        (
            "the object prose in front of it does not hide",
            r#"filter orderId = "o-3" | fields amount"#,
            vec![vec![("amount", "2.25".to_string())]],
        ),
        (
            "a SECOND object of the same message names no field",
            r#"filter orderId = "second-fragment" | fields @message"#,
            vec![],
        ),
        (
            "a plain-text event carries none of the discovered fields",
            "filter not ispresent(orderId) and not ispresent(@type) | fields @message",
            vec![vec![("@message", EVENTS[4].1.to_string())]],
        ),
    ];

    for (case, query_string, expected) in cases {
        let produced = query(&logs, case, window, query_string).await;
        assert_eq!(
            produced.len(),
            expected.len(),
            "case {case:?}: expected {} rows, got {produced:?}",
            expected.len()
        );
        for (index, wanted) in expected.iter().enumerate() {
            for (field, expected_value) in wanted {
                let actual = value(&produced[index], field);
                assert_eq!(
                    &actual, expected_value,
                    "case {case:?}: row {index} must carry {field}={expected_value:?}, got \
                     {actual:?} in {produced:?}"
                );
            }
        }
    }
}

/// The platform lines of an invocation name the fields they state, under the `@` names they are
/// discovered as — one row per line the platform wrote, whichever separator laid its figures
/// out.
#[tokio::test]
async fn a_platform_line_names_the_figures_it_states() {
    let logs = Logs::new();
    let (_, window) = group_with_events(&logs).await;

    let reports = query(
        &logs,
        "the reports of the invocations",
        window,
        "filter @type = \"REPORT\" | fields @requestId, @duration, @billedDuration, \
         @memorySize, @maxMemoryUsed, @initDuration | sort @requestId asc",
    )
    .await;

    // (case, the invocation, the figures the report stated: duration, billed duration,
    // configured megabytes, used megabytes, initialization)
    let expected: [(&str, &str, &str, &str, i64, i64, &str); 2] = [
        (
            "a tab-separated report of a cold start",
            "req-1",
            "12.35",
            "13",
            128,
            54,
            "102.50",
        ),
        (
            "a space-separated report with no initialization",
            "req-2",
            "3.00",
            "3",
            512,
            70,
            "",
        ),
    ];
    assert_eq!(
        reports.len(),
        expected.len(),
        "expected one row per report line, got {reports:?}"
    );
    for (index, (case, request_id, duration, billed, memory_mb, used_mb, init)) in
        expected.iter().enumerate()
    {
        let row = &reports[index];
        let found: Vec<(&str, String)> = vec![
            ("@requestId", value(row, "@requestId")),
            ("@duration", value(row, "@duration")),
            ("@billedDuration", value(row, "@billedDuration")),
            ("@memorySize", value(row, "@memorySize")),
            ("@maxMemoryUsed", value(row, "@maxMemoryUsed")),
            ("@initDuration", value(row, "@initDuration")),
        ];
        let wanted: Vec<(&str, String)> = vec![
            ("@requestId", (*request_id).to_string()),
            ("@duration", (*duration).to_string()),
            ("@billedDuration", (*billed).to_string()),
            ("@memorySize", (memory_mb * BYTES_PER_MEGABYTE).to_string()),
            ("@maxMemoryUsed", (used_mb * BYTES_PER_MEGABYTE).to_string()),
            ("@initDuration", (*init).to_string()),
        ];
        assert_eq!(
            found, wanted,
            "case {case:?}: expected {wanted:?}, got {found:?}"
        );
    }

    // The line that OPENS an invocation states its type and its invocation and no figures.
    let started = query(
        &logs,
        "the line that opens an invocation",
        window,
        "filter @type = \"START\" | fields @requestId, @duration",
    )
    .await;
    assert_eq!(
        started.len(),
        1,
        "case the line that opens an invocation: expected one row, got {started:?}"
    );
    assert_eq!(
        (
            value(&started[0], "@requestId"),
            value(&started[0], "@duration")
        ),
        ("req-3".to_string(), String::new()),
        "case the line that opens an invocation: expected the invocation and no duration, got \
         {started:?}"
    );
}

/// `GetLogGroupFields` reports the SAME fields a query of those events reads, each at the
/// percentage of the searched events that carried it.
#[tokio::test]
async fn the_reported_fields_are_the_ones_a_query_reads() {
    let logs = Logs::new();
    let (stamped_at, _) = group_with_events(&logs).await;

    // "If you specify time, the 8 minutes before and 8 minutes after this time are searched":
    // centred on the instant the events are stamped from, so every one of them is searched.
    let answer = logs
        .ok(
            GROUP_FIELDS,
            &json!({"logGroupName": GROUP, "time": stamped_at}),
        )
        .await;
    let reported: BTreeMap<String, i64> = answer["logGroupFields"]
        .as_array()
        .unwrap_or_else(|| panic!("GetLogGroupFields answers logGroupFields, got {answer}"))
        .iter()
        .map(|field| {
            (
                field["name"].as_str().unwrap_or_default().to_string(),
                // `LogGroupField$percent` is modelled with `default: 0`, so the wire may omit
                // it for a field that rounds to no whole percent.
                field["percent"].as_i64().unwrap_or(0),
            )
        })
        .collect();

    let events = i64::try_from(EVENTS.len()).expect("the event count fits in an i64");
    let share = |carried: i64| (carried * 100 + events / 2) / events;
    // (case, the field, how many of the events carry it)
    let cases: [(&str, &str, i64); 7] = [
        ("a key of every embedded object", "orderId", 4),
        ("the second key of those objects", "amount", 4),
        ("the type of each platform line", "@type", 3),
        ("the invocation each platform line names", "@requestId", 3),
        ("a figure only the reports state", "@duration", 2),
        ("the memory a report states", "@memorySize", 2),
        ("the initialization only one report paid", "@initDuration", 1),
    ];
    for (case, field, carried) in cases {
        let percent = reported.get(field).copied();
        assert_eq!(
            percent,
            Some(share(carried)),
            "case {case:?}: {field} is carried by {carried} of {events} events, so it is \
             reported at {}%, got {percent:?} in {reported:?}",
            share(carried)
        );
    }
}
