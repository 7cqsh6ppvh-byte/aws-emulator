// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ARRAY forms a published PostgreSQL engine endpoint serves: the
//! constructor, a subscript of one, the concatenation of one, the length of one of its
//! dimensions, and a comparison quantified over one.
//!
//! The rules under test:
//!
//! * `ARRAY[<expression>, …]` is an array VALUE, written back to a client in the text form
//!   PostgreSQL writes an array in (`{1,2,3}`), and the nested form is the multidimensional
//!   array it denotes;
//! * a subscript reads one element under PostgreSQL's "one-based numbering convention", and
//!   "subscripting an array outside its bounds … yields a null result" rather than an error;
//! * `||` concatenates an array with an element, with another array, and with an element on
//!   either side;
//! * `array_length(<array>, <dimension>)` "returns the length of the requested array
//!   dimension", and nothing at all for a dimension the array does not have;
//! * the type each column is described under is the array of its ELEMENTS' type, because a
//!   client picks its decoder by that type.
//!
//! The tables span what the rules generalise over — the element type, the element count, the
//! nesting, the subscript position (the first, the last, one past the end, one below the
//! first), the side a concatenated element sits on, and the dimension asked for — rather than
//! the one statement a recording carried.

use crate::db_instance_engine_endpoint::{
    available_instance, postgres_login, PostgresSession, Rows, Transport,
};
use crate::db_instances::emulator;

/// The master user every instance here is created with, and its test password — the suite's
/// own, as every engine-endpoint suite has.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-99";
/// The `DBName` every instance here is created with.
const DATABASE: &str = "appdb";

/// The `pg_type` OIDs the row description carries for the columns asserted below. Source: the
/// OIDs of those types in PostgreSQL's own `pg_type` — `int8` 20, `int4` 23, `text` 25,
/// `bool` 16, and the array of a type at its own OID (`int8[]` 1016, `float8[]` 1022,
/// `text[]` 1009).
const BOOLEAN_OID: i32 = 16;
const BIGINT_OID: i32 = 20;
const INTEGER_OID: i32 = 23;
const TEXT_OID: i32 = 25;
const TEXT_ARRAY_OID: i32 = 1009;
const BIGINT_ARRAY_OID: i32 = 1016;
const DOUBLE_ARRAY_OID: i32 = 1022;

/// `[(name, value.to_string()), ..]` — the query parameters of one call.
macro_rules! params {
    ($($name:expr => $value:expr),* $(,)?) => {
        [$(($name, $value.to_string())),*]
    };
}

/// A PostgreSQL instance with a session open on its published endpoint.
async fn postgres_session(
    identifier: &str,
) -> (smithy_server_runtime::MultiServiceRouter, PostgresSession) {
    let router = emulator();
    let (address, port) = available_instance(
        &router,
        identifier,
        "postgres",
        &params!["EngineVersion" => "16.4"],
    )
    .await;
    let session = postgres_login(
        &address,
        port,
        // The default parameter group of this engine admits no login in the clear, so the
        // session is opened the way a client does: the in-band upgrade first.
        Transport::Tls,
        MASTER_USER,
        MASTER_PASSWORD,
        Some(DATABASE),
    )
    .await
    .expect("the master user must be admitted");
    (router, session)
}

/// The rows a statement answered with, which it has to answer at all.
async fn rows(session: &mut PostgresSession, sql: &str) -> Rows {
    session
        .query(sql)
        .await
        .unwrap_or_else(|refusal| panic!("{sql:?} must run, got {refusal:?}"))
}

/// Assert that `sql` answers one row of one column carrying `expected` (`None` for SQL NULL)
/// under the type `type_oid`.
async fn assert_one_value(
    session: &mut PostgresSession,
    case: &str,
    sql: &str,
    expected: Option<&str>,
    type_oid: i32,
) {
    let read = rows(session, sql).await;
    let answered = read
        .rows
        .first()
        .and_then(|row| row.first().cloned())
        .unwrap_or_else(|| panic!("case {case:?}: expected one row of one column, got {read:?}"));
    assert_eq!(
        answered.as_deref(),
        expected,
        "case {case:?}: expected {expected:?}, got {answered:?}"
    );
    assert_eq!(
        read.type_oids.first().copied(),
        Some(type_oid),
        "case {case:?}: expected the column to be described under type {type_oid}, got {:?}",
        read.type_oids
    );
}

