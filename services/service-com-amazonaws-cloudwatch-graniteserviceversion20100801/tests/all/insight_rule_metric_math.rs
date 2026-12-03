// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for reading a Contributor Insights rule as a METRIC: the metric-math
//! function `INSIGHT_RULE_METRIC`, and the log groups a rule's definition selects.
//!
//! The rules under test:
//!
//! * **`GetMetricData` evaluates `INSIGHT_RULE_METRIC(ruleName, metricName)` to ONE time series:
//!   the statistic `metricName` of the rule `ruleName`, folded into the query's `Period`-wide
//!   windows of the request's range, the same statistics `GetInsightRuleReport` reports
//!   (`smithy_query(query="doc",shape="GetInsightRuleReportInput",member="Metrics")`: every one
//!   of `UniqueContributors`, `MaxContributorValue`, `SampleCount`, `Sum`, `Minimum`, `Maximum`
//!   and `Average`) — and a name outside that set is refused as the expression fault it is;**
//! * **a log-group entry of a rule definition that ends in `*` selects every log group whose
//!   name begins with the text before it, so the events of every such group — including a group
//!   first written to after the rule was created — are counted into the rule.**
//!
//! Every read goes over the wire. The log events are evaluated through the SAME entry point the
//! CloudWatch Logs side of this emulator calls on ingest
//! (`state::insight_rules::record_log_events`), which is what makes the rows' observations the
//! ones an ingestion would have produced; the whole ingest-to-read path across the two services
//! is asserted in `core/router/tests/all/logs_vended_metrics_and_contributor_insights.rs`.
//!
//! The rows span what the rules generalise over: each statistic of the catalog, both
//! aggregations a rule can be written with (counting occurrences and summing a field), a period
//! of the window that holds no observation, a window at two different periods, and — for the
//! selection — a prefix matching two groups, a prefix matching the group named exactly like it,
//! a group outside the prefix, and an exactly-named selector.

use std::sync::Arc;

use crate::harness::{build_router_with_engine, call, error_code, error_message, ok};
use serde_json::{json, Value};
use service_com_amazonaws_cloudwatch_graniteserviceversion20100801::state as cloudwatch;
use smithy_server_runtime::MultiServiceRouter;

/// The instant every window below is measured from: a whole minute AND a whole five minutes
/// past the epoch, so a datapoint's anchored timestamp is predictable for every period a row
/// asks for.
const ANCHOR_SECS: i64 = 1_767_225_600;

/// The period the rows read their series at unless they say otherwise.
const PERIOD_SECS: i64 = 60;

/// The class every expression refusal carries, which the `awsQueryCompatible` envelope names
/// `com.amazon.coral.validate#ValidationException`.
const VALIDATION_CLASS: &str = "ValidationException";

/// A rule definition over the log groups `log_groups`, with `overrides` merged over a `JSON`
/// rule keyed on one field.
fn definition(log_groups: &[&str], overrides: Value) -> String {
    let mut rule = json!({
        "Schema": {"Name": "CloudWatchLogRule", "Version": 1},
        "LogGroupNames": log_groups,
        "LogFormat": "JSON",
        "Contribution": {"Keys": ["$.ip"]},
    });
    let members = rule.as_object_mut().expect("the base rule is an object");
    for (member, value) in overrides.as_object().expect("the overrides are an object") {
        members.insert(member.clone(), value.clone());
    }
    serde_json::to_string(&rule).expect("the definition serializes")
}

/// Create the ENABLED rule `name` with `rule_definition`.
async fn given_rule(router: &MultiServiceRouter, name: &str, rule_definition: &str) {
    ok(
        router,
        "PutInsightRule",
        &json!({
            "RuleName": name,
            "RuleDefinition": rule_definition,
            "RuleState": "ENABLED",
        }),
    )
    .await;
}

/// Ingest log events into `log_group` through the SAME seam the CloudWatch Logs side of this
/// emulator calls when a `PutLogEvents` batch is stored: each event is `(seconds after
/// [`ANCHOR_SECS`], message)`.
fn ingest(engine: &engine::InMemoryEngine, log_group: &str, events: &[(i64, String)]) {
    let stored: Vec<(i64, String)> = events
        .iter()
        .map(|(offset_secs, message)| ((ANCHOR_SECS + offset_secs) * 1_000, message.clone()))
        .collect();
    cloudwatch::insight_rules::record_log_events(engine, log_group, &stored);
}

