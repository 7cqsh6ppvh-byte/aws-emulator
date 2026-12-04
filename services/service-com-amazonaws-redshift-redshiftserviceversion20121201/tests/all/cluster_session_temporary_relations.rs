// SPDX-License-Identifier: CC0-1.0

//! The TEMPORARY relations a session on a cluster's endpoint holds, over a real
//! socket.
//!
//! The rule under test: **a relation a session declares `TEMPORARY` takes rows
//! like any other relation of the database it is on — inside a transaction as
//! well as outside one — and what a committed transaction wrote to it is there
//! afterwards, while a rolled-back transaction leaves neither the relation nor
//! its rows.** A temporary relation belongs to the connection that made it, which
//! is why Amazon Redshift holds one in a schema of the session's own
//! (`pg_temp`); what it is NOT is a relation whose rows the database keeps no
//! account of, so a write to one is served rather than refused.
//!
//! Source: the Amazon Redshift `CREATE TABLE` reference — "TEMPORARY | TEMP:
//! keyword that creates a temporary table that is visible only within the
//! current session. The table is automatically dropped at the end of the session
//! in which it is created" — and the `pg_temp` search-path entry a session
//! qualifies its own temporary relations with.
//!
//! Every case drives a PostgreSQL session over a TCP connection to the endpoint
//! the control plane published, so what it exercises is the wire a stock driver
//! speaks: a driver out of autocommit opens a transaction of its own before the
//! first statement, which is the shape these rows cover.
//!
//! The rows differ along what the rule generalises over: the keyword the
//! declaration is spelled with, whether the relation is read by its bare name or
//! qualified with the session's own schema, and whether the transaction that
//! filled it commits or rolls back.

use service_com_amazonaws_redshift_redshiftserviceversion20121201::state;

use crate::cluster_engine_endpoint::{
    available_cluster, endpoint_of, postgres_login, PostgresSession, Transport, MASTER_PASSWORD,
    MASTER_USER,
};
use crate::cluster_lifecycle::Emulator;

/// One row: how the temporary relation is declared and how it is read back.
struct Row {
    case: &'static str,
    /// The relation's name, as the session declares it.
    relation: &'static str,
    /// The keyword the declaration is spelled with.
    keyword: &'static str,
    /// How a read of it names the relation: its bare name, or qualified with the
    /// session's own temporary schema.
    read_as: &'static str,
}

/// The rows: both spellings of the keyword, read by the bare name and through
/// the session's own schema qualifier.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "TEMP, read by its bare name",
            relation: "temp_short",
            keyword: "TEMP",
            read_as: "temp_short",
        },
        Row {
            case: "TEMPORARY, read by its bare name",
            relation: "temp_long",
            keyword: "TEMPORARY",
            read_as: "temp_long",
        },
        Row {
            case: "TEMP, read through the session's own schema",
            relation: "temp_qualified",
            keyword: "TEMP",
            read_as: "pg_temp.temp_qualified",
        },
    ]
}

/// Open a session on the cluster `identifier`'s published endpoint.
async fn session_on(emulator: &Emulator, case: &str, identifier: &str) -> PostgresSession {
    let described = emulator
        .call("DescribeClusters", &[("ClusterIdentifier", identifier)])
        .await;
    let (address, port) = endpoint_of(case, &described);
    postgres_login(
        case,
        emulator,
        &address,
        port,
        Transport::Plaintext,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(state::DEFAULT_DB_NAME),
    )
    .await
    .unwrap_or_else(|refusal| panic!("case {case}: expected a session, got {refusal:?}"))
}

