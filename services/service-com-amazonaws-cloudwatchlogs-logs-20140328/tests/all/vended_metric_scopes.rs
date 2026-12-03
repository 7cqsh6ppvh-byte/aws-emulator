// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SCOPES the `AWS/Logs` figures of an ingestion are published at, and
//! for the audit figure a data protection policy publishes.
//!
//! The rules under test:
//!
//! * **a figure about what an account took IN is published by the ingestion at two scopes: once
//!   under the `LogGroupName` dimension of the group that took the events, and once with NO
//!   dimensions for the account as a whole — so a reader asking what the account ingested reads
//!   the sum over every one of its log groups;**
//! * **a log group covered by a data protection policy publishes, per ingestion,
//!   `LogEventsWithFindings` counting the stored events at least one of the policy's data
//!   identifiers was found in — one event counting once however many identifiers or terms it
//!   carried — under the log group the data was found in AND the data-protection operation that
//!   reported it (`DataProtectionOperation` = `Audit`), and an ingestion nothing was found in
//!   publishes none.**
//!
//! Every write goes over the wire through the shared harness, so a datapoint no ingestion
//! published cannot appear; the datapoints are read from the CloudWatch emulator's own metric
//! store on the shared engine, which is where they have to land for `GetMetricStatistics` to
//! answer with them.
//!
//! The rows span what the rules generalise over: how many events a batch stores, how many log
//! groups of the account were written to, which managed data identifier the policy names, how
//! many of a batch's events carry the data, how many identifiers one event carries, and a group
//! with no policy at all.

use serde_json::json;

use crate::harness::{base_ms, group_with_stream, Logs};
use crate::metric_filter_extraction::published;

/// The namespace this service publishes its own metrics into: "the AWS/Logs namespace".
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

/// The prefix every AWS-managed data identifier ARN carries, as
/// `PutDataProtectionPolicy$policyDocument`'s `DataIdentifier` array names one.
const DATA_IDENTIFIER_PREFIX: &str = "arn:aws:dataprotection::aws:data-identifier/";

/// The values published for `metric` at the ACCOUNT's scope — the series carrying no dimension
/// at all — in the order they were published.
fn account_values(logs: &Logs, metric: &str) -> Vec<f64> {
    published(logs, LOGS_NAMESPACE, metric)
        .into_iter()
        .filter(|datapoint| datapoint.dimensions.is_empty())
        .map(|datapoint| datapoint.value)
        .collect()
}

/// The values published for `metric` under the log group `group`, in the order they were
/// published.
fn group_values(logs: &Logs, metric: &str, group: &str) -> Vec<f64> {
    published(logs, LOGS_NAMESPACE, metric)
        .into_iter()
        .filter(|datapoint| {
            datapoint.dimensions.get(LOG_GROUP_NAME_DIMENSION) == Some(&group.to_string())
                && datapoint.dimensions.len() == 1
        })
        .map(|datapoint| datapoint.value)
        .collect()
}

/// The values published for `metric` under the log group `group` and the AUDIT operation of its
/// data protection policy — the series an audit figure of that group is published as.
fn audited_values(logs: &Logs, metric: &str, group: &str) -> Vec<f64> {
    published(logs, LOGS_NAMESPACE, metric)
        .into_iter()
        .filter(|datapoint| {
            datapoint.dimensions.get(LOG_GROUP_NAME_DIMENSION) == Some(&group.to_string())
                && datapoint.dimensions.get(DATA_PROTECTION_OPERATION_DIMENSION)
                    == Some(&AUDIT_OPERATION.to_string())
        })
        .map(|datapoint| datapoint.value)
        .collect()
}

/// Ingest `messages` as one batch into `group`'s one stream, each stamped at its own instant
/// inside the ingestion window.
async fn ingest(logs: &Logs, case: &str, group: &str, messages: &[&str]) {
    let at = base_ms();
    let events: Vec<(i64, &str)> = messages
        .iter()
        .enumerate()
        .map(|(offset, message)| (at + offset as i64, *message))
        .collect();
    let (status, parsed) = logs
        .call(
            "PutLogEvents",
            &json!({
                "logGroupName": group,
                "logStreamName": "events",
                "logEvents": crate::harness::batch(&events),
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the batch must be accepted, got {status} {parsed}"
    );
}

/// One row of the account-scope table: the log groups written to, and the messages each batch
/// carries.
struct ScopeRow {
    /// What the row varies, named in every assertion.
    case: &'static str,
    /// One `(log group suffix, messages)` pair per batch, in the order they are ingested.
    batches: &'static [(&'static str, &'static [&'static str])],
}

