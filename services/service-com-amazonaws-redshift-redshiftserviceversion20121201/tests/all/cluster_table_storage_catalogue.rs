// SPDX-License-Identifier: CC0-1.0

//! How a cluster STORES a table, as the catalogue its endpoint publishes reports
//! it.
//!
//! The rule under test: **a `CREATE TABLE` on a cluster's endpoint may carry
//! this warehouse's storage attributes — `DISTSTYLE`, `DISTKEY`, `SORTKEY`, as
//! table attributes or on the column itself — and the table it declares is
//! created WITH those attributes recorded, so the catalogue the warehouse
//! publishes reports them: `PG_TABLE_DEF` says per column whether it is the
//! distribution key and where it sits in the sort key, and `SVV_TABLE_INFO` says
//! per table which distribution style it has and which sort key. A table that
//! declares none reports none, and a table the database no longer holds is in
//! neither view.**
//!
//! The clauses say how a cluster LAYS the table out and nothing about what the
//! table holds, so the engine behind the endpoint is handed a statement without
//! them — which is why what the client declared has to be recorded and reported
//! from the record rather than read back out of that engine.
//!
//! Sources for the values, all from the Amazon Redshift SQL reference: the
//! `CREATE TABLE` entry for the clauses and their defaults ("DISTSTYLE { AUTO |
//! EVEN | KEY | ALL }", "DISTKEY ( column_name )", "[ COMPOUND | INTERLEAVED ]
//! SORTKEY ( column_name [, … ] )", "SORTKEY AUTO", and `AUTO` as the
//! distribution a table that names none has); the `PG_TABLE_DEF` entry for
//! `distkey` ("true if this column is the distribution key for the table") and
//! `sortkey` ("order of the column in the sort key … if the table uses an
//! interleaved sort key, then each column that is part of the sort key has a
//! value that is alternately positive or negative"); and the `SVV_TABLE_INFO`
//! entry for `diststyle` ("the distribution style or distribution key column, if
//! key distribution is defined"), `sortkey1`, `sortkey_num`, `max_varchar`,
//! `encoded` and `tbl_rows`.
//!
//! The rows span what the rule generalises over: each distribution style, the
//! table-level and the column-level spelling of each key, a compound and an
//! interleaved sort key over more than one column, `SORTKEY AUTO`, a declaration
//! that names no attribute at all, a `DISTKEY` with no `DISTSTYLE` beside it, a
//! column carrying an `ENCODE` as well, and a table of a schema of its own.

use std::collections::BTreeMap;

use crate::cluster_engine_endpoint::{PostgresSession, Rows};
use crate::cluster_engine_sql_surface::session_on;
use crate::cluster_lifecycle::Emulator;

/// The schema a relation of no schema of its own is in, which is what the
/// catalogue reports for it.
const PUBLIC: &str = "public";

/// Run a statement that must succeed.
async fn run(session: &mut PostgresSession, case: &str, sql: &str) -> Rows {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("case {case:?}: {sql:?} must be served, got {refusal:?}"))
}

/// What `PG_TABLE_DEF` reports for the columns of one table: by column name, the
/// `distkey` flag and the `sortkey` position, as a client reads them.
async fn table_def(
    session: &mut PostgresSession,
    case: &str,
    schema: &str,
    table: &str,
) -> BTreeMap<String, (String, String)> {
    let answered = run(
        session,
        case,
        &format!(
            "SELECT \"column\", distkey, sortkey FROM pg_table_def \
             WHERE schemaname = '{schema}' AND tablename = '{table}'"
        ),
    )
    .await;
    answered
        .rows
        .iter()
        .map(|row| {
            let value = |at: usize| row.get(at).cloned().flatten().unwrap_or_default();
            (value(0), (value(1), value(2)))
        })
        .collect()
}

/// What `SVV_TABLE_INFO` reports for one table: its `diststyle`, `sortkey1`,
/// `sortkey_num`, `max_varchar`, `encoded` and `tbl_rows`.
async fn table_info(
    session: &mut PostgresSession,
    case: &str,
    schema: &str,
    table: &str,
) -> Option<Vec<Option<String>>> {
    let answered = run(
        session,
        case,
        &format!(
            "SELECT diststyle, sortkey1, sortkey_num, max_varchar, encoded, tbl_rows \
             FROM svv_table_info WHERE schema = '{schema}' AND \"table\" = '{table}'"
        ),
    )
    .await;
    answered.rows.first().cloned()
}

