// SPDX-License-Identifier: CC0-1.0

//! THE EXECUTION HISTORY of the scheduled query CloudWatch manages for a log alarm, read where a
//! client reads it: `logs GetScheduledQueryHistory` on the query the alarm's own configuration
//! names.
//!
//! RULE under test: **a scheduled query's runs are recorded as its execution history
//! ("Retrieves the execution history of a scheduled query", `GetScheduledQueryHistory`), whoever
//! made them — so each evaluation of a log alarm appends one `TriggerHistoryRecord` to the
//! AWS-managed query backing it, carrying the `queryId` of that execution ("The unique identifier
//! for this query execution"), the `ExecutionStatus` the run ended in ("The execution status of
//! the scheduled query run") and the instant it was triggered; the execution a transition rests on
//! is the one the alarm's notification names as its `QueryExecutionId` and the one every result of
//! its `StateReasonData` is attributed to; the reported records are those of the requested
//! `[startTime, endTime]` window, narrowed to the `executionStatuses` the request names ("Only
//! executions with the specified statuses are returned") and paged by `maxResults`/`nextToken`;
//! and `GetScheduledQuery`'s `lastTriggeredTime` / `lastExecutionStatus` name the newest of
//! them.**
//!
//! Four services have to agree for that to hold — CloudWatch owns the alarm and makes its
//! evaluations, CloudWatch Logs holds the log events, runs the query and answers for its history,
//! SNS fans the notification out and SQS holds what arrived — so the suite lives here: a
//! crate-local suite can only ever see one side of the join between the execution a notification
//! blames and the record of it the query reports.
//!
//! The rows differ along what the rule generalises over: which form of `ScheduledQueryIdentifier`
//! addresses the query, where the window's two ends fall relative to the recorded runs, which
//! statuses the read is narrowed to, and how many records a page may hold.

use std::collections::BTreeSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The harness that assembles the whole emulator, speaks to CloudWatch and SQS, wires a topic to a
// subscribed queue and reads the alarm notifications off it is the sibling suite's: a suite that
// writes its own drifts from it.
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{
    authorization, cw, drain, given_topic_with_subscriber, router, Grant,
};

/// The Region the whole wiring of this suite lives in.
const REGION: &str = "us-east-1";

/// CloudWatch Logs' `X-Amz-Target` prefix and the `awsJson1_1` media type its model declares.
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";
const LOGS_CONTENT_TYPE: &str = "application/x-amz-json-1.1";

/// The role the alarm's managed query is executed under
/// (`ScheduledQueryConfiguration$ScheduledQueryRoleARN`). This account's IAM holds nothing under
/// it, which is a role an execution is made with: a role is routinely provisioned out of band, so
/// its absence says nothing about it.
const QUERY_ROLE: &str = "arn:aws:iam::000000000000:role/cwl-managed-query-history";

/// The log group the alarm's query reads, and the alarm itself.
const GROUP: &str = "/suite/log-alarm-query-history";
const ALARM: &str = "managed-query-history-alarm";

/// The query every execution runs, and the aggregation its rows are folded by.
const MATCHING_LINES_QUERY: &str = "fields @timestamp, @message | filter @message like /BREACH/";
const AGGREGATION: &str = "count(*)";

/// The lines the log group holds, one log event each: seven that match the query's filter and
/// three that do not, so a completed execution's aggregate is seven.
const LINES: [&str; 10] = [
    "BREACH 1", "calm 1", "BREACH 2", "BREACH 3", "calm 2", "BREACH 4", "BREACH 5", "calm 3",
    "BREACH 6", "BREACH 7",
];

/// The threshold the aggregate is compared against — below the aggregate [`LINES`] implies, so an
/// execution that ran crosses it.
const THRESHOLD: f64 = 3.0;

/// The lookback each execution queries over, in seconds (`ScheduleConfiguration$StartTimeOffset`):
/// wide enough that every line this suite published is inside the window of each execution.
const START_TIME_OFFSET: i64 = 300;

/// The alarm states this suite reads, spelled out here rather than imported, so a wrong constant
/// in the implementation cannot make the suite pass.
const ALARM_STATE: &str = "ALARM";
const INSUFFICIENT_DATA: &str = "INSUFFICIENT_DATA";

