// SPDX-License-Identifier: CC0-1.0

//! What a caller's `WaitTimeSeconds` decides for a READ of one statement, driven
//! over the wire through the shared harness in [`super::emulator`]: every call
//! below is a real `POST /` with `X-Amz-Target: RedshiftData.<Operation>`, so
//! what is asserted is the emulator's HTTP behaviour and not a handler's return
//! value.
//!
//! The rule under test: every operation that reads ONE statement by `Id` carries
//! `WaitTimeSeconds` and is held to it — "the number of seconds to wait for the
//! SQL statement to complete execution before returning the description" for
//! `DescribeStatement`, and "... before returning the result" for
//! `GetStatementResult` and `GetStatementResultV2`
//! (`smithy_query(query="doc",shape="DescribeStatementRequest",member="WaitTimeSeconds")`).
//! So a read that names a wait is answered as soon as the statement it addressed
//! has stopped running, which is what lets a client read an outcome, or a
//! statement's rows, in ONE call instead of polling for it; and the wait bounds
//! that RESPONSE and nothing else — a read that names none is answered from the
//! record as it stands, and a read whose wait runs out is answered with what the
//! statement has reached by then.
//!
//! It is asserted over a TABLE rather than one case: the rows differ along the
//! operation that reads (the description, and the two result readers, which serve
//! the two formats a statement's rows are read in) and along the patience the
//! read asks for (none at all, the shortest the model admits, the longest it
//! admits). Whether the statement can run at all is what this suite drives
//! rather than how fast the host is: the turn on its database is held by the
//! test, so a statement that must not have stopped yet certainly has not
//! ([`Emulator::hold_turn`]).

use serde_json::{json, Value};

use super::emulator::{
    error_code, id_of, list, number, timestamp, Emulator, LONGEST_MODELLED_WAIT_SECONDS,
    SHORTEST_MODELLED_WAIT_SECONDS,
};

/// The cluster every statement below is submitted against.
const CLUSTER: &str = "my-cluster";

/// How many rows the statement below generates and counts: real work in the
/// engine, so the statement is running when the read that waits for it is made,
/// and far inside the engine's own execution bound, so what the waited read
/// reports is the statement's completion and never a bound that stopped it.
const COUNTED_ROWS: i64 = 200_000;

/// A statement that does that work and produces a result set: it counts the rows
/// it generates itself, so the statement's cost is in the engine rather than in
/// a clock.
fn counting_sql() -> String {
    format!(
        "WITH RECURSIVE counter(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM counter WHERE x < \
         {COUNTED_ROWS}) SELECT count(*) AS counted FROM counter"
    )
}

/// One reader of a statement: the operation, and the `ResultFormat` a statement
/// has to be submitted with for that reader to serve it.
struct Reader {
    /// The operation that reads one statement by `Id`.
    operation: &'static str,
    /// The `ResultFormat` the submit names, or `None` for the documented JSON
    /// default.
    format: Option<&'static str>,
    /// The database this reader's statement is submitted against, so each row
    /// holds the turn on a queue of its own.
    database: &'static str,
}

/// Every operation whose input models `WaitTimeSeconds` and addresses ONE
/// statement. Source: `smithy_query(query="operation",operation="<Operation>")`
/// -> member `WaitTimeSeconds` under `input`, which `DescribeStatement`,
/// `GetStatementResult` and `GetStatementResultV2` all carry. The two submit
/// operations carry it too and are asserted by [`super::caller_patience`] and
/// [`super::statement_wait`].
const READERS: &[Reader] = &[
    Reader {
        operation: "DescribeStatement",
        format: None,
        database: "readwait0",
    },
    Reader {
        operation: "GetStatementResult",
        format: None,
        database: "readwait1",
    },
    Reader {
        operation: "GetStatementResultV2",
        format: Some("CSV"),
        database: "readwait2",
    },
];

/// Read `id` through `reader`, with the patience `wait` asks for.
async fn read(emulator: &Emulator, reader: &Reader, id: &str, wait: Option<i32>) -> (u16, Value) {
    let mut request = json!({"Id": id});
    if let Some(wait) = wait {
        request["WaitTimeSeconds"] = json!(wait);
    }
    emulator.call(reader.operation, &request).await
}

