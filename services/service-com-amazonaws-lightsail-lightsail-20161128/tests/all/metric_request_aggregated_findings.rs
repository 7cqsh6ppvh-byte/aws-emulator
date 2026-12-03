// SPDX-License-Identifier: CC0-1.0

//! The request-level findings a Lightsail metric read reports, and WHEN it
//! reports them, driven over the wire through the same front door a client uses:
//! `POST /` with `X-Amz-Target: Lightsail_20161128.<Operation>` and an
//! `awsJson1_1` body, dispatched by the multi-service router, so the
//! modelled-constraint walk, the handler and the awsJson error envelope are all
//! exercised rather than bypassed.
//!
//! The rule under test: the metric readers that aggregate their findings —
//! `GetInstanceMetricData`, `GetRelationalDatabaseMetricData` and
//! `GetLoadBalancerMetricData` — check the request's OWN parameters before they
//! resolve the resource the request names, and answer every rule it breaks in
//! ONE 400 `InvalidInputException` whose message opens with how many findings
//! there were and then states one fixed sentence per finding. Two consequences
//! are what these cases are about:
//!
//! * the refusal is the same whether or not the resource exists, so a request
//!   that both names a resource the account does not hold and breaks a request
//!   rule is told about the REQUEST — the thing the caller has to fix — and the
//!   request rules are exercised for a resource that was never created;
//! * the findings are AGGREGATED, so a request breaking three rules earns one
//!   answer stating three, not three answers stating one each.
//!
//! So the cases are TABLES: one row per rule a request can break and per
//! combination of them, crossed with the three readers, with the granularities
//! and window sizes the rules generalise over — plus the datapoint limit driven
//! at the limit, one datapoint past it, and at every granularity the model
//! admits.
//!
//! The granularity rows include values the modelled `MetricPeriod` range rejects
//! (0, a negative one, one either side of the published bounds): the service's own
//! rule is what holds here, so such a request reaches the handler and earns these
//! findings rather than the boundary walk's constraint rejection — which is why
//! the member carries `skip_validation` on these three input shapes.

use serde_json::{json, Value};

use crate::instance_lifecycle::{error_code, Emulator};

/// The wire error (awsJson `__type`) of an input-validation refusal: the modelled
/// shape's own name.
const INVALID_INPUT: &str = "InvalidInputException";

/// The body `code` such a refusal carries on these readers.
///
/// SOURCE: the recorded refusals of a `GetRelationalDatabaseMetricData` and a
/// `GetInstanceMetricData` whose request broke a request-level rule.
const INVALID_PARAMS: &str = "InvalidParams";

/// The fixed sentence a window whose end does not follow its start earns.
///
/// SOURCE: the recorded refusal of a `GetRelationalDatabaseMetricData` whose
/// `startTime` was not earlier than its `endTime`. Nothing in it comes from the
/// request.
const INVERTED_WINDOW_FINDING: &str =
    "Start time (in seconds) must be less than end time (in seconds).";

/// The fixed sentence a `period` that is not a whole number of minutes earns.
///
/// SOURCE: the recorded refusal of a `GetRelationalDatabaseMetricData` whose
/// `period` was inside the modelled `MetricPeriod` range but not a multiple of
/// 60.
const PERIOD_FINDING: &str = "Period must be greater than 0 and a multiple of 60.";

/// The fixed sentence a request asking for more datapoints than the service's
/// per-request limit earns, which states that limit and both ways of getting
/// under it.
///
/// SOURCE: the recorded refusals of a `GetInstanceMetricData` and a
/// `GetRelationalDatabaseMetricData` whose window cut at their `period` asked for
/// more than [`DATAPOINT_LIMIT`] datapoints.
const DATAPOINT_FINDING: &str = "Your requested number of datapoints exceeds the limit of 1,440. \
                                 Please reduce the datapoints requested by increasing Period, or \
                                 decreasing the time range..";

