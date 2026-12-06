// SPDX-License-Identifier: CC0-1.0

//! What `ResultSize` COUNTS: the bytes the warehouse returned for a statement's
//! result, driven over the wire — every call below is a real `POST /` with
//! `X-Amz-Target: RedshiftData.<Operation>` dispatched through the router.
//!
//! The rule under test: a result is returned to the client as one record per row,
//! carrying the characters of that row's values plus the fixed framing of the
//! record itself, so the size a statement reports is
//!
//! ```text
//! sum over returned rows of (10 + bytes of that row's values' text)
//! ```
//!
//! The framing is a cost of the RECORD and not of the values in it, so a row of
//! five values is framed in exactly as many bytes as a row of one, and the column
//! names — described once, ahead of the rows, rather than in a record — are no
//! part of it at all. Every case below is one row of a table that varies what the
//! rule generalises over: how many columns a row carries, how many bytes the
//! column names take, how many rows the result has, which TYPE each value is and
//! how many bytes its text takes, a value whose text carries a separator, and a
//! result that returned no row at all. Each case is checked twice: against the
//! number counted by hand from the rule, and against the same number derived from
//! the rows the result reader actually serves, so the size reported and the bytes
//! a caller reads back cannot disagree.

use serde_json::{json, Value};

use super::emulator::{id_of, list, number, wait_for_terminal, Emulator};

/// The relation the sizing cases read: three columns of three different types,
/// so a case's size depends on the TEXT each value carries and not on the
/// storage class the engine kept it in.
const PARTS_DDL: &str = "CREATE TABLE parts (id INTEGER NOT NULL, label VARCHAR(16) NOT NULL, \
                         amount DECIMAL(8,2) NOT NULL)";
const PARTS_ROWS: &str = "INSERT INTO parts VALUES (1, 'bolt', 2.50), (22, 'washer', 10.75)";

/// What one record costs beyond the characters of its values: the framing the
/// row is returned in, which is the same for a record of one value as for a
/// record of five.
const RECORD_FRAMING_BYTES: usize = 10;

/// One row of the sizing table: the statements that prepare the relation, the
/// statement whose result is sized, and the size its record must report —
/// counted by hand from the rule.
struct SizeRow {
    label: &'static str,
    setup: &'static [&'static str],
    sql: &'static str,
    expected: i64,
}

/// The table: one row per shape of result the rule generalises over.
const ROWS: &[SizeRow] = &[
    SizeRow {
        label: "two columns of two rows",
        // `1`, `bolt` (5 bytes of text) and `22`, `washer` (8), a framing each.
        setup: &[PARTS_DDL, PARTS_ROWS],
        sql: "SELECT id, label FROM parts ORDER BY id",
        expected: 33,
    },
    SizeRow {
        label: "three columns of two rows, one of them an exact-numeric column",
        // `1`, `bolt`, `2.50` (9) and `22`, `washer`, `10.75` (13): a third
        // value costs its text and no more framing.
        setup: &[PARTS_DDL, PARTS_ROWS],
        sql: "SELECT id, label, amount FROM parts ORDER BY id",
        expected: 42,
    },
    SizeRow {
        label: "one column of one row",
        setup: &[],
        sql: "SELECT 1 AS n",
        expected: 11,
    },
    SizeRow {
        label: "a long column name, which is no part of the bytes the row carries",
        // The same one-byte value under a fifteen-character name: the name is
        // described ahead of the rows and costs nothing.
        setup: &[PARTS_DDL, PARTS_ROWS],
        sql: "SELECT id AS part_identifier FROM parts WHERE id = 1",
        expected: 11,
    },
    SizeRow {
        label: "a multi-byte column name, which costs nothing either",
        setup: &[],
        sql: "SELECT 1 AS \"é\"",
        expected: 11,
    },
    SizeRow {
        label: "five columns of one row, which costs one framing and five texts",
        setup: &[],
        sql: "SELECT 1 AS a, 2 AS b, 3 AS c, 4 AS d, 5 AS e",
        expected: 15,
    },
    SizeRow {
        label: "three rows of one column, which costs a framing per row",
        // `1` (11), `22` (12) and `333` (13).
        setup: &[],
        sql: "SELECT 1 AS n UNION ALL SELECT 22 UNION ALL SELECT 333",
        expected: 36,
    },
    SizeRow {
        label: "four rows of one column, which costs four framings",
        // `alpha` (15), `bravo` (15), `charlie` (17) and `delta` (15).
        setup: &[],
        sql: "SELECT 'alpha' AS title UNION ALL SELECT 'bravo' UNION ALL SELECT 'charlie' UNION \
              ALL SELECT 'delta'",
        expected: 62,
    },
    SizeRow {
        label: "a NULL, which carries no text at all",
        setup: &[],
        sql: "SELECT 'x' AS a, NULL AS b",
        expected: 11,
    },
    SizeRow {
        label: "text counted in the bytes it takes, not the characters it spells",
        // `é` is one character of two bytes, so this value's text is 3 bytes.
        setup: &[],
        sql: "SELECT 'hé' AS t",
        expected: 13,
    },
    SizeRow {
        label: "a value whose own text carries a separator, counted as its bytes",
        // `a,b` is three bytes of text like any other three.
        setup: &[],
        sql: "SELECT 'a,b' AS t",
        expected: 13,
    },
    SizeRow {
        label: "an approximate-numeric value, which carries the digits it prints",
        setup: &[],
        sql: "SELECT 1.5 AS ratio",
        expected: 13,
    },
    SizeRow {
        label: "booleans, which carry the text they print",
        // `true` (4) and `false` (5), one row each.
        setup: &[
            "CREATE TABLE flags (flag BOOLEAN)",
            "INSERT INTO flags (flag) VALUES (1), (0)",
        ],
        sql: "SELECT flag FROM flags ORDER BY flag DESC",
        expected: 29,
    },
    SizeRow {
        label: "binary, which carries its bytes as hexadecimal",
        // Two bytes print as the four characters `6162`.
        setup: &[],
        sql: "SELECT x'6162' AS raw",
        expected: 14,
    },
    SizeRow {
        label: "an empty result set, which returned no row and so no byte",
        setup: &[PARTS_DDL, PARTS_ROWS],
        sql: "SELECT id FROM parts WHERE id < 0",
        expected: 0,
    },
];

