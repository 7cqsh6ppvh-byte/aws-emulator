// SPDX-License-Identifier: CC0-1.0

//! The QUERY PLAN a session on a cluster's endpoint reads with `EXPLAIN`.
//!
//! The rule under test: **`EXPLAIN` answers the plan of the statement it names
//! without running it — ONE text column, `QUERY PLAN`, whose rows are the plan's
//! nodes in the warehouse's own vocabulary — and every join node says how the
//! rows it needs are MOVED between the slices the relations are spread over,
//! which follows the distribution the relations were declared with and the
//! equality the statement relates them by.** A join of two relations
//! distributed on the columns it equates needs no movement (`DS_DIST_NONE`); one
//! whose inner relation is spread by anything else has a copy of that relation
//! broadcast (`DS_BCAST_INNER`); and one whose inner relation every node already
//! holds in whole needs none either (`DS_DIST_ALL_NONE`).
//!
//! Sources: the Amazon Redshift *EXPLAIN* reference — "shows the execution plan
//! for a query statement without running the query", whose output is the single
//! column `QUERY PLAN` and whose "data redistribution" section names
//! `DS_BCAST_INNER`, `DS_DIST_NONE`, `DS_DIST_ALL_NONE`, `DS_DIST_INNER` and
//! `DS_DIST_BOTH` — and the *CREATE TABLE* reference for `DISTSTYLE`/`DISTKEY`.
//!
//! The rows differ along what the rule generalises over: which distribution each
//! side of the join declares, whether the statement equates the distribution
//! columns or other ones, and whether the statement joins anything at all.

use service_com_amazonaws_redshift_redshiftserviceversion20121201::state;

use crate::cluster_engine_endpoint::{
    available_cluster, endpoint_of, postgres_login, PostgresSession, Rows, Transport,
    MASTER_PASSWORD, MASTER_USER,
};
use crate::cluster_lifecycle::Emulator;

/// The PostgreSQL type OID of `text`, which is the type a plan's rows carry.
///
/// Source: PostgreSQL's `pg_type` — `text` is OID 25. A client reads the plan as
/// lines of text, so a plan answered under any other type is one it cannot read.
const TEXT_OID: i32 = 25;

/// Run one statement on `session`, which must be served.
async fn run(session: &mut PostgresSession, case: &str, sql: &str) -> Rows {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("case {case}: {sql} must run, got {refusal:?}"))
}

/// The plan `sql` is answered with, as one block of text — which is what a
/// client that reads the rows of `QUERY PLAN` has.
async fn plan_of(session: &mut PostgresSession, case: &str, sql: &str) -> String {
    let answered = run(session, case, &format!("EXPLAIN {sql}")).await;
    assert_eq!(
        answered.columns,
        vec!["QUERY PLAN".to_string()],
        "case {case}: expected the plan under the one column EXPLAIN answers, got {:?}",
        answered.columns
    );
    assert_eq!(
        answered.column_types,
        vec![TEXT_OID],
        "case {case}: expected the plan's column to be text, got {:?}",
        answered.column_types
    );
    assert!(
        !answered.rows.is_empty(),
        "case {case}: expected the plan to carry at least one node, got {answered:?}"
    );
    answered
        .rows
        .iter()
        .map(|row| {
            row.first()
                .and_then(Option::as_deref)
                .unwrap_or_else(|| panic!("case {case}: a plan row carries a line"))
                .to_string()
        })
        .collect::<Vec<String>>()
        .join("\n")
}

/// One row: how the two relations of a join are declared, and how the rows of
/// that join must move.
struct Row {
    case: &'static str,
    /// The DISTSTYLE/DISTKEY clause of the relation the join reads first.
    outer_storage: &'static str,
    /// The same for the relation it joins to it.
    inner_storage: &'static str,
    /// The columns the join equates, as `(outer, inner)`.
    on: (&'static str, &'static str),
    /// The redistribution the plan must report, and the ones it must not.
    expected: &'static str,
    rejected: &'static [&'static str],
}

