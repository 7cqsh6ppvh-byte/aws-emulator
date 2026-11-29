// SPDX-License-Identifier: CC0-1.0

//! Whether a catalog column may be read from the leaf a SELF-DESCRIBING object stores for
//! it.
//!
//! An object of a columnar format carries its own schema, so a read of it has two
//! statements about every column: the type the FILE stores the values as, and the type the
//! catalog entry DECLARES for the column. A client that evolves a table's schema makes the
//! two differ, and what may be read then is not a free reinterpretation of the bytes: a
//! declaration of the same type family as the stored leaf is read (a wider integer type over
//! a narrower stored one included), a declaration of another family is not readable from
//! those bytes at all, and a stored value outside the range of the declared type is not a
//! value of it — so neither is reinterpreted or truncated. The two fail in different classes of
//! Hive's own: a declaration the file's schema CONTRADICTS is bad data for the table, while a
//! value the declared type cannot hold is the reader giving up on the object it was decoding.
//!
//! What the two formats' own vocabularies share is the FAMILY: integers, floating-point
//! numbers, booleans and character/byte data. A declaration this module places in none of
//! them — a calendar value, an exact-numeric value, a collection or a record — and a leaf of
//! none of them are left to the reader, which holds every such value as the text the format
//! decoded it to.

use ::service_com_amazonaws_glue_awsglue::state as glue_state;

use super::parquet_objects::{LeafType, LeafValue};
use super::{DeclaredColumn, Failure};

/// The TYPE FAMILY a stored leaf or a declared column belongs to: what the two vocabularies
/// have in common, and so what decides whether one can be read as the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    /// An integral number, of the width the member carries.
    Integer(IntegerWidth),
    /// A floating-point number.
    Floating,
    /// A boolean.
    Boolean,
    /// Character or byte data: text, a bounded character type, and raw bytes — one family,
    /// because a byte array is what a columnar format stores every one of them as.
    Characters,
}

/// How wide an integral type is, as the values it can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IntegerWidth {
    /// The largest value of the type, which is what a stored value has to fit in.
    max: i64,
    /// The smallest value of the type.
    min: i64,
}

/// The integral types Hive declares, with the range of each.
///
/// Source: the Data Catalog's own integral column types — `tinyint` (8-bit), `smallint`
/// (16-bit), `int`/`integer` (32-bit) and `bigint` (64-bit) — each over the range of a signed
/// number of that width.
const TINYINT: IntegerWidth = IntegerWidth {
    max: i8::MAX as i64,
    min: i8::MIN as i64,
};
/// See [`TINYINT`].
const SMALLINT: IntegerWidth = IntegerWidth {
    max: i16::MAX as i64,
    min: i16::MIN as i64,
};
/// See [`TINYINT`].
const INT: IntegerWidth = IntegerWidth {
    max: i32::MAX as i64,
    min: i32::MIN as i64,
};
/// See [`TINYINT`].
const BIGINT: IntegerWidth = IntegerWidth {
    max: i64::MAX,
    min: i64::MIN,
};

/// Why `column` cannot be read from the leaf `held` of the object at `split`, or `None` when
/// it can.
///
/// Two refusals, in this order: a declaration of another type family cannot be read from
/// those bytes at all, and a value the declared type has no room for is not a value of it.
/// Everything else is readable — including a declaration WIDER than the stored leaf, which is
/// the schema change a client makes to keep older files readable.
///
/// `field` is the name the FILE declares the leaf under, which is the field such a failure
/// names: under position-based resolution the leaf read at a column's ordinal is a field of
/// another name than the declaration's, and the message states the field it actually read.
pub fn refusal(
    split: &str,
    field: &str,
    column: &DeclaredColumn,
    held: &LeafValue,
) -> Option<Failure> {
    let stored = family_of_leaf(held.stored)?;
    let declared = family_of_declaration(&column.data_type)?;
    if !same_family(stored, declared) {
        return Some(incompatible(split, field, column, held.stored));
    }
    let Family::Integer(declared) = declared else {
        return None;
    };
    // The stored leaf is an integer, so its value is one — and a value the declared type has
    // no room for stops the read rather than being narrowed to fit. A value of the stored
    // width that this platform cannot read as a number at all is left to the reader.
    let value: i64 = held.cell.text().trim().parse().ok()?;
    if value > declared.max || value < declared.min {
        return Some(out_of_range(split));
    }
    None
}

/// Whether a column DECLARED in the family `declared` can be read from a leaf stored in the
/// family `stored`.
///
/// The same family, whatever the width: a wider integral declaration over a narrower stored
/// integer is the schema change that keeps older files readable, and the width is judged on
/// the VALUE rather than on the declaration ([`refusal`]).
fn same_family(stored: Family, declared: Family) -> bool {
    matches!(
        (stored, declared),
        (Family::Integer(..), Family::Integer(..))
            | (Family::Floating, Family::Floating)
            | (Family::Boolean, Family::Boolean)
            | (Family::Characters, Family::Characters)
    )
}

