// SPDX-License-Identifier: CC0-1.0

//! The KIND the invoked model gives a member of an answer whose wire form is TEXT, and
//! the reading of that text as the value the member is.
//!
//! An answer carries two kinds of value as text whatever the member's own type is: an
//! HTTP header field, and the element of an XML document (`restXml`). A `Task` state's
//! result is the invoked operation's own output members, so a member that operation
//! types as a count, a size, a flag or an instant is reported as that value rather than
//! as the text the wire carried it in — which is what a definition comparing a count
//! against a number, or branching on a flag, reads. The kinds are stated per integration
//! ([`super::ANSWER_KINDS`]) because they are the INVOKED model's own fact, which this
//! crate cannot read.
//!
//! Pure: the conversion is the answer's own value in another form, so it is pinned by
//! this module's own tests.

use ::serde_json::Value;

/// The members of ONE integration's answer whose kind is not the text its wire form
/// carried, each with the kind the invoked model gives it.
///
/// An entry is keyed by the member's own NAME, wherever in that answer the member sits:
/// one name is one member of one shape throughout an operation's output — the same
/// reading the list members of an XML payload are stated by ([`super::Lists`]) — so a
/// member nested in a list entry is read by the name it carries there. Empty for an
/// integration whose every output member is already the value it is: a JSON answer
/// carries each member's own type, so only a header and an XML element need this at all.
pub type Kinds = &'static [(&'static str, Kind)];

/// What ONE member of an answer IS, where the wire carried it as text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A member the invoked model types as a NUMBER (`integer`, `long`), reported as the
    /// number its text is.
    Number,
    /// A member it types as a BOOLEAN, reported as the flag its text names.
    Flag,
    /// A member it types as an INSTANT the answer carries as an HTTP date
    /// (`timestampFormat` `http-date`, the form a header field carries a date in),
    /// reported as the date-time form the same instant is written in everywhere else a
    /// result carries one — so one member is one form however the call that read it was
    /// bound.
    HttpDate,
    /// A member it types as a LIST whose entries are the ELEMENTS THEMSELVES
    /// (`xmlFlattened`): the document carries one element per entry under the list
    /// member's own name, which a reading of that document reports as one value for one
    /// entry and an array for several ([`crate::state::xml_answer::as_value`]), so the
    /// member is reported as the list it is however many entries the answer carried.
    Flattened,
}

/// How deeply into an answer's document the kinds are read: past it nothing is
/// descended into, so a document an answer carried cannot be walked into this thread's
/// stack. Far deeper than any operation's own output, whose deepest nesting is a few
/// structures.
const MAX_DEPTH: usize = 32;

/// `document` with every member `kinds` names reported as the value that member IS.
///
/// A member the answer did not carry is absent rather than filled in, and one carried as
/// text this cannot read as its kind is left exactly as it came back: what the result
/// reports is always the answer's own value.
#[must_use]
pub fn in_kinds(mut document: Value, kinds: Kinds) -> Value {
    if kinds.is_empty() {
        return document;
    }
    read_kinds(&mut document, kinds, 0);
    document
}

/// Read every member of `document` that `kinds` names as its own kind, `depth` levels
/// into the answer's document.
fn read_kinds(document: &mut Value, kinds: Kinds, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    match document {
        Value::Array(entries) => {
            for entry in entries {
                read_kinds(entry, kinds, depth + 1);
            }
        }
        Value::Object(members) => {
            for (member, held) in members.iter_mut() {
                read_kinds(held, kinds, depth + 1);
                let Some((_, kind)) = kinds.iter().find(|(named, _)| *named == member.as_str())
                else {
                    continue;
                };
                *held = as_kind(held, *kind);
            }
        }
        _ => {}
    }
}

/// `held` as the value a member of kind `kind` carries.
fn as_kind(held: &Value, kind: Kind) -> Value {
    // A list is the SHAPE of what the answer carried rather than a reading of one
    // value's text: an answer carrying one entry carried that entry, and one carrying
    // none carried nothing at all.
    if kind == Kind::Flattened {
        return match held {
            Value::Array(entries) => Value::Array(entries.clone()),
            // An element the answer carried nothing in holds no entry, which is the same
            // reading a WRAPPED list's empty wrapper has ([`super::xml_body`]).
            Value::String(text) if text.is_empty() => Value::Array(Vec::new()),
            one => Value::Array(vec![one.clone()]),
        };
    }
    match held {
        Value::String(text) => of_text(text, kind),
        // A value that is already the kind it is — a JSON answer's own number or flag —
        // is what it is.
        other => other.clone(),
    }
}

/// `text` as the value a member of the scalar kind `kind` carries, and the text itself
/// where it is not one this reads.
fn of_text(text: &str, kind: Kind) -> Value {
    match kind {
        Kind::Number => text
            .parse::<i64>()
            .map(Value::from)
            .ok()
            .or_else(|| {
                text.parse::<f64>()
                    .ok()
                    .and_then(::serde_json::Number::from_f64)
                    .map(Value::Number)
            })
            .unwrap_or_else(|| Value::String(text.to_string())),
        Kind::Flag => match text {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => Value::String(text.to_string()),
        },
        Kind::HttpDate => {
            date_time(text).map_or_else(|| Value::String(text.to_string()), Value::String)
        }
        // Read by the shape of what the answer carried rather than by one value's text.
        Kind::Flattened => Value::String(text.to_string()),
    }
}

