// SPDX-License-Identifier: CC0-1.0

//! The DATA API half of the ONE reading of what a warehouse's catalogue reports
//! for a table's declared storage ([`super::super::state::table_distribution`]),
//! driven over the wire through the shared harness in [`super::emulator`]: every
//! call below is a real `POST /` with
//! `X-Amz-Target: RedshiftData.<Operation>`.
//!
//! The rule under test: **`PG_TABLE_DEF.distkey`, `PG_TABLE_DEF.sortkey` and
//! `SVV_TABLE_INFO`'s `diststyle`, `sortkey1` and `sortkey_num` report what the
//! table's own `CREATE TABLE` declared, and both catalogues this emulator serves
//! report them the same way** — the one a statement submitted through this API
//! reads (here) and the one a session on a cluster's own endpoint reads
//! (`service-com-amazonaws-redshift-redshiftserviceversion20121201`'s
//! `cluster_engine_storage_catalogue` suite, whose rows are these rows).
//!
//! `DISTSTYLE`, `DISTKEY` and `SORTKEY` are stripped from the statement the
//! engine runs — they say how a cluster spreads and orders a table's rows and
//! nothing about what it holds — so what the catalogue reports them from is the
//! declaration the create left, and a table that declared none reports none.
//!
//! Sources for the values: the Amazon Redshift *CREATE TABLE*, *PG_TABLE_DEF*
//! and *SVV_TABLE_INFO* references.
//!
//! The rows span what the rule generalises over: a keyed distribution, a
//! `DISTKEY` with no `DISTSTYLE`, an even distribution, the column-level form of
//! both clauses, an interleaved sort key over several columns, and a table that
//! declares no storage at all.

use serde_json::{json, Value};

use super::emulator::{id_of, list, wait_for_terminal, Emulator, WAIT_SECONDS};

/// The connection every submission below is made with.
fn connection() -> Value {
    json!({"ClusterIdentifier": "my-cluster", "Database": "dev", "DbUser": "awsuser"})
}

/// Run `sql`, wait for it, and require that it FINISHED.
async fn finished(emulator: &Emulator, case: &str, sql: &str) -> Value {
    let mut request = connection();
    request["Sql"] = json!(sql);
    request["WaitTimeSeconds"] = json!(WAIT_SECONDS);
    let submitted = emulator.ok("ExecuteStatement", &request).await;
    let described = wait_for_terminal(emulator, case, &id_of(&submitted)).await;
    assert_eq!(
        described["Status"], "FINISHED",
        "case {case}: [{sql}] must FINISH, got {described}"
    );
    described
}

/// The one row `sql` answers, cell by cell: the value each cell carries, or
/// `None` for one the view reports nothing in.
async fn row(emulator: &Emulator, case: &str, sql: &str) -> Vec<Option<String>> {
    let described = finished(emulator, case, sql).await;
    let fetched = emulator
        .ok("GetStatementResult", &json!({"Id": described["Id"]}))
        .await;
    let records = list(&fetched, "Records");
    assert_eq!(
        records.len(),
        1,
        "case {case}: [{sql}] answers one row, got {fetched}"
    );
    records[0]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: [{sql}] answers a row of cells, got {fetched}"))
        .iter()
        .map(|cell| {
            for member in ["stringValue", "longValue", "booleanValue"] {
                if let Some(value) = cell.get(member).filter(|value| !value.is_null()) {
                    return Some(value.to_string().trim_matches('"').to_string());
                }
            }
            None
        })
        .collect()
}

/// One table a case declares, and what the catalogue must then report for it.
struct Row {
    case: &'static str,
    table: &'static str,
    create: &'static str,
    /// Each column, the `distkey` flag and the `sortkey` position
    /// `PG_TABLE_DEF` must report for it.
    columns: &'static [(&'static str, bool, i64)],
    /// `SVV_TABLE_INFO.diststyle`.
    diststyle: &'static str,
    /// `SVV_TABLE_INFO.sortkey1`, and `None` for a table that defined no sort
    /// key.
    sortkey1: Option<&'static str>,
    /// `SVV_TABLE_INFO.sortkey_num`.
    sortkey_num: i64,
}