/// One declaration, and what the two catalogue views must then report for it.
struct Row {
    case: &'static str,
    /// The table the declaration creates.
    table: &'static str,
    /// The `CREATE TABLE`, exactly as a client of this dialect writes it.
    create: &'static str,
    /// The column `PG_TABLE_DEF` must report `distkey` true for, and `None` for
    /// a table that declares no distribution key.
    distkey: Option<&'static str>,
    /// The `sortkey` position each named column must be reported at; every
    /// column not named here must be reported at 0.
    sortkey: &'static [(&'static str, &'static str)],
    /// `SVV_TABLE_INFO.diststyle`.
    diststyle: &'static str,
    /// `SVV_TABLE_INFO.sortkey1` and `sortkey_num`.
    sortkey1: Option<&'static str>,
    sortkey_num: &'static str,
    /// `SVV_TABLE_INFO.max_varchar`: the width of the widest `VARCHAR` column,
    /// and 0 for a table that declares none.
    max_varchar: &'static str,
}

/// The declaration cases.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the table-level clauses of a fact table",
            table: "storage_fact",
            create: "CREATE TABLE storage_fact (fid INT NOT NULL, dkey INT NOT NULL, \
                     amt DECIMAL(9,2)) DISTSTYLE KEY DISTKEY(dkey) SORTKEY(fid)",
            distkey: Some("dkey"),
            sortkey: &[("fid", "1")],
            diststyle: "KEY(dkey)",
            sortkey1: Some("fid"),
            sortkey_num: "1",
            max_varchar: "0",
        },
        Row {
            case: "the column-level spelling of the same two keys",
            table: "storage_columns",
            create: "CREATE TABLE storage_columns (fid INT NOT NULL SORTKEY, \
                     dkey INT NOT NULL DISTKEY, amt DECIMAL(9,2))",
            distkey: Some("dkey"),
            sortkey: &[("fid", "1")],
            diststyle: "KEY(dkey)",
            sortkey1: Some("fid"),
            sortkey_num: "1",
            max_varchar: "0",
        },
        Row {
            case: "a distribution key with no DISTSTYLE beside it, which is KEY",
            table: "storage_key_only",
            create: "CREATE TABLE storage_key_only (k INT NOT NULL, v INT) DISTKEY(k)",
            distkey: Some("k"),
            sortkey: &[],
            diststyle: "KEY(k)",
            sortkey1: None,
            sortkey_num: "0",
            max_varchar: "0",
        },
        Row {
            case: "DISTSTYLE EVEN and no sort key",
            table: "storage_even",
            create: "CREATE TABLE storage_even (id INT NOT NULL, label VARCHAR(64)) \
                     DISTSTYLE EVEN",
            distkey: None,
            sortkey: &[],
            diststyle: "EVEN",
            sortkey1: None,
            sortkey_num: "0",
            max_varchar: "64",
        },
        Row {
            case: "DISTSTYLE ALL",
            table: "storage_all",
            create: "CREATE TABLE storage_all (id INT NOT NULL, label VARCHAR(8)) DISTSTYLE ALL",
            distkey: None,
            sortkey: &[],
            diststyle: "ALL",
            sortkey1: None,
            sortkey_num: "0",
            max_varchar: "8",
        },
        Row {
            case: "a declaration that names no storage attribute at all",
            table: "storage_plain",
            create: "CREATE TABLE storage_plain (id INT NOT NULL, label VARCHAR(16))",
            distkey: None,
            sortkey: &[],
            diststyle: "AUTO(ALL)",
            sortkey1: None,
            sortkey_num: "0",
            max_varchar: "16",
        },
        Row {
            case: "DISTSTYLE AUTO with SORTKEY AUTO, where the cluster chooses both",
            table: "storage_auto",
            create: "CREATE TABLE storage_auto (id INT NOT NULL, label VARCHAR(32)) \
                     DISTSTYLE AUTO SORTKEY AUTO",
            distkey: None,
            sortkey: &[],
            diststyle: "AUTO(ALL)",
            sortkey1: None,
            sortkey_num: "0",
            max_varchar: "32",
        },
        Row {
            case: "a compound sort key over two columns",
            table: "storage_compound",
            create: "CREATE TABLE storage_compound (a INT NOT NULL, b INT NOT NULL, c INT) \
                     DISTSTYLE EVEN COMPOUND SORTKEY(a, b)",
            distkey: None,
            sortkey: &[("a", "1"), ("b", "2")],
            diststyle: "EVEN",
            sortkey1: Some("a"),
            sortkey_num: "2",
            max_varchar: "0",
        },
        Row {
            // The reference: the columns of an interleaved sort key carry
            // alternately positive and negative positions.
            case: "an interleaved sort key over three columns",
            table: "storage_interleaved",
            create: "CREATE TABLE storage_interleaved (a INT NOT NULL, b INT NOT NULL, \
                     c INT NOT NULL) INTERLEAVED SORTKEY(a, b, c)",
            distkey: None,
            sortkey: &[("a", "1"), ("b", "-2"), ("c", "3")],
            diststyle: "AUTO(ALL)",
            sortkey1: Some("a"),
            sortkey_num: "3",
            max_varchar: "0",
        },
        Row {
            case: "columns carrying a compression encoding beside the keys",
            table: "storage_encoded",
            create: "CREATE TABLE storage_encoded (id INT NOT NULL ENCODE az64, \
                     label VARCHAR(128) ENCODE lzo) DISTSTYLE KEY DISTKEY(id) SORTKEY(id)",
            distkey: Some("id"),
            sortkey: &[("id", "1")],
            diststyle: "KEY(id)",
            sortkey1: Some("id"),
            sortkey_num: "1",
            max_varchar: "128",
        },
    ]
}

