// SPDX-License-Identifier: CC0-1.0

//! The REGULAR-EXPRESSION readings of Athena's own SQL library that the engine under [`super`]
//! has no implementation of.
//!
//! Athena's SQL is Trino's, whose regular expression functions chapter carries `regexp_like`,
//! `regexp_extract`, `regexp_extract_all`, `regexp_replace`, `regexp_count` and
//! `regexp_split`. The engine under [`super`] (SQLite) carries none of those names — its own
//! `REGEXP` operator is left to the application to supply and it has no regular expression
//! engine at all — so a statement AWS answers, the standard narrowing of a log column by a
//! pattern, was refused as naming a function that does not exist.
//!
//! Each reading is registered as a function of the engine, under the name Athena's own SQL
//! calls it by, exactly as the aggregates and the collection readings beside it are
//! ([`super::trino_aggregates`], [`super::trino_collections`]): a statement that writes the
//! call is planned and run by the engine like any other call, and nothing rewrites or matches
//! on the submitted text.
//!
//! The pattern is matched by [`::regex`], the LINEAR-TIME matcher this crate already matches a
//! catalog listing's pattern with: a caller-supplied pattern cannot drive the match into
//! exponential backtracking, because the engine has none, and the program one pattern compiles
//! into is bounded ([`MAX_PATTERN_PROGRAM_BYTES`]) so a short pattern cannot name a large one.
//! What a reading BUILDS is bounded as well ([`MAX_RESULT_BYTES`]): a replacement written at
//! every position of the subject is the product of two caller-chosen sizes, and a scalar
//! function runs between two of the engine's own instructions where the run's progress handler
//! cannot interrupt it — so each piece of the value is checked against that cap BEFORE it is
//! appended, by its own largest possible size, and the call is refused rather than the
//! allocation performed. Text a pattern cannot be read from is refused in Athena's own words
//! for that class rather than quietly matching nothing.

use ::regex::{Regex, RegexBuilder};
use ::rusqlite::functions::{Context, FunctionFlags};
use ::rusqlite::types::{Value, ValueRef};

/// How large a program one caller-supplied pattern may compile into, and how large the cache
/// its match may build.
///
/// The EMULATOR's own bounds: a pattern is as long as the engine admits a value
/// (`super::MAX_VALUE_BYTES`), and a short one can name a large program (a bounded repetition
/// of a bounded repetition), so both the compiled size and the lazy automaton the match builds
/// are capped here. Far above what any pattern a statement writes needs, and low enough that
/// compiling and matching one is bounded work — which matters because a scalar function runs
/// between two of the engine's own instructions and the run's progress handler cannot interrupt
/// it.
const MAX_PATTERN_PROGRAM_BYTES: usize = 1 << 20;

/// How large a value one of these readings may build.
///
/// The EMULATOR's own bound: a reading here can produce a value far larger than the one it was
/// handed — a replacement written at every position of the subject is the product of two
/// caller-chosen sizes — so what it builds is checked against this as it is built. The same size
/// as the largest value the engine itself holds (`super::MAX_VALUE_BYTES`), so no value the
/// engine would have accepted is refused by it.
const MAX_RESULT_BYTES: usize = super::MAX_VALUE_CHARACTERS;

/// What Athena's message for a pattern it cannot read opens with: the class of a pattern that
/// is no regular expression.
const INVALID_PATTERN: &str = "INVALID_FUNCTION_ARGUMENT";

/// Which capturing group `regexp_extract` answers when the call names none: "the first
/// substring matched by the regular expression pattern", which is the whole match.
const WHOLE_MATCH: i64 = 0;