/// The cases, one `CREATE TABLE` each — the rows the endpoint suite declares
/// too.
const ROWS: &[Row] = &[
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

/// RULE: the catalogue reports each column's `distkey` and `sortkey` and each
/// table's `diststyle`, `sortkey1` and `sortkey_num` as that table's own
/// `CREATE TABLE` declared them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_catalogue_reports_the_storage_each_table_declared() {
    let emulator = Emulator::new();
    for declared in ROWS {
        finished(&emulator, declared.case, declared.create).await;
    }

    for declared in ROWS {
        let case = declared.case;
        for (column, distkey, sortkey) in declared.columns {
            let answered = row(
                &emulator,
                case,
                &format!(
                    "SELECT distkey, sortkey FROM pg_table_def WHERE tablename = '{}' \
                     AND \"column\" = '{column}'",
                    declared.table
                ),
            )
            .await;
            assert_eq!(
                answered,
                vec![Some(distkey.to_string()), Some(sortkey.to_string())],
                "case {case}: expected PG_TABLE_DEF to report distkey {distkey} and sortkey \
                 {sortkey} for {column:?}, got {answered:?}"
            );
        }

        let answered = row(
            &emulator,
            case,
            &format!(
                "SELECT diststyle, sortkey1, sortkey_num FROM svv_table_info \
                 WHERE \"table\" = '{}'",
                declared.table
            ),
        )
        .await;
        assert_eq!(
            answered,
            vec![
                Some(declared.diststyle.to_string()),
                declared.sortkey1.map(str::to_string),
                Some(declared.sortkey_num.to_string())
            ],
            "case {case}: expected SVV_TABLE_INFO to report {:?} / {:?} / {}, got {answered:?}",
            declared.diststyle,
            declared.sortkey1,
            declared.sortkey_num
        );
    }
}

/// RULE: the record lives exactly as long as the table it describes — a table
/// created again reports the storage it has NOW, and a table that was dropped is
/// reported nowhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_catalogue_follows_the_database_it_reports() {
    let emulator = Emulator::new();
    let case = "the storage a table has now";
    finished(
        &emulator,
        case,
        "CREATE TABLE moving (id INT NOT NULL, other INT NOT NULL) DISTKEY(id) SORTKEY(id)",
    )
    .await;
    let first = row(
        &emulator,
        case,
        "SELECT diststyle, sortkey1 FROM svv_table_info WHERE \"table\" = 'moving'",
    )
    .await;
    assert_eq!(
        first,
        vec![Some("KEY(id)".to_string()), Some("id".to_string())],
        "case {case}: expected the storage the first declaration carried, got {first:?}"
    );

    finished(&emulator, case, "DROP TABLE moving").await;
    let gone = row(
        &emulator,
        case,
        "SELECT count(*) FROM svv_table_info WHERE \"table\" = 'moving'",
    )
    .await;
    assert_eq!(
        gone,
        vec![Some("0".to_string())],
        "case {case}: a table the database no longer holds must be reported nowhere, got {gone:?}"
    );

    finished(
        &emulator,
        case,
        "CREATE TABLE moving (id INT NOT NULL, other INT NOT NULL) DISTSTYLE EVEN SORTKEY(other)",
    )
    .await;
    let again = row(
        &emulator,
        case,
        "SELECT diststyle, sortkey1, sortkey_num FROM svv_table_info WHERE \"table\" = 'moving'",
    )
    .await;
    assert_eq!(
        again,
        vec![
            Some("EVEN".to_string()),
            Some("other".to_string()),
            Some("1".to_string())
        ],
        "case {case}: expected the storage the second declaration carried, got {again:?}"
    );
    let keys = row(
        &emulator,
        case,
        "SELECT distkey, sortkey FROM pg_table_def WHERE tablename = 'moving' \
         AND \"column\" = 'other'",
    )
    .await;
    assert_eq!(
        keys,
        vec![Some("false".to_string()), Some("1".to_string())],
        "case {case}: expected the keys of the new declaration, got {keys:?}"
    );
}
