// SPDX-License-Identifier: CC0-1.0

//! What a log group OUTSIDE the Standard log class still ingests and still answers a query
//! with.
//!
//! RULE: a log group's `logGroupClass` decides which FEATURES the group carries — "the
//! `Standard` log class supports all CloudWatch Logs features" while the other classes support
//! a subset (`CreateLogGroup$logGroupClass`) — and nothing else: whatever its class, a group
//! takes log events in and serves them through the query path every class supports (a
//! CloudWatch Logs Insights query over the group), so a class gate must not reach the
//! ingestion or the query.
//!
//! Which FEATURES each class refuses, and with which refusal, is the neighbouring
//! `log_group_class_features.rs`; this suite is the other half of that rule, and asserts
//! nothing about a refusal.
//!
//! The rows differ along what the rule generalises over: the class the group was created in,
//! including the Standard control that supports every feature.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a response
//! that is not computed from the shared store cannot pass.

use std::time::Duration;

use serde_json::{json, Value};

use crate::harness::{base_ms, batch, now_ms, Logs};

/// The classes under test: the one that supports every feature, and two that support a subset.
/// Source: the model's `LogGroupClass` enum (`crate::ops::types::LOG_GROUP_CLASS_VALUES`); the
/// `DELIVERY` class is left to its own suites, service-vended delivery having rules of its own
/// about what may be written into such a group at all.
const CLASSES: [&str; 3] = ["STANDARD", "INFREQUENT_ACCESS", "ESSENTIALS"];

/// The status a query reports once it has finished. Source: `GetQueryResults$status`.
const QUERY_COMPLETE: &str = "Complete";

/// How long a case waits for a started query to finish, and how often it looks. The deadline is
/// generous: it is not a limit any case tests, only room for a loaded host.
const QUERY_DEADLINE: Duration = Duration::from_secs(30);
/// See [`QUERY_DEADLINE`].
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The message every row ingests, which its query then has to report back.
const MESSAGE: &str = "ingested whatever the class";

/// The rows of `GetQueryResults` of the query `query_id`, once it reports itself finished.
///
/// The CONDITION is what is waited for rather than a span of the clock: a start arms the spans
/// the service's own clock owes, and this looks again until the query reports it has finished or
/// [`QUERY_DEADLINE`] has passed.
async fn completed_rows(logs: &Logs, case: &str, query_id: &str) -> Vec<Value> {
    let deadline = std::time::Instant::now() + QUERY_DEADLINE;
    loop {
        let answered = logs.ok("GetQueryResults", &json!({"queryId": query_id})).await;
        let status = answered["status"].as_str().unwrap_or_default().to_string();
        if status == QUERY_COMPLETE {
            return answered["results"].as_array().cloned().unwrap_or_default();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: expected the query to reach {QUERY_COMPLETE}, it reports {status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The value one result row carries for `field`.
fn field_of(row: &Value, field: &str) -> Option<String> {
    row.as_array()?.iter().find_map(|column| {
        (column["field"].as_str() == Some(field))
            .then(|| column["value"].as_str().unwrap_or_default().to_string())
    })
}

/// RULE: whatever class a log group was created in, it ingests log events and a query over it
/// reports them back — the class decides which features the group carries, not what it takes in.
#[tokio::test]
async fn a_group_of_any_class_ingests_its_events_and_answers_a_query_over_them() {
    for class in CLASSES {
        let logs = Logs::new();
        let case = format!("a {class} class log group");
        let group = format!("/class/{}", class.to_lowercase());
        let stream = "stream";
        logs.ok(
            "CreateLogGroup",
            &json!({"logGroupName": group, "logGroupClass": class}),
        )
        .await;
        // The class the group actually holds, read back the way a client reads it: what the rows
        // vary has to be what the store holds, or they all test one class.
        let held = logs
            .describe_group(&group)
            .await
            .and_then(|reported| {
                reported
                    .get("logGroupClass")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| panic!("case {case:?}: the group reports its class"));
        assert_eq!(
            held, class,
            "case {case:?}: expected the group to hold the class it was created in, got {held:?}"
        );

        logs.ok(
            "CreateLogStream",
            &json!({"logGroupName": group, "logStreamName": stream}),
        )
        .await;
        // Aligned on a whole second, because a query's window is stated in whole SECONDS.
        let at_ms = base_ms() / 1_000 * 1_000;
        logs.ok(
            "PutLogEvents",
            &json!({
                "logGroupName": group,
                "logStreamName": stream,
                "logEvents": batch(&[(at_ms, MESSAGE)]),
            }),
        )
        .await;
        let started = logs
            .ok(
                "StartQuery",
                &json!({
                    "logGroupName": group,
                    "queryString": "fields @timestamp, @message",
                    "startTime": at_ms / 1_000 - 60,
                    "endTime": now_ms() / 1_000 + 60,
                }),
            )
            .await;
        let query_id = started["queryId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: StartQuery answers a queryId, got {started}"))
            .to_string();
        let rows = completed_rows(&logs, &case, &query_id).await;
        let messages: Vec<String> = rows
            .iter()
            .filter_map(|row| field_of(row, "@message"))
            .collect();
        assert_eq!(
            messages,
            vec![MESSAGE.to_string()],
            "case {case:?}: expected the query to report the ingested event, got {rows:?}"
        );
        // The events the group stores are the ones it was given, so a stream read reports the
        // same one event: the query's answer is not the only place it landed.
        let described = logs
            .ok("DescribeLogStreams", &json!({"logGroupName": group}))
            .await;
        assert_eq!(
            described["logStreams"][0]["lastEventTimestamp"].as_i64(),
            Some(at_ms),
            "case {case:?}: expected the stream to report the ingested event, got {described}"
        );
    }
}
