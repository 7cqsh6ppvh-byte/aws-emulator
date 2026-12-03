// SPDX-License-Identifier: CC0-1.0

//! The observability surface CloudWatch Logs vends into CloudWatch, read back through
//! CloudWatch's own readers: what an account took IN, what its data protection policies found,
//! and what its Contributor Insights rules collected.
//!
//! The rules under test:
//!
//! * **a figure about what an account took in is published by the ingestion at TWO scopes — once
//!   under the `LogGroupName` dimension of the group that took the events, and once with no
//!   dimensions for the account as a whole — so `AWS/Logs` `IncomingLogEvents` and
//!   `IncomingBytes` read with no dimension answer with the account's total across its log
//!   groups;**
//! * **a log group covered by a data protection policy publishes `AWS/Logs`
//!   `LogEventsWithFindings` counting the ingested events at least one of the policy's data
//!   identifiers was found in, under the log group the data was found in and the
//!   data-protection operation that reported it (`DataProtectionOperation` = `Audit`);**
//! * **`GetMetricData` evaluates the metric-math expression
//!   `INSIGHT_RULE_METRIC(ruleName, metricName)` to the named Contributor Insights rule's series
//!   of that statistic, and a rule whose log-group entry ends in `*` collects from every log
//!   group whose name begins with the text before it — including the groups first written to
//!   after the rule was created.**
//!
//! Two crates have to agree for any of it to hold (CloudWatch Logs publishes and collects,
//! CloudWatch answers for the series), so the suite lives here: a crate-local test can only ever
//! see one side of it. Every write and every read goes over the wire.
//!
//! The rows span what the rules generalise over: how many events a batch stores, how many log
//! groups of the account were written to, which managed data identifier the policy names, how
//! many of a batch's events carry the data, and — for the rule — a prefix matching two groups
//! against a group outside it.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// CloudWatch Logs' `X-Amz-Target` prefix and the signing name its credential scope carries.
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";
const LOGS_SIGNING_NAME: &str = "logs";

/// CloudWatch's `X-Amz-Target` prefix and signing name (`sigv4Name: monitoring`).
const CLOUDWATCH_TARGET_PREFIX: &str = "GraniteServiceVersion20100801";
const CLOUDWATCH_SIGNING_NAME: &str = "monitoring";

/// The namespace CloudWatch Logs publishes its own figures in.
const LOGS_NAMESPACE: &str = "AWS/Logs";

/// The figures of an ingestion, and the audit figure of a data protection policy.
const INCOMING_LOG_EVENTS: &str = "IncomingLogEvents";
const INCOMING_BYTES: &str = "IncomingBytes";
const LOG_EVENTS_WITH_FINDINGS: &str = "LogEventsWithFindings";

/// The dimension the per-group scope carries.
const LOG_GROUP_NAME_DIMENSION: &str = "LogGroupName";

/// The dimension naming the data-protection operation an audit figure reports on, and the value
/// of the operation that reports findings.
const DATA_PROTECTION_OPERATION_DIMENSION: &str = "DataProtectionOperation";
const AUDIT_OPERATION: &str = "Audit";

/// The granularity every series below is read at: one minute.
const PERIOD_SECS: i64 = 60;

/// The stream every batch is written to.
const STREAM: &str = "events";

/// The prefix every AWS-managed data identifier ARN carries, as
/// `PutDataProtectionPolicy$policyDocument`'s `DataIdentifier` array names one.
const DATA_IDENTIFIER_PREFIX: &str = "arn:aws:dataprotection::aws:data-identifier/";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// The SigV4 header a request carries, naming the signing name the router routes on.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=0123456789abcdef"
    )
}

/// Call one operation of either service over its awsJson wire.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    content_type: &str,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(
            serde_json::to_vec(request).expect("the request serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Call one CloudWatch Logs operation, requiring it to succeed.
async fn logs(router: &MultiServiceRouter, case: &str, operation: &str, request: &Value) -> Value {
    let (status, parsed) = call(
        router,
        LOGS_SIGNING_NAME,
        LOGS_TARGET_PREFIX,
        "application/x-amz-json-1.1",
        operation,
        request,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from logs {operation}, got {status} with body {parsed}"
    );
    parsed
}

/// Call one CloudWatch operation, requiring it to succeed.
async fn cloudwatch(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
) -> Value {
    let (status, parsed) = call(
        router,
        CLOUDWATCH_SIGNING_NAME,
        CLOUDWATCH_TARGET_PREFIX,
        "application/x-amz-json-1.0",
        operation,
        request,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CloudWatch {operation}, got {status} with body \
         {parsed}"
    );
    parsed
}

/// Epoch seconds, the unit a CloudWatch window is named in.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_secs_f64()
}