/// The fixed sentence a request naming no statistic earns, which lists the whole
/// set it had to choose one from — so a list that is empty and a list naming only
/// values the set does not hold both earn it.
///
/// SOURCE: the recorded refusal of a `GetInstanceMetricData` carrying an empty
/// `statistics`; the set is the modelled `MetricStatistic` enum
/// (`smithy_query(query="shape",shape="MetricStatistic")`).
const STATISTICS_FINDING: &str = "You must provide at least 1 statistic from the set Minimum, \
                                  Maximum, Sum, Average, SampleCount.";

/// The most datapoints one metric read may ask for — the service's own quota, the
/// number [`DATAPOINT_FINDING`] states.
const DATAPOINT_LIMIT: i64 = 1_440;

/// The bounds of the modelled `MetricPeriod` range (`@range(min: 60, max: 86400)`
/// on `MetricPeriod`), and two granularities between them.
const PERIODS: &[i64] = &[60, 300, 3_600, 86_400];

/// The instant the windows in this suite start at, in epoch seconds — an
/// arbitrary fixed point, so a case's window is the same on every run.
const WINDOW_START: i64 = 1_760_000_000;

/// The availability zone, blueprint and bundle the stood-up resources use.
const ZONE: &str = "us-east-1a";
const BLUEPRINT: &str = "amazon_linux_2023";
const BUNDLE: &str = "micro_3_0";

/// The whole message a set of findings earns: how many there were, then each
/// sentence, in the order the service states them.
fn findings_message(findings: &[&str]) -> String {
    format!(
        "There were {} issues found with your request. {}",
        findings.len(),
        findings.join(" ")
    )
}

/// One reader's request body for a resource name, granularity, window and
/// statistic set.
type Body = fn(&str, i64, i64, i64, &[&str]) -> Value;

/// One metric reader that aggregates its findings: the operation, a body carrying
/// the request's own parameters, the kind of resource its name addresses, and a
/// name a case stands one up under.
struct Reader {
    operation: &'static str,
    kind: Kind,
    body: Body,
    /// The name the stood-up resource of this reader's kind carries. One per
    /// reader, because a Lightsail account addresses its resources by name.
    held: &'static str,
}

/// The kind of resource a reader's name addresses, which is what standing one up
/// means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Instance,
    RelationalDatabase,
    LoadBalancer,
}

fn instance_body(name: &str, period: i64, start: i64, end: i64, statistics: &[&str]) -> Value {
    json!({
        "instanceName": name,
        "metricName": "CPUUtilization",
        "unit": "Percent",
        "period": period,
        "startTime": start,
        "endTime": end,
        "statistics": statistics,
    })
}

fn database_body(name: &str, period: i64, start: i64, end: i64, statistics: &[&str]) -> Value {
    json!({
        "relationalDatabaseName": name,
        "metricName": "CPUUtilization",
        "unit": "Percent",
        "period": period,
        "startTime": start,
        "endTime": end,
        "statistics": statistics,
    })
}

fn load_balancer_body(name: &str, period: i64, start: i64, end: i64, statistics: &[&str]) -> Value {
    json!({
        "loadBalancerName": name,
        "metricName": "RequestCount",
        "unit": "Count",
        "period": period,
        "startTime": start,
        "endTime": end,
        "statistics": statistics,
    })
}

/// The three readers whose findings are aggregated.
const READERS: &[Reader] = &[
    Reader {
        operation: "GetInstanceMetricData",
        kind: Kind::Instance,
        body: instance_body,
        held: "findings-host",
    },
    Reader {
        operation: "GetRelationalDatabaseMetricData",
        kind: Kind::RelationalDatabase,
        body: database_body,
        held: "findings-database",
    },
    Reader {
        operation: "GetLoadBalancerMetricData",
        kind: Kind::LoadBalancer,
        body: load_balancer_body,
        held: "findings-balancer",
    },
];

