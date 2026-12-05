// SPDX-License-Identifier: CC0-1.0

//! WHY a `context` an evaluating operation was handed is not JSON, as the operation
//! REPORTS it.
//!
//! `EvaluateCode` "evaluates the given code and returns the response", whose `error` member
//! is "the payload of the response error" — so a context the service could not read is an
//! outcome of the call rather than a refusal of it: the call is served (200) and the
//! parser's own diagnosis of the document is what the `error` payload carries, exactly as a
//! diagnostic of the submitted CODE is (`crate::state::code_diagnostics`). That is what a
//! caller debugging a template needs: the refusal says only that something was wrong,
//! where the diagnosis says what stopped the parse and where.
//!
//! The readings are the shared ones (`::service_common::json_parse_fault`), which every
//! service that reports a JSON parser's diagnostic takes them from, so two services handed
//! the same document cannot disagree about where it went wrong. Only the SENTENCE around
//! them is stated here. The source of each location clause is reported as REDACTED: the
//! submitted document is not echoed back into the answer.

use ::service_common::json_parse_fault as fault;

/// The diagnosis of a `context` that is not JSON, or `None` for one that parses — whatever
/// the document then describes, which is a question about the context's SHAPE
/// (`crate::state::mock_context`) rather than about the parse.
pub fn unreadable_context(context: &str) -> Option<String> {
    let error = ::serde_json::from_str::<::serde_json::Value>(context).err()?;
    Some(diagnosis(context, &error))
}

/// The whole diagnostic for a context the parse `error` refused: the fault, the start marker
/// of a container the document left open, and the position the parse ended at.
///
/// `error` is the parse that refused `context`: call this where that parse failed, and
/// nowhere else.
///
/// A bare word where a VALUE belongs is named WHOLE, at the position just PAST it (every
/// character of the word was read before it could be judged); every other fault names the
/// character, or the end of the input, the parse stopped on, at the position the parse
/// itself reports.
fn diagnosis(context: &str, error: &::serde_json::Error) -> String {
    let (reading, line, column) = match fault::unrecognized_token(context, error) {
        Some((word, line, column)) => (
            format!(
                "Unrecognized token '{word}': was expecting ({})",
                fault::VALUE_CLASSES
            ),
            line,
            column + word.chars().count(),
        ),
        None => {
            let (line, column) = fault::stopped_at(context, error);
            (fault::unexpected_input(context, error), line, column)
        }
    };
    // A document that ran out of input inside a collection reports where that collection
    // OPENED as well, which is what says which brace was left unmatched.
    let framed = match fault::unclosed_container_start(context, error) {
        Some((marker_line, marker_column)) => format!(
            "{reading} (start marker at {})",
            fault::location_clause(fault::REDACTED_SOURCE, marker_line, marker_column)
        ),
        None => reading,
    };
    format!("{framed}{}", fault::source_location(line, column))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a context that is not JSON reads as the fault the parse stopped on, at the
    /// position it stopped — the position just PAST an unrecognised word — and a context
    /// that IS JSON carries no fault here at all, whatever it describes.
    ///
    /// The rows differ along the class of fault (a bare word, a word a literal starts like,
    /// a character no value begins, an unquoted member name, a collection left open), where
    /// in the document the fault sits, and which LINE it is on.
    #[test]
    fn a_context_that_is_not_json_reads_as_the_fault_the_parse_stopped_on() {
        let redacted = fault::REDACTED_SOURCE;
        let classes = fault::VALUE_CLASSES;
        let rows: &[(&str, &str, Option<String>)] = &[
            ("an empty resolver context", "{}", None),
            (
                "a context carrying arguments",
                r#"{"arguments":{"n":1}}"#,
                None,
            ),
            ("a document that is JSON but not a map", "[1]", None),
            (
                "a bare word where a value belongs",
                "arguments are not json",
                Some(format!(
                    "Unrecognized token 'arguments': was expecting ({classes})\n at [Source: \
                     {redacted}; line: 1, column: 10]"
                )),
            ),
            (
                "a bare word a literal starts like",
                "not json",
                Some(format!(
                    "Unrecognized token 'not': was expecting ({classes})\n at [Source: \
                     {redacted}; line: 1, column: 4]"
                )),
            ),
            (
                "a word on the second line of the document",
                "{\n  oops\n}",
                Some(format!(
                    "Unexpected character ('o' (code 111)): was expecting double-quote to start \
                     field name\n at [Source: {redacted}; line: 2, column: 3]"
                )),
            ),
        ];
        for (case, context, expected) in rows {
            let read = unreadable_context(context);
            assert_eq!(
                read.as_deref(),
                expected.as_deref(),
                "case {case:?}: expected the parse's own diagnosis, got {read:?}"
            );
        }
    }

    /// RULE's position half: the word a diagnosis names is the WHOLE word, and the position
    /// it reports is one past that word — so a longer word moves the column by its own
    /// length and by nothing else.
    #[test]
    fn the_reported_position_is_one_past_the_unrecognised_word() {
        for word in ["a", "ab", "arguments", "argumentsAndMore"] {
            let read = unreadable_context(word).unwrap_or_default();
            let expected = format!(
                "Unrecognized token '{word}': was expecting ({})\n at [Source: {}; line: 1, \
                 column: {}]",
                fault::VALUE_CLASSES,
                fault::REDACTED_SOURCE,
                word.chars().count() + 1
            );
            assert_eq!(
                read, expected,
                "case {word:?}: expected the position one past the word, got {read:?}"
            );
        }
    }
}