/// A `GetMetricData` request over one expression query, covering
/// `[ANCHOR_SECS, ANCHOR_SECS + window_secs)` at `period`.
///
/// Read oldest first — "TimestampAscending returns the oldest data first"
/// (`GetMetricDataInput$ScanBy`) — so the series a row states and the series the answer carries
/// are in the same order.
fn read(expression: &str, period: i64, window_secs: i64) -> Value {
    json!({
        "MetricDataQueries": [{"Id": "u", "Expression": expression, "Period": period}],
        "StartTime": ANCHOR_SECS,
        "EndTime": ANCHOR_SECS + window_secs,
        "ScanBy": "TimestampAscending",
    })
}

/// The `(Timestamp, Value)` pairs the one result of a `GetMetricData` answer carries, oldest
/// first, with the label it was reported under.
fn series(case: &str, body: &Value) -> (String, Vec<(f64, f64)>) {
    let results = body
        .get("MetricDataResults")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: the answer carries results, got {body}"));
    assert_eq!(
        results.len(),
        1,
        "case {case:?}: one query answers one series, got {body}"
    );
    let result = &results[0];
    let timestamps: Vec<f64> = result
        .get("Timestamps")
        .and_then(Value::as_array)
        .map(|stamps| stamps.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    let values: Vec<f64> = result
        .get("Values")
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_f64).collect())
        .unwrap_or_default();
    assert_eq!(
        timestamps.len(),
        values.len(),
        "case {case:?}: every value carries its own instant, got {result}"
    );
    (
        result
            .get("Label")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        timestamps.into_iter().zip(values).collect(),
    )
}

/// The messages the statistic rows ingest into the rule's log group: a counting rule's
/// contributors, placed in the first and the third period of the window so the period between
/// them holds nothing.
///
/// `(seconds after the anchor, the contributor's address, the bytes it carried)`.
const OBSERVED: [(i64, &str, i64); 4] = [
    (10, "203.0.113.42", 100),
    (20, "203.0.113.42", 300),
    (30, "198.51.100.7", 50),
    (130, "203.0.113.42", 7),
];

/// [`OBSERVED`] as the messages a `JSON` rule reads.
fn observed_messages() -> Vec<(i64, String)> {
    OBSERVED
        .iter()
        .map(|(at, ip, bytes)| (*at, json!({"ip": ip, "requestBytes": bytes}).to_string()))
        .collect()
}

/// The series `values` stands for: one value per period of the window, the first at `anchor`
/// and each `period` seconds after the one before it.
fn at_each_period(anchor: f64, period: f64, values: &[f64]) -> Vec<(f64, f64)> {
    let mut series = Vec::with_capacity(values.len());
    let mut at = anchor;
    for value in values {
        series.push((at, *value));
        at += period;
    }
    series
}

/// One row of the statistic table: the statistic asked for, and the series it must answer with
/// for the counting rule and for the summing rule.
struct StatisticRow {
    /// The statistic, as `INSIGHT_RULE_METRIC`'s second argument names it.
    metric: &'static str,
    /// The series a rule aggregating by COUNT answers with, one value per period of the window.
    counting: [f64; 3],
    /// The series a rule aggregating by SUM of `$.requestBytes` answers with.
    summing: [f64; 3],
}