/// `Complete`: the status of a scheduled query run that produced its results. One value of the
/// model's `ExecutionStatus` enum.
const COMPLETE: &str = "Complete";

/// `Running`: the same enum's value for a run still in flight. A run CloudWatch has already made
/// for an alarm is over by the time the alarm holds what it produced, so no record of a managed
/// query is reported under it.
const RUNNING: &str = "Running";

/// Every value the model's `ExecutionStatus` enum admits. Source: the `ExecutionStatus` shape of
/// this service's model (`smithy_query(query="shape",shape="ExecutionStatus")`), which enumerates
/// exactly these five.
const EVERY_EXECUTION_STATUS: [&str; 5] = ["Running", "InvalidQuery", "Complete", "Failed", "Timeout"];

/// How many recorded executions the suite waits for before reading: more than one, because what is
/// under test is that EACH evaluation appends a record of its own rather than that a single one
/// ever appears.
const WANTED_RUNS: usize = 2;

/// How long a wait keeps looking for the CONDITION it is about before giving up.
///
/// Every execution of an alarm's managed query is owed a span of its own and a run a loaded host
/// cut short is simply looked at again, so the budget is deliberately generous. Nothing here is
/// asserted about the wall clock: a wait ends as soon as what it waits for holds.
const SETTLE_DEADLINE: Duration = Duration::from_secs(240);

/// How long one look waits before the next, beside the long poll the queue read makes.
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// One CloudWatch Logs call over the `awsJson1_1` wire that service serves, which must answer 200.
async fn logs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("logs.{REGION}.amazonaws.com"))
        .header("authorization", authorization("logs", REGION))
        .header("content-type", LOGS_CONTENT_TYPE)
        .header("x-amz-target", format!("{LOGS_TARGET_PREFIX}.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from logs {operation}, got {status} with {parsed}"
    );
    parsed
}

/// Wall-clock now as epoch seconds, the clock an execution's window is measured against.
fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(0))
}

/// A log group holding [`LINES`] as one log event each, stamped at the instant this runs.
async fn given_log_group(router: &MultiServiceRouter, case: &str) {
    logs(router, case, "CreateLogGroup", &json!({"logGroupName": GROUP})).await;
    logs(
        router,
        case,
        "CreateLogStream",
        &json!({"logGroupName": GROUP, "logStreamName": "s"}),
    )
    .await;
    let at = now_secs() * 1_000;
    let events: Vec<Value> = LINES
        .iter()
        .enumerate()
        .map(|(index, message)| {
            json!({"timestamp": at - (LINES.len() - index) as i64, "message": message})
        })
        .collect();
    let accepted = logs(
        router,
        case,
        "PutLogEvents",
        &json!({"logGroupName": GROUP, "logStreamName": "s", "logEvents": events}),
    )
    .await;
    assert!(
        accepted.get("rejectedLogEventsInfo").is_none(),
        "case {case:?}: the lines of {GROUP} must all be accepted, got {accepted}"
    );
}

/// The `PutLogAlarm` request this suite writes: every member the operation requires, the query
/// whose executions are under test, and the topic its transition notifies.
fn put_log_alarm_request(topic: &str) -> Value {
    json!({
        "AlarmName": ALARM,
        "QueryResultsToEvaluate": 2,
        "QueryResultsToAlarm": 1,
        "Threshold": THRESHOLD,
        "ComparisonOperator": "GreaterThanOrEqualToThreshold",
        "AlarmActions": [topic],
        "ScheduledQueryConfiguration": {
            "QueryString": MATCHING_LINES_QUERY,
            "LogGroupIdentifiers": [GROUP],
            "ScheduledQueryRoleARN": QUERY_ROLE,
            "AggregationExpression": AGGREGATION,
            "ScheduleConfiguration": {
                "ScheduleExpression": "rate(1 minute)",
                "StartTimeOffset": START_TIME_OFFSET,
                "EndTimeOffset": 0,
            },
        },
    })
}

/// The log alarm `DescribeAlarms` reports. Reading the alarm is also what settles the evaluations
/// the clock has made due, so the wait below looks through it.
async fn described(router: &MultiServiceRouter, case: &str) -> Value {
    let body = cw(
        router,
        case,
        REGION,
        "DescribeAlarms",
        &json!({"AlarmNames": [ALARM], "AlarmTypes": ["LogAlarm"]}),
    )
    .await;
    let alarms = body["LogAlarms"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        alarms.len(),
        1,
        "case {case:?}: expected exactly the log alarm {ALARM}, got {body}"
    );
    alarms[0].clone()
}

