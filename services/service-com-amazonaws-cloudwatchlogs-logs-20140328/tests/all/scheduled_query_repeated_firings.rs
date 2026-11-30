// SPDX-License-Identifier: CC0-1.0

//! REPEATED firings of one scheduled query: what its execution history accumulates once its own
//! schedule has made several runs due.
//!
//! The rule under test: an `ENABLED` scheduled query owes ONE execution per instant its own
//! `scheduleExpression` names from the instant it became eligible to run, and each of those
//! executions is a real run — it mints the query that ran, so its `queryId` resolves through
//! `GetQueryResults` to the rows of that run's own lookback window, and it carries a terminal
//! `ExecutionStatus` — so repeated firings accumulate as separate records, one per firing, at
//! the instants the schedule names and in `triggeredTimestamp` order.
//!
//! WHEN a firing falls due is owed by the CLOCK rather than by a call, so a case moves the
//! clock the schedule hangs off instead of waiting for it: the stored instant the query became
//! eligible at is pushed into the past by whole periods of its own schedule — the way a suite
//! whose subject is a metering cycle pushes that cycle's instant back — and the next read then
//! materialises exactly the firings those periods owe, over the wire, as it would for a client
//! whose query had really been scheduled that long.
//!
//! The table spans what the rule generalises over: how many firings the clock has made due
//! (from two periods to more firings than one read carries out at a time), the form of the
//! expression that names them (a rate in one minute, a rate of several minutes, a cron naming
//! every minute) and therefore the period they are spaced by.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_cloudwatchlogs_logs_20140328::state::{
    ComAmazonawsCloudwatchlogsLogs20140328State, FIRST_EXECUTION_DELAY_MS,
};

use crate::harness::{base_ms, batch, group_with_stream, now_ms, Logs};

/// The operations under test, and the one a recorded run's results are proved through.
const HISTORY: &str = "GetScheduledQueryHistory";
const CREATE: &str = "CreateScheduledQuery";
const RESULTS: &str = "GetQueryResults";

/// The log group every case queries, and the stream its events are written to.
const GROUP: &str = "/aws/emulator/scheduled-query-firings";
const STREAM: &str = "runs";

/// The IAM role every case executes under: "The ARN of the IAM role that grants permissions to
/// execute the query and deliver results to the specified destination."
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/scheduled-query-execution";

/// The pipeline every case runs: the ERROR events of the window, as rows.
const QUERY_STRING: &str = "fields @timestamp, @message | filter @message like /ERROR/";

/// The messages seeded into the group — two of them ERROR, which is what the pipeline above
/// selects, so a run that really read the log data produces exactly two rows.
const MESSAGES: [&str; 3] = [
    "ERROR order 1 failed",
    "INFO order 2 accepted",
    "ERROR order 3 failed",
];

/// How many of [`MESSAGES`] the pipeline selects.
const SELECTED_ROWS: usize = 2;

/// The lookback every case states, in the seconds `startTimeOffset` is stated in: two hours, so
/// the window of every firing below — each triggered within the last quarter of an hour — holds
/// the events seeded an hour back ([`seed_events`]), whichever firing it is.
const LOOKBACK_SECONDS: i64 = 2 * 60 * 60;

/// The statuses that are TERMINAL — every value of the model's `ExecutionStatus` enum
/// (`smithy_query(query="shape",shape="ExecutionStatus")`: `Running` | `InvalidQuery` |
/// `Complete` | `Failed` | `Timeout`) except the one a run still in flight carries.
const TERMINAL_STATUSES: [&str; 4] = ["Complete", "Failed", "Timeout", "InvalidQuery"];

/// The status a run that produced its results over a query this service can run reaches.
const COMPLETE: &str = "Complete";

/// The milliseconds a second holds — a record states its `triggeredTimestamp` in seconds while
/// the store keeps a scheduled query's instants in milliseconds.
const MILLIS_PER_SECOND: i64 = 1_000;

/// One minute, in the milliseconds a schedule's period is stated in here.
const MINUTE_MS: i64 = 60 * MILLIS_PER_SECOND;

