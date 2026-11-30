// SPDX-License-Identifier: CC0-1.0

//! WHERE a PostgreSQL diagnostic says the fault is: the `Position` field of an engine
//! diagnostic the Data API carries, driven end to end over the wire so what is asserted is
//! the message a client reads.
//!
//! The rule under test, pinned by the two tests below:
//!
//! * a diagnostic about a NAME the statement writes and the database could not resolve
//!   carries `Position: <1-based character offset the reference to that name starts at in
//!   the submitted sql>`, between the sentence and the SQLSTATE, on every path a statement
//!   reaches the engine by
//!   ([`an_unresolved_name_is_reported_at_the_place_the_statement_writes_it`]);
//! * a diagnostic about the ROWS a statement touched is about no place in its text and
//!   carries no such field
//!   ([`a_condition_about_the_rows_a_statement_touched_carries_no_place`]).

use serde_json::json;

use crate::sql_data_api::{error_code, DataApi};

/// The schema every statement below is refused against: a table with a key and a column
/// that admits no NULL, a schema of its own and a relation in it, and a table nothing below
/// reads from.
async fn given_the_schema(api: &DataApi) {
    for ddl in [
        "CREATE TABLE gadgets (id INT PRIMARY KEY, label TEXT NOT NULL)",
        "INSERT INTO gadgets (id, label) VALUES (1, 'alpha'), (2, 'beta')",
        "CREATE SCHEMA vault",
        "CREATE TABLE vault.things (id INT PRIMARY KEY, label TEXT)",
        "CREATE TABLE things (id INT PRIMARY KEY, label TEXT)",
        "CREATE TABLE widgets (id INT PRIMARY KEY, label TEXT)",
    ] {
        api.run(json!({"sql": ddl})).await;
    }
}

/// One statement a name in it is not resolved for: the sentence the refusal carries, the
/// SQLSTATE of that condition, and the TEXT in the statement the reported place must point
/// at — the reference the diagnostic is about, as the statement writes it.
struct Row {
    case: &'static str,
    sql: &'static str,
    points_at: &'static str,
    sentence: &'static str,
    sqlstate: &'static str,
}

/// The SQLSTATEs of the conditions below, from PostgreSQL's "Error Codes" appendix.
const UNDEFINED_TABLE: &str = "42P01";
const UNDEFINED_COLUMN: &str = "42703";
const UNDEFINED_FUNCTION: &str = "42883";

/// The whole message a row must be refused with: PostgreSQL introduces the condition, then
/// the place in the submitted statement, then the SQLSTATE. The place is the 1-based
/// character offset of the text the diagnostic is about, computed from the statement here
/// rather than written down, so each row states WHICH reference is reported and not a
/// number copied out of one.
fn expected(row: &Row) -> String {
    assert!(
        row.sql.is_ascii(),
        "case {:?}: this row's offset counts characters, so its statement is ASCII",
        row.case
    );
    let offset = row
        .sql
        .find(row.points_at)
        .unwrap_or_else(|| panic!("case {:?}: {} is not in {}", row.case, row.points_at, row.sql));
    format!(
        "ERROR: {}; Position: {}; SQLState: {}",
        row.sentence,
        offset + 1,
        row.sqlstate
    )
}