/// The join cases: the distribution styles `CREATE TABLE` publishes, equated on
/// the distribution column and on another one.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "both relations distributed on the column the join equates",
            outer_storage: "DISTSTYLE KEY DISTKEY(dkey)",
            inner_storage: "DISTSTYLE KEY DISTKEY(dkey)",
            on: ("dkey", "dkey"),
            expected: "DS_DIST_NONE",
            rejected: &["DS_BCAST_INNER", "DS_DIST_ALL_NONE"],
        },
        Row {
            case: "the inner relation spread evenly, by nothing the join equates",
            outer_storage: "DISTSTYLE KEY DISTKEY(dkey)",
            inner_storage: "DISTSTYLE EVEN",
            on: ("dkey", "dkey"),
            expected: "DS_BCAST_INNER",
            rejected: &["DS_DIST_NONE"],
        },
        Row {
            case: "every node holding the whole inner relation",
            outer_storage: "DISTSTYLE KEY DISTKEY(dkey)",
            inner_storage: "DISTSTYLE ALL",
            on: ("dkey", "dkey"),
            expected: "DS_DIST_ALL_NONE",
            rejected: &["DS_BCAST_INNER"],
        },
        Row {
            case: "both distributed on a key, equated on another column",
            outer_storage: "DISTSTYLE KEY DISTKEY(dkey)",
            inner_storage: "DISTSTYLE KEY DISTKEY(other)",
            on: ("dkey", "dkey"),
            expected: "DS_BCAST_INNER",
            rejected: &["DS_DIST_NONE"],
        },
        Row {
            case: "the outer relation held on every node",
            outer_storage: "DISTSTYLE ALL",
            inner_storage: "DISTSTYLE EVEN",
            on: ("dkey", "dkey"),
            expected: "DS_DIST_ALL_INNER",
            rejected: &["DS_DIST_NONE", "DS_BCAST_INNER"],
        },
    ]
}

/// RULE: the redistribution a join's plan reports follows the distribution the
/// two relations declared and the equality the statement relates them by.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_joins_plan_reports_how_its_rows_move() {
    let emulator = Emulator::new();
    let described = available_cluster(&emulator, "plan-joins", &[("ClusterType", "single-node")])
        .await;
    let (address, port) = endpoint_of("plans", &described);
    let mut session = postgres_login(
        "plans",
        &emulator,
        &address,
        port,
        Transport::Plaintext,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(state::DEFAULT_DB_NAME),
    )
    .await
    .unwrap_or_else(|refusal| panic!("case plans: expected a session, got {refusal:?}"));

    for (at, row) in rows().iter().enumerate() {
        let case = row.case;
        let (outer, inner) = (format!("outer_{at}"), format!("inner_{at}"));
        for (relation, storage) in [
            (&outer, row.outer_storage),
            (&inner, row.inner_storage),
        ] {
            run(
                &mut session,
                case,
                &format!(
                    "CREATE TABLE {relation} (id INT NOT NULL, dkey INT NOT NULL, \
                     other INT NOT NULL, label VARCHAR(16)) {storage}"
                ),
            )
            .await;
            run(
                &mut session,
                case,
                &format!("INSERT INTO {relation} VALUES (1, 7, 9, 'row')"),
            )
            .await;
        }
        let plan = plan_of(
            &mut session,
            case,
            &format!(
                "SELECT {outer}.label, {inner}.label FROM {outer} JOIN {inner} \
                 ON {outer}.{} = {inner}.{}",
                row.on.0, row.on.1
            ),
        )
        .await;
        assert!(
            plan.contains(row.expected),
            "case {case}: expected the plan to report {}, got\n{plan}",
            row.expected
        );
        for rejected in row.rejected {
            assert!(
                !plan.contains(rejected),
                "case {case}: expected the plan NOT to report {rejected}, got\n{plan}"
            );
        }
        // The plan names both relations and the equality the join is keyed on,
        // and the inner relation is the hashed side.
        for named in [outer.as_str(), inner.as_str(), "XN Hash Join", "XN Hash"] {
            assert!(
                plan.contains(named),
                "case {case}: expected the plan to name {named}, got\n{plan}"
            );
        }
        assert!(
            plan.contains(&format!("Hash Cond: ({outer}.{} = {inner}.{})", row.on.0, row.on.1)),
            "case {case}: expected the plan to carry the condition the join is keyed on, got\n\
             {plan}"
        );
    }
}