/// Room left past the last firing a case backdates for, so the instant it expects is
/// comfortably behind the clock rather than on it.
const SLACK_MS: i64 = MILLIS_PER_SECOND;

/// How long the firings a case backdated for are given to show up in the history. Generous on
/// purpose: every wait here is on the CONDITION — the records being there — and never on a
/// span, so a loaded host and a fast one reach the same verdict.
const HISTORY_DEADLINE: Duration = Duration::from_secs(180);

/// How long to wait between two looks while polling for that condition.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// A window that covers every instant a case's firings can fall at, in the epoch milliseconds
/// this operation states its window in.
fn whole_window() -> (i64, i64) {
    (0, now_ms() + 24 * 60 * 60 * MILLIS_PER_SECOND)
}

/// Seed [`GROUP`] with [`MESSAGES`], one event per second an hour back, so the lookback window
/// of every firing below holds them.
async fn seed_events(logs: &Logs) {
    group_with_stream(logs, GROUP, STREAM, None).await;
    let first_ms = base_ms();
    let events: Vec<(i64, &str)> = MESSAGES
        .iter()
        .enumerate()
        .map(|(index, message)| (first_ms + index as i64 * MILLIS_PER_SECOND, *message))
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
}

/// The `triggerHistory` of one read of `name`'s history over the whole window.
async fn history(logs: &Logs, name: &str) -> Vec<Value> {
    let (start_time, end_time) = whole_window();
    let page = logs
        .ok(
            HISTORY,
            &json!({"identifier": name, "startTime": start_time, "endTime": end_time}),
        )
        .await;
    page["triggerHistory"]
        .as_array()
        .unwrap_or_else(|| panic!("a history page carries triggerHistory, got {page}"))
        .clone()
}