/// Assert that `answer` is what `reader` says about a statement that has NOT
/// stopped running: the description reports a non-terminal status and no outcome,
/// and a result read is refused because the statement has no result to read yet.
fn assert_still_running(reader: &Reader, case: &str, answer: &(u16, Value)) {
    let (status, body) = answer;
    if reader.operation == "DescribeStatement" {
        assert_eq!(
            *status, 200,
            "case {case}: {} must report the running statement, got {status} {body}",
            reader.operation
        );
        let reported = body["Status"].as_str().unwrap_or_default();
        assert!(
            ["SUBMITTED", "PICKED", "STARTED"].contains(&reported),
            "case {case}: a statement that cannot have stopped must report a non-terminal \
             status, got {body}"
        );
        assert_eq!(
            number(body, "Duration"),
            0,
            "case {case}: a statement still running has run for no reported time, got {body}"
        );
        assert!(
            body.get("HasResultSet").is_none(),
            "case {case}: whether a running statement has a result set is not known yet, got \
             {body}"
        );
        return;
    }
    assert_eq!(
        *status, 400,
        "case {case}: {} must refuse a statement with no result to read, got {status} {body}",
        reader.operation
    );
    assert_eq!(
        error_code(body),
        "ResourceNotFoundException",
        "case {case}: a result that does not exist is the missing-result refusal, got {body}"
    );
    assert_eq!(
        body["Message"].as_str(),
        Some("Query does not have result. Please check query status with DescribeStatement."),
        "case {case}: expected the service's fixed missing-result wording, got {body}"
    );
}

/// Assert that `answer` is what `reader` says about the statement once it has
/// stopped: the description reports the terminal status and the outcome, and a
/// result read serves the single counted row.
fn assert_stopped(reader: &Reader, case: &str, answer: &(u16, Value)) {
    let (status, body) = answer;
    assert_eq!(
        *status, 200,
        "case {case}: {} must serve the stopped statement, got {status} {body}",
        reader.operation
    );
    match reader.operation {
        "DescribeStatement" => {
            assert_eq!(
                body["Status"], "FINISHED",
                "case {case}: the statement ran to completion, got {body}"
            );
            assert!(
                number(body, "Duration") > 0,
                "case {case}: a statement that ran reports the time it ran for, got {body}"
            );
            assert_eq!(
                number(body, "ResultRows"),
                1,
                "case {case}: the count is one row, got {body}"
            );
        }
        "GetStatementResult" => {
            assert_eq!(
                body["Records"],
                json!([[{"longValue": COUNTED_ROWS}]]),
                "case {case}: the read must serve the {COUNTED_ROWS} rows the statement \
                 counted, got {body}"
            );
            assert_eq!(
                number(body, "TotalNumRows"),
                1,
                "case {case}: the count is one row, got {body}"
            );
        }
        _ => {
            assert_eq!(
                body["Records"],
                json!([{"CSVRecords": format!("counted\r\n{COUNTED_ROWS}\r\n")}]),
                "case {case}: the CSV form must carry the header and the counted row, got {body}"
            );
            assert_eq!(
                list(body, "Records").len(),
                1,
                "case {case}: the CSV form is one record, got {body}"
            );
        }
    }
}

/// Submit the counting statement for `reader` with NO wait, and answer its `Id`.
async fn submit(emulator: &Emulator, reader: &Reader) -> String {
    let mut request = json!({
        "ClusterIdentifier": CLUSTER,
        "Database": reader.database,
        "DbUser": "awsuser",
        "Sql": counting_sql(),
    });
    if let Some(format) = reader.format {
        request["ResultFormat"] = json!(format);
    }
    let submitted = emulator.ok("ExecuteStatement", &request).await;
    assert_eq!(
        submitted["Status"], "SUBMITTED",
        "case {}: a submit that asks for no wait answers with the submission as accepted, got \
         {submitted}",
        reader.operation
    );
    id_of(&submitted)
}