#[tokio::test]
async fn an_array_constructor_answers_the_array_value_it_denotes() {
    let (_router, mut session) = postgres_session("emu-pg-array-value").await;
    // A stored row too, so an array is built out of a COLUMN's values and not only out of
    // literals the statement carries.
    for setup in [
        "CREATE TABLE readings (id int, low int, high int, label text)",
        "INSERT INTO readings (id, low, high, label) VALUES (1, 10, 30, 'north')",
    ] {
        rows(&mut session, setup).await;
    }

    // (case, the statement, the value PostgreSQL answers, the type its column carries)
    let cases: &[(&str, &str, Option<&str>, i32)] = &[
        (
            "whole numbers",
            "SELECT ARRAY[1,2,3]",
            Some("{1,2,3}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "one element",
            "SELECT ARRAY[7]",
            Some("{7}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "many elements, which is the list a client binds",
            "SELECT ARRAY[1,2,3,4,5,6,7,8]",
            Some("{1,2,3,4,5,6,7,8}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "fractions, which are a floating-point array",
            "SELECT ARRAY[1.5,2.25]",
            Some("{1.5,2.25}"),
            DOUBLE_ARRAY_OID,
        ),
        (
            "text, quoted only where the syntax needs it",
            "SELECT ARRAY['alice','a,b','']",
            Some("{alice,\"a,b\",\"\"}"),
            TEXT_ARRAY_OID,
        ),
        (
            "the null element",
            "SELECT ARRAY[1,NULL,3]",
            Some("{1,NULL,3}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "a nested constructor, which is the multidimensional array",
            "SELECT ARRAY[[1,2,3],[4,5,6]]",
            Some("{{1,2,3},{4,5,6}}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "elements the engine computes",
            "SELECT ARRAY[1+1, 2*3]",
            Some("{2,6}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "elements read out of a stored row",
            "SELECT ARRAY[low, high] FROM readings WHERE id = 1",
            Some("{10,30}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "a stored text value beside a literal",
            "SELECT ARRAY[label, 'south'] FROM readings WHERE id = 1",
            Some("{north,south}"),
            TEXT_ARRAY_OID,
        ),
    ];
    for (case, sql, expected, type_oid) in cases {
        assert_one_value(&mut session, case, sql, *expected, *type_oid).await;
    }
}

#[tokio::test]
async fn a_subscript_reads_one_element_and_answers_nothing_outside_the_bounds() {
    let (_router, mut session) = postgres_session("emu-pg-array-subscript").await;

    // (case, the statement, the value PostgreSQL answers, the type its column carries)
    let cases: &[(&str, &str, Option<&str>, i32)] = &[
        (
            "the first element, which is subscript 1",
            "SELECT (ARRAY[10,20,30])[1]",
            Some("10"),
            BIGINT_OID,
        ),
        (
            "an element in the middle",
            "SELECT (ARRAY[10,20,30])[2]",
            Some("20"),
            BIGINT_OID,
        ),
        (
            "the last element",
            "SELECT (ARRAY[10,20,30])[3]",
            Some("30"),
            BIGINT_OID,
        ),
        (
            "one past the end, which is a null result and no error",
            "SELECT (ARRAY[10,20,30])[4]",
            None,
            TEXT_OID,
        ),
        (
            "below the first, which is also outside the bounds",
            "SELECT (ARRAY[10,20,30])[0]",
            None,
            TEXT_OID,
        ),
        (
            "a text element",
            "SELECT (ARRAY['alice','bob'])[2]",
            Some("bob"),
            TEXT_OID,
        ),
        (
            "an element that is the null element",
            "SELECT (ARRAY[1,NULL,3])[2]",
            None,
            TEXT_OID,
        ),
        (
            "a chain of subscripts, which reads an element of the inner dimension",
            "SELECT (ARRAY[[1,2,3],[4,5,6]])[2][3]",
            Some("6"),
            BIGINT_OID,
        ),
        (
            "a subscript the engine computes",
            "SELECT (ARRAY[10,20,30])[1+1]",
            Some("20"),
            BIGINT_OID,
        ),
    ];
    for (case, sql, expected, type_oid) in cases {
        assert_one_value(&mut session, case, sql, *expected, *type_oid).await;
    }
}

#[tokio::test]
async fn a_concatenation_grows_the_array_on_either_side() {
    let (_router, mut session) = postgres_session("emu-pg-array-concat").await;

    // (case, the statement, the value PostgreSQL answers, the type its column carries)
    let cases: &[(&str, &str, Option<&str>, i32)] = &[
        (
            "an element pushed onto the end",
            "SELECT ARRAY[3,1,2] || 4",
            Some("{3,1,2,4}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "an element pushed onto the beginning",
            "SELECT 0 || ARRAY[3,1,2]",
            Some("{0,3,1,2}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "two arrays",
            "SELECT ARRAY[1,2] || ARRAY[3,4]",
            Some("{1,2,3,4}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "a concatenation of a concatenation",
            "SELECT ARRAY[1] || 2 || 3",
            Some("{1,2,3}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "an element onto an array of one",
            "SELECT ARRAY[1] || 2",
            Some("{1,2}"),
            BIGINT_ARRAY_OID,
        ),
        (
            "a text element onto a text array",
            "SELECT ARRAY['alice'] || 'bob'",
            Some("{alice,bob}"),
            TEXT_ARRAY_OID,
        ),
        (
            "a null operand, which makes the whole concatenation null",
            "SELECT ARRAY[1,2] || NULL",
            None,
            TEXT_OID,
        ),
    ];
    for (case, sql, expected, type_oid) in cases {
        assert_one_value(&mut session, case, sql, *expected, *type_oid).await;
    }

    // `||` over two values that are no arrays is still the engine's own string operator: the
    // array operator is the one an ARRAY operand makes it.
    assert_one_value(
        &mut session,
        "two strings concatenated",
        "SELECT 'a' || 'b'",
        Some("ab"),
        TEXT_OID,
    )
    .await;
}

#[tokio::test]
async fn a_dimensions_length_is_the_number_of_elements_it_carries() {
    let (_router, mut session) = postgres_session("emu-pg-array-length").await;

    // (case, the statement, the value PostgreSQL answers, the type its column carries)
    let cases: &[(&str, &str, Option<&str>, i32)] = &[
        (
            "the first dimension of a flat array",
            "SELECT array_length(ARRAY[1,2,3], 1)",
            Some("3"),
            INTEGER_OID,
        ),
        (
            "the first dimension of a nested array",
            "SELECT array_length(ARRAY[[1,2,3],[4,5,6]], 1)",
            Some("2"),
            INTEGER_OID,
        ),
        (
            "the second dimension of a nested array",
            "SELECT array_length(ARRAY[[1,2,3],[4,5,6]], 2)",
            Some("3"),
            INTEGER_OID,
        ),
        (
            "a dimension the array does not have",
            "SELECT array_length(ARRAY[1,2,3], 2)",
            None,
            INTEGER_OID,
        ),
        (
            "a dimension below the first, which no array has",
            "SELECT array_length(ARRAY[1,2,3], 0)",
            None,
            INTEGER_OID,
        ),
        (
            "the length of a concatenation",
            "SELECT array_length(ARRAY[1,2] || 3, 1)",
            Some("3"),
            INTEGER_OID,
        ),
    ];
    for (case, sql, expected, type_oid) in cases {
        assert_one_value(&mut session, case, sql, *expected, *type_oid).await;
    }
}

#[tokio::test]
async fn the_array_forms_serve_one_statement_and_the_rows_of_a_table_together() {
    let (_router, mut session) = postgres_session("emu-pg-array-rows").await;
    for setup in [
        "CREATE TABLE members (name text, rank int)",
        "INSERT INTO members (name, rank) VALUES ('alice', 1)",
        "INSERT INTO members (name, rank) VALUES ('bob', 2)",
        "INSERT INTO members (name, rank) VALUES ('carol', 3)",
    ] {
        rows(&mut session, setup).await;
    }

    // Every form at once, in ONE statement, as an application sends them: the subscript, the
    // concatenation, a dimension's length, the quantified comparison over a constructed array,
    // and a subscript outside the bounds.
    let read = rows(
        &mut session,
        "SELECT (ARRAY[10,20,30])[1], ARRAY[3,1,2] || 4, \
         array_length(ARRAY[[1,2,3],[4,5,6]], 2), 2 = ANY(ARRAY[1,2,3]), (ARRAY[10,20,30])[4]",
    )
    .await;
    assert_eq!(
        read.rows,
        vec![vec![
            Some("10".to_string()),
            Some("{3,1,2,4}".to_string()),
            Some("3".to_string()),
            Some("t".to_string()),
            None,
        ]],
        "every array form of one statement must answer its own value, got {read:?}"
    );
    assert_eq!(
        read.type_oids,
        vec![
            BIGINT_OID,
            BIGINT_ARRAY_OID,
            INTEGER_OID,
            BOOLEAN_OID,
            TEXT_OID
        ],
        "each column must be described under the type a client decodes it with, got {read:?}"
    );

    // And over a TABLE's rows: the array a statement builds out of a column, the membership
    // test every driver writes as `= ANY(…)`, and a subscript of the array built per row.
    let read = rows(
        &mut session,
        "SELECT name, (ARRAY[rank, rank * 10])[2] FROM members \
         WHERE rank = ANY(ARRAY[1,3]) ORDER BY name",
    )
    .await;
    assert_eq!(
        read.rows,
        vec![
            vec![Some("alice".to_string()), Some("10".to_string())],
            vec![Some("carol".to_string()), Some("30".to_string())],
        ],
        "the array forms must be computed per row, got {read:?}"
    );
}
