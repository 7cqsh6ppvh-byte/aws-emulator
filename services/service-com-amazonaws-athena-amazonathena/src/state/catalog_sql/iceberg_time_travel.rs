// SPDX-License-Identifier: CC0-1.0

//! Athena's ICEBERG TIME TRAVEL clause: which SNAPSHOT of a table a read of it sees.
//!
//! A table of the Iceberg open table format keeps every commit made to it, so a read of one
//! can name the commit it wants rather than the current one: `FROM <table> FOR VERSION AS OF
//! <snapshot id>` reads the table as that snapshot left it. `FOR SYSTEM_VERSION AS OF` is the
//! other spelling of the same clause.
//!
//! The clause belongs to a relation, not to the statement, so it is read off the SUBMITTED
//! TOKENS here and taken out of the text the general parser is handed — that parser has no
//! production for it at all, and a statement carrying one would otherwise be no statement of
//! this language. Each clause is replaced by exactly as many spaces as it held, so every line
//! and column the parse reports, and every position a refusal names, is the position the
//! submitted text has.
//!
//! The clause is attributed to the relation written in front of it, by the name as the
//! statement wrote it — the key a resolved relation carries — so the pin reaches the read of
//! that relation and of no other.

use ::std::collections::{HashMap, HashSet};

use ::sqlparser::dialect::GenericDialect;
use ::sqlparser::tokenizer::{Token, Tokenizer};

/// The words the clause is written with, in order: `FOR`, one of the two spellings of what is
/// pinned, then `AS OF` and the value.
const FOR: &str = "FOR";
/// See [`FOR`]: the two spellings of a pin on a SNAPSHOT.
const VERSION: &[&str] = &["VERSION", "SYSTEM_VERSION"];
/// See [`FOR`].
const AS: &str = "AS";
/// See [`FOR`].
const OF: &str = "OF";

/// How many significant tokens one clause holds: the four words and the value.
const CLAUSE_TOKENS: usize = 5;

/// What a time-travel clause pins a relation to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pinned {
    /// `FOR VERSION AS OF <snapshot id>`: the snapshot of that id, whichever snapshot the
    /// table's metadata reports as current.
    Snapshot(i64),
}

/// The relations a statement PINS, and the text with every clause that pinned one taken out.
#[derive(Debug, Clone)]
pub struct TimeTravel {
    /// The submitted text with each clause blanked, which is the text the parser reads.
    pub sql: String,
    /// The pin each relation carries, by the name the statement wrote that relation as.
    pub pinned: HashMap<String, Pinned>,
}

/// The time-travel clauses `sql` carries, or `None` for text carrying none this reader claims.
///
/// `None` as well for text whose tokens this reader could not put back exactly as they were
/// written: what is handed to the parser then is the submitted text itself, so a statement is
/// never changed in a way this reader cannot account for.
#[must_use]
pub fn read(sql: &str) -> Option<TimeTravel> {
    let tokens = Tokenizer::new(&GenericDialect {}, sql).tokenize().ok()?;
    // The tokens put back together ARE the submitted text, which is what makes blanking a
    // clause inside them a change to nothing else.
    let rendered: String = tokens.iter().map(Token::to_string).collect();
    if rendered != sql {
        return None;
    }
    let significant: Vec<usize> = tokens
        .iter()
        .enumerate()
        .filter(|(_, token)| !matches!(token, Token::Whitespace(..)))
        .map(|(at, _)| at)
        .collect();
    let mut blanked: HashSet<usize> = HashSet::new();
    let mut pinned: HashMap<String, Pinned> = HashMap::new();
    let mut at = 0usize;
    while at + CLAUSE_TOKENS <= significant.len() {
        let clause = significant.get(at..at + CLAUSE_TOKENS).unwrap_or_default();
        let held = |held: usize| clause.get(held).and_then(|at| tokens.get(*at));
        let word = |at: usize, named: &str| held(at).is_some_and(|token| word_is(token, named));
        let opens = word(0, FOR)
            && VERSION.iter().any(|named| word(1, named))
            && word(2, AS)
            && word(3, OF);
        let snapshot = opens.then(|| held(4).and_then(number)).flatten();
        let named = snapshot
            .and_then(|_| significant.get(..at))
            .and_then(|before| relation_before(&tokens, before));
        let (Some(snapshot), Some(named)) = (snapshot, named) else {
            at = at.saturating_add(1);
            continue;
        };
        blanked.extend(clause.iter().copied());
        pinned.insert(named, Pinned::Snapshot(snapshot));
        at = at.saturating_add(CLAUSE_TOKENS);
    }
    if pinned.is_empty() {
        return None;
    }
    let sql = tokens
        .iter()
        .enumerate()
        .map(|(at, token)| {
            let text = token.to_string();
            if blanked.contains(&at) {
                " ".repeat(text.len())
            } else {
                text
            }
        })
        .collect();
    Some(TimeTravel { sql, pinned })
}

