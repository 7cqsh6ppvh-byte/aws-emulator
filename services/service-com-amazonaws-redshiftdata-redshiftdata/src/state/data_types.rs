// SPDX-License-Identifier: CC0-1.0

//! The data warehouse's own TYPE SYSTEM: which types a submitted statement may
//! name.
//!
//! A type is not a name the engine happens to accept. Amazon Redshift's type
//! system is a CLOSED set — the types its *Database Developer Guide* publishes,
//! under their published aliases — and a statement naming anything else is
//! refused by the engine before it runs: `SELECT 1::uuid` fails, because the
//! warehouse has no `uuid` type, and no value of one can therefore be produced.
//!
//! The engine behind this service is a different SQL engine, and a permissive
//! one about type names: it reads an unknown name in a cast as an affinity and
//! returns the value unchanged, which would hand a caller a value of a type its
//! warehouse cannot hold. So which types exist is decided HERE, against the
//! published set, and a statement naming one outside it fails with the
//! warehouse's own sentence for a type that does not exist.
//!
//! SCOPE: what is checked against the set is the target of a CAST, which is
//! where a statement asks for a value of a type
//! ([`super::redshift_sql`]). A type named in a column DECLARATION is not
//! checked here — the engine takes the declaration and the column then holds
//! what it is given — so that is a concern of its own rather than part of this
//! one.
//!
//! The types this emulator implements ON TOP of the engine
//! ([`super::warehouse_types`]) belong to the set too: a cast to one of them is
//! carried out by that type's own implementation.

/// The TYPES the warehouse defines, each spelled as the Amazon Redshift
/// *Database Developer Guide*'s "Data types" chapter names it, with every alias
/// that chapter lists for it.
///
/// Source: that chapter's table of data types and aliases — `SMALLINT` (`INT2`),
/// `INTEGER` (`INT`, `INT4`), `BIGINT` (`INT8`), `DECIMAL` (`NUMERIC`), `REAL`
/// (`FLOAT4`), `DOUBLE PRECISION` (`FLOAT8`, `FLOAT`), `BOOLEAN` (`BOOL`),
/// `CHAR` (`CHARACTER`, `NCHAR`, `BPCHAR`), `VARCHAR` (`CHARACTER VARYING`,
/// `NVARCHAR`, `TEXT`), `DATE`, `TIMESTAMP` (`TIMESTAMP WITHOUT TIME ZONE`),
/// `TIMESTAMPTZ` (`TIMESTAMP WITH TIME ZONE`), `TIME` (`TIME WITHOUT TIME
/// ZONE`), `TIMETZ` (`TIME WITH TIME ZONE`), `INTERVAL`, `GEOMETRY`,
/// `GEOGRAPHY`, `HLLSKETCH`, `SUPER` and `VARBYTE` (`VARBINARY`, `BINARY
/// VARYING`) — and nothing else.
///
/// A name is matched case-insensitively and without the size, precision or
/// scale a declaration carries, because those say how wide a value of the type
/// is and not which type it is.
const WAREHOUSE_TYPES: &[&str] = &[
    "smallint",
    "int2",
    "integer",
    "int",
    "int4",
    "bigint",
    "int8",
    "decimal",
    "numeric",
    "real",
    "float4",
    "double precision",
    "float8",
    "float",
    "boolean",
    "bool",
    "char",
    "character",
    "nchar",
    "bpchar",
    "varchar",
    "character varying",
    "nvarchar",
    "text",
    "date",
    "timestamp",
    "timestamp without time zone",
    "timestamptz",
    "timestamp with time zone",
    "time",
    "time without time zone",
    "timetz",
    "time with time zone",
    "interval",
    "interval year to month",
    "interval day to second",
    "geometry",
    "geography",
    "hllsketch",
    "super",
    "varbyte",
    "varbinary",
    "binary varying",
];

