// SPDX-License-Identifier: CC0-1.0

//! The ENDPOINT half of the ONE reading of what a warehouse's catalogue reports
//! for a table's declared storage
//! (`service_com_amazonaws_redshiftdata_redshiftdata::state::table_distribution`).
//!
//! The rule under test: **`PG_TABLE_DEF.distkey`, `PG_TABLE_DEF.sortkey` and
//! `SVV_TABLE_INFO`'s `diststyle`, `sortkey1` and `sortkey_num` report what the
//! table's own `CREATE TABLE` declared, and both catalogues this emulator serves
//! report them the same way** — the one a session on a cluster's endpoint reads
//! (here) and the one a statement submitted through the Amazon Redshift Data API
//! reads (`service-com-amazonaws-redshiftdata-redshiftdata`'s
//! `table_storage_catalogue` suite), because there is one statement of what each
//! of those columns reports and both call it.
//!
//! What the suite beside this one pins is the endpoint's own contract for those
//! views (`cluster_table_storage_catalogue`); what this one adds is that the
//! shared reading is what answers there, over the rows the two catalogues have
//! in common.
//!
//! The rows span what the rule generalises over: a keyed distribution, a
//! `DISTKEY` with no `DISTSTYLE`, an even distribution, the column-level form of
//! both clauses, an interleaved sort key over several columns, and a table that
//! declares no storage at all.

use crate::cluster_engine_endpoint::{
    available_cluster, endpoint_of, postgres_login, PostgresSession, Rows, Transport,
    MASTER_PASSWORD, MASTER_USER,
};
use crate::cluster_lifecycle::Emulator;

/// The database every case below runs on.
const DATABASE: &str = "devdb";

/// Open a session on a freshly created, serving cluster's published endpoint.
async fn session_on(emulator: &Emulator, identifier: &str) -> PostgresSession {
    let described = available_cluster(
        emulator,
        identifier,
        &[("ClusterType", "single-node"), ("DBName", DATABASE)],
    )
    .await;
    let (address, port) = endpoint_of(identifier, &described);
    postgres_login(
        identifier,
        emulator,
        &address,
        port,
        Transport::Plaintext,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .unwrap_or_else(|refusal| {
        panic!("case {identifier}: the admin user must be admitted, got {refusal:?}")
    })
}

/// Run a statement that must succeed.
async fn run(session: &mut PostgresSession, case: &str, sql: &str) -> Rows {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("case {case:?}: {sql:?} must be served, got {refusal:?}"))
}

/// One table a case declares, and what the catalogue must then report for it.
///
/// The rows are the ones the Data API suite declares too, so the two can be read
/// against each other.
pub(crate) struct Row {
    pub(crate) case: &'static str,
    pub(crate) table: &'static str,
    pub(crate) create: &'static str,
    /// Each column, the `distkey` flag and the `sortkey` position
    /// `PG_TABLE_DEF` must report for it.
    pub(crate) columns: &'static [(&'static str, bool, i64)],
    /// `SVV_TABLE_INFO.diststyle`.
    pub(crate) diststyle: &'static str,
    /// `SVV_TABLE_INFO.sortkey1`, and `None` for a table that defined no sort
    /// key — the view reports none for one.
    pub(crate) sortkey1: Option<&'static str>,
    /// `SVV_TABLE_INFO.sortkey_num`.
    pub(crate) sortkey_num: i64,
}

