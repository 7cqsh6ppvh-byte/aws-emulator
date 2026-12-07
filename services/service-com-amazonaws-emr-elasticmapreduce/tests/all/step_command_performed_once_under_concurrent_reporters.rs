// SPDX-License-Identifier: CC0-1.0

//! How many times a step's command is PERFORMED when several callers report the same cluster at
//! once, end to end over the wire.
//!
//! THE RULE: a step's command is performed exactly ONCE, however many callers report the step or
//! its cluster and however they interleave — the effects the command's work leaves (the rows its
//! statement writes under a catalog table's registered location) are real writes on the object
//! store, so applying them a second time is not what the command line asked for. A reporting
//! operation may only apply the work the clock had already made due, and that work is owed once.
//!
//! The rows span what the rule generalises over: the form of the statement whose effect is a write
//! (an insert into a location that holds nothing, an insert that appends beside rows already
//! there, and an `INSERT OVERWRITE` that replaces them), each driven to its terminal state by
//! SEVERAL overlapping reporters of the same cluster rather than by one poller.
//!
//! Every call goes through the shared pairing's `dispatch` — Amazon EMR, the Glue Data Catalog and
//! Amazon S3 over one engine (`crate::glue_metastore_steps::Pairing`) — and the effects are read
//! back through Amazon S3's own surface with the catalog helpers that suite already owns
//! (`crate::glue_catalog_table_writes`), so what this suite asserts is the state the work really
//! left.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

// The database, the bucket and the readers of a catalog table's data already exist beside this
// suite, for the same tables: this one registers its own tables through those rather than a
// second copy of the catalog and object-store plumbing.
use crate::glue_catalog_table_writes::{
    put_object, register_database, register_table, rows_under, DATABASE,
};
use crate::glue_metastore_steps::{sql_step, Pairing};
use crate::job_flow_lifecycle::at;

/// The columns every table below declares, in declaration order.
const COLUMNS: &[(&str, &str)] = &[("id", "int"), ("label", "string")];

/// How long the poll below keeps asking for the steps to settle. Generous: the condition is
/// POLLED, so a budget that is never spent costs nothing, and a loaded host has room.
const SETTLE_BUDGET: Duration = Duration::from_secs(120);

/// How long the poll waits between rounds.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The step states a step never leaves again (`com.amazonaws.emr#StepState`).
const TERMINAL_STATES: [&str; 4] = ["COMPLETED", "CANCELLED", "FAILED", "INTERRUPTED"];

/// One row: the table the statement writes into, what that location already holds, the statement
/// a step submits, and the records the location must hold once — exactly once — afterwards.
struct Row {
    case: &'static str,
    table: &'static str,
    seeded: Option<&'static str>,
    statement: String,
    held: &'static [&'static str],
}

