// SPDX-License-Identifier: CC0-1.0

//! The system catalog's view of WHICH TABLES a database holds, driven over the
//! wire through the shared harness in [`super::emulator`]: every call below is a
//! real `POST /` with `X-Amz-Target: RedshiftData.<Operation>`, so what is
//! asserted is the emulator's HTTP behaviour and not a handler's return value.
//!
//! The rule under test: a Redshift database's system catalog carries the
//! PostgreSQL view `PG_TABLES`, so a statement that reads it RUNS like any other
//! statement and answers one row per TABLE the database holds — the schema it is
//! in, its name and the user that created it — and no row for anything the
//! database does not hold as a table. That is how a client discovers which
//! tables exist and who owns them, and how it tells "the table is absent" from
//! "the statement could not run at all".
//!
//! Sources for the columns: `PG_TABLES` is PostgreSQL's view "about each table
//! in the database" — `schemaname`, `tablename`, `tableowner`, `tablespace`,
//! `hasindexes`, `hasrules`, `hastriggers` on the release Amazon Redshift is
//! based on — and "the owner of the new table is the issuer of the CREATE TABLE
//! command" (the Amazon Redshift *CREATE TABLE* reference). Amazon Redshift
//! supports neither indexes nor rules nor triggers, so no table of one carries
//! any of them, and a table in the database's default tablespace reports no
//! tablespace.
//!
//! It is asserted over a TABLE of relations rather than one case: the rows differ
//! in the schema a relation is in, in the statement that made it, in the kind of
//! relation it is (a view is not a table), and in whether the database holds it
//! at all.

use serde_json::{json, Value};

use super::emulator::{id_of, list, wait_for_terminal, Emulator, WAIT_SECONDS};

/// The database user every submission runs as unless a case names another one.
const OWNER: &str = "awsuser";

/// The connection a submission of the user `user` is made with: one documented
/// authorization combination (a provisioned cluster as a database user).
fn connection(user: &str) -> Value {
    json!({"ClusterIdentifier": "my-cluster", "Database": "dev", "DbUser": user})
}

/// Submit `sql` as `user` and wait for it to stop.
async fn submitted(emulator: &Emulator, case: &str, user: &str, sql: &str) -> Value {
    let mut request = connection(user);
    request["Sql"] = json!(sql);
    request["WaitTimeSeconds"] = json!(WAIT_SECONDS);
    let accepted = emulator.ok("ExecuteStatement", &request).await;
    wait_for_terminal(emulator, case, &id_of(&accepted)).await
}

/// Run `sql` as `user` and require that it FINISHED.
async fn finished(emulator: &Emulator, case: &str, user: &str, sql: &str) -> Value {
    let described = submitted(emulator, case, user, sql).await;
    assert_eq!(
        described["Status"], "FINISHED",
        "case {case}: [{sql}] must FINISH, got {described}"
    );
    described
}

/// The cells of the ONE row `sql` answers: each cell's value, or `None` for one
/// the view reports nothing in.
async fn row(emulator: &Emulator, case: &str, sql: &str) -> Vec<Option<String>> {
    let described = finished(emulator, case, OWNER, sql).await;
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

/// The single number `sql` answers.
async fn number(emulator: &Emulator, case: &str, sql: &str) -> i64 {
    let answered = row(emulator, case, sql).await;
    answered
        .first()
        .cloned()
        .flatten()
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| panic!("case {case}: [{sql}] answers one number, got {answered:?}"))
}

/// How many rows the catalog holds for the table name `table`, which is what a
/// client probing for a table's existence asks.
async fn held(emulator: &Emulator, case: &str, table: &str) -> i64 {
    number(
        emulator,
        case,
        &format!("SELECT count(*) FROM pg_tables WHERE tablename = '{table}'"),
    )
    .await
}

/// One relation a case makes, and what the catalog must then report for it.
struct Relation {
    case: &'static str,
    /// The statements that make it, in order.
    create: &'static [&'static str],
    /// The name `PG_TABLES.tablename` carries for it.
    table: &'static str,
    /// The schema it is in, and `None` for a relation `PG_TABLES` reports
    /// nowhere.
    schema: Option<&'static str>,
}

/// The relations the listing case makes, spanning what the rule generalises
/// over: the schema a relation is in, the statement that made it, and the kind
/// of relation it is.
const RELATIONS: &[Relation] = &[
    Relation {
        case: "a table of the default schema",
        create: &["CREATE TABLE orders (id INT NOT NULL, total DECIMAL(9,2))"],
        table: "orders",
        schema: Some("public"),
    },
    Relation {
        case: "a table of a schema the database was given",
        create: &["CREATE SCHEMA sales", "CREATE TABLE sales.regions (region VARCHAR(8))"],
        table: "regions",
        schema: Some("sales"),
    },
    Relation {
        case: "a table a CREATE TABLE AS made",
        create: &["CREATE TABLE recent AS SELECT id FROM orders"],
        table: "recent",
        schema: Some("public"),
    },
    Relation {
        case: "a table that holds no row at all",
        create: &["CREATE TABLE empty_one (id INT)"],
        table: "empty_one",
        schema: Some("public"),
    },
    Relation {
        // "The view pg_tables provides access to useful information about each
        // TABLE in the database": a view is a relation of the database and no
        // row of this view.
        case: "a view, which is not a table",
        create: &["CREATE VIEW order_ids AS SELECT id FROM orders"],
        table: "order_ids",
        schema: None,
    },
    Relation {
        case: "a name nothing ever created",
        create: &[],
        table: "never_made",
        schema: None,
    },
];

