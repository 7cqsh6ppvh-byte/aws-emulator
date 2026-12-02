// SPDX-License-Identifier: CC0-1.0

//! The ENGINE's refusal of a statement, worded as the DATA WAREHOUSE words it.
//!
//! A statement the Data API accepted and the engine then refused is reported
//! asynchronously: the submit answers 200 with an `Id`, and the reason lives in
//! the statement record `DescribeStatement` reads
//! ([`super::statement_record::Statement::error`]). What that reason SAYS is
//! part of the API: a client classifies a failure by reading the message — it
//! looks for the missing-relation sentence, or parses the `ERROR: ` prefix the
//! warehouse opens every statement error with — so a sentence in another
//! engine's wording is a failure the client cannot place.
//!
//! The engine behind this service is a different SQL engine, so the sentence it
//! produces for a condition is re-worded here into the one the warehouse
//! produces for the SAME condition. Amazon Redshift's engine is
//! PostgreSQL-derived and its statement errors are PostgreSQL's: the leading
//! `ERROR: ` severity, `relation "<name>" does not exist` for a relation the
//! statement names and the database does not hold, `column "<name>" does not
//! exist` for a column of one, `syntax error at or near "<token>"` for a text
//! the grammar cannot read. Each row of [`WORDINGS`] is one such pair.
//!
//! Only the WORDING is this module's: the condition is the engine's own verdict
//! and the names in the sentence are the ones the statement wrote, so nothing
//! here decides that a statement failed or invents what it failed on. A
//! condition no row covers keeps the engine's own sentence, under the same
//! severity prefix — the message is then the engine's, never a guess at what
//! the warehouse might have said.

/// The severity a PostgreSQL-derived engine opens every statement error with,
/// which is what a client parses the message by.
pub const ERROR_PREFIX: &str = "ERROR: ";

/// One re-wording: the engine's own sentence, split around the VALUE it names,
/// and the warehouse's sentence for the same condition, split the same way.
///
/// A row matches when the engine's sentence starts with `engine_before` and ends
/// with `engine_after`; what lies between them is the value the condition is
/// about — a relation, a column, a function, a token — and it is carried into
/// the warehouse's sentence unchanged, because it is what the statement wrote.
struct Wording {
    /// WHICH condition the engine reported, for a surface that reports a class
    /// beside the sentence.
    condition: Condition,
    /// What the engine's sentence opens with.
    engine_before: &'static str,
    /// What it closes with, which is empty for a sentence ending in the value.
    engine_after: &'static str,
    /// What the warehouse's sentence opens with, after the severity prefix.
    warehouse_before: &'static str,
    /// What it closes with.
    warehouse_after: &'static str,
}

/// WHICH condition an engine sentence reports, for the surfaces that carry a
/// class of their own beside the sentence — a wire that reports a `SQLSTATE`
/// reads this rather than keeping a second copy of the mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    /// A relation the statement names and the database does not hold.
    UndefinedTable,
    /// A column of a relation it does hold.
    UndefinedColumn,
    /// A function the warehouse does not have.
    UndefinedFunction,
    /// An index the database does not hold.
    UndefinedIndex,
    /// A relation the statement would create a second of.
    DuplicateTable,
    /// A text the grammar could not read.
    Syntax,
    /// Every other condition, whose sentence is the engine's own.
    Unworded,
}

/// The conditions the engine words differently from the warehouse.
///
/// Source: the PostgreSQL error messages Amazon Redshift's engine is derived
/// from and emits verbatim — `relation "x" does not exist` (the one a client
/// looks for to tell a missing relation from any other failure), `column "x"
/// does not exist`, `function x does not exist`, `relation "x" already exists`,
/// `syntax error at or near "x"` and `syntax error at end of input` — beside the
/// SQLite sentence for each of the same conditions.
///
/// Longest-matching is not needed: no engine sentence here is a prefix of
/// another, so the first row that matches is the only one that can.
const WORDINGS: &[Wording] = &[
    Wording {
        condition: Condition::UndefinedTable,
        engine_before: "no such table: ",
        engine_after: "",
        warehouse_before: "relation \"",
        warehouse_after: "\" does not exist",
    },
    Wording {
        condition: Condition::UndefinedColumn,
        engine_before: "no such column: ",
        engine_after: "",
        warehouse_before: "column \"",
        warehouse_after: "\" does not exist",
    },
    Wording {
        condition: Condition::UndefinedFunction,
        engine_before: "no such function: ",
        engine_after: "",
        warehouse_before: "function ",
        warehouse_after: " does not exist",
    },
    Wording {
        condition: Condition::UndefinedTable,
        engine_before: "no such view: ",
        engine_after: "",
        warehouse_before: "relation \"",
        warehouse_after: "\" does not exist",
    },
    Wording {
        condition: Condition::UndefinedIndex,
        engine_before: "no such index: ",
        engine_after: "",
        warehouse_before: "index \"",
        warehouse_after: "\" does not exist",
    },
    Wording {
        condition: Condition::DuplicateTable,
        engine_before: "table ",
        engine_after: " already exists",
        warehouse_before: "relation \"",
        warehouse_after: "\" already exists",
    },
    Wording {
        condition: Condition::DuplicateTable,
        engine_before: "view ",
        engine_after: " already exists",
        warehouse_before: "relation \"",
        warehouse_after: "\" already exists",
    },
    Wording {
        condition: Condition::Syntax,
        engine_before: "near \"",
        engine_after: "\": syntax error",
        warehouse_before: "syntax error at or near \"",
        warehouse_after: "\"",
    },
    Wording {
        condition: Condition::Syntax,
        engine_before: "unrecognized token: \"",
        engine_after: "\"",
        warehouse_before: "syntax error at or near \"",
        warehouse_after: "\"",
    },
    Wording {
        condition: Condition::Syntax,
        engine_before: "incomplete input",
        engine_after: "",
        warehouse_before: "syntax error at end of input",
        warehouse_after: "",
    },
];