/// Epoch milliseconds, the unit a CloudWatch Logs timestamp carries.
fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_millis(),
    )
    .expect("the epoch milliseconds fit in an i64")
}

/// A log group and its one stream, both created.
async fn group_with_stream(router: &MultiServiceRouter, case: &str, group: &str) {
    logs(router, case, "CreateLogGroup", &json!({"logGroupName": group})).await;
    logs(
        router,
        case,
        "CreateLogStream",
        &json!({"logGroupName": group, "logStreamName": STREAM}),
    )
    .await;
}

/// Ingest `messages` into `group` as one `PutLogEvents` batch, each event stamped a minute ago —
/// comfortably inside the ingestion window, and inside the windows read below.
async fn ingest(router: &MultiServiceRouter, case: &str, group: &str, messages: &[&str]) {
    let at = now_ms() - 60_000;
    let events: Vec<Value> = messages
        .iter()
        .enumerate()
        .map(|(offset, message)| {
            json!({
                "timestamp": at + i64::try_from(offset).unwrap_or_default(),
                "message": message,
            })
        })
        .collect();
    logs(
        router,
        case,
        "PutLogEvents",
        &json!({
            "logGroupName": group,
            "logStreamName": STREAM,
            "logEvents": events,
        }),
    )
    .await;
}

/// The `Sum` of one `AWS/Logs` series over the last few minutes, or `None` for a series that
/// holds no datapoint at all.
///
/// `dimensions` is the scope read: the empty list is the ACCOUNT's own series, which carries no
/// dimension. The window is several periods wide and summed across them, because a run of writes
/// can straddle a minute boundary: what was published is the total, not one window's.
async fn summed(
    router: &MultiServiceRouter,
    case: &str,
    metric: &str,
    dimensions: &[(&str, &str)],
) -> Option<f64> {
    let now = now_secs();
    let dimensions: Vec<Value> = dimensions
        .iter()
        .map(|(name, value)| json!({"Name": name, "Value": value}))
        .collect();
    let body = cloudwatch(
        router,
        case,
        "GetMetricData",
        &json!({
            "MetricDataQueries": [{
                "Id": "vended",
                "MetricStat": {
                    "Metric": {
                        "Namespace": LOGS_NAMESPACE,
                        "MetricName": metric,
                        "Dimensions": dimensions,
                    },
                    "Period": PERIOD_SECS,
                    "Stat": "Sum",
                },
            }],
            "StartTime": now - 600.0,
            "EndTime": now + 120.0,
        }),
    )
    .await;
    let values: Vec<f64> = body
        .get("MetricDataResults")
        .and_then(Value::as_array)
        .and_then(|results| results.first().cloned())
        .and_then(|result| result.get("Values").cloned())
        .and_then(|values| values.as_array().cloned())
        .map(|values| values.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum())
}

/// One row of the ingestion table: the log groups written to, with the messages each batch
/// carries.
struct IngestionRow {
    /// What the row varies, named in every assertion.
    case: &'static str,
    /// One `(log group, messages)` pair per batch, in the order they are ingested.
    batches: &'static [(&'static str, &'static [&'static str])],
}

