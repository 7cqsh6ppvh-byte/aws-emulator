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
//! A result travels back one RECORD per row, in the delimited character form a
//! result set is returned in: each value's text enclosed by the pair of
//! delimiters that bounds it, one separator between two neighbouring values, and
//! the line break that ends the record — two bytes, the CRLF such a record is
//! delimited by (RFC 4180 §2: "Each record is located on a separate line,
//! delimited by a line break (CRLF)"). So the bytes a result returned are the
//! bytes of those records ([`result_size`]) — the accounting Amazon Redshift's
//! own `SYS_QUERY_HISTORY.returned_bytes` ("the total size, in bytes, of the
//! returned data") reports for the query. The column names are described once,
//! ahead of the rows rather than in a record, so they are no part of it, and a
//! result that returned no row returned no bytes.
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

/// What ONE value of a record costs beyond its text: the pair of delimiters that
/// encloses it, one before and one after. A NULL carries no text at all, so it
/// costs exactly this.
const VALUE_DELIMITER_BYTES: usize = 2;

/// What ONE value costs for standing next to another: the single separator
/// between two neighbouring values. A record of `n` values carries `n - 1` of
/// them, and a record of one value carries none.
const VALUE_SEPARATOR_BYTES: usize = 1;

/// What ONE record costs beyond its values: the line break that ends it, which is
/// the two-byte CRLF the delimited form specifies.
const RECORD_TERMINATOR_BYTES: usize = 2;

/// `ResultSize` for one result set: the bytes the warehouse returned for it — one
/// record per row of the result, each carrying every value of that row as its
/// text ([`value_text`]) between the delimiters that enclose it
/// ([`VALUE_DELIMITER_BYTES`]), the separators between neighbouring values
/// ([`VALUE_SEPARATOR_BYTES`]) and the line break that ends the record
/// ([`RECORD_TERMINATOR_BYTES`]).
///
/// A value's own bytes are the characters it carries, so a result's size is a
/// function of the result alone: the same rows are the same number of bytes
/// whatever storage class the engine happened to keep each value in, and a NULL
/// carries no text — only the delimiters of the empty cell that says so. A result
/// of no rows returned nothing, so it measures 0.
pub fn result_size(rows: &[Vec<Field>]) -> i64 {
    let mut bytes: usize = 0;
    for row in rows {
        bytes = bytes
            .saturating_add(RECORD_TERMINATOR_BYTES)
            .saturating_add(row.len().saturating_sub(1).saturating_mul(VALUE_SEPARATOR_BYTES));
        for field in row {
            bytes = bytes
                .saturating_add(VALUE_DELIMITER_BYTES)
                .saturating_add(value_text(field).len());
        }
    }
    i64::try_from(bytes).unwrap_or(i64::MAX)
}