/// RULE: the storage attributes a `CREATE TABLE` declares are recorded with the
/// table, and the catalogue this warehouse publishes reports them — per column in
/// `PG_TABLE_DEF` and per table in `SVV_TABLE_INFO`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_catalogue_reports_the_storage_a_declaration_named() {
    let emulator = Emulator::new();
    let mut session = session_on(&emulator, "sql-storage-catalogue").await;
    for row in rows() {
        let case = row.case;
        run(&mut session, case, row.create).await;
        let reported = table_def(&mut session, case, PUBLIC, row.table).await;
        assert!(
            !reported.is_empty(),
            "case {case:?}: PG_TABLE_DEF must report the columns of {}, got {reported:?}",
            row.table
        );
        for (column, (distkey, sortkey)) in &reported {
            let is_distkey = row
                .distkey
                .is_some_and(|named| named.eq_ignore_ascii_case(column));
            assert_eq!(
                distkey.as_str(),
                if is_distkey { "t" } else { "f" },
                "case {case:?}: expected distkey {} for {column:?}, got {distkey:?}",
                if is_distkey { "true" } else { "false" }
            );
            let expected = row
                .sortkey
                .iter()
                .find(|(named, _)| named.eq_ignore_ascii_case(column))
                .map_or("0", |(_, position)| *position);
            assert_eq!(
                sortkey.as_str(), expected,
                "case {case:?}: expected sortkey {expected} for {column:?}, got {sortkey:?}"
            );
        }

        let info = table_info(&mut session, case, PUBLIC, row.table)
            .await
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: SVV_TABLE_INFO must report the table {}",
                    row.table
                )
            });
        assert_eq!(
            info,
            vec![
                Some(row.diststyle.to_string()),
                row.sortkey1.map(str::to_string),
                Some(row.sortkey_num.to_string()),
                Some(row.max_varchar.to_string()),
                // Every column of this engine is stored uncompressed, which is
                // what `PG_TABLE_DEF.encoding` reports as `none`.
                Some("N".to_string()),
                Some("0".to_string()),
            ],
            "case {case:?}: expected SVV_TABLE_INFO to report {:?} / {:?} / {} / {} for {}, got \
             {info:?}",
            row.diststyle,
            row.sortkey1,
            row.sortkey_num,
            row.max_varchar,
            row.table
        );
    }
}