/// The instant the HTTP date `text` names, written in the date-time form; `None` for text
/// that is not an HTTP date at all.
fn date_time(text: &str) -> Option<String> {
    use ::aws_smithy_types::date_time::Format;

    ::aws_smithy_types::DateTime::from_str(text, Format::HttpDate)
        .ok()?
        .fmt(Format::DateTime)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kinds of the one listing whose document this crate reads as an operation's own
    /// output members, plus the instant a HEAD's header carries: the rows below are read
    /// against them.
    const LISTING: Kinds = &[
        ("Contents", Kind::Flattened),
        ("KeyCount", Kind::Number),
        ("Size", Kind::Number),
        ("IsTruncated", Kind::Flag),
        ("LastModified", Kind::HttpDate),
    ];

    /// Every member the kinds name is reported as the value it IS, and every other member
    /// exactly as the answer carried it.
    ///
    /// The rows differ along the kind: a number, a flag, a list of one, of several and of
    /// none, an instant, a member nested in a list entry, a member no kind names, and text
    /// that is not the kind it is named by.
    #[test]
    fn each_named_member_is_reported_as_the_value_it_is() {
        // (case, what the answer was read as, the value the result carries)
        let rows: &[(&str, Value, Value)] = &[
            (
                "a count and a flag",
                ::serde_json::json!({ "KeyCount": "2", "IsTruncated": "false" }),
                ::serde_json::json!({ "KeyCount": 2, "IsTruncated": false }),
            ),
            (
                "a flag that is set",
                ::serde_json::json!({ "IsTruncated": "true" }),
                ::serde_json::json!({ "IsTruncated": true }),
            ),
            (
                "one list entry is the list of that entry",
                ::serde_json::json!({ "Contents": { "Key": "a", "Size": "1" } }),
                ::serde_json::json!({ "Contents": [{ "Key": "a", "Size": 1 }] }),
            ),
            (
                "several entries stay the list they are, each read through",
                ::serde_json::json!({
                    "Contents": [{ "Key": "a", "Size": "1" }, { "Key": "b", "Size": "22" }],
                }),
                ::serde_json::json!({
                    "Contents": [{ "Key": "a", "Size": 1 }, { "Key": "b", "Size": 22 }],
                }),
            ),
            (
                "an element the answer left empty holds no entry",
                ::serde_json::json!({ "Contents": "" }),
                ::serde_json::json!({ "Contents": [] }),
            ),
            (
                "an instant an HTTP date names",
                ::serde_json::json!({ "LastModified": "Tue, 15 Nov 2022 12:45:26 GMT" }),
                ::serde_json::json!({ "LastModified": "2022-11-15T12:45:26Z" }),
            ),
            (
                "a member no kind names is the text it came as",
                ::serde_json::json!({ "ETag": "\"abc\"", "Name": "bucket" }),
                ::serde_json::json!({ "ETag": "\"abc\"", "Name": "bucket" }),
            ),
            (
                "text that is not the kind it is named by is the text it came as",
                ::serde_json::json!({ "KeyCount": "lots", "IsTruncated": "maybe" }),
                ::serde_json::json!({ "KeyCount": "lots", "IsTruncated": "maybe" }),
            ),
            (
                "a value already the kind it is",
                ::serde_json::json!({ "KeyCount": 2, "IsTruncated": false }),
                ::serde_json::json!({ "KeyCount": 2, "IsTruncated": false }),
            ),
        ];
        for (case, answered, expected) in rows {
            let read = in_kinds(answered.clone(), LISTING);
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected}, got {read}"
            );
        }
    }

    /// An answer no kind is stated for is reported exactly as it came back.
    #[test]
    fn an_answer_with_no_kinds_is_reported_as_it_came() {
        let answered = ::serde_json::json!({ "KeyCount": "2", "Contents": { "Key": "a" } });
        let read = in_kinds(answered.clone(), &[]);
        assert_eq!(
            read, answered,
            "expected the answer's own document, got {read}"
        );
    }

    /// Nothing is descended into past the depth this reads, so a document an answer
    /// carried cannot be walked into this thread's stack. What is already read stands as
    /// the answer wrote it.
    #[test]
    fn nothing_is_read_past_the_depth_it_descends() {
        let past = MAX_DEPTH + 2;
        let mut nested = ::serde_json::json!({ "KeyCount": "2" });
        for _ in 0..past {
            nested = ::serde_json::json!({ "Deeper": nested });
        }
        let read = in_kinds(nested, LISTING);
        let mut held = &read;
        for _ in 0..past {
            held = held.get("Deeper").expect("the nesting is the answer's own");
        }
        assert_eq!(
            held.get("KeyCount"),
            Some(&Value::String("2".to_string())),
            "expected the deepest member left as it came, got {held}"
        );
    }
}