#[tokio::test]
async fn insight_rule_metric_answers_each_statistic_of_the_named_rule() {
    let (router, engine) = build_router_with_engine();
    const GROUP: &str = "/app/insight-rule-metric";
    const COUNTING: &str = "counting-rule";
    const SUMMING: &str = "summing-rule";

    given_rule(&router, COUNTING, &definition(&[GROUP], json!({}))).await;
    given_rule(
        &router,
        SUMMING,
        &definition(
            &[GROUP],
            json!({
                "AggregateOn": "Sum",
                "Contribution": {"Keys": ["$.ip"], "ValueOf": "$.requestBytes"},
            }),
        ),
    )
    .await;
    ingest(&engine, GROUP, &observed_messages());

    // The whole published catalog of a rule's statistics, each over the same observations: the
    // first period holds three of them from two contributors, the second none, the third one.
    let rows = [
        StatisticRow {
            metric: "UniqueContributors",
            counting: [2.0, 0.0, 1.0],
            summing: [2.0, 0.0, 1.0],
        },
        StatisticRow {
            metric: "MaxContributorValue",
            counting: [2.0, 0.0, 1.0],
            summing: [400.0, 0.0, 7.0],
        },
        StatisticRow {
            metric: "SampleCount",
            counting: [3.0, 0.0, 1.0],
            summing: [3.0, 0.0, 1.0],
        },
        StatisticRow {
            metric: "Sum",
            counting: [3.0, 0.0, 1.0],
            summing: [450.0, 0.0, 7.0],
        },
        StatisticRow {
            metric: "Minimum",
            counting: [1.0, 0.0, 1.0],
            summing: [50.0, 0.0, 7.0],
        },
        StatisticRow {
            metric: "Maximum",
            counting: [1.0, 0.0, 1.0],
            summing: [300.0, 0.0, 7.0],
        },
        StatisticRow {
            metric: "Average",
            counting: [1.0, 0.0, 1.0],
            summing: [150.0, 0.0, 7.0],
        },
    ];

    #[allow(clippy::cast_precision_loss)]
    let anchor = ANCHOR_SECS as f64;
    #[allow(clippy::cast_precision_loss)]
    let period = PERIOD_SECS as f64;

    for row in rows {
        for (rule, expected) in [(COUNTING, row.counting), (SUMMING, row.summing)] {
            let case = format!("{} of the {rule}", row.metric);
            let expression = format!("INSIGHT_RULE_METRIC('{rule}', '{}')", row.metric);
            let body = ok(&router, "GetMetricData", &read(&expression, PERIOD_SECS, 180)).await;
            let (label, answered) = series(&case, &body);
            let wanted = at_each_period(anchor, period, &expected);
            assert_eq!(
                answered, wanted,
                "case {case:?}: expected the series {wanted:?}, got {answered:?} in {body}"
            );
            // "If Label is omitted, CloudWatch generates a default": the default for an
            // expression result is the query's own `Id`.
            assert_eq!(
                label, "u",
                "case {case:?}: expected the query's id as the label, got {label:?}"
            );
        }
    }
}

#[tokio::test]
async fn insight_rule_metric_folds_the_rule_at_the_querys_own_period() {
    let (router, engine) = build_router_with_engine();
    const GROUP: &str = "/app/insight-rule-period";
    const RULE: &str = "period-rule";
    given_rule(&router, RULE, &definition(&[GROUP], json!({}))).await;
    ingest(&engine, GROUP, &observed_messages());

    #[allow(clippy::cast_precision_loss)]
    let anchor = ANCHOR_SECS as f64;
    // (case, the period, the window, the series it must answer with)
    let rows: Vec<(&str, i64, i64, Vec<f64>)> = vec![
        (
            "a one-minute period over three minutes",
            60,
            180,
            vec![3.0, 0.0, 1.0],
        ),
        (
            "a five-minute period folding the same observations into one datapoint",
            300,
            300,
            vec![4.0],
        ),
        (
            "a thirty-second period splitting the first minute",
            30,
            180,
            vec![2.0, 1.0, 0.0, 0.0, 1.0, 0.0],
        ),
    ];

    for (case, period_secs, window_secs, expected) in rows {
        let expression = format!("INSIGHT_RULE_METRIC('{RULE}', 'SampleCount')");
        let body = ok(
            &router,
            "GetMetricData",
            &read(&expression, period_secs, window_secs),
        )
        .await;
        let (_, answered) = series(case, &body);
        #[allow(clippy::cast_precision_loss)]
        let period = period_secs as f64;
        let wanted = at_each_period(anchor, period, &expected);
        assert_eq!(
            answered, wanted,
            "case {case:?}: expected the series {wanted:?}, got {answered:?} in {body}"
        );
    }
}