/// The `QueryARN` of the described alarm's scheduled query configuration — the identifier of the
/// query CloudWatch manages for it.
fn query_arn(alarm: &Value) -> String {
    alarm["ScheduledQueryConfiguration"]["QueryARN"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a populated QueryARN, got {alarm}"))
        .to_string()
}

/// The execution ids every result of the alarm's `StateReasonData` is attributed to.
fn cited_execution_ids(alarm: &Value) -> Vec<String> {
    alarm
        .get("StateReasonData")
        .and_then(Value::as_str)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|data| data["results"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|result| result["queryExecutionId"].as_str().map(str::to_string))
        .collect()
}

/// Every notification delivered so far that names this suite's alarm.
fn notifications(delivered: &[Value]) -> Vec<&Value> {
    delivered
        .iter()
        .filter(|notification| notification["AlarmName"].as_str() == Some(ALARM))
        .collect()
}

/// The `triggerHistory` of one response.
fn records(body: &Value) -> Vec<Value> {
    body["triggerHistory"].as_array().cloned().unwrap_or_default()
}

/// One record's `queryId`, `executionStatus` and `triggeredTimestamp`.
fn query_id(record: &Value) -> String {
    record["queryId"]
        .as_str()
        .unwrap_or_else(|| panic!("a record names the execution it is of, got {record}"))
        .to_string()
}

fn execution_status(record: &Value) -> String {
    record["executionStatus"]
        .as_str()
        .unwrap_or_else(|| panic!("a record names the status its run ended in, got {record}"))
        .to_string()
}

fn triggered(record: &Value) -> i64 {
    record["triggeredTimestamp"]
        .as_i64()
        .unwrap_or_else(|| panic!("a record names the instant it was triggered, got {record}"))
}

/// The `queryId` of each of `reported`, in the order they were reported.
fn ids(reported: &[Value]) -> Vec<String> {
    reported.iter().map(query_id).collect()
}

/// Read a whole history enumeration, walking `nextToken` until the last page — so what comes back
/// is every record of the window rather than one page of it. `max_results` is the page size the
/// request states, or `None` to state none.
async fn read_history(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
    start: i64,
    end: i64,
    statuses: Option<&[&str]>,
    max_results: Option<i64>,
) -> Vec<Value> {
    let mut collected: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    // A page per record is the most pages an enumeration of a bounded history can need; the guard
    // is only there so a token the service never retires cannot loop forever.
    for _ in 0..256 {
        let mut request = json!({
            "identifier": identifier,
            "startTime": start,
            "endTime": end,
        });
        if let Some(statuses) = statuses {
            request["executionStatuses"] = json!(statuses);
        }
        if let Some(max_results) = max_results {
            request["maxResults"] = json!(max_results);
        }
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let body = logs(router, case, "GetScheduledQueryHistory", &request).await;
        // "The name of the scheduled query" and "The ARN of the scheduled query": the query this
        // history belongs to, whichever form of identifier addressed it.
        assert_eq!(
            body["name"].as_str(),
            Some(ALARM),
            "case {case:?}: the history names the query it is of, got {body}"
        );
        assert!(
            body["scheduledQueryArn"]
                .as_str()
                .is_some_and(|arn| arn.ends_with(&format!(":scheduled-query:{ALARM}"))),
            "case {case:?}: the history names the query's ARN, got {body}"
        );
        let page = records(&body);
        if let Some(max_results) = max_results {
            assert!(
                i64::try_from(page.len()).unwrap_or(i64::MAX) <= max_results,
                "case {case:?}: a page holds at most the {max_results} records it asked for, got \
                 {page:?}"
            );
        }
        collected.extend(page);
        token = body["nextToken"].as_str().map(str::to_string);
        if token.is_none() {
            return collected;
        }
    }
    panic!("case {case:?}: the enumeration never ended, got {collected:?}")
}

/// One read of the history: the identifier form it addresses the query by, the window it asks for,
/// the statuses it narrows to and the page size it states.
struct Read {
    /// What this row varies, named in every assertion it makes.
    case: &'static str,
    /// Whether the query is addressed by its NAME; otherwise by the ARN the alarm names it by.
    /// "The ARN or name of the scheduled query to retrieve history for."
    by_name: bool,
    /// The window's two ends, as epoch seconds offset from the runs the suite recorded: each is
    /// resolved against the oldest and the newest of them.
    start: Bound,
    end: Bound,
    /// The statuses the read is narrowed to, or `None` to name none at all.
    statuses: Option<&'static [&'static str]>,
    /// The page size the read states, or `None` to state none.
    max_results: Option<i64>,
}