/// Register every regular-expression reading of this module on `connection`, so a statement
/// that calls one is planned and run by the engine like any other call.
pub(super) fn register_trino_regexp(
    connection: &::rusqlite::Connection,
) -> ::rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    // `regexp_like(string, pattern)`: "whether the regular expression pattern is found in
    // string" — found anywhere in it, not matched against the whole of it.
    connection.create_scalar_function("regexp_like", 2, flags, |context| {
        let (Some(value), Some(pattern)) = (text(context, 0), compiled(context, 1)?) else {
            return Ok(Value::Null);
        };
        Ok(Value::Integer(i64::from(pattern.is_match(&value))))
    })?;
    // `regexp_count(string, pattern)`: "the number of occurrences of pattern in string".
    connection.create_scalar_function("regexp_count", 2, flags, |context| {
        let (Some(value), Some(pattern)) = (text(context, 0), compiled(context, 1)?) else {
            return Ok(Value::Null);
        };
        Ok(Value::Integer(
            i64::try_from(pattern.find_iter(&value).count()).unwrap_or(i64::MAX),
        ))
    })?;
    // `regexp_extract(string, pattern[, group])`: "the first substring matched by the regular
    // expression pattern", or by "the capturing group number group" where one is named.
    connection.create_scalar_function("regexp_extract", 2, flags, |context| {
        extracted(context, WHOLE_MATCH)
    })?;
    connection.create_scalar_function("regexp_extract", 3, flags, |context| {
        let group = match context.get_raw(2) {
            ValueRef::Null => return Ok(Value::Null),
            ValueRef::Integer(group) => group,
            _ => return Err(refused("regexp_extract names a capturing group by number")),
        };
        extracted(context, group)
    })?;
    // `regexp_extract_all(string, pattern[, group])`: "the substring(s) matched", as the array
    // document this engine carries a collection as ([`super::trino_collections`]).
    connection.create_scalar_function("regexp_extract_all", 2, flags, |context| {
        extracted_all(context, WHOLE_MATCH)
    })?;
    connection.create_scalar_function("regexp_extract_all", 3, flags, |context| {
        let group = match context.get_raw(2) {
            ValueRef::Null => return Ok(Value::Null),
            ValueRef::Integer(group) => group,
            _ => {
                return Err(refused(
                    "regexp_extract_all names a capturing group by number",
                ))
            }
        };
        extracted_all(context, group)
    })?;
    // `regexp_replace(string, pattern)`: "string with every instance of the substring matched
    // by pattern removed"; the three-argument form replaces it with the replacement, in which
    // `$g` names a capturing group.
    connection.create_scalar_function("regexp_replace", 2, flags, |context| {
        replaced(context, String::new())
    })?;
    connection.create_scalar_function("regexp_replace", 3, flags, |context| {
        let Some(replacement) = text(context, 2) else {
            return Ok(Value::Null);
        };
        replaced(context, replacement)
    })?;
    // `regexp_split(string, pattern)`: "string split on pattern", as the same array document.
    connection.create_scalar_function("regexp_split", 2, flags, |context| {
        let (Some(value), Some(pattern)) = (text(context, 0), compiled(context, 1)?) else {
            return Ok(Value::Null);
        };
        let mut fields = Vec::new();
        let mut built = 0usize;
        for field in pattern.split(&value) {
            built = held(built, field.len())?;
            fields.push(::serde_json::Value::String(field.to_string()));
        }
        Ok(Value::Text(
            ::serde_json::Value::Array(fields).to_string(),
        ))
    })
}

/// `regexp_extract`: the text one group of the FIRST match holds, and NULL where the pattern
/// matches nothing or that group took part in no match.
fn extracted(context: &Context<'_>, group: i64) -> ::rusqlite::Result<Value> {
    let (Some(value), Some(pattern)) = (text(context, 0), compiled(context, 1)?) else {
        return Ok(Value::Null);
    };
    let group = numbered_group(&pattern, group)?;
    let Some(matched) = pattern.captures(&value) else {
        return Ok(Value::Null);
    };
    Ok(matched
        .get(group)
        .map_or(Value::Null, |held| Value::Text(held.as_str().to_string())))
}

/// `regexp_extract_all`: the text one group holds in EVERY match, as an array document.
fn extracted_all(context: &Context<'_>, group: i64) -> ::rusqlite::Result<Value> {
    let (Some(value), Some(pattern)) = (text(context, 0), compiled(context, 1)?) else {
        return Ok(Value::Null);
    };
    let group = numbered_group(&pattern, group)?;
    let mut matches = Vec::new();
    let mut built = 0usize;
    for matched in pattern.captures_iter(&value) {
        matches.push(match matched.get(group) {
            Some(found) => {
                built = held(built, found.as_str().len())?;
                ::serde_json::Value::String(found.as_str().to_string())
            }
            None => ::serde_json::Value::Null,
        });
    }
    Ok(Value::Text(
        ::serde_json::Value::Array(matches).to_string(),
    ))
}