#[tokio::test]
async fn insight_rule_metric_may_stand_where_any_other_series_does() {
    let (router, engine) = build_router_with_engine();
    const GROUP: &str = "/app/insight-rule-arithmetic";
    const RULE: &str = "arithmetic-rule";
    given_rule(&router, RULE, &definition(&[GROUP], json!({}))).await;
    ingest(&engine, GROUP, &observed_messages());

    // The call's value is ONE time series, so it is an operand of arithmetic like any other.
    let case = "twice the rule's sample count";
    let body = ok(
        &router,
        "GetMetricData",
        &read(
            &format!("2 * INSIGHT_RULE_METRIC('{RULE}', 'SampleCount')"),
            PERIOD_SECS,
            180,
        ),
    )
    .await;
    let (_, answered) = series(case, &body);
    let values: Vec<f64> = answered.iter().map(|(_, value)| *value).collect();
    assert_eq!(
        values,
        vec![6.0, 0.0, 2.0],
        "case {case:?}: expected the doubled series, got {answered:?} in {body}"
    );
}

#[tokio::test]
async fn a_rule_the_store_holds_none_of_has_collected_nothing() {
    let (router, _engine) = build_router_with_engine();
    let case = "a rule nothing created";
    let body = ok(
        &router,
        "GetMetricData",
        &read(
            "INSIGHT_RULE_METRIC('no-such-rule', 'SampleCount')",
            PERIOD_SECS,
            180,
        ),
    )
    .await;
    let (_, answered) = series(case, &body);
    assert!(
        answered.is_empty(),
        "case {case:?}: expected no datapoint, got {answered:?} in {body}"
    );
}

#[tokio::test]
async fn a_statistic_no_rule_reports_is_refused() {
    let (router, _engine) = build_router_with_engine();
    const RULE: &str = "refusal-rule";
    given_rule(
        &router,
        RULE,
        &definition(&["/app/insight-rule-refusals"], json!({})),
    )
    .await;

    // (case, the expression, the fragment the refusal must name)
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a statistic that is no statistic of a rule",
            format!("INSIGHT_RULE_METRIC('{RULE}', 'p99')"),
            "'p99' is not a metric of a Contributor Insights rule".to_string(),
        ),
        (
            "a statistic of the right kind spelled in the wrong case",
            format!("INSIGHT_RULE_METRIC('{RULE}', 'samplecount')"),
            "'samplecount' is not a metric of a Contributor Insights rule".to_string(),
        ),
        (
            "a call naming only the rule",
            format!("INSIGHT_RULE_METRIC('{RULE}')"),
            "INSIGHT_RULE_METRIC takes the name of a Contributor Insights rule".to_string(),
        ),
    ];

    for (case, expression, expected) in rows {
        let (status, body) = call(
            &router,
            "GetMetricData",
            &read(&expression, PERIOD_SECS, 180),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            VALIDATION_CLASS,
            "case {case:?}: expected the request-validation class, got {body}"
        );
        let message = error_message(&body);
        assert!(
            message.starts_with("Error in expression 'u': ") && message.contains(&expected),
            "case {case:?}: expected a refusal of query 'u' naming {expected:?}, got {message:?}"
        );
    }
}

/// One row of the log-group selection table: the entries the rule's definition names, the log
/// groups events are ingested into, and how many of those events the rule must then count.
struct SelectionRow {
    /// What the row varies, named in every assertion.
    case: &'static str,
    /// The rule definition's log-group entries.
    selectors: &'static [&'static str],
    /// The log groups the row ingests one event into, in order.
    ingested_into: &'static [&'static str],
    /// How many of those events the rule counts.
    counted: f64,
}