#[tokio::test]
async fn an_ingestion_is_counted_for_the_account_as_well_as_for_its_log_group() {
    let rows = [
        IngestionRow {
            case: "one batch into one log group",
            batches: &[("vended/one", &["the first line"])],
        },
        IngestionRow {
            case: "two batches into one log group",
            batches: &[("vended/one", &["a", "bb"]), ("vended/one", &["ccc"])],
        },
        IngestionRow {
            case: "batches into two log groups of the account",
            batches: &[
                ("vended/one", &["a", "bb"]),
                ("vended/two", &["ccc", "dddd", "eeeee"]),
            ],
        },
    ];

    for row in rows {
        let case = row.case;
        // A fresh emulator per row, so the only figures published are the row's own.
        let router = build_router();
        let mut created: Vec<&str> = Vec::new();
        for (group, _) in row.batches {
            if created.contains(group) {
                continue;
            }
            created.push(group);
            group_with_stream(&router, case, group).await;
        }
        for (group, messages) in row.batches {
            ingest(&router, case, group, messages).await;
        }

        // The account's figure is the total over its log groups, published by the ingestions
        // themselves: a reader naming no dimension reads it.
        #[allow(clippy::cast_precision_loss)]
        let total_events = row
            .batches
            .iter()
            .map(|(_, messages)| messages.len())
            .sum::<usize>() as f64;
        #[allow(clippy::cast_precision_loss)]
        let total_bytes = row
            .batches
            .iter()
            .flat_map(|(_, messages)| messages.iter())
            .map(|message| message.len())
            .sum::<usize>() as f64;
        for (metric, expected) in [
            (INCOMING_LOG_EVENTS, total_events),
            (INCOMING_BYTES, total_bytes),
        ] {
            let account = summed(&router, case, metric, &[]).await;
            assert_eq!(
                account,
                Some(expected),
                "case {case:?}: expected the account's {metric} to be {expected}, got {account:?}"
            );
        }

        // And each log group's own figure is still its own.
        for group in created {
            #[allow(clippy::cast_precision_loss)]
            let of_group = row
                .batches
                .iter()
                .filter(|(named, _)| named == &group)
                .map(|(_, messages)| messages.len())
                .sum::<usize>() as f64;
            let read = summed(
                &router,
                case,
                INCOMING_LOG_EVENTS,
                &[(LOG_GROUP_NAME_DIMENSION, group)],
            )
            .await;
            assert_eq!(
                read,
                Some(of_group),
                "case {case:?}: expected {group}'s IncomingLogEvents to be {of_group}, got \
                 {read:?}"
            );
        }
    }
}

/// A policy document whose Audit action names the managed data identifiers `names` and sends its
/// findings to the log group `destination`, as `PutDataProtectionPolicy$policyDocument` states
/// the two blocks.
fn policy_document(names: &[&str], destination: &str) -> String {
    let identifiers: Vec<String> = names
        .iter()
        .map(|name| format!("{DATA_IDENTIFIER_PREFIX}{name}"))
        .collect();
    json!({
        "Name": "vended-findings-policy",
        "Version": "2021-06-01",
        "Statement": [
            {
                "Sid": "audit",
                "DataIdentifier": identifiers,
                "Operation": {
                    "Audit": {
                        "FindingsDestination": {"CloudWatchLogs": {"LogGroup": destination}},
                    },
                },
            },
            {
                "Sid": "mask",
                "DataIdentifier": identifiers,
                "Operation": {"Deidentify": {"MaskConfig": {}}},
            },
        ],
    })
    .to_string()
}

/// One row of the audit table: the identifiers the policy names, the messages ingested, and how
/// many of them a finding is made in.
struct FindingsRow {
    /// What the row varies, named in every assertion.
    case: &'static str,
    /// The managed data identifiers the policy names.
    identifiers: &'static [&'static str],
    /// The messages ingested, in one batch.
    messages: &'static [&'static str],
    /// How many of them at least one named identifier is found in.
    with_findings: Option<f64>,
}