/// The relation written in front of a clause, as the statement wrote it: the name the
/// significant tokens `before` close with — one identifier, or several joined by the
/// separator a qualified name is written with.
///
/// `None` where they close with anything else, which is a clause this reader attributes to no
/// relation and so does not claim.
fn relation_before(tokens: &[Token], before: &[usize]) -> Option<String> {
    let mut parts: Vec<usize> = Vec::new();
    let mut held = before.len();
    loop {
        let at = *before.get(held.checked_sub(1)?)?;
        if !matches!(tokens.get(at)?, Token::Word(..)) {
            return None;
        }
        parts.push(at);
        held -= 1;
        // A qualified name goes on through the separator; anything else closes the name.
        match before
            .get(held.checked_sub(1)?)
            .and_then(|at| tokens.get(*at).map(|token| (at, token)))
        {
            Some((separator, Token::Period)) => {
                parts.push(*separator);
                held -= 1;
            }
            _ => break,
        }
    }
    parts.reverse();
    Some(
        parts
            .iter()
            .filter_map(|at| tokens.get(*at).map(Token::to_string))
            .collect::<String>(),
    )
}

/// Whether one token is the WORD `named`, whatever case it is written in — and never a name
/// the statement QUOTED, which is an identifier rather than one of the clause's words.
fn word_is(token: &Token, named: &str) -> bool {
    match token {
        Token::Word(word) => {
            word.quote_style.is_none() && word.value.eq_ignore_ascii_case(named)
        }
        _ => false,
    }
}

/// The whole number a token carries, and `None` for a token that carries no number: a
/// snapshot id is a 64-bit number, and anything else pins no snapshot.
fn number(token: &Token) -> Option<i64> {
    match token {
        Token::Number(digits, _) => digits.parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of the table below: what the row is about, the submitted text, the pins it
    /// carries as `(the relation as written, the snapshot it names)`, and the text the parser
    /// is handed — `None` where this reader claims the statement not at all.
    type Case = (&'static str, &'static str, Vec<(&'static str, i64)>, Option<&'static str>);

    /// What a statement's clauses are read as: the pins, and the text the parser is handed.
    ///
    /// The rows differ along what the rule generalises over: the spelling of the clause, the
    /// case it is written in, how the relation in front of it is qualified and quoted, how
    /// many relations one statement pins, and the forms that pin nothing at all.
    #[test]
    fn a_time_travel_clause_pins_the_relation_written_in_front_of_it() {
        let cases: Vec<Case> = vec![
            (
                "a qualified, quoted relation",
                "SELECT * FROM \"db\".\"t\" FOR VERSION AS OF 12 ORDER BY id",
                vec![("\"db\".\"t\"", 12)],
                Some("SELECT * FROM \"db\".\"t\"                      ORDER BY id"),
            ),
            (
                "the other spelling, in another case",
                "select * from t for system_version as of 7",
                vec![("t", 7)],
                Some("select * from t                           "),
            ),
            (
                "two relations, each pinned to its own snapshot",
                "SELECT * FROM a FOR VERSION AS OF 1 JOIN b FOR VERSION AS OF 2 ON a.id = b.id",
                vec![("a", 1), ("b", 2)],
                Some(
                    "SELECT * FROM a                     JOIN b                     \
                     ON a.id = b.id",
                ),
            ),
            (
                "a three-part name",
                "SELECT * FROM cat.db.t FOR VERSION AS OF 3",
                vec![("cat.db.t", 3)],
                Some("SELECT * FROM cat.db.t                    "),
            ),
            (
                "a statement carrying no clause at all",
                "SELECT * FROM t WHERE name = 'for version as of 9'",
                Vec::new(),
                None,
            ),
            (
                "a clause whose value is no snapshot id",
                "SELECT * FROM t FOR VERSION AS OF 'nine'",
                Vec::new(),
                None,
            ),
            (
                "a clause with no relation in front of it",
                "SELECT FOR VERSION AS OF 9",
                Vec::new(),
                None,
            ),
        ];

        for (case, sql, expected, text) in cases {
            let read = read(sql);
            let pinned: Option<Vec<(String, i64)>> = read.as_ref().map(|travel| {
                let mut held: Vec<(String, i64)> = travel
                    .pinned
                    .iter()
                    .map(|(name, Pinned::Snapshot(id))| (name.clone(), *id))
                    .collect();
                held.sort();
                held
            });
            let wanted: Option<Vec<(String, i64)>> = (!expected.is_empty()).then(|| {
                let mut held: Vec<(String, i64)> = expected
                    .iter()
                    .map(|(name, id)| ((*name).to_string(), *id))
                    .collect();
                held.sort();
                held
            });
            assert_eq!(
                pinned, wanted,
                "case {case:?}: expected the pins {wanted:?}, got {pinned:?}"
            );
            let read_sql = read.as_ref().map(|travel| travel.sql.clone());
            assert_eq!(
                read_sql.as_deref(),
                text,
                "case {case:?}: expected the parser to read {text:?}, got {read_sql:?}"
            );
            if let Some(text) = text {
                assert_eq!(
                    text.len(),
                    sql.len(),
                    "case {case:?}: blanking a clause must hold every position the \
                     submitted text has"
                );
            }
        }
    }
}