/// RULE: a diagnostic the database raises about a NAME the statement writes that nothing
/// resolved — a column qualified by a relation the statement never put in scope, a column
/// of a relation it does read, a bare column, a relation the database does not hold, a
/// function it does not define — reports the 1-based character offset the reference to that
/// name starts at in the SUBMITTED statement as `Position`, between the sentence and the
/// SQLSTATE.
///
/// The rows differ along which name was unresolved, along the clause it is written in (the
/// projection, the condition, the ordering, an insert's column list, a write's condition),
/// along the form the statement writes it in (bare, delimited, qualified by a relation,
/// qualified by a relation of a schema, qualified by an alias), along the statement kind
/// (query, insert, update, delete) and along the LINE it is written on.
#[tokio::test]
async fn an_unresolved_name_is_reported_at_the_place_the_statement_writes_it() {
    let api = DataApi::new();
    given_the_schema(&api).await;

    let rows: &[Row] = &[
        // The statement an AppSync RDS resolver's `select` helper builds for a column
        // qualified by a table that is not the one it reads: every name delimited, so the
        // place reported is the opening delimiter of the qualifier.
        Row {
            case: "a delimited column qualified by a relation the statement does not read",
            sql: "SELECT \"id\", \"widgets\".\"label\" FROM \"gadgets\" ORDER BY \"id\" ASC",
            points_at: "\"widgets\"",
            sentence: "missing FROM-clause entry for table \"widgets\"",
            sqlstate: UNDEFINED_TABLE,
        },
        Row {
            case: "the same, written bare",
            sql: "SELECT id, widgets.label FROM gadgets",
            points_at: "widgets.label",
            sentence: "missing FROM-clause entry for table \"widgets\"",
            sqlstate: UNDEFINED_TABLE,
        },
        Row {
            case: "a qualifier in the condition rather than the projection",
            sql: "SELECT label FROM gadgets WHERE widgets.id = 1",
            points_at: "widgets.id",
            sentence: "missing FROM-clause entry for table \"widgets\"",
            sqlstate: UNDEFINED_TABLE,
        },
        Row {
            case: "a qualifier in the ordering",
            sql: "SELECT label FROM gadgets ORDER BY widgets.id",
            points_at: "widgets.id",
            sentence: "missing FROM-clause entry for table \"widgets\"",
            sqlstate: UNDEFINED_TABLE,
        },
        Row {
            case: "a qualifier in an update's condition",
            sql: "UPDATE gadgets SET label = 'x' WHERE widgets.id = 1",
            points_at: "widgets.id",
            sentence: "missing FROM-clause entry for table \"widgets\"",
            sqlstate: UNDEFINED_TABLE,
        },
        Row {
            case: "a qualifier in a delete's condition",
            sql: "DELETE FROM gadgets WHERE widgets.id = 1",
            points_at: "widgets.id",
            sentence: "missing FROM-clause entry for table \"widgets\"",
            sqlstate: UNDEFINED_TABLE,
        },
        Row {
            case: "a relation of a schema the statement does not read",
            sql: "SELECT vault.things.label FROM things",
            points_at: "vault.things.label",
            sentence: "missing FROM-clause entry for table \"things\"",
            sqlstate: UNDEFINED_TABLE,
        },
        Row {
            case: "a qualifier an alias hides, written on the second line of the statement",
            sql: "SELECT things.label\n  FROM things AS held",
            points_at: "things.label",
            sentence: "missing FROM-clause entry for table \"things\"",
            sqlstate: UNDEFINED_TABLE,
        },
        Row {
            case: "a column the relation the statement reads does not declare",
            sql: "SELECT gadgets.missing FROM gadgets",
            points_at: "gadgets.missing",
            sentence: "column gadgets.missing does not exist",
            sqlstate: UNDEFINED_COLUMN,
        },
        Row {
            case: "the same, qualified by the alias the statement gave the relation",
            sql: "SELECT held.missing FROM gadgets AS held",
            points_at: "held.missing",
            sentence: "column held.missing does not exist",
            sqlstate: UNDEFINED_COLUMN,
        },
        Row {
            case: "a bare column nothing declares",
            sql: "SELECT missing FROM gadgets",
            points_at: "missing",
            sentence: "column \"missing\" does not exist",
            sqlstate: UNDEFINED_COLUMN,
        },
        Row {
            case: "a bare column nothing declares, on the third line of the statement",
            sql: "SELECT label\n  FROM gadgets\n  WHERE missing = 1",
            points_at: "missing",
            sentence: "column \"missing\" does not exist",
            sqlstate: UNDEFINED_COLUMN,
        },
        // A name the GRAMMAR spells the same way as one of its own words is still a name the
        // statement writes.
        Row {
            case: "a bare column whose name is also a word of the grammar",
            sql: "SELECT value FROM gadgets",
            points_at: "value",
            sentence: "column \"value\" does not exist",
            sqlstate: UNDEFINED_COLUMN,
        },
        Row {
            case: "a column an insert's column list names and the relation does not declare",
            sql: "INSERT INTO gadgets (id, missing) VALUES (3, 'x')",
            points_at: "missing",
            sentence: "column \"missing\" of relation \"gadgets\" does not exist",
            sqlstate: UNDEFINED_COLUMN,
        },
        Row {
            case: "a relation the database does not hold, read by a query",
            sql: "SELECT id FROM nowhere",
            points_at: "nowhere",
            sentence: "relation \"nowhere\" does not exist",
            sqlstate: UNDEFINED_TABLE,
        },
        Row {
            case: "a relation the database does not hold, written to by an insert",
            sql: "INSERT INTO nowhere (id) VALUES (3)",
            points_at: "nowhere",
            sentence: "relation \"nowhere\" does not exist",
            sqlstate: UNDEFINED_TABLE,
        },
        // A relation NAMED with the schema that would hold it: the database holds the schema
        // and no such relation in it, and the reference the diagnostic is about is the whole
        // qualified name.
        Row {
            case: "a relation of a schema that holds no such relation",
            sql: "SELECT id FROM vault.nowhere",
            points_at: "vault.nowhere",
            sentence: "relation \"vault.nowhere\" does not exist",
            sqlstate: UNDEFINED_TABLE,
        },
        Row {
            case: "a function the database does not define",
            sql: "SELECT no_such_function(label) FROM gadgets",
            points_at: "no_such_function",
            sentence: "function no_such_function() does not exist",
            sqlstate: UNDEFINED_FUNCTION,
        },
    ];

    for row in rows {
        let (status, body) = api.execute(json!({"sql": row.sql})).await;
        assert_eq!(
            status, 400,
            "case {:?}: expected the refusal of {}, got {body}",
            row.case, row.sql
        );
        assert_eq!(
            error_code(&body),
            "DatabaseErrorException",
            "case {:?}: expected the database's own error class, got {body}",
            row.case
        );
        let message = body["message"].as_str().unwrap_or_default();
        assert_eq!(
            message,
            expected(row),
            "case {:?}: expected the place {} is written at, got {message:?} from {}",
            row.case,
            row.points_at,
            row.sql
        );
    }

    // The same diagnostic on the OTHER path a statement reaches the engine by: a batch
    // carries the place as well, because it is the statement that decides it.
    let batched = &rows[0];
    let (status, body) = api
        .batch(json!({"sql": batched.sql, "parameterSets": [[]]}))
        .await;
    assert_eq!(
        status, 400,
        "case {:?} as a batch: expected the refusal, got {body}",
        batched.case
    );
    assert_eq!(
        body["message"].as_str().unwrap_or_default(),
        expected(batched),
        "case {:?} as a batch: expected the same diagnostic the single statement earns",
        batched.case
    );
}

