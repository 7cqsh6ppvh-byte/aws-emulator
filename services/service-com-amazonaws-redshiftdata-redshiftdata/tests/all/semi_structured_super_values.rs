// SPDX-License-Identifier: CC0-1.0

//! The warehouse's SEMI-STRUCTURED type, `SUPER`, driven end-to-end over the
//! wire.
//!
//! The RULE under test: the `Field` member a result cell is reported under
//! follows its COLUMN's type, and a column of the warehouse's semi-structured
//! type carries the value's own JSON text under `stringValue` — the union
//! `GetStatementResult` answers with (`isNull`, `booleanValue`, `longValue`,
//! `doubleValue`, `stringValue`, `blobValue`) has no member of its own for
//! semi-structured data, so the JSON text is what travels, exactly as the
//! warehouse prints such a value.
//!
//! The rows span what the rule generalises over: the value's kind (an integer,
//! an integer wider than a double holds exactly, a fractional number, a
//! character string, a string carrying a character JSON escapes, the absent
//! value), the spelling the value is written with (a `::` cast, the standard
//! `CAST`, a typed literal, in either case), and where the column comes from (a
//! projection of the statement, and a column DECLARED semi-structured in a
//! table). A JSON string carries its quotes, which is why a semi-structured
//! string reads back with them.
//!
//! The contrast rows are what keeps the rule from leaking: an ordinary integer
//! column still reports `longValue`, because that column's type is an integer
//! type and not a semi-structured one.

use serde_json::{json, Value};

use super::emulator::{flag, list, Emulator, Warehouses, WAIT_SECONDS};

/// One statement, and what the single column of its single row must be.
struct Row {
    label: &'static str,
    sql: &'static str,
    /// `ColumnMetadata.typeName`: the type of the column the statement
    /// projects.
    type_name: &'static str,
    /// The one cell the statement's one row must carry, as `GetStatementResult`
    /// reports it.
    expected: fn() -> Value,
}

/// Every spelling and every kind of value, in one table: the class the rule is
/// stated over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "an integer cast to the semi-structured type",
            sql: "SELECT 42::super",
            type_name: "super",
            expected: || json!({"stringValue": "42"}),
        },
        Row {
            label: "the same cast written in the standard spelling",
            sql: "SELECT CAST(42 AS super) AS payload",
            type_name: "super",
            expected: || json!({"stringValue": "42"}),
        },
        Row {
            label: "the type named in upper case",
            sql: "SELECT 42::SUPER",
            type_name: "super",
            expected: || json!({"stringValue": "42"}),
        },
        Row {
            label: "a negative integer",
            sql: "SELECT (-7)::super",
            type_name: "super",
            expected: || json!({"stringValue": "-7"}),
        },
        // Rendered from the integer itself, so a value past what a double holds
        // exactly keeps every digit it was written with.
        Row {
            label: "an integer wider than a double holds exactly",
            sql: "SELECT 9007199254740993::super",
            type_name: "super",
            expected: || json!({"stringValue": "9007199254740993"}),
        },
        Row {
            label: "a fractional number",
            sql: "SELECT 2.5::super",
            type_name: "super",
            expected: || json!({"stringValue": "2.5"}),
        },
        // A JSON string carries its quotes: that is the text of the value, not
        // decoration added to it.
        Row {
            label: "a character string",
            sql: "SELECT 'abc'::super",
            type_name: "super",
            expected: || json!({"stringValue": "\"abc\""}),
        },
        Row {
            label: "a string carrying a character JSON escapes",
            sql: "SELECT 'say \"hi\"'::super",
            type_name: "super",
            expected: || json!({"stringValue": "\"say \\\"hi\\\"\""}),
        },
        Row {
            label: "a typed literal rather than a cast",
            sql: "SELECT super '7'",
            type_name: "super",
            expected: || json!({"stringValue": "\"7\""}),
        },
        // The absent value is absent whatever the column's type is: the union
        // reports it as `isNull`, which is the member for a value that is not
        // there at all.
        Row {
            label: "the absent value",
            sql: "SELECT NULL::super",
            type_name: "super",
            expected: || json!({"isNull": true}),
        },
        // The contrast: a column that is NOT semi-structured keeps the member
        // its own type calls for.
        Row {
            label: "a plain integer column",
            sql: "SELECT 42 AS plain",
            type_name: "int4",
            expected: || json!({"longValue": 42}),
        },
        Row {
            label: "an integer column written as a cast to an integer type",
            sql: "SELECT 42::integer",
            type_name: "int4",
            expected: || json!({"longValue": 42}),
        },
    ]
}

/// Submit `sql` against one database, wait for it, and answer the record the
/// service reports for it — already in its terminal state.
async fn describe(emulator: &Emulator, sql: &str) -> Value {
    let submitted = emulator
        .execute_and_wait(&json!({
            "ClusterIdentifier": "my-cluster",
            "Database": "dev",
            "DbUser": "awsuser",
            "Sql": sql,
        }))
        .await;
    emulator
        .ok("DescribeStatement", &json!({"Id": submitted["Id"]}))
        .await
}