/// The family a stored leaf belongs to, or `None` for a leaf whose family these two
/// vocabularies do not share.
fn family_of_leaf(stored: LeafType) -> Option<Family> {
    match stored {
        LeafType::Boolean => Some(Family::Boolean),
        LeafType::Int32 => Some(Family::Integer(INT)),
        LeafType::Int64 => Some(Family::Integer(BIGINT)),
        LeafType::Float | LeafType::Double => Some(Family::Floating),
        LeafType::ByteArray => Some(Family::Characters),
        LeafType::Other => None,
    }
}

/// The family the Hive type `declared` belongs to, or `None` for a declaration outside the
/// families the two vocabularies share.
///
/// The BASE name decides it, so a bounded character type and a parameterised one are read as
/// the family they belong to whatever their parameters say.
fn family_of_declaration(declared: &str) -> Option<Family> {
    match glue_state::base_hive_type(declared).as_str() {
        "tinyint" | "byte" => Some(Family::Integer(TINYINT)),
        "smallint" | "short" => Some(Family::Integer(SMALLINT)),
        "int" | "integer" => Some(Family::Integer(INT)),
        "bigint" | "long" => Some(Family::Integer(BIGINT)),
        "float" | "double" | "real" => Some(Family::Floating),
        "boolean" => Some(Family::Boolean),
        "string" | "varchar" | "char" | "binary" => Some(Family::Characters),
        _ => None,
    }
}

/// How Hive classifies DATA that is not what the table declares: the bytes the object holds
/// under a column are not readable as that column's declared type, which is what the file's
/// own schema says about it — known before a value of it is read.
const HIVE_BAD_DATA: &str = "HIVE_BAD_DATA";

/// What Hive's message for that class says after the code: the file the read went through is
/// MALFORMED for the table it is read through, which is the sentence the class is stated in
/// before the field is named. Fixed text.
const MALFORMED_PARQUET_FILE: &str = "Malformed Parquet file.";

/// The failure a column declared in another type family than the leaf stored for it reports.
///
/// Hive's class for data that is not what the table declares, the sentence that class is
/// stated in, and then the field the file holds, the type the FILE stores it as, where that
/// file is, the type the TABLE declares, and the object the read failed on once more in
/// brackets — the locator a client reads the offending file off the message by. The two
/// schemas contradict each other whatever any record holds, so this is reported on the FILE
/// rather than as a split the reader got part way through — which is what tells its wording
/// from [`out_of_range`]'s.
///
/// The FIELD is the file schema's own name for the leaf that was read, never the catalog
/// declaration's name for the column that read it: the two differ exactly where a read
/// resolves its columns by ordinal position, and what the message describes is the field in
/// the file the declaration collides with.
///
/// Source: Athena's own troubleshooting reference for this class, which states the sentence
/// for a Parquet column whose stored type the table's declaration contradicts. The declared
/// type is stated as the name Athena's SQL gives it
/// (`super::super::hive_types::reported_type`) — the name the engine reading the column knows
/// it by, and the one the harness's own expectation for this failure carries. Every
/// declaration that reaches here HAS such a name: a collection or record type, the one kind
/// that has none, belongs to no family this reading shares with the file's own vocabulary and
/// is never refused here ([`family_of_declaration`]), so one message never mixes the two
/// vocabularies.
fn incompatible(
    split: &str,
    field: &str,
    column: &DeclaredColumn,
    stored: LeafType,
) -> Failure {
    let declared = super::super::hive_types::reported_type(&column.data_type)
        .unwrap_or_else(|| column.data_type.clone());
    Failure::classified(
        format!(
            "{HIVE_BAD_DATA}: {MALFORMED_PARQUET_FILE} Field {field}'s type {} in parquet \
             file {split} is incompatible with type {declared} defined in table schema \
             [{split}]",
            stored.name(),
        ),
        super::super::ERROR_CATEGORY_USER,
        super::super::ERROR_TYPE_CONTRADICTED_DECLARATION,
    )
}

/// How Hive classifies a read its own CURSOR over the data gave up part way through: the
/// file's schema is one the table can be read through, and what stopped the read is a value
/// one record carries.
const HIVE_CURSOR_ERROR: &str = "HIVE_CURSOR_ERROR";

/// What that message says after the code: the reader could not read the Parquet object, which
/// it names. Fixed text in front of the object's URI, the one variable part.
const FAILED_TO_READ_PARQUET: &str = "Failed to read Parquet file:";

/// The failure a stored value the declared type has no room for reports.
///
/// A VALUE stops this read rather than the file's own schema: the column is declared in the
/// family the file stores it in, and what the declared type cannot hold is the value one
/// record carries — so this is the reader giving up on the object it was decoding, reported in
/// Hive's cursor-error class naming the file it could not read, rather than a contradiction
/// between the two schemas ([`incompatible`]).
fn out_of_range(split: &str) -> Failure {
    Failure::classified(
        format!("{HIVE_CURSOR_ERROR}: {FAILED_TO_READ_PARQUET} {split}"),
        super::super::ERROR_CATEGORY_USER,
        super::super::ERROR_TYPE_READ_GAVE_UP,
    )
}