/// The count and the volume of an ingestion are published for the account as a whole as well as
/// for the log group that took the events in.
#[tokio::test]
async fn an_ingestion_publishes_its_figures_for_the_account_as_well_as_for_the_log_group() {
    let rows = [
        ScopeRow {
            case: "one batch into one log group",
            batches: &[("one", &["the first line"])],
        },
        ScopeRow {
            case: "two batches into one log group",
            batches: &[("one", &["a", "bb"]), ("one", &["ccc"])],
        },
        ScopeRow {
            case: "batches into two log groups of the account",
            batches: &[("one", &["a", "bb"]), ("two", &["ccc", "dddd", "eeeee"])],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let logs = Logs::new();
        let group_of = |suffix: &str| format!("scopes/{index}-{suffix}");
        // Each DISTINCT group the row names is created once, however many batches reach it.
        let mut created: Vec<&str> = Vec::new();
        for (suffix, _) in row.batches {
            if created.contains(suffix) {
                continue;
            }
            created.push(suffix);
            group_with_stream(&logs, &group_of(suffix), "events", None).await;
        }
        for (suffix, messages) in row.batches {
            ingest(&logs, case, &group_of(suffix), messages).await;
        }

        // Every batch publishes one account-scoped datapoint per figure, carrying exactly what
        // the group-scoped datapoint of that batch carries.
        let mut expected_counts: Vec<f64> = row
            .batches
            .iter()
            .map(|(_, messages)| messages.len() as f64)
            .collect();
        let mut expected_bytes: Vec<f64> = row
            .batches
            .iter()
            .map(|(_, messages)| messages.iter().map(|message| message.len()).sum::<usize>() as f64)
            .collect();
        // The published datapoints of one series are read in value order, so the expectation is
        // compared in that order rather than in the order the batches were written.
        expected_counts.sort_by(f64::total_cmp);
        expected_bytes.sort_by(f64::total_cmp);

        let counted = account_values(&logs, INCOMING_LOG_EVENTS);
        assert_eq!(
            counted, expected_counts,
            "case {case:?}: expected the account-scoped counts {expected_counts:?}, got \
             {counted:?}"
        );
        let weighed = account_values(&logs, INCOMING_BYTES);
        assert_eq!(
            weighed, expected_bytes,
            "case {case:?}: expected the account-scoped volumes {expected_bytes:?}, got \
             {weighed:?}"
        );

        // The account's total is the sum over its log groups: the figure a reader of the
        // account-scoped series sees.
        let account_total: f64 = counted.iter().sum();
        let group_total: f64 = row
            .batches
            .iter()
            .map(|(suffix, _)| {
                group_values(&logs, INCOMING_LOG_EVENTS, &group_of(suffix))
                    .iter()
                    .sum::<f64>()
            })
            .sum();
        // A group written to twice is summed once per batch, so the two sides are compared over
        // the DISTINCT groups the row named.
        let distinct_total: f64 = {
            let mut seen: Vec<&str> = Vec::new();
            let mut total = 0.0;
            for (suffix, _) in row.batches {
                if seen.contains(suffix) {
                    continue;
                }
                seen.push(suffix);
                total += group_values(&logs, INCOMING_LOG_EVENTS, &group_of(suffix))
                    .iter()
                    .sum::<f64>();
            }
            total
        };
        assert!(
            (account_total - distinct_total).abs() < f64::EPSILON,
            "case {case:?}: expected the account total {distinct_total} (group totals summed \
             {group_total}), got {account_total}"
        );
    }
}

/// A policy document whose Audit action names the managed data identifiers `names` and sends its
/// findings to the log group `destination`, as `PutDataProtectionPolicy$policyDocument` states
/// the two blocks: an `Audit` action carrying a `FindingsDestination`, and a `Deidentify` action
/// over the same `DataIdentifier` array.
fn policy_document(names: &[&str], destination: &str) -> String {
    let identifiers: Vec<String> = names
        .iter()
        .map(|name| format!("{DATA_IDENTIFIER_PREFIX}{name}"))
        .collect();
    json!({
        "Name": "findings-metric-policy",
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

/// One row of the audit-figure table: the identifiers the policy names (none for a group no
/// policy covers), the messages the batch carries, and how many of them a finding is made in.
struct FindingsRow {
    /// What the row varies, named in every assertion.
    case: &'static str,
    /// The managed data identifiers the policy names, or empty for a group with no policy.
    identifiers: &'static [&'static str],
    /// The messages ingested, in one batch.
    messages: &'static [&'static str],
    /// How many of them at least one named identifier is found in.
    with_findings: Option<f64>,
}

/// A data protection policy counts the ingested events it found sensitive data in, at the log
/// group's scope and the account's.
#[tokio::test]
async fn a_data_protection_policy_counts_the_events_it_found_data_in() {
    let rows = [
        FindingsRow {
            case: "two of two events carry the named data",
            identifiers: &["EmailAddress"],
            messages: &[
                "sign-in from ada@example.com failed",
                "sign-in from grace@example.org failed",
            ],
            with_findings: Some(2.0),
        },
        FindingsRow {
            case: "one of three events carries the named data",
            identifiers: &["EmailAddress"],
            messages: &[
                "a plain line",
                "sign-in from ada@example.com failed",
                "another plain line",
            ],
            with_findings: Some(1.0),
        },
        FindingsRow {
            case: "another managed identifier",
            identifiers: &["IpAddress"],
            messages: &["request from 203.0.113.42 refused"],
            with_findings: Some(1.0),
        },
        FindingsRow {
            case: "one event carrying two of the named identifiers counts once",
            identifiers: &["EmailAddress", "IpAddress"],
            messages: &["ada@example.com from 203.0.113.42"],
            with_findings: Some(1.0),
        },
        FindingsRow {
            case: "one event carrying several terms of one identifier counts once",
            identifiers: &["EmailAddress"],
            messages: &["ada@example.com and grace@example.org"],
            with_findings: Some(1.0),
        },
        FindingsRow {
            case: "a policy whose data none of the events carry",
            identifiers: &["EmailAddress"],
            messages: &["a plain line", "another plain line"],
            with_findings: None,
        },
        FindingsRow {
            case: "a log group no policy covers",
            identifiers: &[],
            messages: &["sign-in from ada@example.com failed"],
            with_findings: None,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let logs = Logs::new();
        let group = format!("findings/metric-{index}");
        let destination = format!("findings/audit-{index}");
        group_with_stream(&logs, &group, "events", None).await;
        group_with_stream(&logs, &destination, "events", None).await;
        if !row.identifiers.is_empty() {
            logs.ok(
                "PutDataProtectionPolicy",
                &json!({
                    "logGroupIdentifier": group,
                    "policyDocument": policy_document(row.identifiers, &destination),
                }),
            )
            .await;
        }

        ingest(&logs, case, &group, row.messages).await;

        let expected: Vec<f64> = row.with_findings.into_iter().collect();
        let got = audited_values(&logs, LOG_EVENTS_WITH_FINDINGS, &group);
        assert_eq!(
            got, expected,
            "case {case:?}: expected {expected:?} events with findings for the audited group, \
             got {got:?}"
        );
        // The figure is the AUDIT operation's, for the group the data was found in: it is not
        // the group's whole-traffic figure, and the destination the findings were delivered to
        // counts none of its own — a finding carries no sensitive data to find.
        for (scope, got) in [
            (
                "the log group alone",
                group_values(&logs, LOG_EVENTS_WITH_FINDINGS, &group),
            ),
            ("the account", account_values(&logs, LOG_EVENTS_WITH_FINDINGS)),
            (
                "the findings destination",
                audited_values(&logs, LOG_EVENTS_WITH_FINDINGS, &destination),
            ),
        ] {
            assert!(
                got.is_empty(),
                "case {case:?}: {scope} must carry no audit figure of its own, got {got:?}"
            );
        }
    }
}

/// The audit figure is published per ingestion, so repeated writes accumulate rather than
/// overwrite — which is what makes the metric's `Sum` over a window the number of events the
/// policy found data in.
#[tokio::test]
async fn each_ingestion_publishes_its_own_audit_figure() {
    let case = "two batches with findings";
    let logs = Logs::new();
    let group = "findings/accumulating";
    let destination = "findings/accumulating-audit";
    group_with_stream(&logs, group, "events", None).await;
    group_with_stream(&logs, destination, "events", None).await;
    logs.ok(
        "PutDataProtectionPolicy",
        &json!({
            "logGroupIdentifier": group,
            "policyDocument": policy_document(&["EmailAddress"], destination),
        }),
    )
    .await;

    ingest(&logs, case, group, &["ada@example.com", "grace@example.org"]).await;
    ingest(&logs, case, group, &["hedy@example.net"]).await;

    let got = audited_values(&logs, LOG_EVENTS_WITH_FINDINGS, group);
    let total: f64 = got.iter().sum();
    assert_eq!(
        (got.len(), total),
        (2, 3.0),
        "case {case:?}: expected a datapoint per ingestion summing to 3, got {got:?}"
    );
}