/// RULE: a temporary relation declared inside a transaction takes rows, reads
/// them back inside that transaction, and keeps them once it commits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_temporary_relation_takes_rows_in_a_transaction_and_keeps_them_after_the_commit() {
    let emulator = Emulator::new();
    available_cluster(&emulator, "temp-relations", &[("ClusterType", "single-node")]).await;
    let mut session = session_on(&emulator, "a session on the endpoint", "temp-relations").await;

    for row in rows() {
        let case = row.case;
        // A driver out of autocommit opens the transaction itself, which is what
        // every statement below then runs inside.
        session
            .query("BEGIN")
            .await
            .unwrap_or_else(|refusal| panic!("case {case}: BEGIN must run, got {refusal:?}"));
        for statement in [
            format!(
                "CREATE {} TABLE {} (id INT, note VARCHAR(32))",
                row.keyword, row.relation
            ),
            format!("INSERT INTO {} VALUES (42, 'kept')", row.relation),
        ] {
            session.query(&statement).await.unwrap_or_else(|refusal| {
                panic!("case {case}: {statement} must run, got {refusal:?}")
            });
        }
        let inside = session
            .query(&format!("SELECT note FROM {} WHERE id = 42", row.read_as))
            .await
            .unwrap_or_else(|refusal| {
                panic!("case {case}: the read inside the transaction must run, got {refusal:?}")
            });
        assert_eq!(
            inside.only(),
            Some("kept"),
            "case {case}: expected the row the transaction wrote, got {inside:?}"
        );
        session
            .query("COMMIT")
            .await
            .unwrap_or_else(|refusal| panic!("case {case}: COMMIT must run, got {refusal:?}"));

        let after = session
            .query(&format!("SELECT note FROM {} WHERE id = 42", row.read_as))
            .await
            .unwrap_or_else(|refusal| {
                panic!("case {case}: the read after the commit must run, got {refusal:?}")
            });
        assert_eq!(
            after.only(),
            Some("kept"),
            "case {case}: expected the committed row to still be there, got {after:?}"
        );
        // A second row written OUTSIDE a transaction lands in the same relation,
        // so the relation is the session's own either way.
        session
            .query(&format!(
                "INSERT INTO {} VALUES (43, 'also-kept')",
                row.relation
            ))
            .await
            .unwrap_or_else(|refusal| {
                panic!("case {case}: the write outside a transaction must run, got {refusal:?}")
            });
        let counted = session
            .query(&format!("SELECT COUNT(*) FROM {}", row.read_as))
            .await
            .unwrap_or_else(|refusal| panic!("case {case}: the count must run, got {refusal:?}"));
        assert_eq!(
            counted.only(),
            Some("2"),
            "case {case}: expected both rows in the relation, got {counted:?}"
        );
    }
}

/// RULE: a transaction that declared a temporary relation and filled it leaves
/// neither behind when it rolls back — the relation is unknown to the next
/// statement, under the SQLSTATE the protocol names an undefined relation with.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rolled_back_transaction_leaves_no_temporary_relation() {
    let emulator = Emulator::new();
    available_cluster(&emulator, "temp-rollback", &[("ClusterType", "single-node")]).await;
    let mut session = session_on(&emulator, "a session on the endpoint", "temp-rollback").await;

    for (case, keyword) in [("TEMP", "TEMP"), ("TEMPORARY", "TEMPORARY")] {
        let relation = format!("rolled_back_{}", keyword.to_ascii_lowercase());
        session
            .query("BEGIN")
            .await
            .unwrap_or_else(|refusal| panic!("case {case}: BEGIN must run, got {refusal:?}"));
        for statement in [
            format!("CREATE {keyword} TABLE {relation} (id INT, note VARCHAR(32))"),
            format!("INSERT INTO {relation} VALUES (42, 'gone')"),
        ] {
            session.query(&statement).await.unwrap_or_else(|refusal| {
                panic!("case {case}: {statement} must run, got {refusal:?}")
            });
        }
        session
            .query("ROLLBACK")
            .await
            .unwrap_or_else(|refusal| panic!("case {case}: ROLLBACK must run, got {refusal:?}"));

        let refusal = session
            .query(&format!("SELECT note FROM {relation}"))
            .await
            .err()
            .unwrap_or_else(|| {
                panic!("case {case}: expected the rolled-back relation to be unknown")
            });
        assert_eq!(
            refusal.code, "42P01",
            "case {case}: expected the undefined-relation SQLSTATE, got {refusal:?}"
        );
    }
}

/// RULE: a temporary relation is the SESSION's and not part of the database's
/// catalogue — the warehouse's own column catalogue reports the database's
/// tables and not this relation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_temporary_relation_is_not_in_the_databases_catalogue() {
    let emulator = Emulator::new();
    available_cluster(&emulator, "temp-catalogue", &[("ClusterType", "single-node")]).await;
    let mut session = session_on(&emulator, "a session on the endpoint", "temp-catalogue").await;
    for statement in [
        "CREATE TABLE kept_in_the_database (id INT)",
        "CREATE TEMP TABLE held_by_the_session (id INT)",
    ] {
        session
            .query(statement)
            .await
            .unwrap_or_else(|refusal| panic!("{statement} must run, got {refusal:?}"));
    }
    // (case, the relation the catalogue is asked about, whether it must report it)
    for (case, relation, reported) in [
        ("the database's own table", "kept_in_the_database", true),
        ("the session's temporary table", "held_by_the_session", false),
    ] {
        let answer = session
            .query(&format!(
                "SELECT \"column\" FROM pg_table_def WHERE tablename = '{relation}'"
            ))
            .await
            .unwrap_or_else(|refusal| {
                panic!("case {case}: the catalogue read must run, got {refusal:?}")
            });
        assert_eq!(
            !answer.rows.is_empty(),
            reported,
            "case {case}: expected the catalogue to report it = {reported}, got {answer:?}"
        );
    }
}