/// The message to report for `error`, as the data warehouse words it.
///
/// The engine's own SENTENCE is read off the error rather than off its rendered
/// form: the engine renders a statement it could not prepare as the sentence
/// followed by the text and the offset it stopped at, which is the rendering of
/// a client library and not an answer any data warehouse gives — so what is
/// re-worded is the sentence alone.
pub fn reported(error: &rusqlite::Error) -> String {
    let sentence = match error {
        rusqlite::Error::SqlInputError { msg, .. } => msg.clone(),
        other => other.to_string(),
    };
    warehouse_wording(&super::scrub_paths(&sentence))
}

/// The warehouse's sentence for the condition `sentence` reports, under the
/// severity prefix every statement error of that engine carries.
///
/// A sentence that already carries the prefix is one this emulator worded as
/// the warehouse words it (a catalogue refusal, a load that could not run): it
/// is reported as it stands.
pub fn warehouse_wording(sentence: &str) -> String {
    let sentence = sentence.trim();
    if sentence.starts_with(ERROR_PREFIX) {
        return sentence.to_string();
    }
    format!("{ERROR_PREFIX}{}", worded(sentence).1)
}

/// WHICH condition `sentence` reports, and the warehouse's sentence for it —
/// without the severity, which each surface adds as its own protocol carries it.
///
/// The one mapping, so a surface that reports a CLASS beside the sentence (a
/// wire that carries a `SQLSTATE`) reads the condition from here instead of
/// keeping a second copy of the same table. A condition no row covers is
/// [`Condition::Unworded`] and keeps the engine's own sentence.
pub fn worded(sentence: &str) -> (Condition, String) {
    let sentence = sentence.trim();
    for wording in WORDINGS {
        if let Some(value) = named_value(sentence, wording) {
            return (
                wording.condition,
                format!(
                    "{}{value}{}",
                    wording.warehouse_before, wording.warehouse_after
                ),
            );
        }
    }
    (Condition::Unworded, sentence.to_string())
}

/// The value `sentence` names, when it is the engine's sentence for `wording`'s
/// condition; `None` when it is a sentence about something else.
fn named_value<'a>(sentence: &'a str, wording: &Wording) -> Option<&'a str> {
    let rest = sentence.strip_prefix(wording.engine_before)?;
    let value = rest.strip_suffix(wording.engine_after)?;
    // A value is what the statement WROTE, so a sentence whose value is empty is
    // not this condition's sentence — except for the conditions that name none.
    if value.is_empty() && !(wording.engine_after.is_empty() && rest.is_empty()) {
        return None;
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One engine sentence per condition the engine words differently, and the
    /// warehouse sentence each is reported as: the fixed text is the
    /// warehouse's and the NAME in it is the one the engine reported, whatever
    /// that name is.
    #[test]
    fn every_engine_sentence_is_reported_as_the_warehouse_words_it() {
        let cases = [
            (
                "no such table: orders",
                "ERROR: relation \"orders\" does not exist",
            ),
            (
                "no such table: sales.orders",
                "ERROR: relation \"sales.orders\" does not exist",
            ),
            (
                "no such column: total",
                "ERROR: column \"total\" does not exist",
            ),
            (
                "no such function: LPAD",
                "ERROR: function LPAD does not exist",
            ),
            (
                "table orders already exists",
                "ERROR: relation \"orders\" already exists",
            ),
            (
                "near \"DATABASE\": syntax error",
                "ERROR: syntax error at or near \"DATABASE\"",
            ),
            ("incomplete input", "ERROR: syntax error at end of input"),
            (
                "no such index: orders_by_id",
                "ERROR: index \"orders_by_id\" does not exist",
            ),
            // A condition no row covers keeps the engine's own sentence, under
            // the severity prefix the warehouse always carries.
            ("interrupted", "ERROR: interrupted"),
            ("datatype mismatch", "ERROR: datatype mismatch"),
            // A sentence this emulator already worded as the warehouse does is
            // reported as it stands, never prefixed twice.
            (
                "ERROR: schema \"sales\" does not exist",
                "ERROR: schema \"sales\" does not exist",
            ),
        ];
        for (sentence, expected) in cases {
            let worded = warehouse_wording(sentence);
            assert_eq!(
                worded, expected,
                "case {sentence:?}: expected {expected:?}, got {worded:?}"
            );
        }
    }
}