/// `ResultSize` is the bytes the warehouse returned for the result: the text of
/// every value of every record it sent, and one record framing per row.
#[tokio::test]
async fn result_size_is_the_bytes_the_rows_were_returned_in() {
    for case in ROWS {
        // One emulator per case, so a case's relation is the only one its
        // statement can read.
        let emulator = Emulator::new();
        for statement in case.setup {
            emulator.run(statement).await;
        }
        let id = emulator.run(case.sql).await;
        let described = wait_for_terminal(&emulator, case.label, &id).await;
        assert_eq!(
            described["Status"], "FINISHED",
            "case {}: expected a FINISHED statement, got {described}",
            case.label
        );
        let reported = number(&described, "ResultSize");
        assert_eq!(
            reported, case.expected,
            "case {}: expected ResultSize {}, got {reported} in {described}",
            case.label, case.expected
        );

        // The same number, derived from the rows the reader serves: the size
        // reported and the result read back cannot disagree.
        let fetched = emulator
            .ok("GetStatementResult", &json!({"Id": id}))
            .await;
        let derived = returned_bytes(&list(&fetched, "Records"));
        assert_eq!(
            reported, derived,
            "case {}: ResultSize {reported} must be the {derived} bytes the {} row(s) the reader \
             serves were returned in, got {fetched}",
            case.label,
            list(&fetched, "Records").len()
        );
    }
}

/// Every reader of a statement's record reports that one number: a batch's
/// statements each report the size of what THEY returned, and the record read
/// back for one position of the batch reports the same.
#[tokio::test]
async fn a_batch_statement_reports_the_bytes_its_own_rows_were_returned_in() {
    let emulator = Emulator::new();
    let batched = emulator
        .batch_and_wait(&json!({
            "ClusterIdentifier": "my-cluster",
            "Database": "dev",
            "DbUser": "awsuser",
            "Sqls": [PARTS_DDL, PARTS_ROWS, "SELECT id, label FROM parts ORDER BY id"],
        }))
        .await;
    let id = id_of(&batched);
    let described = wait_for_terminal(&emulator, "a batch", &id).await;

    // The statements that returned no result set returned no bytes; the third
    // returned two records — `1`, `bolt` (15 bytes) and `22`, `washer` (18).
    let expected = [0, 0, 33];
    let subs = list(&described, "SubStatements");
    assert_eq!(
        subs.len(),
        expected.len(),
        "one SubStatements entry per submitted statement, got {described}"
    );
    for (index, sub) in subs.iter().enumerate() {
        assert_eq!(
            number(sub, "ResultSize"),
            expected[index],
            "case statement {}: expected ResultSize {}, got {sub}",
            index + 1,
            expected[index]
        );
    }

    // The record read back for one POSITION of the batch reports the same size
    // for that statement as the batch's own list does. A position is addressed
    // by the 1-based suffix `SubStatementData.Id` documents.
    for (index, expected) in expected.iter().enumerate() {
        let addressed = emulator
            .ok(
                "DescribeStatement",
                &json!({"Id": format!("{id}:{}", index + 1)}),
            )
            .await;
        let narrowed = list(&addressed, "SubStatements");
        assert_eq!(
            narrowed.len(),
            1,
            "case statement {}: addressing one position reports that statement alone, got \
             {addressed}",
            index + 1
        );
        assert_eq!(
            number(&narrowed[0], "ResultSize"),
            *expected,
            "case statement {}: the addressed record must report ResultSize {expected}, got \
             {addressed}",
            index + 1
        );
    }
}

/// The rule, applied to the rows a reader served: per record its framing, and per
/// value of that record the bytes of its text.
fn returned_bytes(records: &[Value]) -> i64 {
    let mut bytes: usize = 0;
    for row in records {
        let values = row.as_array().map(Vec::as_slice).unwrap_or_default();
        bytes += RECORD_FRAMING_BYTES;
        for field in values {
            bytes += text_bytes(field);
        }
    }
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

/// How many bytes one served value's text takes: the characters the warehouse
/// prints for it, as the member the value arrived under spells them. A NULL
/// prints nothing; binary arrives base64-encoded on the wire and prints as two
/// hexadecimal characters per byte, so its text is twice the bytes that encoding
/// carries (three per four characters, less its padding).
fn text_bytes(field: &Value) -> usize {
    if field.get("isNull").is_some() {
        return 0;
    }
    if let Some(value) = field.get("booleanValue").and_then(Value::as_bool) {
        return value.to_string().len();
    }
    if let Some(value) = field.get("longValue").and_then(Value::as_i64) {
        return value.to_string().len();
    }
    if let Some(value) = field.get("doubleValue").and_then(Value::as_f64) {
        return value.to_string().len();
    }
    if let Some(value) = field.get("stringValue").and_then(Value::as_str) {
        return value.len();
    }
    let encoded = field
        .get("blobValue")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a served value carries none of the modelled members: {field}"));
    let padding = encoded.chars().filter(|character| *character == '=').count();
    (encoded.len() / 4 * 3 - padding) * 2
}