/// Create a resource of `kind` under `name`, so a case can send the same request
/// for a resource the store HOLDS.
async fn stand_up(emulator: &Emulator, kind: Kind, name: &str) {
    match kind {
        Kind::Instance => {
            emulator
                .ok(
                    "CreateInstances",
                    json!({
                        "instanceNames": [name],
                        "availabilityZone": ZONE,
                        "blueprintId": BLUEPRINT,
                        "bundleId": BUNDLE,
                    }),
                )
                .await;
        }
        Kind::RelationalDatabase => {
            emulator
                .ok(
                    "CreateRelationalDatabase",
                    json!({
                        "relationalDatabaseName": name,
                        "relationalDatabaseBlueprintId": "mysql_8_4",
                        "relationalDatabaseBundleId": "micro_1_0",
                        "availabilityZone": ZONE,
                        "masterDatabaseName": "appdb",
                        "masterUsername": "dbadmin",
                        "masterUserPassword": "Pw9#x!ZqPw9#x!Zq",
                    }),
                )
                .await;
        }
        Kind::LoadBalancer => {
            emulator
                .ok(
                    "CreateLoadBalancer",
                    json!({"loadBalancerName": name, "instancePort": 80}),
                )
                .await;
        }
    }
}

/// Assert `status`/`body` is the aggregated refusal stating exactly `findings`.
fn assert_findings(case: &str, status: u16, body: &Value, findings: &[&str]) {
    assert_eq!(
        status, 400,
        "case {case}: expected HTTP 400, got {status} {body:?}"
    );
    assert_eq!(
        error_code(body),
        INVALID_INPUT,
        "case {case}: expected the wire error {INVALID_INPUT}, got {body:?}"
    );
    assert_eq!(
        body["code"].as_str(),
        Some(INVALID_PARAMS),
        "case {case}: expected the body code {INVALID_PARAMS}, got {body:?}"
    );
    let want = findings_message(findings);
    assert_eq!(
        body["message"].as_str(),
        Some(want.as_str()),
        "case {case}: expected the message {want:?}, got {body:?}"
    );
}

/// One request that breaks one or more request-level rules, and the findings it
/// must earn.
struct Row {
    case: &'static str,
    period: i64,
    /// The window, as offsets from [`WINDOW_START`] in seconds.
    start_offset: i64,
    end_offset: i64,
    statistics: &'static [&'static str],
    findings: &'static [&'static str],
}