#[tokio::test]
async fn a_prefix_wildcard_selector_counts_every_log_group_with_that_prefix() {
    #[allow(clippy::cast_precision_loss)]
    let anchor = ANCHOR_SECS as f64;

    let rows = [
        SelectionRow {
            case: "a prefix matching two groups",
            selectors: &["/wild/front*"],
            ingested_into: &["/wild/front-one", "/wild/front-two", "/wild/front-one"],
            counted: 3.0,
        },
        SelectionRow {
            case: "a prefix matching the group named exactly like it",
            selectors: &["/wild/front*"],
            ingested_into: &["/wild/front"],
            counted: 1.0,
        },
        SelectionRow {
            case: "a group whose name does not begin with the prefix",
            selectors: &["/wild/front*"],
            ingested_into: &["/wild/back-one", "/other/front-one"],
            counted: 0.0,
        },
        SelectionRow {
            case: "an exactly named selector takes only that group",
            selectors: &["/wild/front"],
            ingested_into: &["/wild/front", "/wild/front-one"],
            counted: 1.0,
        },
        SelectionRow {
            case: "a prefix beside an exactly named group",
            selectors: &["/wild/back*", "/other/front-one"],
            ingested_into: &["/wild/back-one", "/other/front-one", "/wild/front-one"],
            counted: 2.0,
        },
        SelectionRow {
            case: "a prefix that is the whole of the name space",
            selectors: &["*"],
            ingested_into: &["/wild/front-one", "/other/front-one"],
            counted: 2.0,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let (router, engine) = build_router_with_engine();
        let rule = format!("selection-rule-{index}");
        given_rule(&router, &rule, &definition(row.selectors, json!({}))).await;

        // Every group is written to AFTER the rule was created, which is the half of the rule
        // that makes a prefix cover the groups a client adds later.
        for (offset, group) in row.ingested_into.iter().enumerate() {
            let message = json!({"ip": "203.0.113.42"}).to_string();
            let at = 10 + i64::try_from(offset).unwrap_or_default();
            ingest(&engine, group, &[(at, message)]);
        }

        let body = ok(
            &router,
            "GetMetricData",
            &read(
                &format!("INSIGHT_RULE_METRIC('{rule}', 'SampleCount')"),
                PERIOD_SECS,
                60,
            ),
        )
        .await;
        let (_, answered) = series(case, &body);
        assert_eq!(
            answered,
            vec![(anchor, row.counted)],
            "case {case:?}: expected {} events counted, got {answered:?} in {body}",
            row.counted
        );

        // The same selection answers the rule's own report, since both read what the rule
        // collected at ingest.
        let report = ok(
            &router,
            "GetInsightRuleReport",
            &json!({
                "RuleName": rule,
                "StartTime": ANCHOR_SECS,
                "EndTime": ANCHOR_SECS + 60,
                "Period": PERIOD_SECS,
                "Metrics": ["SampleCount"],
            }),
        )
        .await;
        let aggregate = report
            .get("AggregateValue")
            .and_then(Value::as_f64)
            .unwrap_or_default();
        assert_eq!(
            aggregate, row.counted,
            "case {case:?}: the report must agree with the metric, got {report}"
        );
    }
}

/// Reading a rule as a metric changes nothing a later caller sees: the fold is the rule's own
/// report, and a report reads.
#[tokio::test]
async fn reading_a_rule_as_a_metric_leaves_its_observations_alone() {
    let (router, engine) = build_router_with_engine();
    const GROUP: &str = "/app/insight-rule-reads";
    const RULE: &str = "read-only-rule";
    given_rule(&router, RULE, &definition(&[GROUP], json!({}))).await;
    ingest(&engine, GROUP, &observed_messages());

    let observations = |engine: &Arc<engine::InMemoryEngine>| -> usize {
        cloudwatch::service_state(&**engine)
            .expect("the CloudWatch store exists")
            .lock()
            .insight_rules
            .get(RULE)
            .map_or(0, |rule| rule.observations.len())
    };
    let before = observations(&engine);
    for metric in [
        "UniqueContributors",
        "MaxContributorValue",
        "SampleCount",
        "Sum",
        "Minimum",
        "Maximum",
        "Average",
    ] {
        ok(
            &router,
            "GetMetricData",
            &read(
                &format!("INSIGHT_RULE_METRIC('{RULE}', '{metric}')"),
                PERIOD_SECS,
                180,
            ),
        )
        .await;
    }
    let after = observations(&engine);
    assert_eq!(
        (before, after),
        (OBSERVED.len(), OBSERVED.len()),
        "case \"a run of reads\": a read must leave the rule's observations alone, expected \
         {before} to stay, got {after}"
    );
}