/// RULE: a statement that joins nothing is planned as the scan it is, a
/// statement that orders its rows carries the node that orders them, and a
/// statement that reads no relation at all is planned without a scan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_statement_without_a_join_is_planned_as_what_it_reads() {
    let emulator = Emulator::new();
    let described = available_cluster(&emulator, "plan-scans", &[("ClusterType", "single-node")])
        .await;
    let (address, port) = endpoint_of("scans", &described);
    let mut session = postgres_login(
        "scans",
        &emulator,
        &address,
        port,
        Transport::Plaintext,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(state::DEFAULT_DB_NAME),
    )
    .await
    .unwrap_or_else(|refusal| panic!("case scans: expected a session, got {refusal:?}"));
    run(
        &mut session,
        "scans",
        "CREATE TABLE sales (id INT NOT NULL, amount INT NOT NULL) DISTSTYLE EVEN",
    )
    .await;
    run(&mut session, "scans", "INSERT INTO sales VALUES (1, 10)").await;

    // (case, the statement, what its plan must name, what it must not)
    let cases: Vec<(&str, &str, Vec<&str>, Vec<&str>)> = vec![
        (
            "a scan of one relation",
            "SELECT id FROM sales",
            vec!["XN Seq Scan on sales"],
            vec!["XN Hash Join", "DS_"],
        ),
        (
            "a scan whose rows are ordered",
            "SELECT id FROM sales ORDER BY amount",
            vec!["XN Sort", "XN Seq Scan on sales"],
            vec!["XN Hash Join"],
        ),
        (
            "a statement that reads no relation",
            "SELECT 1",
            vec!["XN Result"],
            vec!["XN Seq Scan"],
        ),
    ];
    for (case, sql, named, rejected) in cases {
        let plan = plan_of(&mut session, case, sql).await;
        for expected in named {
            assert!(
                plan.contains(expected),
                "case {case}: expected the plan to name {expected}, got\n{plan}"
            );
        }
        for unwanted in rejected {
            assert!(
                !plan.contains(unwanted),
                "case {case}: expected the plan NOT to name {unwanted}, got\n{plan}"
            );
        }
    }
}

/// RULE: `EXPLAIN` runs nothing — the statement it named leaves the database
/// exactly as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explaining_a_statement_runs_none_of_it() {
    let emulator = Emulator::new();
    let described = available_cluster(&emulator, "plan-dry", &[("ClusterType", "single-node")])
        .await;
    let (address, port) = endpoint_of("dry", &described);
    let mut session = postgres_login(
        "dry",
        &emulator,
        &address,
        port,
        Transport::Plaintext,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(state::DEFAULT_DB_NAME),
    )
    .await
    .unwrap_or_else(|refusal| panic!("case dry: expected a session, got {refusal:?}"));
    run(
        &mut session,
        "dry",
        "CREATE TABLE ledger (id INT NOT NULL, amount INT NOT NULL)",
    )
    .await;
    run(&mut session, "dry", "INSERT INTO ledger VALUES (1, 10)").await;

    for (case, sql, node) in [
        ("an insert", "INSERT INTO ledger VALUES (2, 20)", "XN Insert"),
        ("a delete", "DELETE FROM ledger", "XN Delete"),
        (
            "an update",
            "UPDATE ledger SET amount = 99 WHERE id = 1",
            "XN Update",
        ),
    ] {
        let plan = plan_of(&mut session, case, sql).await;
        assert!(
            plan.contains(node),
            "case {case}: expected the plan to report {node}, got\n{plan}"
        );
        let counted = run(&mut session, case, "SELECT COUNT(*) FROM ledger").await;
        assert_eq!(
            counted.rows.first().and_then(|row| row.first().cloned()),
            Some(Some("1".to_string())),
            "case {case}: expected the one row the insert wrote to be untouched, got {counted:?}"
        );
        let amounts = run(&mut session, case, "SELECT amount FROM ledger").await;
        assert_eq!(
            amounts.rows.first().and_then(|row| row.first().cloned()),
            Some(Some("10".to_string())),
            "case {case}: expected the row to be exactly as it was, got {amounts:?}"
        );
    }
}