/// RULE: a condition about the ROWS a statement touched — a value a key already holds, a
/// NULL in a column that admits none — is about no place in the statement's text, so its
/// diagnostic carries the sentence and the SQLSTATE and no `Position` field.
///
/// The rows differ along the condition raised and along which constraint raised it.
#[tokio::test]
async fn a_condition_about_the_rows_a_statement_touched_carries_no_place() {
    let api = DataApi::new();
    given_the_schema(&api).await;

    // (case, the statement, the whole diagnostic it is refused with)
    let rows: &[(&str, &str, &str)] = &[
        (
            "a key the primary key already holds",
            "INSERT INTO gadgets (id, label) VALUES (1, 'again')",
            "ERROR: duplicate key value violates unique constraint \"gadgets_pkey\"; \
             SQLState: 23505",
        ),
        (
            "a NULL in a column that admits none",
            "INSERT INTO gadgets (id, label) VALUES (4, NULL)",
            "ERROR: null value in column \"label\" of relation \"gadgets\" violates not-null \
             constraint; SQLState: 23502",
        ),
    ];
    for (case, sql, diagnostic) in rows {
        let (status, body) = api.execute(json!({"sql": sql})).await;
        assert_eq!(status, 400, "case {case:?}: expected the refusal, got {body}");
        let message = body["message"].as_str().unwrap_or_default();
        assert_eq!(
            message, *diagnostic,
            "case {case:?}: expected the condition's own sentence with no place in it, got \
             {message:?}"
        );
    }
}