/// The cases, one `CREATE TABLE` each.
pub(crate) const ROWS: &[Row] = &[
    Row {
        case: "a keyed distribution and one sort column, both table-level",
        table: "fact_keyed",
        create: "CREATE TABLE fact_keyed (fid INT NOT NULL, dkey INT NOT NULL, amt DECIMAL(9,2)) \
                 DISTSTYLE KEY DISTKEY(dkey) SORTKEY(fid)",
        columns: &[("fid", false, 1), ("dkey", true, 0), ("amt", false, 0)],
        diststyle: "KEY(dkey)",
        sortkey1: Some("fid"),
        sortkey_num: 1,
    },
    Row {
        case: "a DISTKEY with no DISTSTYLE, which the warehouse reads as KEY",
        table: "fact_implied",
        create: "CREATE TABLE fact_implied (fid INT NOT NULL, dkey INT NOT NULL) DISTKEY(dkey)",
        columns: &[("fid", false, 0), ("dkey", true, 0)],
        diststyle: "KEY(dkey)",
        sortkey1: None,
        sortkey_num: 0,
    },
    Row {
        case: "an even distribution and no sort key",
        table: "dim_even",
        create: "CREATE TABLE dim_even (id INT NOT NULL, label VARCHAR(64)) DISTSTYLE EVEN",
        columns: &[("id", false, 0), ("label", false, 0)],
        diststyle: "EVEN",
        sortkey1: None,
        sortkey_num: 0,
    },
    Row {
        case: "the column-level form of both clauses",
        table: "fact_column_level",
        create: "CREATE TABLE fact_column_level (id INT NOT NULL DISTKEY SORTKEY, \
                 label VARCHAR(16))",
        columns: &[("id", true, 1), ("label", false, 0)],
        diststyle: "KEY(id)",
        sortkey1: Some("id"),
        sortkey_num: 1,
    },
    Row {
        // "If the table uses an interleaved sort key, then each column that is
        // part of the sort key has a value that is alternately positive or
        // negative, where the absolute value indicates the position of the
        // column in the sort key" (PG_TABLE_DEF).
        case: "an interleaved sort key, whose positions alternate in sign",
        table: "fact_interleaved",
        create: "CREATE TABLE fact_interleaved (a INT NOT NULL, b INT NOT NULL, c INT NOT NULL) \
                 INTERLEAVED SORTKEY (a, b, c)",
        columns: &[("a", false, 1), ("b", false, -2), ("c", false, 3)],
        diststyle: "AUTO(ALL)",
        sortkey1: Some("a"),
        sortkey_num: 3,
    },
    Row {
        case: "a table that declares no storage at all",
        table: "plain",
        create: "CREATE TABLE plain (id INT NOT NULL, label VARCHAR(64))",
        columns: &[("id", false, 0), ("label", false, 0)],
        diststyle: "AUTO(ALL)",
        sortkey1: None,
        sortkey_num: 0,
    },
];

/// RULE: a session on the endpoint reads each column's `distkey` and `sortkey`
/// out of `PG_TABLE_DEF` as that table's own `CREATE TABLE` declared them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_endpoint_reports_the_keys_the_declaration_said() {
    let emulator = Emulator::new();
    let mut session = session_on(&emulator, "shared-storage-reading-keys").await;
    for declared in ROWS {
        run(&mut session, declared.case, declared.create).await;
    }
    for declared in ROWS {
        let case = declared.case;
        for (column, distkey, sortkey) in declared.columns {
            let reported = run(
                &mut session,
                case,
                &format!(
                    "SELECT distkey, sortkey FROM pg_table_def WHERE tablename = '{}' \
                     AND \"column\" = '{column}'",
                    declared.table
                ),
            )
            .await;
            assert_eq!(
                reported.rows,
                vec![vec![
                    Some(if *distkey { "t" } else { "f" }.to_string()),
                    Some(sortkey.to_string())
                ]],
                "case {case:?}: expected PG_TABLE_DEF to report distkey {distkey} and sortkey \
                 {sortkey} for {column:?}, got {reported:?}"
            );
        }
    }
}

/// RULE: the same session reads each table's `diststyle`, `sortkey1` and
/// `sortkey_num` out of `SVV_TABLE_INFO` as that declaration said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_endpoint_reports_the_storage_the_declaration_said() {
    let emulator = Emulator::new();
    let mut session = session_on(&emulator, "shared-storage-reading-tables").await;
    for declared in ROWS {
        run(&mut session, declared.case, declared.create).await;
    }
    for declared in ROWS {
        let case = declared.case;
        let reported = run(
            &mut session,
            case,
            &format!(
                "SELECT diststyle, sortkey1, sortkey_num FROM svv_table_info \
                 WHERE \"table\" = '{}'",
                declared.table
            ),
        )
        .await;
        assert_eq!(
            reported.rows,
            vec![vec![
                Some(declared.diststyle.to_string()),
                declared.sortkey1.map(str::to_string),
                Some(declared.sortkey_num.to_string())
            ]],
            "case {case:?}: expected SVV_TABLE_INFO to report {:?} / {:?} / {}, got {reported:?}",
            declared.diststyle,
            declared.sortkey1,
            declared.sortkey_num
        );
    }
}