#[cfg(test)]
mod tests {
    use super::super::parquet_objects::Cell;
    use super::*;

    /// One declared column.
    fn column(name: &str, data_type: &str) -> DeclaredColumn {
        DeclaredColumn {
            name: name.to_string(),
            data_type: data_type.to_string(),
            comment: None,
        }
    }

    /// One stored leaf.
    fn leaf(text: &str, stored: LeafType) -> LeafValue {
        LeafValue {
            cell: Cell::Text(text.to_string()),
            stored,
        }
    }

    /// One row of the table below: the case, the name the FILE declares the leaf under, the
    /// stored leaf, the name the catalog declares the reading column under, that column's
    /// declared type, and the refusal's own text — `None` where the column reads.
    type Row = (
        &'static str,
        &'static str,
        LeafValue,
        &'static str,
        &'static str,
        Option<&'static str>,
    );

    /// A declaration of the stored leaf's own family is read, a wider integral declaration
    /// over a narrower stored integer is read, a declaration of another family is not, and a
    /// stored value the declared type has no room for is not.
    ///
    /// The rows differ along the stored type, the declared type, the direction of the width
    /// change, the value stored, and whether the FILE's field is the declared column's name or
    /// another one — which is what a read resolving its columns by ordinal position hands in.
    #[test]
    fn a_column_is_read_from_a_leaf_of_its_own_family_that_holds_its_value() {
        let cases: Vec<Row> = vec![
            (
                "the declared type the file stores",
                "id",
                leaf("7", LeafType::Int32),
                "id",
                "int",
                None,
            ),
            (
                "a wider integral declaration over a narrower stored integer",
                "id",
                leaf("7", LeafType::Int32),
                "id",
                "bigint",
                None,
            ),
            (
                "a narrower declaration the stored value still fits",
                "id",
                leaf("7", LeafType::Int64),
                "id",
                "smallint",
                None,
            ),
            (
                "text stored as a byte array, declared as a bounded character type",
                "name",
                leaf("alpha", LeafType::ByteArray),
                "name",
                "varchar(10)",
                None,
            ),
            (
                "a floating-point leaf declared as the wider floating-point type",
                "ratio",
                leaf("1.5", LeafType::Float),
                "ratio",
                "double",
                None,
            ),
            (
                "a leaf whose family the two vocabularies do not share",
                "day",
                leaf("2024-01-02", LeafType::Other),
                "day",
                "date",
                None,
            ),
            (
                "an integral leaf declared as character data",
                "id",
                leaf("7", LeafType::Int32),
                "id",
                "string",
                Some(
                    "HIVE_BAD_DATA: Malformed Parquet file. Field id's type INT32 in parquet \
                     file s3://b/p/f is incompatible with type varchar defined in table \
                     schema [s3://b/p/f]",
                ),
            ),
            (
                "character data declared as an integral type",
                "name",
                leaf("alpha", LeafType::ByteArray),
                "name",
                "int",
                Some(
                    "HIVE_BAD_DATA: Malformed Parquet file. Field name's type BINARY in \
                     parquet file s3://b/p/f is incompatible with type integer defined in \
                     table schema [s3://b/p/f]",
                ),
            ),
            (
                "a floating-point leaf declared as an integral type",
                "ratio",
                leaf("1.5", LeafType::Double),
                "ratio",
                "bigint",
                Some(
                    "HIVE_BAD_DATA: Malformed Parquet file. Field ratio's type DOUBLE in \
                     parquet file s3://b/p/f is incompatible with type bigint defined in \
                     table schema [s3://b/p/f]",
                ),
            ),
            (
                "a leaf read at a column's ordinal, which the file declares under its own name",
                "id",
                leaf("7", LeafType::Int32),
                "name",
                "string",
                Some(
                    "HIVE_BAD_DATA: Malformed Parquet file. Field id's type INT32 in parquet \
                     file s3://b/p/f is incompatible with type varchar defined in table \
                     schema [s3://b/p/f]",
                ),
            ),
            (
                "a collection declaration, which belongs to none of the shared families",
                "id",
                leaf("7", LeafType::Int32),
                "id",
                "array<string>",
                None,
            ),
            (
                "a stored value past the declared type's bound",
                "id",
                leaf("100000", LeafType::Int32),
                "id",
                "smallint",
                Some("HIVE_CURSOR_ERROR: Failed to read Parquet file: s3://b/p/f"),
            ),
            (
                "a stored value past the declared 32-bit bound",
                "id",
                leaf("2147483648", LeafType::Int64),
                "id",
                "int",
                Some("HIVE_CURSOR_ERROR: Failed to read Parquet file: s3://b/p/f"),
            ),
            (
                "a stored value below the declared type's bound",
                "id",
                leaf("-200", LeafType::Int32),
                "id",
                "tinyint",
                Some("HIVE_CURSOR_ERROR: Failed to read Parquet file: s3://b/p/f"),
            ),
        ];

        for (case, field, held, named, declared, expected) in cases {
            let refused = refusal("s3://b/p/f", field, &column(named, declared), &held);
            let actual = refused.as_ref().map(|failure| failure.message.as_str());
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