/// Poll `name`'s history until it holds at least `wanted` records, answering them.
async fn history_of_at_least(logs: &Logs, case: &str, name: &str, wanted: usize) -> Vec<Value> {
    let deadline = Instant::now() + HISTORY_DEADLINE;
    loop {
        let found = history(logs, name).await;
        if found.len() >= wanted {
            return found;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected at least {wanted} execution(s) in the history of {name}, \
             got {found:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The value of `member` on `record`, as a string.
fn string_member(case: &str, record: &Value, member: &str) -> String {
    record[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a record carries {member}, got {record}"))
        .to_string()
}

/// The instant `record` was triggered at, as it is reported: the epoch seconds a history record
/// states its own instant in.
fn triggered_secs(case: &str, record: &Value) -> i64 {
    record["triggeredTimestamp"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: a record is triggered at an instant, got {record}"))
}

/// Push the stored instant the scheduled query `name` became eligible to run at `by_ms` into the
/// past, answering the instant it now carries.
///
/// A firing is owed by the clock from that instant on, so this is how a case stands a query up
/// that has ALREADY been scheduled for several of its own periods: nothing else about the query
/// moves, and every firing the periods owe is materialised by the next read over the wire.
///
/// Eligibility is the latest of the query's creation and the instant it entered the `ENABLED`
/// state it is in — a query owes no run for a time it was not running — and this query was
/// enabled by its own create, so both instants move together.
fn backdate_eligibility(logs: &Logs, name: &str, by_ms: i64) -> i64 {
    let state = logs
        .engine()
        .state::<ComAmazonawsCloudwatchlogsLogs20140328State>();
    let mut store = state.lock();
    let query = store
        .scheduled_query_mut(name)
        .unwrap_or_else(|| panic!("the scheduled query {name} is stored"));
    let created_ms = now_ms() - by_ms;
    query.creation_time_ms = Some(created_ms);
    query.enabled_since_ms = Some(created_ms);
    created_ms
}

/// One row of the table: how a query is scheduled, and how many of its own periods have passed
/// since it became eligible to run.
struct Firings {
    /// What this row varies, named in every assertion.
    case: &'static str,
    /// The name the scheduled query is created under.
    name: &'static str,
    /// Its `scheduleExpression`.
    expression: &'static str,
    /// The period that expression names, in milliseconds — the gap between two instants it
    /// names, which is what consecutive firings are spaced by.
    period_ms: i64,
    /// How many whole periods have passed since the query became eligible to run, so the
    /// firings it owes are that many plus its first one.
    periods_back: i64,
    /// Whether the instants of those firings are DERIVABLE from the eligibility instant: a
    /// rate's grid hangs off that instant, while a cron's hangs off the calendar, so only the
    /// former's instants can be stated by the case.
    instants_derivable: bool,
}

/// The rows: each form of expression that names a repeating instant, at a number of periods
/// that spans from two of them to more firings than one read of the history carries out at a
/// time.
fn rows() -> Vec<Firings> {
    vec![
        Firings {
            case: "two periods of a one-minute rate have passed",
            name: "errors-every-minute",
            expression: "rate(1 minute)",
            period_ms: MINUTE_MS,
            periods_back: 2,
            instants_derivable: true,
        },
        Firings {
            case: "three periods of a five-minute rate have passed",
            name: "errors-every-five-minutes",
            expression: "rate(5 minutes)",
            period_ms: 5 * MINUTE_MS,
            periods_back: 3,
            instants_derivable: true,
        },
        Firings {
            case: "more firings are due than one read carries out",
            name: "errors-every-minute-for-a-quarter-hour",
            expression: "rate(1 minute)",
            period_ms: MINUTE_MS,
            periods_back: 14,
            instants_derivable: true,
        },
        Firings {
            case: "three periods of a cron naming every minute have passed",
            name: "errors-on-every-minute-of-the-hour",
            // Six fields, as this service's cron form takes them: minute, hour, day of month,
            // month, day of week, year.
            expression: "cron(* * * * ? *)",
            period_ms: MINUTE_MS,
            periods_back: 3,
            instants_derivable: false,
        },
    ]
}

/// Repeated firings of one scheduled query accumulate as one record per firing — each a real
/// run whose results are reachable under its own `queryId` — spaced by the period of the
/// schedule that named them and reported in `triggeredTimestamp` order.
#[tokio::test]
async fn repeated_firings_accumulate_one_record_each() {
    let logs = Logs::new();
    seed_events(&logs).await;

    for Firings {
        case,
        name,
        expression,
        period_ms,
        periods_back,
        instants_derivable,
    } in rows()
    {
        logs.ok(
            CREATE,
            &json!({
                "name": name,
                "queryLanguage": "CWLI",
                "queryString": QUERY_STRING,
                "scheduleExpression": expression,
                "executionRoleArn": EXECUTION_ROLE,
                "logGroupIdentifiers": [GROUP],
                "startTimeOffset": LOOKBACK_SECONDS,
            }),
        )
        .await;

        // The query has been eligible to run for `periods_back` whole periods, so its own
        // schedule owes it that many firings beyond its first one.
        let backdate_ms = FIRST_EXECUTION_DELAY_MS + periods_back * period_ms + SLACK_MS;
        let eligible_from_ms = backdate_eligibility(&logs, name, backdate_ms);
        let expected = usize::try_from(periods_back + 1).expect("a count of firings fits in usize");

        let found = history_of_at_least(&logs, case, name, expected).await;
        assert!(
            found.len() >= expected,
            "case {case:?}: expected at least {expected} firing(s) to have accumulated, got \
             {found:?}"
        );

        // The history is reported in `triggeredTimestamp` order — newest run first — so the
        // instants it reports are strictly ordered and name a total order over the records.
        let reported: Vec<i64> = found
            .iter()
            .map(|record| triggered_secs(case, record))
            .collect();
        for pair in reported.windows(2) {
            assert!(
                pair[0] > pair[1],
                "case {case:?}: expected the records ordered by the instant each was triggered \
                 at, got {reported:?}"
            );
        }

        // One record per firing, each naming the query ITS OWN run minted: two firings never
        // share a query id, so the rows of one run are never reported as another's.
        let mut query_ids: Vec<String> = found
            .iter()
            .map(|record| string_member(case, record, "queryId"))
            .collect();
        let distinct = {
            let mut seen = query_ids.clone();
            seen.sort();
            seen.dedup();
            seen.len()
        };
        assert_eq!(
            distinct,
            query_ids.len(),
            "case {case:?}: expected one query id per firing, got {query_ids:?}"
        );
        query_ids.truncate(expected);

        // Oldest firing first: the firings the periods owe are the OLDEST records, whatever the
        // schedule has named since the read.
        let mut oldest_first = reported.clone();
        oldest_first.sort_unstable();
        let owed = &oldest_first[..expected];

        // Consecutive firings are spaced by the PERIOD of the schedule that named them. The
        // first firing falls a short span after the query became eligible rather than on the
        // schedule's own grid, so the spacing is asserted from the second firing on, which is
        // the one both forms of expression place on that grid.
        for pair in owed.windows(2).skip(1) {
            assert_eq!(
                pair[1] - pair[0],
                period_ms / MILLIS_PER_SECOND,
                "case {case:?}: expected consecutive firings one period apart, got \
                 {oldest_first:?}"
            );
        }

        if instants_derivable {
            let derived: Vec<i64> = (0..periods_back + 1)
                .map(|index| {
                    (eligible_from_ms + FIRST_EXECUTION_DELAY_MS + index * period_ms)
                        .div_euclid(MILLIS_PER_SECOND)
                })
                .collect();
            assert_eq!(
                owed, &derived[..],
                "case {case:?}: expected a firing at each instant the schedule named since the \
                 query became eligible, got {oldest_first:?}"
            );
        }

        // Every record carries a status the model's enum names as terminal, and a run over a
        // query this service can run, with rows to match, completed.
        for record in &found {
            let status = string_member(case, record, "executionStatus");
            assert!(
                TERMINAL_STATUSES.contains(&status.as_str()),
                "case {case:?}: expected a terminal execution status, got {record}"
            );
            assert_eq!(
                status, COMPLETE,
                "case {case:?}: a run that produced its results is complete, got {record}"
            );
        }

        // The id each record carries is a handle on THAT firing's results: every firing read
        // the ERROR events of its own window, and nothing else.
        for query_id in &query_ids {
            let results = logs.ok(RESULTS, &json!({"queryId": query_id})).await;
            assert_eq!(
                results["status"].as_str(),
                Some(COMPLETE),
                "case {case:?}: the firing under {query_id} has run, got {results}"
            );
            let rows = results["results"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: the results are rows, got {results}"))
                .clone();
            assert_eq!(
                rows.len(),
                SELECTED_ROWS,
                "case {case:?}: expected the {SELECTED_ROWS} ERROR events of the window the \
                 firing under {query_id} read, got {rows:?}"
            );
            let messages: Vec<String> = rows
                .iter()
                .flat_map(|row| row.as_array().cloned().unwrap_or_default())
                .filter(|field| field["field"].as_str() == Some("@message"))
                .map(|field| field["value"].as_str().unwrap_or_default().to_string())
                .collect();
            for expected_message in MESSAGES.iter().filter(|message| message.contains("ERROR")) {
                assert!(
                    messages.contains(&expected_message.to_string()),
                    "case {case:?}: expected the rows of the firing under {query_id} to hold \
                     {expected_message:?}, got {messages:?}"
                );
            }
        }

        // Reading the history runs nothing again: every firing the first read reported is still
        // reported, under the same query id and at the same instant.
        let again = history(&logs, name).await;
        let identify = |records: &[Value]| -> Vec<(String, i64)> {
            records
                .iter()
                .map(|record| {
                    (
                        string_member(case, record, "queryId"),
                        triggered_secs(case, record),
                    )
                })
                .collect()
        };
        let before = identify(&found);
        let after = identify(&again);
        for firing in &before {
            assert!(
                after.contains(firing),
                "case {case:?}: expected a second read to report the firing {firing:?} it had \
                 already recorded, got {after:?}"
            );
        }
    }
}