#[tokio::test]
async fn a_data_protection_policy_publishes_the_events_it_found_data_in() {
    let rows = [
        FindingsRow {
            case: "two matching events",
            identifiers: &["EmailAddress"],
            messages: &["sign-in by ada@example.com", "sign-in by grace@example.org"],
            with_findings: Some(2.0),
        },
        FindingsRow {
            case: "one of three events matching",
            identifiers: &["EmailAddress"],
            messages: &["a plain line", "sign-in by ada@example.com", "another line"],
            with_findings: Some(1.0),
        },
        FindingsRow {
            case: "another managed identifier",
            identifiers: &["IpAddress"],
            messages: &["request from 203.0.113.42 refused"],
            with_findings: Some(1.0),
        },
        FindingsRow {
            case: "a policy whose data none of the events carry",
            identifiers: &["EmailAddress"],
            messages: &["a plain line", "another line"],
            with_findings: None,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let router = build_router();
        let group = format!("vended/findings-{index}");
        let destination = format!("vended/findings-audit-{index}");
        group_with_stream(&router, case, &group).await;
        group_with_stream(&router, case, &destination).await;
        logs(
            &router,
            case,
            "PutDataProtectionPolicy",
            &json!({
                "logGroupIdentifier": group,
                "policyDocument": policy_document(row.identifiers, &destination),
            }),
        )
        .await;

        ingest(&router, case, &group, row.messages).await;

        for (scope, dimensions) in [
            (
                "the audited group",
                vec![
                    (LOG_GROUP_NAME_DIMENSION, group.as_str()),
                    (DATA_PROTECTION_OPERATION_DIMENSION, AUDIT_OPERATION),
                ],
            ),
            (
                "the group alone",
                vec![(LOG_GROUP_NAME_DIMENSION, group.as_str())],
            ),
            ("the account", Vec::new()),
        ] {
            let read = summed(&router, case, LOG_EVENTS_WITH_FINDINGS, &dimensions).await;
            // The figure is the AUDIT operation's, for the group the data was found in: the
            // group's own whole-traffic series and the account's carry none of it.
            let expected = if scope == "the audited group" {
                row.with_findings
            } else {
                None
            };
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected:?} events with findings at {scope}, got \
                 {read:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_prefix_wildcard_insight_rule_reads_as_a_metric_over_the_groups_it_matches() {
    let case = "a prefix-wildcard rule over two of three log groups";
    let router = build_router();
    const RULE: &str = "vended-prefix-rule";
    const PREFIX: &str = "vended/insights-";

    // The rule comes FIRST and names a prefix, so nothing about the selection can have been
    // decided from the log groups that existed when it was written.
    cloudwatch(
        &router,
        case,
        "PutInsightRule",
        &json!({
            "RuleName": RULE,
            "RuleState": "ENABLED",
            "RuleDefinition": json!({
                "Schema": {"Name": "CloudWatchLogRule", "Version": 1},
                "LogGroupNames": [format!("{PREFIX}*")],
                "LogFormat": "JSON",
                "Contribution": {"Keys": ["$.ip"]},
            })
            .to_string(),
        }),
    )
    .await;

    // Two groups inside the prefix and one outside it, each created and written to after the
    // rule was put.
    let inside_one = format!("{PREFIX}one");
    let inside_two = format!("{PREFIX}two");
    let outside = "vended/other-one";
    for group in [inside_one.as_str(), inside_two.as_str(), outside] {
        group_with_stream(&router, case, group).await;
    }
    let busy = json!({"ip": "203.0.113.42"}).to_string();
    let quiet = json!({"ip": "198.51.100.7"}).to_string();
    ingest(&router, case, &inside_one, &[&busy, &busy]).await;
    ingest(&router, case, &inside_two, &[&quiet]).await;
    ingest(&router, case, outside, &[&busy]).await;

    // The rule's own series, read as a metric: three of the four events reached a group the
    // prefix selects.
    let now = now_secs();
    let body = cloudwatch(
        &router,
        case,
        "GetMetricData",
        &json!({
            "MetricDataQueries": [{
                "Id": "u",
                "Expression": format!("INSIGHT_RULE_METRIC('{RULE}', 'SampleCount')"),
                "Period": PERIOD_SECS,
            }],
            "StartTime": now - 600.0,
            "EndTime": now + 120.0,
            "ScanBy": "TimestampAscending",
        }),
    )
    .await;
    let counted: f64 = body
        .get("MetricDataResults")
        .and_then(Value::as_array)
        .and_then(|results| results.first().cloned())
        .and_then(|result| result.get("Values").cloned())
        .and_then(|values| values.as_array().cloned())
        .map(|values| values.iter().filter_map(Value::as_f64).sum())
        .unwrap_or_default();
    assert_eq!(
        counted, 3.0,
        "case {case:?}: expected the three events of the matched groups counted, got {body}"
    );

    // The contributors the same collection comes to, through the rule's own report: the busy
    // address contributed twice and the quiet one once, and the event written outside the
    // prefix contributed nothing.
    let report = cloudwatch(
        &router,
        case,
        "GetInsightRuleReport",
        &json!({
            "RuleName": RULE,
            "StartTime": now - 600.0,
            "EndTime": now + 120.0,
            "Period": PERIOD_SECS,
            "Metrics": ["UniqueContributors", "SampleCount"],
        }),
    )
    .await;
    let contributors: Vec<(String, f64)> = report
        .get("Contributors")
        .and_then(Value::as_array)
        .map(|listed| {
            listed
                .iter()
                .map(|contributor| {
                    let keys = contributor
                        .get("Keys")
                        .and_then(Value::as_array)
                        .map(|keys| {
                            keys.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(",")
                        })
                        .unwrap_or_default();
                    let value = contributor
                        .get("ApproximateAggregateValue")
                        .and_then(Value::as_f64)
                        .unwrap_or_default();
                    (keys, value)
                })
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        contributors,
        vec![
            ("203.0.113.42".to_string(), 2.0),
            ("198.51.100.7".to_string(), 1.0),
        ],
        "case {case:?}: expected the contributors of the matched groups alone, got {report}"
    );
}