/// Where one end of a row's window falls relative to the runs the suite recorded.
#[derive(Debug, Clone, Copy)]
enum Bound {
    /// The epoch itself, the smallest value `startTime` admits (`@range(min: 0)`).
    Epoch,
    /// The second the oldest recorded run was triggered at, and the one before it.
    Oldest,
    OneBeforeOldest,
    /// The second the newest recorded run of the frozen set was triggered at.
    Newest,
    /// A fixed instant long before any run of this suite.
    LongBefore,
    LongBeforePlusAMinute,
}

impl Bound {
    /// The epoch second this bound names, given the span the frozen record set covers.
    fn seconds(self, oldest: i64, newest: i64) -> i64 {
        match self {
            Self::Epoch => 0,
            Self::Oldest => oldest,
            Self::OneBeforeOldest => oldest - 1,
            Self::Newest => newest,
            Self::LongBefore => 1_000_000,
            Self::LongBeforePlusAMinute => 1_000_060,
        }
    }
}

/// The reads this suite makes of one frozen set of records. Every window ends no later than the
/// newest run of that set, so a run the clock makes while the suite reads cannot enter it.
fn reads() -> Vec<Read> {
    vec![
        Read {
            case: "the whole window, narrowed by nothing",
            by_name: false,
            start: Bound::Epoch,
            end: Bound::Newest,
            statuses: None,
            max_results: None,
        },
        Read {
            case: "the same window, addressed by the query's name",
            by_name: true,
            start: Bound::Epoch,
            end: Bound::Newest,
            statuses: None,
            max_results: None,
        },
        Read {
            case: "both ends exactly at the oldest and the newest run",
            by_name: false,
            start: Bound::Oldest,
            end: Bound::Newest,
            statuses: None,
            max_results: None,
        },
        Read {
            case: "a window that ends the second before the oldest run",
            by_name: false,
            start: Bound::Epoch,
            end: Bound::OneBeforeOldest,
            statuses: None,
            max_results: None,
        },
        Read {
            case: "a window long before any run",
            by_name: false,
            start: Bound::LongBefore,
            end: Bound::LongBeforePlusAMinute,
            statuses: None,
            max_results: None,
        },
        Read {
            case: "a window holding the newest run alone",
            by_name: false,
            start: Bound::Newest,
            end: Bound::Newest,
            statuses: None,
            max_results: None,
        },
        Read {
            case: "narrowed to the status a completed run ends in",
            by_name: false,
            start: Bound::Epoch,
            end: Bound::Newest,
            statuses: Some(&[COMPLETE]),
            max_results: None,
        },
        Read {
            case: "narrowed to the status of a run still in flight",
            by_name: false,
            start: Bound::Epoch,
            end: Bound::Newest,
            statuses: Some(&[RUNNING]),
            max_results: None,
        },
        Read {
            case: "narrowed to every status the model enumerates",
            by_name: false,
            start: Bound::Epoch,
            end: Bound::Newest,
            statuses: Some(&EVERY_EXECUTION_STATUS),
            max_results: None,
        },
        Read {
            case: "one record per page",
            by_name: false,
            start: Bound::Epoch,
            end: Bound::Newest,
            statuses: None,
            max_results: Some(1),
        },
        Read {
            case: "two records per page",
            by_name: false,
            start: Bound::Epoch,
            end: Bound::Newest,
            statuses: None,
            max_results: Some(2),
        },
    ]
}

