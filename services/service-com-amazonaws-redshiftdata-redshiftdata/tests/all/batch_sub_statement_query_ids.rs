// SPDX-License-Identifier: CC0-1.0

//! The WAREHOUSE query identifier each statement of a batch submission reports,
//! driven over the wire: every call below is a real `POST /` with
//! `X-Amz-Target: RedshiftData.<Operation>` dispatched through the router.
//!
//! The rule under test: a statement the warehouse really ran as a query reports
//! the identifier that warehouse's own query log holds that query under, so
//! `RedshiftQueryId` and the `query` column of the cluster's query views name one
//! query — whether the statement was submitted on its own or as one statement of a
//! batch. The modelled default 0 is the absent marker, for a statement the
//! warehouse recorded no query for: one that never ran, and a batch submission
//! itself, which is not a query.
//!
//! Asserted over a TABLE of batches that differ in how many statements they
//! submit, what kind of statement each one is (session setting, DDL, DML, read)
//! and whether every statement ran.

use serde_json::{json, Value};

use super::emulator::{id_of, list, number, wait_for_terminal, Emulator};

/// One batch submission, and which of its statements the warehouse ran a query
/// for.
struct BatchCase {
    label: &'static str,
    /// How the batch's statements are committed, as `ExecutionMode` spells it.
    mode: &'static str,
    sqls: &'static [&'static str],
    /// Per submitted statement, whether the warehouse ran it as a query: false
    /// for a statement the batch never reached.
    ran: &'static [bool],
}

/// The batches: a single statement, a session setting followed by the read it
/// labels, DDL and DML and a read together, and a batch stopped by a failure so
/// its last statement never ran.
const CASES: &[BatchCase] = &[
    BatchCase {
        label: "one statement",
        mode: "AUTO_COMMIT",
        sqls: &["SELECT 1 AS lone_read"],
        ran: &[true],
    },
    BatchCase {
        label: "a session setting and the read it labels",
        mode: "AUTO_COMMIT",
        sqls: &["SET query_group TO 'sub_statement_ids'", "SELECT 2 AS labelled_read"],
        ran: &[true, true],
    },
    BatchCase {
        label: "DDL, DML and a read",
        mode: "TRANSACTION",
        sqls: &[
            "CREATE TABLE sub_ids (n INTEGER)",
            "INSERT INTO sub_ids (n) VALUES (1), (2)",
            "SELECT n FROM sub_ids ORDER BY n",
        ],
        ran: &[true, true, true],
    },
    BatchCase {
        label: "a failure stops the batch before its last statement",
        mode: "TRANSACTION",
        sqls: &[
            "SELECT 3 AS read_before_failure",
            "SELECT n FROM nowhere",
            "SELECT 4 AS never_reached",
        ],
        ran: &[true, true, false],
    },
];

/// Every statement of a batch that the warehouse ran reports the id of its OWN
/// query in the cluster's query log, and the ids of one batch's statements are
/// distinct from each other and from the id of the same SQL submitted on its own.
#[tokio::test]
async fn each_statement_of_a_batch_reports_the_query_the_warehouse_logged_for_it() {
    for case in CASES {
        let emulator = Emulator::new();
        let submitted = emulator
            .batch_and_wait(&json!({
                "ClusterIdentifier": "my-cluster",
                "Database": "dev",
                "DbUser": "awsuser",
                "ExecutionMode": case.mode,
                "Sqls": case.sqls,
            }))
            .await;
        let batch_id = id_of(&submitted);
        let described = wait_for_terminal(&emulator, case.label, &batch_id).await;

        // A batch is not itself a query, so it reports the absent marker.
        assert_eq!(
            number(&described, "RedshiftQueryId"),
            0,
            "case {}: a batch is not itself a query, so no query id names it, got {described}",
            case.label
        );

        let subs = list(&described, "SubStatements");
        assert_eq!(
            subs.len(),
            case.sqls.len(),
            "case {}: one SubStatements entry per submitted statement, got {described}",
            case.label
        );

        // What the cluster's own query log holds, read AFTER the batch ran: the
        // query id of each logged statement and the text it logged for it.
        let logged = logged_queries(&emulator).await;
        let wlm = wlm_queries(&emulator).await;

        let mut reported: Vec<i64> = Vec::new();
        for (index, sub) in subs.iter().enumerate() {
            let position = index + 1;
            let query_id = number(sub, "RedshiftQueryId");
            if !case.ran[index] {
                assert_eq!(
                    query_id, 0,
                    "case {}: statement {position} never ran, so the warehouse recorded no query \
                     for it, got {sub}",
                    case.label
                );
                continue;
            }
            assert!(
                query_id > 0,
                "case {}: statement {position} ran as a query, so it reports the id the \
                 warehouse gave it, got {sub}",
                case.label
            );
            let text = logged.iter().find_map(|(logged_id, text)| {
                (*logged_id == query_id).then(|| text.clone())
            });
            assert_eq!(
                text.as_deref(),
                Some(case.sqls[index]),
                "case {}: statement {position} reports query id {query_id}, which the query log \
                 must hold its own text under, got {logged:?}",
                case.label
            );
            assert!(
                wlm.contains(&query_id),
                "case {}: statement {position}'s query id {query_id} must name a row of the \
                 workload-management query log, got {wlm:?}",
                case.label
            );
            reported.push(query_id);
        }

        // The ids of one batch's statements are each a query of their own.
        let mut distinct = reported.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(
            distinct.len(),
            reported.len(),
            "case {}: each statement of a batch ran as its own query, got {reported:?}",
            case.label
        );

        // And none of them is the id of the same SQL submitted on its own: two
        // submissions of one text are two queries of the cluster.
        let standalone = emulator
            .execute_and_wait(&json!({
                "ClusterIdentifier": "my-cluster",
                "Database": "dev",
                "DbUser": "awsuser",
                "Sql": case.sqls[0],
            }))
            .await;
        let standalone = wait_for_terminal(&emulator, case.label, &id_of(&standalone)).await;
        let standalone_id = number(&standalone, "RedshiftQueryId");
        assert!(
            standalone_id > 0 && !reported.contains(&standalone_id),
            "case {}: the same SQL submitted on its own is another query of the cluster, got \
             {standalone_id} against the batch's {reported:?}",
            case.label
        );
    }
}

/// The `(query, querytxt)` pairs the cluster's query log holds, read through the
/// Data API like any other query.
async fn logged_queries(emulator: &Emulator) -> Vec<(i64, String)> {
    records(
        emulator,
        "SELECT query, querytxt FROM stl_query WHERE querytxt NOT LIKE '%stl_query%' ORDER BY \
         query",
    )
    .await
    .iter()
    .filter_map(|row| {
        let id = row.get(0)?["longValue"].as_i64()?;
        let text = row.get(1)?["stringValue"].as_str()?.to_string();
        Some((id, text))
    })
    .collect()
}

/// The query ids the workload-management query log holds a row for.
async fn wlm_queries(emulator: &Emulator) -> Vec<i64> {
    records(
        emulator,
        "SELECT query FROM stl_wlm_query ORDER BY query",
    )
    .await
    .iter()
    .filter_map(|row| row.get(0)?["longValue"].as_i64())
    .collect()
}

/// Run `sql` and answer the rows it returned.
async fn records(emulator: &Emulator, sql: &str) -> Vec<Value> {
    let id = emulator.run(sql).await;
    let fetched = emulator
        .ok("GetStatementResult", &json!({"Id": id}))
        .await;
    list(&fetched, "Records")
}