/// A read that names a wait is answered once the statement has stopped, and a
/// read that names none — or whose wait runs out while the statement still
/// cannot run — is answered from the record as it stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_read_that_names_a_wait_is_answered_once_the_statement_has_stopped() {
    let emulator = Emulator::new();

    for reader in READERS {
        let case = reader.operation;
        // The turn on this row's database, held by the test: the submissions of
        // one database run one at a time, so the statement below certainly has
        // not stopped while this guard is alive — whatever the host does.
        let held = emulator.hold_turn(CLUSTER, reader.database);
        let id = submit(&emulator, reader).await;

        // A read that asks for no wait at all is answered from the record as it
        // stands.
        let unwaited = read(&emulator, reader, &id, None).await;
        assert_still_running(reader, &format!("{case}, no wait"), &unwaited);

        // A read whose wait runs out while the statement still cannot run is
        // answered with the same thing: the wait bounds the response, and
        // nothing about it moves the statement.
        let expired = read(
            &emulator,
            reader,
            &id,
            Some(SHORTEST_MODELLED_WAIT_SECONDS),
        )
        .await;
        assert_still_running(
            reader,
            &format!("{case}, a wait of {SHORTEST_MODELLED_WAIT_SECONDS}s that runs out"),
            &expired,
        );

        // The statement may run from here, and it takes real time in the engine:
        // a read that names the longest wait the model admits is answered with
        // the statement's own outcome rather than with the status it is passing
        // through.
        drop(held);
        let waited = read(&emulator, reader, &id, Some(LONGEST_MODELLED_WAIT_SECONDS)).await;
        assert_stopped(
            reader,
            &format!("{case}, a wait of {LONGEST_MODELLED_WAIT_SECONDS}s"),
            &waited,
        );

        // And the record is unchanged by having been waited for: a read that
        // asks for no wait now answers with the same outcome.
        let after = read(&emulator, reader, &id, None).await;
        assert_stopped(reader, &format!("{case}, read again with no wait"), &after);
    }
}

/// How much of the gap between `CreatedAt` and `UpdatedAt` is rounding rather
/// than time: both are rendered as the modelled `Timestamp` at millisecond
/// resolution, so the lifetime read back can be up to a millisecond shorter than
/// the one the record kept. Two of them, so the bound below is never the thing
/// that fails.
const TIMESTAMP_RESOLUTION_SECONDS: f64 = 0.002;

/// `Duration` is the time the statement RAN, measured by the execution that ran
/// it: it is zero for a statement that has not run, and for one that has it is
/// positive and fits inside that statement's own lifetime — the span between the
/// `CreatedAt` the record was opened at and the `UpdatedAt` its execution
/// reported at. A number taken from anywhere but the executor — a constant, or
/// the time the request took — could not satisfy that for every statement.
///
/// Asserted over a TABLE whose rows differ along the work the statement does, by
/// three orders of magnitude: a statement that does none at all, and two that
/// generate and count rows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_duration_a_statement_reports_is_the_time_its_execution_measured() {
    let emulator = Emulator::new();
    let counted = |rows: i64| {
        format!(
            "WITH RECURSIVE counter(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM counter WHERE x \
             < {rows}) SELECT count(*) FROM counter"
        )
    };
    let rows = [
        ("a statement that does no work at all", "SELECT 1".to_string()),
        ("a statement counting a few hundred rows", counted(200)),
        (
            "a statement counting two hundred thousand rows",
            counted(COUNTED_ROWS),
        ),
    ];

    for (index, (case, sql)) in rows.into_iter().enumerate() {
        let database = format!("duration{index}");
        // While nothing may run, the statement has run for no time at all.
        let held = emulator.hold_turn(CLUSTER, &database);
        let submitted = emulator
            .ok(
                "ExecuteStatement",
                &json!({
                    "ClusterIdentifier": CLUSTER,
                    "Database": database,
                    "DbUser": "awsuser",
                    "Sql": sql,
                }),
            )
            .await;
        let id = id_of(&submitted);
        let queued = emulator.ok("DescribeStatement", &json!({"Id": &id})).await;
        assert_eq!(
            number(&queued, "Duration"),
            0,
            "case {case}: a statement that has not run reports no duration, got {queued}"
        );
        drop(held);

        let described = emulator
            .ok(
                "DescribeStatement",
                &json!({"Id": &id, "WaitTimeSeconds": LONGEST_MODELLED_WAIT_SECONDS}),
            )
            .await;
        assert_eq!(
            described["Status"], "FINISHED",
            "case {case}: the statement must have run, got {described}"
        );
        let duration_seconds = number(&described, "Duration") as f64 / 1e9;
        assert!(
            duration_seconds > 0.0,
            "case {case}: a statement that ran reports the time it ran for, got {described}"
        );
        let lifetime_seconds = timestamp(&described, "UpdatedAt") - timestamp(&described, "CreatedAt");
        assert!(
            duration_seconds <= lifetime_seconds + TIMESTAMP_RESOLUTION_SECONDS,
            "case {case}: a measured execution time fits inside the statement's own lifetime of \
             {lifetime_seconds}s, got {duration_seconds}s in {described}"
        );
    }
}