/// RULE: the keys reported for a table are the keys of the declaration that
/// created the TABLE THAT IS THERE — a table the database no longer holds is in
/// neither view, and a name created again by a declaration naming no attribute
/// reports none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_catalogue_reports_the_table_that_is_there() {
    let emulator = Emulator::new();
    let mut session = session_on(&emulator, "sql-storage-lifecycle").await;
    run(
        &mut session,
        "the keyed table",
        "CREATE TABLE storage_cycle (id INT NOT NULL, dkey INT NOT NULL) \
         DISTSTYLE KEY DISTKEY(dkey) SORTKEY(id)",
    )
    .await;
    let keyed = table_def(&mut session, "the keyed table", PUBLIC, "storage_cycle").await;
    assert_eq!(
        keyed.get("dkey").map(|(distkey, _)| distkey.as_str()),
        Some("t"),
        "case the keyed table: expected the declared distribution key, got {keyed:?}"
    );

    // Dropped: the rows of both views go with the table.
    run(
        &mut session,
        "the drop",
        "DROP TABLE storage_cycle",
    )
    .await;
    let dropped = table_def(&mut session, "the drop", PUBLIC, "storage_cycle").await;
    assert!(
        dropped.is_empty(),
        "case the drop: expected no PG_TABLE_DEF row for a table the database no longer holds, \
         got {dropped:?}"
    );
    assert_eq!(
        table_info(&mut session, "the drop", PUBLIC, "storage_cycle").await,
        None,
        "case the drop: expected no SVV_TABLE_INFO row for a table the database no longer holds"
    );

    // Created again, by a declaration that names no attribute: the keys of the
    // table that was there are not the keys of this one.
    run(
        &mut session,
        "the name created again",
        "CREATE TABLE storage_cycle (id INT NOT NULL, dkey INT NOT NULL)",
    )
    .await;
    let again = table_def(&mut session, "the name created again", PUBLIC, "storage_cycle").await;
    assert_eq!(
        again
            .iter()
            .map(|(column, (distkey, sortkey))| (
                column.clone(),
                distkey.clone(),
                sortkey.clone()
            ))
            .collect::<Vec<(String, String, String)>>(),
        vec![
            ("dkey".to_string(), "f".to_string(), "0".to_string()),
            ("id".to_string(), "f".to_string(), "0".to_string()),
        ],
        "case the name created again: expected a table with no keys of its own, got {again:?}"
    );
    let info = table_info(&mut session, "the name created again", PUBLIC, "storage_cycle")
        .await
        .expect("the table created again is reported");
    assert_eq!(
        info.first().cloned(),
        Some(Some("AUTO(ALL)".to_string())),
        "case the name created again: expected the documented default distribution, got {info:?}"
    );
}

/// RULE: the views report the table of the SCHEMA it was created in, and
/// `SVV_TABLE_INFO.tbl_rows` reports how many rows that table holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_catalogue_reports_a_schemas_table_and_the_rows_it_holds() {
    let emulator = Emulator::new();
    let mut session = session_on(&emulator, "sql-storage-schema").await;
    for (case, sql) in [
        ("the schema", "CREATE SCHEMA reporting"),
        (
            "the schema's table",
            "CREATE TABLE reporting.totals (id INT NOT NULL, dkey INT NOT NULL, \
             label VARCHAR(24)) DISTSTYLE KEY DISTKEY(dkey) SORTKEY(id)",
        ),
        (
            "a table of the default schema under the same name",
            "CREATE TABLE totals (id INT NOT NULL) DISTSTYLE EVEN",
        ),
        (
            "the rows the schema's table holds",
            "INSERT INTO reporting.totals (id, dkey, label) VALUES (1, 7, 'a'), (2, 8, 'b')",
        ),
    ] {
        run(&mut session, case, sql).await;
    }

    let qualified = table_def(&mut session, "the schema's table", "reporting", "totals").await;
    assert_eq!(
        qualified.get("dkey").map(|(distkey, _)| distkey.as_str()),
        Some("t"),
        "case the schema's table: expected its own declared key, got {qualified:?}"
    );
    assert_eq!(
        qualified.get("id").map(|(_, sortkey)| sortkey.as_str()),
        Some("1"),
        "case the schema's table: expected its own sort key, got {qualified:?}"
    );
    // The table of the default schema with the same name is a table of its own,
    // and carries its own storage.
    let unqualified = table_def(
        &mut session,
        "a table of the default schema under the same name",
        PUBLIC,
        "totals",
    )
    .await;
    assert_eq!(
        unqualified
            .get("id")
            .map(|(distkey, sortkey)| (distkey.as_str(), sortkey.as_str())),
        Some(("f", "0")),
        "case a table of the default schema under the same name: expected no keys of its own, got \
         {unqualified:?}"
    );

    let info = table_info(&mut session, "the schema's table", "reporting", "totals")
        .await
        .expect("the schema's table is reported");
    assert_eq!(
        info,
        vec![
            Some("KEY(dkey)".to_string()),
            Some("id".to_string()),
            Some("1".to_string()),
            Some("24".to_string()),
            Some("N".to_string()),
            Some("2".to_string()),
        ],
        "case the schema's table: expected its storage and the two rows it holds, got {info:?}"
    );
    let other = table_info(
        &mut session,
        "a table of the default schema under the same name",
        PUBLIC,
        "totals",
    )
    .await
    .expect("the table of the default schema is reported");
    assert_eq!(
        other,
        vec![
            Some("EVEN".to_string()),
            None,
            Some("0".to_string()),
            Some("0".to_string()),
            Some("N".to_string()),
            Some("0".to_string()),
        ],
        "case a table of the default schema under the same name: expected its own row, got \
         {other:?}"
    );
}