/// The types the warehouse's own SYSTEM CATALOGUE is typed with, which a client
/// introspection query casts to.
///
/// Source: the `pg_catalog` views Amazon Redshift exposes — PostgreSQL-derived,
/// so their columns carry PostgreSQL's catalogue types (`oid`, `name`,
/// `regclass`, `regproc`, `regtype`, `xid`, `aclitem`). They are not data types
/// a table declares, which is why they are listed apart from the published set
/// above; a statement that reads the catalogue names them all the same.
const CATALOGUE_TYPES: &[&str] = &[
    "oid",
    "name",
    "regclass",
    "regproc",
    "regtype",
    "xid",
    "aclitem",
];

/// Whether the warehouse defines a type `written` names.
///
/// `written` is the type as the statement wrote it, in any case and with
/// whatever size, precision or scale it declared.
#[must_use]
pub fn defines(written: &str) -> bool {
    let name = canonical(written);
    if name.is_empty() {
        return false;
    }
    if WAREHOUSE_TYPES
        .iter()
        .chain(CATALOGUE_TYPES.iter())
        .any(|defined| name.eq_ignore_ascii_case(defined))
    {
        return true;
    }
    // And the types this emulator implements on top of the engine, which the
    // warehouse carries as well.
    super::warehouse_types::type_named(&name).is_some()
}

/// The type NAME `written` carries: its words, with every parenthesised group —
/// a size, a precision, a scale — dropped and its spacing collapsed.
///
/// A declaration carries those parentheses in the middle as well as at the end
/// (`TIMESTAMP(3) WITH TIME ZONE`), so they are dropped wherever they are.
fn canonical(written: &str) -> String {
    let mut words = String::with_capacity(written.len());
    let mut depth: usize = 0;
    for character in written.chars() {
        match character {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => words.push(character),
            _ => {}
        }
    }
    words.split_whitespace().collect::<Vec<&str>>().join(" ")
}

/// The sentence the warehouse refuses a statement naming a type it does not
/// define with, as PostgreSQL — the engine Amazon Redshift's is derived from —
/// words it: `type "<name>" does not exist`.
///
/// The SEVERITY every statement error carries is added where the sentence is
/// reported ([`super::engine_messages`]), so this is the sentence alone.
#[must_use]
pub fn undefined_type_message(written: &str) -> String {
    format!("type \"{}\" does not exist", canonical(written).to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A type the warehouse publishes is defined whatever case and width it is
    /// written in; one it does not publish is not.
    #[test]
    fn only_the_published_types_are_defined() {
        let cases = [
            ("INTEGER", true),
            ("integer", true),
            ("int4", true),
            ("VARCHAR(256)", true),
            ("character varying (12)", true),
            ("DOUBLE PRECISION", true),
            ("decimal(18, 4)", true),
            ("TIMESTAMP(3) WITHOUT TIME ZONE", true),
            ("super", true),
            ("VARBYTE(64)", true),
            // Implemented on top of the engine by this emulator.
            ("money", true),
            ("box", true),
            // The warehouse's own catalogue types, which an introspection query
            // casts to.
            ("oid", true),
            ("regclass", true),
            // Not Amazon Redshift's: PostgreSQL has them, the warehouse does
            // not.
            ("uuid", false),
            ("UUID", false),
            ("json", false),
            ("jsonb", false),
            ("bytea", false),
            ("xml", false),
            ("blob", false),
            ("", false),
        ];
        for (written, expected) in cases {
            let defined = defines(written);
            assert_eq!(
                defined, expected,
                "case {written:?}: expected defines = {expected}, got {defined}"
            );
        }
    }

    /// The refusal names the type the statement wrote, in the warehouse's own
    /// wording, and carries no size.
    #[test]
    fn the_refusal_names_the_type_the_statement_wrote() {
        let cases = [
            ("uuid", "type \"uuid\" does not exist"),
            ("UUID", "type \"uuid\" does not exist"),
            ("JSONB(2)", "type \"jsonb\" does not exist"),
        ];
        for (written, expected) in cases {
            let message = undefined_type_message(written);
            assert_eq!(
                message, expected,
                "case {written:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}