/// RULE: `PG_TABLES` reports one row per table the database holds, with the
/// schema it is in, its name and its owner, and no row for anything else.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_catalog_reports_the_tables_the_database_holds() {
    let emulator = Emulator::new();
    for relation in RELATIONS {
        for create in relation.create {
            finished(&emulator, relation.case, OWNER, create).await;
        }
    }

    for relation in RELATIONS {
        let case = relation.case;
        let counted = held(&emulator, case, relation.table).await;
        let expected = i64::from(relation.schema.is_some());
        assert_eq!(
            counted, expected,
            "case {case}: expected {expected} row(s) of PG_TABLES for {:?}, got {counted}",
            relation.table
        );
        let Some(schema) = relation.schema else {
            continue;
        };
        let answered = row(
            &emulator,
            case,
            &format!(
                "SELECT schemaname, tablename, tableowner FROM pg_tables \
                 WHERE tablename = '{}'",
                relation.table
            ),
        )
        .await;
        assert_eq!(
            answered,
            vec![
                Some(schema.to_string()),
                Some(relation.table.to_string()),
                Some(OWNER.to_string())
            ],
            "case {case}: expected {schema}/{}/{OWNER}, got {answered:?}",
            relation.table
        );
    }

    // The columns the view carries beside those three, for one of the tables
    // above: this warehouse stores every table in the default tablespace and
    // supports no index, rule or trigger, so the first is reported as nothing
    // and the three flags as false.
    let case = "the rest of the view's columns";
    let answered = row(
        &emulator,
        case,
        "SELECT tablespace, hasindexes, hasrules, hastriggers FROM pg_tables \
         WHERE tablename = 'orders'",
    )
    .await;
    assert_eq!(
        answered,
        vec![
            None,
            Some("false".to_string()),
            Some("false".to_string()),
            Some("false".to_string())
        ],
        "case {case}: expected no tablespace and three false flags, got {answered:?}"
    );

    // The view is reachable under the name a statement qualifies it with as well
    // as under the bare one: both name the system catalog's own relation.
    let case = "the view named by its catalog schema";
    let qualified = number(
        &emulator,
        case,
        "SELECT count(*) FROM pg_catalog.pg_tables WHERE tablename = 'orders'",
    )
    .await;
    assert_eq!(
        qualified, 1,
        "case {case}: expected the one row the bare name answers, got {qualified}"
    );
}

/// RULE: the owner a table is reported with is the user whose statement created
/// it — not the user reading the catalog — and the catalog follows the database:
/// a table a `DROP` removed is reported nowhere, and the name is owned by whoever
/// creates it next.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_table_is_owned_by_the_user_that_created_it() {
    let emulator = Emulator::new();
    let case = "two users, one database";
    finished(&emulator, case, "first_user", "CREATE TABLE made_first (id INT)").await;
    finished(
        &emulator,
        case,
        "second_user",
        "CREATE TABLE made_second (id INT)",
    )
    .await;

    // Read by a THIRD user, so the owner reported is the creator and not the
    // user asking.
    for (table, owner) in [("made_first", "first_user"), ("made_second", "second_user")] {
        let answered = row(
            &emulator,
            case,
            &format!("SELECT tableowner FROM pg_tables WHERE tablename = '{table}'"),
        )
        .await;
        assert_eq!(
            answered,
            vec![Some(owner.to_string())],
            "case {case}: expected {table} to be owned by {owner}, got {answered:?}"
        );
    }

    let case = "a table the database no longer holds";
    finished(&emulator, case, "first_user", "DROP TABLE made_first").await;
    let dropped = held(&emulator, case, "made_first").await;
    assert_eq!(
        dropped, 0,
        "case {case}: a dropped table must be reported nowhere, got {dropped} row(s)"
    );

    let case = "the same name created again, by another user";
    finished(
        &emulator,
        case,
        "second_user",
        "CREATE TABLE made_first (id INT)",
    )
    .await;
    let answered = row(
        &emulator,
        case,
        "SELECT tableowner FROM pg_tables WHERE tablename = 'made_first'",
    )
    .await;
    assert_eq!(
        answered,
        vec![Some("second_user".to_string())],
        "case {case}: expected the new creator, got {answered:?}"
    );
}

/// RULE: a statement that FAILED brings no relation into existence, and the
/// catalog is what a client proves that with — the probe itself runs and answers
/// a count whether the name is there or not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_statement_leaves_the_catalog_alone() {
    let emulator = Emulator::new();
    let case = "a read of a relation the database does not hold";
    let refused = submitted(
        &emulator,
        case,
        OWNER,
        "SELECT count(*) FROM absent_relation",
    )
    .await;
    assert_eq!(
        refused["Status"], "FAILED",
        "case {case}: the read must FAIL, got {refused}"
    );
    assert_eq!(
        refused["Error"], "ERROR: relation \"absent_relation\" does not exist",
        "case {case}: expected the warehouse's own sentence, got {refused}"
    );

    let after = held(&emulator, case, "absent_relation").await;
    assert_eq!(
        after, 0,
        "case {case}: the failed statement must not have created the relation, got {after} row(s)"
    );

    // And the same probe for a name that IS there afterwards, so the count is
    // read off the catalog rather than always answering zero.
    let case = "the same probe once the table exists";
    finished(
        &emulator,
        case,
        OWNER,
        "CREATE TABLE absent_relation (id INT)",
    )
    .await;
    let after = held(&emulator, case, "absent_relation").await;
    assert_eq!(
        after, 1,
        "case {case}: expected the one row the catalog now holds, got {after}"
    );
}