/// `regexp_replace`: the string with every match replaced by `replacement`, in which `$g`
/// names the text a capturing group holds.
///
/// Built piece by piece against the cap on what one reading may build ([`MAX_RESULT_BYTES`]),
/// and CHECKED BEFORE each piece is appended rather than after: the answer is the product of two
/// caller-chosen sizes — a template that writes a group reference many times, against a long
/// match — so one expansion is bounded by its own largest possible size before it is performed,
/// and the call is refused instead.
fn replaced(context: &Context<'_>, replacement: String) -> ::rusqlite::Result<Value> {
    let (Some(value), Some(pattern)) = (text(context, 0), compiled(context, 1)?) else {
        return Ok(Value::Null);
    };
    // How much ONE expansion of the template can add at most: the template's own bytes, plus
    // the whole match once for every group reference it may write. A reference starts at a `$`,
    // and the text a group holds is a part of the match — so no reference expands to more than
    // the match itself, and this is an upper bound on what `expand` appends.
    let references = replacement.matches('$').count();
    let mut built = String::new();
    let mut past = 0usize;
    for matched in pattern.captures_iter(&value) {
        let Some(whole) = matched.get(0) else {
            continue;
        };
        let between = value.get(past..whole.start()).unwrap_or_default();
        let added = between
            .len()
            .saturating_add(replacement.len())
            .saturating_add(references.saturating_mul(whole.as_str().len()));
        let _ = held(built.len(), added)?;
        built.push_str(between);
        matched.expand(&replacement, &mut built);
        past = whole.end();
    }
    let rest = value.get(past..).unwrap_or_default();
    let _ = held(built.len(), rest.len())?;
    built.push_str(rest);
    Ok(Value::Text(built))
}

/// The size a reading has built once `added` more bytes are in it, refused past the cap on what
/// one of them may build.
fn held(built: usize, added: usize) -> ::rusqlite::Result<usize> {
    let total = built.saturating_add(added);
    if total > MAX_RESULT_BYTES {
        return Err(refused(format!(
            "this emulator builds a value of at most {MAX_RESULT_BYTES} bytes"
        )));
    }
    Ok(total)
}

/// The capturing group `group` names, checked against the pattern's own groups — a number
/// outside them names no group, which Trino refuses rather than answers NULL for.
fn numbered_group(pattern: &Regex, group: i64) -> ::rusqlite::Result<usize> {
    let held = usize::try_from(group).ok().filter(|group| {
        // Group zero is the whole match; the groups past it are the pattern's own.
        *group < pattern.captures_len()
    });
    held.ok_or_else(|| {
        refused(format!(
            "{INVALID_PATTERN}: Pattern has {} groups. Cannot access group {group}",
            pattern.captures_len().saturating_sub(1)
        ))
    })
}

/// The pattern one argument carries, COMPILED — or `None` when the argument is NULL, which
/// every reading here answers NULL for.
fn compiled(context: &Context<'_>, index: usize) -> ::rusqlite::Result<Option<Regex>> {
    let Some(pattern) = text(context, index) else {
        return Ok(None);
    };
    RegexBuilder::new(&pattern)
        .size_limit(MAX_PATTERN_PROGRAM_BYTES)
        .dfa_size_limit(MAX_PATTERN_PROGRAM_BYTES)
        .build()
        .map(Some)
        .map_err(|error| {
            refused(format!(
                "{INVALID_PATTERN}: {pattern} is not a valid regular expression: {error}"
            ))
        })
}

/// The TEXT one argument carries, or `None` for NULL.
fn text(context: &Context<'_>, index: usize) -> Option<String> {
    match context.get_raw(index) {
        ValueRef::Null => None,
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            Some(String::from_utf8_lossy(bytes).into_owned())
        }
        ValueRef::Integer(number) => Some(number.to_string()),
        ValueRef::Real(number) => Some(number.to_string()),
    }
}