/// The records of `frozen` one row must report: those triggered inside its window — both ends
/// included, each end naming the whole second it states — and, when the row names statuses, only
/// the ones whose run ended in one of them.
fn expected(frozen: &[Value], start: i64, end: i64, statuses: Option<&[&str]>) -> Vec<Value> {
    frozen
        .iter()
        .filter(|record| {
            let at = triggered(record);
            at >= start && at <= end
        })
        .filter(|record| {
            statuses.is_none_or(|statuses| statuses.contains(&execution_status(record).as_str()))
        })
        .cloned()
        .collect()
}

/// RULE: every evaluation of a log alarm is one execution of the query CloudWatch manages for it,
/// recorded as one record of that query's trigger history — the execution the transition's
/// notification names included — and the history a read reports is that record set selected by the
/// requested window, narrowed by `executionStatuses` and paged by `maxResults`/`nextToken`.
#[tokio::test]
async fn a_log_alarms_managed_query_records_each_evaluation_in_its_trigger_history() {
    let router = router();
    let suite = "a log alarm's managed query history";
    let (topic, url) = given_topic_with_subscriber(
        &router,
        suite,
        REGION,
        "log-alarm-query-history",
        Grant::Unscoped,
    )
    .await;
    given_log_group(&router, suite).await;
    cw(
        &router,
        suite,
        REGION,
        "PutLogAlarm",
        &put_log_alarm_request(&topic),
    )
    .await;

    let alarm = described(&router, suite).await;
    let arn = query_arn(&alarm);
    assert_eq!(
        alarm["StateValue"].as_str(),
        Some(INSUFFICIENT_DATA),
        "a freshly written log alarm has evaluated nothing yet, got {alarm}"
    );

    // Wait for the CONDITION, not for a span: enough executions recorded to show that each
    // evaluation appends one, the transition they decided, and the notification it published.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let mut delivered: Vec<Value> = Vec::new();
    let mut alarm;
    let mut reported;
    loop {
        alarm = described(&router, suite).await;
        delivered.extend(drain(&router, suite, REGION, &url).await);
        reported = read_history(&router, suite, &arn, 0, now_secs() + 60, None, None).await;
        let complete = reported
            .iter()
            .filter(|record| execution_status(record) == COMPLETE)
            .count();
        let settled = complete >= WANTED_RUNS
            && alarm["StateValue"].as_str() == Some(ALARM_STATE)
            && !notifications(&delivered).is_empty();
        if settled || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }

    assert_eq!(
        alarm["StateValue"].as_str(),
        Some(ALARM_STATE),
        "the alarm must evaluate its executions and transition, got {alarm}"
    );
    let complete: Vec<&Value> = reported
        .iter()
        .filter(|record| execution_status(record) == COMPLETE)
        .collect();
    assert!(
        complete.len() >= WANTED_RUNS,
        "each evaluation appends one completed record, so at least {WANTED_RUNS} are reported, \
         got {reported:?}"
    );
    // One record PER EXECUTION: the ids are distinct, and so are the instants they were triggered
    // at, because the runs the alarm's schedule owes fall at instants of their own.
    let distinct: BTreeSet<String> = ids(&reported).into_iter().collect();
    assert_eq!(
        distinct.len(),
        reported.len(),
        "each execution is recorded once, got {reported:?}"
    );
    let instants: BTreeSet<i64> = reported.iter().map(triggered).collect();
    assert_eq!(
        instants.len(),
        reported.len(),
        "each record names the instant of its own run, got {reported:?}"
    );
    for record in &reported {
        let id = query_id(record);
        assert!(
            !id.is_empty() && id.len() <= 256,
            "a queryId holds 1 to 256 characters, got {id:?}"
        );
        assert!(
            EVERY_EXECUTION_STATUS.contains(&execution_status(record).as_str()),
            "a record's status is one the model enumerates, got {record}"
        );
    }

    // The execution the transition rests on is the one its notification blames, and it is in the
    // history as the completed run it was.
    let delivered_for_alarm = notifications(&delivered);
    assert!(
        !delivered_for_alarm.is_empty(),
        "the transition must reach the subscribed queue, got {delivered:?}"
    );
    let notification = delivered_for_alarm[0];
    let notified = notification["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("the notification names the execution it rests on, got {notification}"))
        .to_string();
    let notified_record = reported
        .iter()
        .find(|record| query_id(record) == notified)
        .unwrap_or_else(|| {
            panic!("the execution {notified} the notification names must be in the query's history, got {reported:?}")
        });
    assert_eq!(
        execution_status(notified_record),
        COMPLETE,
        "the execution the alarm rests on completed, got {notified_record}"
    );

    // EVERY execution the alarm attributes one of its evaluated results to has a record of its
    // own: the history is the record of the evaluations, not of one of them.
    let recorded_ids: BTreeSet<String> = distinct;
    for cited in cited_execution_ids(&alarm) {
        assert!(
            recorded_ids.contains(&cited),
            "the execution {cited} the alarm's StateReasonData cites must be in the query's \
             history {recorded_ids:?}"
        );
    }

    // `GetScheduledQuery` names the NEWEST run: the history read is capped at the instant it
    // reports, so an execution made since cannot be in the window compared against it.
    let query = logs(
        &router,
        suite,
        "GetScheduledQuery",
        &json!({"identifier": &arn}),
    )
    .await;
    let last_triggered_ms = query["lastTriggeredTime"]
        .as_i64()
        .unwrap_or_else(|| panic!("a query that has run names when it last did, got {query}"));
    let last_status = query["lastExecutionStatus"]
        .as_str()
        .unwrap_or_else(|| panic!("a query that has run names how it last ended, got {query}"))
        .to_string();
    let last_triggered_secs = last_triggered_ms.div_euclid(1_000);
    let upto = read_history(&router, suite, &arn, 0, last_triggered_secs, None, None).await;
    let newest = upto
        .iter()
        .max_by_key(|record| triggered(record))
        .unwrap_or_else(|| panic!("the run the query reports as its last must be recorded, got {upto:?}"));
    assert_eq!(
        triggered(newest),
        last_triggered_secs,
        "the query's last trigger instant is the newest record's, got {newest}"
    );
    assert_eq!(
        execution_status(newest),
        last_status,
        "the query's last execution status is the newest record's, got {newest}"
    );

    // ONE frozen record set for the table: every window below ends no later than its newest run,
    // so a run the clock makes while the rows are read cannot enter any of them.
    let newest_secs = upto.iter().map(triggered).max().unwrap_or_default();
    let frozen = read_history(&router, suite, &arn, 0, newest_secs, None, None).await;
    let oldest_secs = frozen.iter().map(triggered).min().unwrap_or_default();
    assert!(
        frozen.len() >= WANTED_RUNS,
        "the frozen set must hold the executions the suite waited for, got {frozen:?}"
    );
    // The order the history is reported in is total: newest run first.
    let order: Vec<i64> = frozen.iter().map(triggered).collect();
    let mut descending = order.clone();
    descending.sort_by(|left, right| right.cmp(left));
    assert_eq!(
        order, descending,
        "the history is reported newest run first, got {order:?}"
    );

    for row in reads() {
        let case = row.case;
        let identifier = if row.by_name { ALARM.to_string() } else { arn.clone() };
        let start = row.start.seconds(oldest_secs, newest_secs);
        let end = row.end.seconds(oldest_secs, newest_secs);
        let wanted = expected(&frozen, start, end, row.statuses);
        let got = read_history(
            &router,
            case,
            &identifier,
            start,
            end,
            row.statuses,
            row.max_results,
        )
        .await;
        assert_eq!(
            ids(&got),
            ids(&wanted),
            "case {case:?}: expected the records of [{start}, {end}] narrowed to {:?}, \
             {:?}, got {:?}",
            row.statuses,
            ids(&wanted),
            ids(&got)
        );
        assert_eq!(
            got, wanted,
            "case {case:?}: a record reports the same way however the read was narrowed or paged, \
             expected {wanted:?}, got {got:?}"
        );
    }

    // The rows above are not vacuous: the whole window really holds records, the completed ones
    // among them, and a window holding none really answers none.
    let whole = expected(&frozen, 0, newest_secs, None);
    assert!(
        whole.len() >= WANTED_RUNS,
        "the whole window must hold the recorded executions, got {whole:?}"
    );
    assert!(
        !expected(&frozen, 0, newest_secs, Some(&[COMPLETE])).is_empty(),
        "the completed executions must be among them, got {frozen:?}"
    );
    assert!(
        expected(&frozen, 0, newest_secs, Some(&[RUNNING])).is_empty(),
        "a run the alarm already holds the outcome of is not in flight, got {frozen:?}"
    );
}
