// SPDX-License-Identifier: CC0-1.0

//! How the size a statement reports GROWS with the result it returned, driven
//! over the wire — every call below is a real `POST /` with `X-Amz-Target:
//! RedshiftData.<Operation>` dispatched through the router.
//!
//! `DescribeStatement.ResultSize` is "the size in bytes of the returned
//! results", and a result is returned one record per row: each value's text
//! between the two delimiters that enclose it, one separator between two
//! neighbouring values, and the two-byte line break that ends the record. So the
//! size is a closed form over the result's SHAPE,
//!
//! ```text
//! sum over records of (sum over its values of (2 + bytes of text)
//!                      + (values - 1) + 2)
//! ```
//!
//! which this suite asserts as an INVARIANT rather than as one number: over a
//! table of shapes that vary how many records the result has, how many values
//! each carries and how many bytes each value's text takes, the reported size
//! must equal that form — so one more byte of text costs exactly one byte, one
//! more value in every record costs exactly three plus its text, and one more
//! record costs its own values plus its separators and its line break.
//!
//! The last case is the shape of a typical round trip — an integer key, a
//! character label and an exact-numeric amount, over rows of unequal width — read
//! back through both the statement record and the result reader, so the size
//! reported and the rows served cannot disagree.

use serde_json::{json, Value};

use super::emulator::{list, number, wait_for_terminal, Emulator};

/// What one value of a record costs beyond its text: the two delimiters that
/// enclose it.
const VALUE_DELIMITER_BYTES: i64 = 2;

/// What one value costs for standing next to another: the separator between it
/// and its neighbour.
const VALUE_SEPARATOR_BYTES: i64 = 1;

/// What one record costs beyond its values: the line break that ends it.
const RECORD_TERMINATOR_BYTES: i64 = 2;

/// One shape of result: how many values each record carries, and how many bytes
/// of text each record's values carry — one entry per record, so records of
/// unequal width are a shape of their own.
struct Shape {
    label: &'static str,
    values_per_record: usize,
    text_bytes_per_record: &'static [usize],
}

/// The table: one row per shape the closed form generalises over.
const SHAPES: &[Shape] = &[
    Shape {
        label: "one record of one value of one byte",
        values_per_record: 1,
        text_bytes_per_record: &[1],
    },
    Shape {
        label: "one byte more of text, which costs exactly one byte more",
        values_per_record: 1,
        text_bytes_per_record: &[2],
    },
    Shape {
        label: "one value more in the record, which costs three bytes more than its text",
        values_per_record: 2,
        text_bytes_per_record: &[2],
    },
    Shape {
        label: "one record more, which costs its own values and its line break",
        values_per_record: 2,
        text_bytes_per_record: &[2, 2],
    },
    Shape {
        label: "records of unequal width",
        values_per_record: 3,
        text_bytes_per_record: &[3, 9, 30],
    },
    Shape {
        label: "a wide record, where every value carries its own delimiters",
        values_per_record: 8,
        text_bytes_per_record: &[8],
    },
    Shape {
        label: "many narrow records",
        values_per_record: 1,
        text_bytes_per_record: &[1, 1, 1, 1, 1, 1, 1],
    },
    Shape {
        label: "a value of no text at all, which still carries its delimiters",
        values_per_record: 2,
        text_bytes_per_record: &[0],
    },
];

/// The size a statement reports is the closed form over the shape of what it
/// returned, whatever that shape is.
#[tokio::test]
async fn the_reported_size_is_the_closed_form_over_the_results_shape() {
    let emulator = Emulator::new();
    for shape in SHAPES {
        let id = emulator.run(&sql_for(shape)).await;
        let described = wait_for_terminal(&emulator, shape.label, &id).await;
        assert_eq!(
            described["Status"], "FINISHED",
            "case {}: expected a FINISHED statement, got {described}",
            shape.label
        );
        assert_eq!(
            number(&described, "ResultRows"),
            i64::try_from(shape.text_bytes_per_record.len()).unwrap_or(i64::MAX),
            "case {}: the statement must report the records it returned, got {described}",
            shape.label
        );
        let expected = expected_size(shape);
        assert_eq!(
            number(&described, "ResultSize"),
            expected,
            "case {}: expected ResultSize {expected} for {} record(s) of {} value(s), got \
             {described}",
            shape.label,
            shape.text_bytes_per_record.len(),
            shape.values_per_record
        );
    }
}