/// The engine's own refusal, carrying the sentence the execution reports.
fn refused(message: impl Into<String>) -> ::rusqlite::Error {
    ::rusqlite::Error::UserFunctionError(message.into().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: every regular-expression reading answers over the matches the pattern finds in
    /// the value it is handed.
    ///
    /// Driven through the engine itself, so what is asserted is what a statement calling the
    /// reading computes. The rows differ along the reading called, whether the pattern matches
    /// at all, whether it is anchored, and which capturing group the answer comes from.
    #[test]
    fn every_regular_expression_reading_answers_over_the_matches_it_finds() {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine to register on");
        register_trino_regexp(&connection).expect("the readings must register");

        // (the expression, the text the engine answers for it)
        let cases: Vec<(&str, Option<&str>)> = vec![
            ("regexp_like('GET /api/v1/items 200', ' [0-9]{3}$')", Some("1")),
            ("regexp_like('GET /api/v1/items', ' [0-9]{3}$')", Some("0")),
            ("regexp_like('abc', '^a')", Some("1")),
            (
                "regexp_extract('GET /api/v1/items 200', '/api/(v[0-9]+)/', 1)",
                Some("v1"),
            ),
            (
                "regexp_extract('GET /api/v1/items 200', '/api/(v[0-9]+)/')",
                Some("/api/v1/"),
            ),
            ("regexp_extract('abc', '(z)', 1)", None),
            ("regexp_replace('a1b22c', '[0-9]+', '#')", Some("a#b#c")),
            ("regexp_replace('a1b22c', '[0-9]+')", Some("abc")),
            (
                "regexp_replace('2024-03-05', '([0-9]+)-([0-9]+)-([0-9]+)', '$3/$2/$1')",
                Some("05/03/2024"),
            ),
            ("regexp_count('a1b22c', '[0-9]+')", Some("2")),
            ("regexp_extract_all('a1b22c', '[0-9]+')", Some("[\"1\",\"22\"]")),
            ("regexp_split('a1b22c', '[0-9]+')", Some("[\"a\",\"b\",\"c\"]")),
            ("regexp_like(NULL, 'a')", None),
            ("regexp_like('a', NULL)", None),
        ];

        for (expression, expected) in &cases {
            let answered: Option<String> = connection
                .query_row(&format!("SELECT CAST({expression} AS TEXT)"), [], |row| {
                    row.get(0)
                })
                .unwrap_or_else(|error| panic!("case {expression:?}: the engine refused: {error}"));
            assert_eq!(
                answered.as_deref(),
                *expected,
                "case {expression:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }

    /// RULE: a pattern that is no regular expression, and a group the pattern does not hold,
    /// are refused in the words of their class rather than answered as no match.
    #[test]
    fn a_pattern_or_a_group_a_reading_cannot_take_is_refused() {
        let connection = ::rusqlite::Connection::open_in_memory().expect("an engine to register on");
        register_trino_regexp(&connection).expect("the readings must register");

        for expression in [
            "regexp_like('a', '[')",
            "regexp_extract('abc', '(a)', 2)",
            "regexp_extract('abc', 'a', -1)",
        ] {
            let answered: Result<Option<String>, _> =
                connection.query_row(&format!("SELECT CAST({expression} AS TEXT)"), [], |row| {
                    row.get(0)
                });
            assert!(
                answered.is_err(),
                "case {expression:?}: the call must be refused, got {answered:?}"
            );
        }
    }

    /// RULE: a value larger than one reading may build is refused rather than allocated, at the
    /// published bound and one byte past it.
    #[test]
    fn a_value_larger_than_one_reading_may_build_is_refused() {
        assert!(
            held(0, MAX_RESULT_BYTES).is_ok(),
            "case exactly the bound: a value of {MAX_RESULT_BYTES} bytes must be built"
        );
        assert!(
            held(1, MAX_RESULT_BYTES).is_err(),
            "case one byte past the bound: the call must be refused"
        );
        assert!(
            held(MAX_RESULT_BYTES, usize::MAX).is_err(),
            "case a size that would overflow the count: the call must be refused"
        );
    }
}