/// One row per rule a request can break, and per combination of them: the rows
/// differ along the granularity, the size and the direction of the window, the
/// statistic set and how many rules are broken at once.
const ROWS: &[Row] = &[
    Row {
        case: "a window that ends before it starts",
        period: 300,
        start_offset: 3_600,
        end_offset: 0,
        statistics: &["Average"],
        findings: &[INVERTED_WINDOW_FINDING],
    },
    Row {
        case: "a window that ends where it starts",
        period: 60,
        start_offset: 0,
        end_offset: 0,
        statistics: &["Sum", "SampleCount"],
        findings: &[INVERTED_WINDOW_FINDING],
    },
    Row {
        case: "a granularity one second past a whole minute",
        period: 61,
        start_offset: 0,
        end_offset: 3_600,
        statistics: &["Average"],
        findings: &[PERIOD_FINDING],
    },
    Row {
        case: "a granularity of a minute and a half",
        period: 90,
        start_offset: 0,
        end_offset: 3_600,
        statistics: &["Minimum", "Maximum"],
        findings: &[PERIOD_FINDING],
    },
    Row {
        case: "a granularity one second short of the modelled maximum",
        period: 86_399,
        start_offset: 0,
        end_offset: 86_400,
        statistics: &["Average"],
        findings: &[PERIOD_FINDING],
    },
    Row {
        case: "a granularity one second below the modelled minimum",
        period: 59,
        start_offset: 0,
        end_offset: 3_600,
        statistics: &["Average"],
        findings: &[PERIOD_FINDING],
    },
    Row {
        case: "a granularity one second above the modelled maximum",
        period: 86_401,
        start_offset: 0,
        end_offset: 86_400,
        statistics: &["Maximum"],
        findings: &[PERIOD_FINDING],
    },
    Row {
        case: "no granularity at all",
        period: 0,
        start_offset: 0,
        end_offset: 3_600,
        statistics: &["Average"],
        findings: &[PERIOD_FINDING, DATAPOINT_FINDING],
    },
    Row {
        case: "a negative granularity",
        period: -60,
        start_offset: 0,
        end_offset: 3_600,
        statistics: &["Sum"],
        findings: &[PERIOD_FINDING, DATAPOINT_FINDING],
    },
    Row {
        case: "a granularity below the modelled minimum over a window of a day",
        period: 59,
        start_offset: 0,
        end_offset: 86_400,
        statistics: &["Average"],
        findings: &[PERIOD_FINDING, DATAPOINT_FINDING],
    },
    Row {
        case: "one datapoint more than the limit at the finest granularity",
        period: 60,
        start_offset: 0,
        end_offset: 60 * (DATAPOINT_LIMIT + 1),
        statistics: &["Average"],
        findings: &[DATAPOINT_FINDING],
    },
    Row {
        case: "a window one second past the limit at the finest granularity",
        period: 60,
        start_offset: 0,
        end_offset: 60 * DATAPOINT_LIMIT + 1,
        statistics: &["Average"],
        findings: &[DATAPOINT_FINDING],
    },
    Row {
        case: "far more datapoints than the limit",
        period: 300,
        start_offset: 0,
        end_offset: 300 * 10 * DATAPOINT_LIMIT,
        statistics: &["Sum"],
        findings: &[DATAPOINT_FINDING],
    },
    Row {
        case: "no statistic at all",
        period: 300,
        start_offset: 0,
        end_offset: 3_600,
        statistics: &[],
        findings: &[STATISTICS_FINDING],
    },
    Row {
        // The set the sentence names is the input DOMAIN of the member, so a list
        // naming only values outside it asks for no statistic of the metric and
        // earns the same finding as an empty one.
        case: "one statistic outside the modelled set",
        period: 300,
        start_offset: 0,
        end_offset: 3_600,
        statistics: &["Median"],
        findings: &[STATISTICS_FINDING],
    },
    Row {
        case: "several statistics, none of them in the modelled set",
        period: 300,
        start_offset: 0,
        end_offset: 3_600,
        statistics: &["median", "p99", "SUM"],
        findings: &[STATISTICS_FINDING],
    },
    Row {
        // A value outside the set is never dropped and the read served as if it
        // had not been sent, so a list that carries one beside a member of the
        // set earns the same finding.
        case: "a statistic of the modelled set beside one outside it",
        period: 300,
        start_offset: 0,
        end_offset: 3_600,
        statistics: &["Sum", "P99"],
        findings: &[STATISTICS_FINDING],
    },
    Row {
        case: "a granularity off the minute AND no statistic of the modelled set",
        period: 61,
        start_offset: 0,
        end_offset: 3_600,
        statistics: &["Median"],
        findings: &[PERIOD_FINDING, STATISTICS_FINDING],
    },
    Row {
        case: "a granularity off the minute AND more datapoints than the limit",
        period: 90,
        start_offset: 0,
        end_offset: 90 * (DATAPOINT_LIMIT + 1),
        statistics: &["Average"],
        findings: &[PERIOD_FINDING, DATAPOINT_FINDING],
    },
    Row {
        case: "an inverted window AND no statistic",
        period: 300,
        start_offset: 600,
        end_offset: 0,
        statistics: &[],
        findings: &[INVERTED_WINDOW_FINDING, STATISTICS_FINDING],
    },
    Row {
        case: "an inverted window AND a granularity off the minute AND no statistic",
        period: 61,
        start_offset: 600,
        end_offset: 0,
        statistics: &[],
        findings: &[
            INVERTED_WINDOW_FINDING,
            PERIOD_FINDING,
            STATISTICS_FINDING,
        ],
    },
];

/// A name of the right modelled form that nothing is ever created under, so the
/// rows below are answered without any resource to resolve. It satisfies the
/// modelled `ResourceName` pattern `^\w[\w\-]*\w$`.
const MISSING_NAME: &str = "never-created-metric-target";

// ---------------------------------------------------------------------------
// The findings, and the envelope around them
// ---------------------------------------------------------------------------