/// A typical round trip's shape — an integer key, a character label and an
/// exact-numeric amount over rows of unequal width — reports the size of the
/// records it returned, and the rows the reader serves add up to that same
/// number.
#[tokio::test]
async fn a_typical_round_trips_result_reports_the_bytes_its_records_carry() {
    let emulator = Emulator::new();
    emulator
        .run(
            "CREATE TABLE fittings (id INTEGER NOT NULL, label VARCHAR(32) NOT NULL, amount \
             DECIMAL(8,2) NOT NULL)",
        )
        .await;
    emulator
        .run("INSERT INTO fittings VALUES (7, 'bracket', 3.75), (118, 'coupling', 240.05)")
        .await;
    let id = emulator
        .run("SELECT id, label, amount FROM fittings ORDER BY id")
        .await;
    let described = wait_for_terminal(&emulator, "a round trip", &id).await;

    // `7`, `bracket`, `3.75` (3 + 9 + 6) and `118`, `coupling`, `240.05`
    // (5 + 10 + 8), each record carrying its two separators and its line break:
    // 22 bytes and 27.
    let expected = 49;
    assert_eq!(
        number(&described, "ResultSize"),
        expected,
        "a three-value record of {expected} bytes must be reported as such, got {described}"
    );

    let fetched = emulator
        .ok("GetStatementResult", &json!({"Id": id}))
        .await;
    let records = list(&fetched, "Records");
    let derived: i64 = records
        .iter()
        .map(|record| {
            let values = record.as_array().cloned().unwrap_or_default();
            let text: i64 = values.iter().map(served_text_bytes).sum();
            text + i64::try_from(values.len()).unwrap_or(0) * VALUE_DELIMITER_BYTES
                + i64::try_from(values.len().saturating_sub(1)).unwrap_or(0)
                    * VALUE_SEPARATOR_BYTES
                + RECORD_TERMINATOR_BYTES
        })
        .sum();
    assert_eq!(
        derived, expected,
        "the {} record(s) the reader serves must add up to the reported size, got {fetched}",
        records.len()
    );
}

/// The statement one shape is produced by: one `SELECT` of character literals
/// per record, so the result's shape is the statement's own and no relation is
/// needed. Every value of a record carries the same text, whose length is the
/// record's own byte count spread over its values — the LAST value takes the
/// remainder, so a record whose byte count does not divide evenly is still
/// exactly that many bytes.
fn sql_for(shape: &Shape) -> String {
    let records: Vec<String> = shape
        .text_bytes_per_record
        .iter()
        .enumerate()
        .map(|(index, bytes)| {
            let values: Vec<String> = (0..shape.values_per_record)
                .map(|position| {
                    let width = width_of(*bytes, shape.values_per_record, position);
                    let text = "x".repeat(width);
                    // The first record names the columns; the rest line up with
                    // it by position, as `UNION ALL` requires.
                    if index == 0 {
                        format!("'{text}' AS c{position}")
                    } else {
                        format!("'{text}'")
                    }
                })
                .collect();
            format!("SELECT {}", values.join(", "))
        })
        .collect();
    records.join(" UNION ALL ")
}

/// How many bytes of text one value of a record carries: its share of the
/// record's byte count, with the remainder on the last value.
fn width_of(record_bytes: usize, values: usize, position: usize) -> usize {
    let share = record_bytes / values;
    if position + 1 == values {
        record_bytes - share * (values - 1)
    } else {
        share
    }
}

/// The closed form, applied to one shape.
fn expected_size(shape: &Shape) -> i64 {
    let values = i64::try_from(shape.values_per_record).unwrap_or(0);
    shape
        .text_bytes_per_record
        .iter()
        .map(|bytes| {
            i64::try_from(*bytes).unwrap_or(0)
                + values * VALUE_DELIMITER_BYTES
                + (values - 1) * VALUE_SEPARATOR_BYTES
                + RECORD_TERMINATOR_BYTES
        })
        .sum()
}

/// How many bytes one served value's text takes: the characters the warehouse
/// prints for it, as the member it arrived under spells them.
fn served_text_bytes(value: &Value) -> i64 {
    if value.get("isNull").is_some() {
        return 0;
    }
    for member in ["booleanValue", "longValue", "doubleValue"] {
        if let Some(number) = value.get(member) {
            return i64::try_from(number.to_string().len()).unwrap_or(0);
        }
    }
    let text = value
        .get("stringValue")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a served value carries no text member: {value}"));
    i64::try_from(text.len()).unwrap_or(0)
}