/// The state one `DescribeStep` reports for a step.
async fn described_state(pairing: &Pairing, cluster_id: &str, step_id: &str) -> String {
    let out = pairing
        .emr(
            "DescribeStep",
            json!({ "ClusterId": cluster_id, "StepId": step_id }),
        )
        .await;
    at(&out, &["Step", "Status", "State"])
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// One `ListSteps` of the cluster — another reporter of the same steps, which resolves the same
/// owed work.
async fn listed_states(pairing: &Pairing, cluster_id: &str) -> Vec<String> {
    let out = pairing
        .emr("ListSteps", json!({ "ClusterId": cluster_id }))
        .await;
    out["Steps"]
        .as_array()
        .map(|steps| {
            steps
                .iter()
                .map(|step| {
                    at(step, &["Status", "State"])
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One `DescribeCluster` — a reporter of the cluster rather than of a step, which resolves the
/// same owed work too.
async fn described_cluster(pairing: &Pairing, cluster_id: &str) -> String {
    let out = pairing
        .emr("DescribeCluster", json!({ "ClusterId": cluster_id }))
        .await;
    at(&out, &["Cluster", "Status", "State"])
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The records one table's location holds, sorted — the comparison is about the records rather
/// than about which object a writer put them in.
fn expected_records(row: &Row) -> Vec<String> {
    let mut expected: Vec<String> = row.held.iter().map(|held| (*held).to_string()).collect();
    expected.sort();
    expected
}

#[tokio::test]
async fn a_steps_command_is_performed_once_however_many_callers_report_it() {
    let pairing = Pairing::new();
    register_database(&pairing).await;

    let rows: Vec<Row> = vec![
        Row {
            case: "an insert into a location that holds nothing",
            table: "once_values",
            seeded: None,
            statement: format!("INSERT INTO {DATABASE}.once_values VALUES (1, 'alpha')"),
            held: &["1,alpha"],
        },
        Row {
            case: "an insert appended beside the rows already there",
            table: "once_append",
            seeded: Some("1,alpha\n"),
            statement: format!("INSERT INTO {DATABASE}.once_append VALUES (2, 'beta')"),
            held: &["1,alpha", "2,beta"],
        },
        Row {
            case: "an overwrite, which replaces the data that was there",
            table: "once_overwrite",
            seeded: Some("1,alpha\n2,beta\n"),
            statement: format!(
                "INSERT OVERWRITE TABLE {DATABASE}.once_overwrite VALUES (9, 'omega')"
            ),
            held: &["9,omega"],
        },
    ];

    for row in &rows {
        register_table(&pairing, row.table, COLUMNS).await;
        if let Some(seeded) = row.seeded {
            put_object(&pairing, &format!("{}/000000_0", row.table), seeded).await;
        }
    }

    let cluster_id = pairing.glue_metastore_cluster("performed once", 25).await;
    let steps: Vec<Value> = rows
        .iter()
        .map(|row| sql_step(row.case, "spark-sql", &row.statement))
        .collect();
    let step_ids = pairing.add_steps(&cluster_id, steps).await;

    // SEVERAL reporters of the same cluster at once, every round: each reads what the cluster
    // owes and resolves it, so one caller's read of the queue overlaps another caller's
    // performance of the very command it read. That is the interleaving the rule is about, and
    // the round repeats until every step is terminal.
    let deadline = Instant::now() + SETTLE_BUDGET;
    loop {
        let (first, second, third, listed, listed_again, cluster) = tokio::join!(
            described_state(&pairing, &cluster_id, &step_ids[0]),
            described_state(&pairing, &cluster_id, &step_ids[1]),
            described_state(&pairing, &cluster_id, &step_ids[2]),
            listed_states(&pairing, &cluster_id),
            listed_states(&pairing, &cluster_id),
            described_cluster(&pairing, &cluster_id),
        );
        let states = [first, second, third];
        if states
            .iter()
            .all(|state| TERMINAL_STATES.contains(&state.as_str()))
        {
            for (row, state) in rows.iter().zip(&states) {
                assert_eq!(
                    state, "COMPLETED",
                    "case {:?}: the statement was performed, so the step completed, got \
                     {state:?} (listing {listed:?} / {listed_again:?}, cluster {cluster:?})",
                    row.case
                );
            }
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the steps must reach a terminal state, last saw {states:?} (listing {listed:?} / \
             {listed_again:?}, cluster {cluster:?})"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // What the overlapping reporters left behind: each statement's rows, ONCE. A command
    // performed twice would show its records twice over under the table's location.
    for row in &rows {
        let held = rows_under(&pairing, row.case, row.table).await;
        let expected = expected_records(row);
        assert_eq!(
            held, expected,
            "case {:?}: the command's effects are applied once, so the location holds \
             {expected:?}, got {held:?}",
            row.case
        );
    }

    // And they stay applied once when the settled steps are reported again: a step that has
    // been answered for is owed no further performance.
    for step_id in &step_ids {
        described_state(&pairing, &cluster_id, step_id).await;
    }
    listed_states(&pairing, &cluster_id).await;
    for row in &rows {
        let held = rows_under(&pairing, row.case, row.table).await;
        let expected = expected_records(row);
        assert_eq!(
            held, expected,
            "case {:?}: reporting a settled step performs nothing again, so the location still \
             holds {expected:?}, got {held:?}",
            row.case
        );
    }
}