/// RULE: every request-level rule a metric read's own parameters break is
/// reported in one refusal — the modelled 400 `InvalidInputException`, the
/// input-validation `code`, the count of findings and one fixed sentence per
/// finding — for each of the readers that aggregate, and for a resource that was
/// never created.
#[tokio::test]
async fn every_request_rule_is_reported_in_the_aggregated_envelope() {
    let emulator = Emulator::new();

    for reader in READERS {
        for row in ROWS {
            let case = format!("{} with {}", reader.operation, row.case);
            let (status, body) = emulator
                .call(
                    reader.operation,
                    (reader.body)(
                        MISSING_NAME,
                        row.period,
                        WINDOW_START + row.start_offset,
                        WINDOW_START + row.end_offset,
                        row.statistics,
                    ),
                )
                .await;
            assert_findings(&case, status, &body, row.findings);
        }
    }
}

// ---------------------------------------------------------------------------
// The findings come before the lookup
// ---------------------------------------------------------------------------

/// RULE: the request's own parameters are checked BEFORE the resource it names is
/// resolved, so a request breaking a rule earns exactly the same refusal whether
/// the account holds that resource or not — and the refusal says nothing about
/// the resource.
#[tokio::test]
async fn the_findings_are_the_same_whether_or_not_the_resource_exists() {
    let emulator = Emulator::new();

    for reader in READERS {
        let held = reader.held;
        stand_up(&emulator, reader.kind, held).await;

        for row in ROWS {
            let request = |name: &str| {
                (reader.body)(
                    name,
                    row.period,
                    WINDOW_START + row.start_offset,
                    WINDOW_START + row.end_offset,
                    row.statistics,
                )
            };
            let case = format!("{} with {}", reader.operation, row.case);
            let (held_status, held_body) =
                emulator.call(reader.operation, request(held)).await;
            let (missing_status, missing_body) =
                emulator.call(reader.operation, request(MISSING_NAME)).await;

            assert_findings(
                &format!("{case}, on a resource the account holds"),
                held_status,
                &held_body,
                row.findings,
            );
            assert_findings(
                &format!("{case}, on a name nothing was created under"),
                missing_status,
                &missing_body,
                row.findings,
            );
            assert_eq!(
                held_body, missing_body,
                "case {case}: the refusal must not depend on whether the resource exists, got \
                 {held_body:?} for {held} and {missing_body:?} for {MISSING_NAME}"
            );
            assert!(
                !missing_body["message"]
                    .as_str()
                    .is_some_and(|message| message.contains(MISSING_NAME)),
                "case {case}: the refusal is about the request, so it must not name the \
                 resource, got {missing_body:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The datapoint limit, at its bound
// ---------------------------------------------------------------------------

/// RULE: the datapoint count a request asks for is its window cut at its
/// `period`, and the limit is on that count — so the limit itself is served and
/// one datapoint past it is refused, at every granularity the model admits.
#[tokio::test]
async fn the_datapoint_limit_is_served_at_the_bound_and_refused_one_past_it() {
    let emulator = Emulator::new();

    for reader in READERS {
        let held = reader.held;
        stand_up(&emulator, reader.kind, held).await;

        for period in PERIODS {
            let at_limit = period * DATAPOINT_LIMIT;
            let case = format!("{} at period {period}", reader.operation);

            let body = emulator
                .ok(
                    reader.operation,
                    (reader.body)(
                        held,
                        *period,
                        WINDOW_START - at_limit,
                        WINDOW_START,
                        &["Average"],
                    ),
                )
                .await;
            assert!(
                body["metricData"].is_array(),
                "case {case}, a window of exactly the limit: expected a served series, got \
                 {body:?}"
            );

            let (status, refused) = emulator
                .call(
                    reader.operation,
                    (reader.body)(
                        held,
                        *period,
                        WINDOW_START - at_limit - 1,
                        WINDOW_START,
                        &["Average"],
                    ),
                )
                .await;
            assert_findings(
                &format!("{case}, a window one second past the limit"),
                status,
                &refused,
                &[DATAPOINT_FINDING],
            );
        }
    }
}