/// A semi-structured column's value is reported as its own JSON text, under the
/// union's string member; a column of another type keeps the member that type
/// calls for.
#[tokio::test]
async fn a_semi_structured_value_is_reported_as_its_json_text() {
    let emulator = Emulator::new();
    for row in rows() {
        let label = row.label;
        let described = describe(&emulator, row.sql).await;
        assert_eq!(
            described["Status"], "FINISHED",
            "case {label:?}: {} must run on the warehouse's type system, got {described}",
            row.sql
        );
        assert!(
            flag(&described, "HasResultSet"),
            "case {label:?}: {} produces a result set, got {described}",
            row.sql
        );

        let fetched = emulator
            .ok("GetStatementResult", &json!({"Id": described["Id"]}))
            .await;
        let columns = list(&fetched, "ColumnMetadata");
        assert_eq!(
            columns.len(),
            1,
            "case {label:?}: expected exactly one described column, got {fetched}"
        );
        assert_eq!(
            columns[0]["typeName"],
            json!(row.type_name),
            "case {label:?}: expected typeName {:?}, got {}",
            row.type_name,
            columns[0]
        );

        let records = list(&fetched, "Records");
        assert_eq!(
            records.len(),
            1,
            "case {label:?}: expected one row, got {fetched}"
        );
        let cell = records[0][0].clone();
        let expected = (row.expected)();
        assert_eq!(
            cell, expected,
            "case {label:?}: expected {expected}, got {cell}"
        );
    }
}

/// A column DECLARED semi-structured reports the same way: the declaration is
/// what types it, so the values written into it read back as their JSON text —
/// beside an integer column of the same table, which reads back under the
/// numeric member.
#[tokio::test]
async fn a_declared_semi_structured_column_round_trips_its_json_text() {
    let emulator = Emulator::new();
    for ddl in [
        "CREATE TABLE documents (label VARCHAR(16), payload SUPER, revision INTEGER)",
        "INSERT INTO documents VALUES ('counted', 42::super, 1)",
        "INSERT INTO documents VALUES ('named', 'abc'::super, 2)",
        "INSERT INTO documents VALUES ('measured', 2.5::super, 3)",
        "INSERT INTO documents VALUES ('missing', NULL::super, 4)",
    ] {
        let described = describe(&emulator, ddl).await;
        assert_eq!(
            described["Status"], "FINISHED",
            "{ddl} must finish before the stored values can be read back, got {described}"
        );
    }

    let described = describe(
        &emulator,
        "SELECT payload, revision FROM documents ORDER BY revision",
    )
    .await;
    assert_eq!(
        described["Status"], "FINISHED",
        "reading the stored columns back must finish, got {described}"
    );
    let fetched = emulator
        .ok("GetStatementResult", &json!({"Id": described["Id"]}))
        .await;
    let columns = list(&fetched, "ColumnMetadata");
    let names: Vec<&Value> = columns.iter().map(|column| &column["typeName"]).collect();
    assert_eq!(
        names,
        vec![&json!("super"), &json!("int4")],
        "a stored column reports the type its declaration names, got {fetched}"
    );
    assert_eq!(
        list(&fetched, "Records"),
        vec![
            json!([{"stringValue": "42"}, {"longValue": 1}]),
            json!([{"stringValue": "\"abc\""}, {"longValue": 2}]),
            json!([{"stringValue": "2.5"}, {"longValue": 3}]),
            json!([{"isNull": true}, {"longValue": 4}]),
        ],
        "a stored semi-structured value reads back as its JSON text, got {fetched}"
    );
}

/// The same rule on a SERVERLESS WORKGROUP: the engine's type system is the
/// warehouse's whichever compute target a statement names, so a workgroup
/// reports these values exactly as a provisioned cluster does.
#[tokio::test]
async fn a_serverless_workgroup_reports_the_same_json_text() {
    let emulator = Warehouses::new();
    emulator.create_workgroup("semi-structured-workgroup").await;

    for row in rows() {
        let label = row.label;
        let submitted = emulator
            .data_ok(
                "ExecuteStatement",
                &json!({
                    "WorkgroupName": "semi-structured-workgroup",
                    "Database": "dev",
                    "Sql": row.sql,
                    "WaitTimeSeconds": WAIT_SECONDS,
                }),
            )
            .await;
        let described = emulator
            .data_ok("DescribeStatement", &json!({"Id": submitted["Id"]}))
            .await;
        assert_eq!(
            described["Status"], "FINISHED",
            "case {label:?}: {} must run on a workgroup's engine too, got {described}",
            row.sql
        );
        let fetched = emulator
            .data_ok("GetStatementResult", &json!({"Id": described["Id"]}))
            .await;
        let columns = list(&fetched, "ColumnMetadata");
        assert_eq!(
            columns[0]["typeName"],
            json!(row.type_name),
            "case {label:?}: expected typeName {:?} on a workgroup too, got {fetched}",
            row.type_name
        );
        let expected = (row.expected)();
        assert_eq!(
            list(&fetched, "Records")[0][0],
            expected,
            "case {label:?}: expected {expected} on a workgroup too, got {fetched}"
        );
    }
}
