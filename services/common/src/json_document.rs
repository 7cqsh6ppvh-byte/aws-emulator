// SPDX-License-Identifier: CC0-1.0

//! The ONE reading of a JSON document a service takes as an opaque string member: whether the
//! text IS a document, and the form it is reported back in.
//!
//! Several emulated services take a JSON document as an opaque string member — a policy,
//! a lifecycle rule set, an approval rule template — and report it back on every read.
//! Such a service does not echo the submitted formatting: what it reports is the document
//! with the insignificant whitespace between its JSON tokens removed, and nothing else
//! about it changed, so a caller that stores the reported text, diffs it against a later
//! read or hashes it to detect drift sees a difference only when the document itself
//! differs.
//!
//! The whitespace is dropped by SCANNING the text rather than by re-serializing a parsed
//! value: a re-serialization would sort the members (`serde_json`'s `Map` is a `BTreeMap`
//! unless its `preserve_order` feature is on) and respell number literals (`1e3` as
//! `1000.0`), both of which a document reported back keeps. Whitespace inside a string
//! literal is part of the value, so it survives, escapes included.
//!
//! The scan is TOTAL over arbitrary UTF-8: the text comes straight off the wire, so text
//! that is not JSON at all is simply returned with the whitespace outside its quotes
//! dropped. Deciding whether a document is acceptable is the caller's own validation,
//! which runs before this.
//!
//! Four services carried a copy of this scan before it was stated here (the ECR lifecycle
//! policy document calls it; the CodeCommit approval rule template content, the RUM
//! resource policy and the ACM PCA resource policy still hold their own). Nothing new
//! should write another.

/// Whether `text` is a JSON DOCUMENT: one complete JSON value and nothing after it.
///
/// The question a service that takes a JSON document as an opaque member asks before it
/// stores one — an execution input, a function payload, a policy — and it is answered by the
/// maintained parser rather than by a scan of the text, so two services handed the same bytes
/// cannot disagree about whether they are a document. The caller bounds the size: the member's
/// own modelled length has already been enforced by the time a handler reads it.
#[must_use]
pub fn is_json_document(text: &[u8]) -> bool {
    ::serde_json::from_slice::<::serde_json::Value>(text).is_ok()
}

/// `document` with the insignificant whitespace between its JSON tokens removed.
///
/// Member order, string literals (escapes and inner whitespace included) and number
/// literals are reported exactly as they arrived; only the space, tab, carriage return
/// and line feed OUTSIDE a string literal — the four characters JSON calls insignificant
/// whitespace — are dropped.
#[must_use]
pub fn minified(document: &str) -> String {
    let mut minified = String::with_capacity(document.len());
    // Where the scan is: inside a string literal, and whether the previous character was
    // the backslash of an escape (so an escaped quote does not close the literal).
    let mut in_string = false;
    let mut escaped = false;
    for character in document.chars() {
        if in_string {
            minified.push(character);
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
            continue;
        }
        match character {
            '"' => {
                in_string = true;
                minified.push(character);
            }
            ' ' | '\t' | '\r' | '\n' => {}
            _ => minified.push(character),
        }
    }
    minified
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row: what a failing assertion calls it, the text submitted, and the text
    /// reported back.
    type Row = (&'static str, &'static str, &'static str);

    /// The rows differ along what the rule generalises over: where the whitespace sits
    /// (between separators, as indentation, around the document), whether it is inside a
    /// string literal (where it belongs to the value), how a string's escapes are
    /// spelled, how a number is spelled, and whether the text is a JSON document at all.
    #[test]
    fn whitespace_between_tokens_is_dropped_and_nothing_else_moves() {
        let rows: [Row; 12] = [
            ("empty text", "", ""),
            (
                "a document already carrying none",
                "{\"a\":1,\"b\":[2,3]}",
                "{\"a\":1,\"b\":[2,3]}",
            ),
            (
                "a space after every separator",
                "{\"a\": 1, \"b\": [2, 3]}",
                "{\"a\":1,\"b\":[2,3]}",
            ),
            (
                "indented over several lines",
                "{\n  \"a\": 1,\n  \"b\": [\n    2,\n    3\n  ]\n}",
                "{\"a\":1,\"b\":[2,3]}",
            ),
            (
                "wrapped in whitespace a parser ignores",
                " \t\r\n{\"a\":1} \n",
                "{\"a\":1}",
            ),
            (
                "whitespace and separators inside a string",
                "{\"a\": \"one:  two, three\"}",
                "{\"a\":\"one:  two, three\"}",
            ),
            (
                "a tab inside a string, written as an escape",
                "{\"a\": \"one\\ttwo\"}",
                "{\"a\":\"one\\ttwo\"}",
            ),
            (
                "an escaped quote that does not close the string",
                "{\"a\": \"one \\\" two\", \"b\": 1}",
                "{\"a\":\"one \\\" two\",\"b\":1}",
            ),
            (
                "an escaped backslash before the closing quote",
                "{\"a\": \"one\\\\\", \"b\": 1}",
                "{\"a\":\"one\\\\\",\"b\":1}",
            ),
            (
                "members in an order no re-serialization would keep",
                "{\"z\": 1, \"a\": 2}",
                "{\"z\":1,\"a\":2}",
            ),
            (
                "numbers keeping their own spelling",
                "{\"a\": 1e3, \"b\": 1.50, \"c\": -0.0}",
                "{\"a\":1e3,\"b\":1.50,\"c\":-0.0}",
            ),
            (
                "text that is not a JSON document",
                "not { a document",
                "not{adocument",
            ),
        ];

        for (case, submitted, reported) in rows {
            let actual = minified(submitted);
            assert_eq!(
                actual, reported,
                "case {case:?}: expected {reported:?}, got {actual:?}"
            );
            // Minifying what was already minified changes nothing: the reported form is a
            // fixed point, so a document read back and put again reports the same bytes.
            let again = minified(&actual);
            assert_eq!(
                again, actual,
                "case {case:?}: the reported form must be a fixed point, got {again:?}"
            );
        }
    }

    /// The rows differ along what the rule generalises over: which JSON value class the text
    /// states (object, array, string, number, literal), whether it is complete, whether
    /// anything follows it, and which notation it is written in.
    #[test]
    fn one_complete_json_value_and_nothing_after_it_is_a_document() {
        // (what a failing assertion calls it, the text, whether it is a JSON document)
        let rows: [(&str, &str, bool); 13] = [
            ("an object", "{\"a\":1}", true),
            ("an array", "[1,2,3]", true),
            ("a string", "\"text\"", true),
            ("a number", "17", true),
            ("a literal", "null", true),
            ("a document wrapped in whitespace", " \n{\"a\":1}\t ", true),
            ("a nested document", "{\"a\":{\"b\":[{}]}}", true),
            ("empty text", "", false),
            ("prose", "not a document", false),
            ("a truncated value", "{\"a\":", false),
            ("a document with trailing text", "{} and more", false),
            ("another notation's quoting", "'text'", false),
            ("an unquoted member name", "{a:1}", false),
        ];

        for (case, text, document) in rows {
            let actual = is_json_document(text.as_bytes());
            assert_eq!(
                actual, document,
                "case {case:?}: expected is_json_document({text:?}) to be {document}, got \
                 {actual}"
            );
        }
    }
}
