// SPDX-License-Identifier: CC0-1.0

//! The size a statement's result is REPORTED as (`ResultSize`), and the one
//! definition of the text a result's value carries.
//!
//! `DescribeStatementResponse.ResultSize` is "the size in bytes of the returned
//! results", so it is the size of what the warehouse RETURNED for the statement
//! — the rows it sent back, as it sent them — and not of whatever the engine
//! holding those values happens to spend on them in this process. Those are two
//! different numbers, and the second one is [`super::value_bytes`], which bounds
//! what the retained history may hold.
//!
//! A result travels back one RECORD per row: the characters of that row's values
//! ([`value_text`]), plus the fixed framing the record itself is carried in
//! ([`RECORD_FRAMING_BYTES`]). That framing is a cost of the RECORD and not of
//! the values in it — the size this API reports for a result grows by the same
//! amount for every row returned, whether a row carries two values or three, and
//! by the characters of the values themselves — so a result's size is the sum
//! over its rows of the bytes of their values and one framing per row. The
//! column names are described once, ahead of the rows rather than in a record, so
//! they are no part of it, and a result that returned no row returned no bytes.
//!
//! The text of a value is also what the CSV form of a result is written from
//! (`GetStatementResultV2`), so it is stated here once: the size a statement
//! reports and the characters a caller reads back are measured over the same
//! text.

use super::*;

/// One value as the TEXT it carries: the characters the warehouse prints for it.
///
/// A SQL NULL carries no text at all, which is the empty cell; binary carries its
/// bytes as hexadecimal, the text form Amazon Redshift prints a `VARBYTE` value
/// in. An exact-numeric value already carries the decimal text its column's scale
/// calls for ([`super::field_from`]), so it is reported with exactly the digits
/// that column declares.
pub fn value_text(field: &Field) -> String {
    match field {
        Field::isNull(_) => String::new(),
        Field::booleanValue(value) => value.to_string(),
        Field::longValue(value) => value.to_string(),
        Field::doubleValue(value) => value.to_string(),
        Field::stringValue(value) => value.clone(),
        Field::blobValue(value) => hex::encode(value),
    }
}

/// What ONE record of a result costs beyond the characters of its values: the
/// framing the row is returned in, which this API reports as ten bytes a record.
///
/// It is a cost of the RECORD: a record of two values is framed in as many bytes
/// as a record of three, so the figure reported for a result rises by this much
/// per row returned and by nothing per column. A NULL therefore costs nothing of
/// its own — it carries no text — and neither does the number of values a row
/// happens to carry.
const RECORD_FRAMING_BYTES: usize = 10;

/// `ResultSize` for one result set: the bytes the warehouse returned for it — per
/// row of the result, the text of every value in that row ([`value_text`]) and
/// the framing of the record that carried it ([`RECORD_FRAMING_BYTES`]).
///
/// A value's own bytes are the characters it carries, so a result's size is a
/// function of the result alone: the same rows are the same number of bytes
/// whatever storage class the engine happened to keep each value in. A result of
/// no rows returned nothing, so it measures 0.
pub fn result_size(rows: &[Vec<Field>]) -> i64 {
    let mut bytes: usize = 0;
    for row in rows {
        bytes = bytes.saturating_add(RECORD_FRAMING_BYTES);
        for field in row {
            bytes = bytes.saturating_add(value_text(field).len());
        }
    }
    i64::try_from(bytes).unwrap_or(i64::MAX)
}
