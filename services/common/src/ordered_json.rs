// SPDX-License-Identifier: CC0-1.0

//! The SHARED reading of a JSON document whose objects keep the ORDER their members were
//! DECLARED in, for every service that answers something computed from the order a
//! caller's own document states.
//!
//! # Why a service needs this
//!
//! A JSON object's members have an order on the wire — the one the caller wrote them in —
//! and the value a general-purpose reader builds from it need not keep that order:
//! `serde_json::Map` is a sorted map unless the build resolves that crate's additive
//! `preserve_order` feature, so a document read into it and walked again comes back in
//! LEXICOGRAPHIC order. A feature is the whole build's to resolve rather than one
//! module's, so a service that reads a caller's document through that value answers one
//! order in a build that turns the feature on and another in a build that does not.
//!
//! [`Document`] is the reading that does not depend on it: a JSON value whose objects hold
//! their members in a vector, in the order the TEXT declares them, read and written through
//! the one maintained JSON implementation this workspace parses with — only its
//! deserializer and serializer seams are used, so no second reading of the format itself
//! arrives with it. What a service computes from a member's POSITION is therefore the same
//! in every build.
//!
//! # Services still carrying their own copy
//!
//! This value predates this module and is inlined in the service crates that needed it
//! before there was anywhere shared to put it: an ordered JSON node of their own, under a
//! name of their own — `JsonNode` in `service-com-amazonaws-schemas-schemas`'s state,
//! `BodyNode` in the REST gateway's `import_documentation_parts`, `InMemberOrder` in
//! `service-com-amazonaws-b2bi-b2bi`'s documents. Those copies are to be MIGRATED onto this
//! module and are left in place only because this change does not own those services'
//! issues, each being covered by its own suite. Nothing new should declare another ordered
//! JSON value — call this module.
//!
//! # What it keeps, and what it does not
//!
//! A member's place, the member names, the strings and the numbers a document carries are
//! the document's own. What is not kept is how the text was FRAMED: the insignificant
//! whitespace between tokens is gone (as it is for any reader), and a number is spelled as
//! the parser spells it, so writing a document back ([`Document::compact`]) gives a COMPACT
//! document and not the caller's bytes. A service that has to report a caller's document
//! back verbatim keeps the text and minifies it ([`crate::json_document::minified`])
//! instead of reading it.

use ::std::fmt;

/// One JSON value, with every object under it holding its members in the order the
/// document declared them.
#[derive(Debug, Clone, PartialEq)]
pub enum Document {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number, as the maintained parser read it — so an integer stays an integer and a
    /// fractional value stays fractional.
    Number(::serde_json::Number),
    /// A string, with its escapes resolved.
    Text(String),
    /// An array, in its own order (which every JSON reader keeps).
    List(Vec<Document>),
    /// An object, as `(name, value)` in DECLARATION order. A name declared twice keeps
    /// both entries, exactly as the text carries them, and the FIRST declaration is the
    /// one [`Document::get`] answers — the same reading the generations over such a
    /// document take, where what a schema declares first is what its sample carries.
    Object(Vec<(String, Document)>),
}

impl Document {
    /// Read `text` as a JSON document whose objects keep their declared member order.
    ///
    /// The parse itself — the grammar, the escapes, the number forms and the nesting
    /// limit that stops a deeply nested text from exhausting the stack — is the
    /// maintained parser's; only the VALUE built from it is this module's.
    pub fn read(text: &str) -> Result<Self, ::serde_json::Error> {
        ::serde_json::from_str(text)
    }

    /// The member `name` names, for a document that is an object declaring it.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Self> {
        self.members()?
            .iter()
            .find(|(declared, _)| declared == name)
            .map(|(_, value)| value)
    }

    /// The members this object declares, in declaration order, or `None` for a value that
    /// is no object.
    #[must_use]
    pub fn members(&self) -> Option<&[(String, Self)]> {
        match self {
            Self::Object(members) => Some(members),
            _ => None,
        }
    }

    /// The entries this array holds, or `None` for a value that is no array.
    #[must_use]
    pub fn entries(&self) -> Option<&[Self]> {
        match self {
            Self::List(entries) => Some(entries),
            _ => None,
        }
    }

    /// This value as the string it carries, for a value that is one.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text.as_str()),
            _ => None,
        }
    }

    /// Whether this value is an object.
    #[must_use]
    pub fn is_object(&self) -> bool {
        matches!(self, Self::Object(_))
    }

    /// The value an RFC 6901 JSON POINTER addresses within this document, for a pointer
    /// this document resolves.
    ///
    /// The empty pointer addresses the document itself; every other pointer is a sequence
    /// of `/`-separated reference tokens, each naming an object member (with `~1` spelling
    /// a `/` and `~0` a `~`, section 3) or an array element by its decimal index. A token
    /// that names neither resolves to nothing.
    #[must_use]
    pub fn pointer(&self, pointer: &str) -> Option<&Self> {
        if pointer.is_empty() {
            return Some(self);
        }
        let mut current = self;
        for token in pointer.strip_prefix('/')?.split('/') {
            let token = token.replace("~1", "/").replace("~0", "~");
            current = match current {
                Self::Object(_) => current.get(&token)?,
                Self::List(entries) => entries.get(token.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(current)
    }

    /// This value as the general-purpose JSON value the SHARED readings of ONE value take —
    /// which class of value it is and which modelled member it can be read into
    /// ([`crate::json_wire_values`]) — carrying exactly what those readings ask of it: a
    /// scalar's own value, and for a list or an object its CLASS and NONE of its entries.
    ///
    /// Entries are left out because they are not what such a question is about: a reader
    /// asking it of an entry walks to that entry — which is what holding a document in its
    /// declared order is for — and asks it there, so no reader pays for a copy of what lies
    /// beneath the value it is asking about.
    #[must_use]
    pub fn class_value(&self) -> ::serde_json::Value {
        match self {
            Self::Null => ::serde_json::Value::Null,
            Self::Bool(held) => ::serde_json::Value::Bool(*held),
            Self::Number(number) => ::serde_json::Value::Number(number.clone()),
            Self::Text(text) => ::serde_json::Value::String(text.clone()),
            Self::List(_) => ::serde_json::Value::Array(Vec::new()),
            Self::Object(_) => ::serde_json::Value::Object(::serde_json::Map::new()),
        }
    }

    /// This document as its own COMPACT JSON text, written by the maintained serializer:
    /// no insignificant whitespace, every object's members in the order it holds them.
    ///
    /// A document read by [`Document::read`] carries only what JSON itself carries — finite
    /// numbers and string member names — so there is nothing in one the serializer can
    /// refuse; a value that somehow could not be written is reported as the JSON value that
    /// says nothing, rather than as a failure a caller of this cannot act on.
    #[must_use]
    pub fn compact(&self) -> String {
        ::serde_json::to_string(self).unwrap_or_else(|_| "null".to_string())
    }
}

/// A document as its own COMPACT JSON text: no insignificant whitespace, every object's
/// members in the order it holds them.
///
/// Written by the maintained serializer through [`Document::compact`], so the escaping, the
/// separators and a number's spelling are that one's and not a rendering stated here.
impl fmt::Display for Document {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.compact())
    }
}

impl ::serde::Serialize for Document {
    fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use ::serde::ser::{SerializeMap, SerializeSeq};
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(value) => serializer.serialize_bool(*value),
            Self::Number(number) => number.serialize(serializer),
            Self::Text(text) => serializer.serialize_str(text),
            Self::List(entries) => {
                let mut sequence = serializer.serialize_seq(Some(entries.len()))?;
                for entry in entries {
                    sequence.serialize_element(entry)?;
                }
                sequence.end()
            }
            // A MAP, written in the order this document holds its members: that order is
            // what the reading keeps, so writing it back has to keep it too.
            Self::Object(members) => {
                let mut map = serializer.serialize_map(Some(members.len()))?;
                for (name, value) in members {
                    map.serialize_entry(name, value)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> ::serde::Deserialize<'de> for Document {
    fn deserialize<D: ::serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Builds the value the parser reports, taking an object's members in the order
        /// the parser hands them over — which is the order the text declares them in.
        struct Reader;

        impl<'de> ::serde::de::Visitor<'de> for Reader {
            type Value = Document;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON value")
            }

            fn visit_unit<E: ::serde::de::Error>(self) -> Result<Document, E> {
                Ok(Document::Null)
            }

            fn visit_none<E: ::serde::de::Error>(self) -> Result<Document, E> {
                Ok(Document::Null)
            }

            fn visit_some<D: ::serde::Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Document, D::Error> {
                deserializer.deserialize_any(self)
            }

            fn visit_bool<E: ::serde::de::Error>(self, value: bool) -> Result<Document, E> {
                Ok(Document::Bool(value))
            }

            fn visit_i64<E: ::serde::de::Error>(self, value: i64) -> Result<Document, E> {
                Ok(Document::Number(value.into()))
            }

            fn visit_u64<E: ::serde::de::Error>(self, value: u64) -> Result<Document, E> {
                Ok(Document::Number(value.into()))
            }

            fn visit_f64<E: ::serde::de::Error>(self, value: f64) -> Result<Document, E> {
                // A float the number type cannot hold is no JSON number either (JSON has
                // no infinity and no NaN), so such a value is read as the absence of one.
                Ok(::serde_json::Number::from_f64(value)
                    .map_or(Document::Null, Document::Number))
            }

            fn visit_str<E: ::serde::de::Error>(self, value: &str) -> Result<Document, E> {
                Ok(Document::Text(value.to_string()))
            }

            fn visit_string<E: ::serde::de::Error>(self, value: String) -> Result<Document, E> {
                Ok(Document::Text(value))
            }

            fn visit_seq<A: ::serde::de::SeqAccess<'de>>(
                self,
                mut entries: A,
            ) -> Result<Document, A::Error> {
                let mut held: Vec<Document> = Vec::new();
                while let Some(entry) = entries.next_element()? {
                    held.push(entry);
                }
                Ok(Document::List(held))
            }

            fn visit_map<A: ::serde::de::MapAccess<'de>>(
                self,
                mut members: A,
            ) -> Result<Document, A::Error> {
                let mut held: Vec<(String, Document)> = Vec::new();
                while let Some((name, value)) = members.next_entry::<String, Document>()? {
                    held.push((name, value));
                }
                Ok(Document::Object(held))
            }
        }

        deserializer.deserialize_any(Reader)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The member names `document` declares, in the order it holds them — what a case
    /// reads a document's order through.
    fn names(document: &Document) -> Vec<&str> {
        document
            .members()
            .unwrap_or_default()
            .iter()
            .map(|(name, _)| name.as_str())
            .collect()
    }

    /// A document read here holds its members where the TEXT put them, whatever order a
    /// sorted map would have given them.
    #[test]
    fn an_objects_members_are_held_in_the_order_the_text_declares_them() {
        // The rows span what the rule generalises over: how the declared order relates to
        // the sorted one (reversed, interleaved, already sorted, one member, none), how
        // deep the object sits (at the root, inside an object, inside an array), and what
        // the names themselves are (plain, upper case, digits, an empty name).
        let rows: &[(&str, &str, &[&str])] = &[
            (
                "members declared in reverse of sorted order",
                r#"{ "z": 1, "m": 2, "a": 3 }"#,
                &["z", "m", "a"],
            ),
            (
                "members declared in an order that is neither sorted nor its reverse",
                r#"{ "n": 1, "b": true, "tags": [], "inner": {} }"#,
                &["n", "b", "tags", "inner"],
            ),
            (
                "members already in sorted order",
                r#"{ "a": 1, "b": 2 }"#,
                &["a", "b"],
            ),
            ("one member", r#"{ "only": 1 }"#, &["only"]),
            ("no member at all", "{}", &[]),
            (
                "names that sort differently from how they are declared",
                r#"{ "b2": 1, "B1": 2, "": 3, "10": 4, "9": 5 }"#,
                &["b2", "B1", "", "10", "9"],
            ),
        ];
        for (case, text, declared) in rows {
            let document = Document::read(text)
                .unwrap_or_else(|error| panic!("case {case:?}: expected a document, got {error}"));
            let read = names(&document);
            assert_eq!(
                read, *declared,
                "case {case:?}: expected the declared order {declared:?}, got {read:?}"
            );
        }
    }

    /// The order holds at every depth, not only at the root.
    #[test]
    fn a_nested_objects_members_keep_their_declared_order_too() {
        let document = Document::read(
            r#"{ "outer": { "z": 1, "a": 2 }, "list": [{ "second": 1, "first": 2 }] }"#,
        )
        .expect("a document the case states");
        let nested = document.get("outer").expect("the outer member");
        assert_eq!(
            names(nested),
            ["z", "a"],
            "case \"inside an object\": expected the declared order, got {nested}"
        );
        let in_list = document
            .get("list")
            .and_then(Document::entries)
            .and_then(<[Document]>::first)
            .expect("the list's first entry");
        assert_eq!(
            names(in_list),
            ["second", "first"],
            "case \"inside an array\": expected the declared order, got {in_list}"
        );
    }

    /// Every JSON value is read as the kind it is, and rendering a document back writes
    /// the document it read — compactly, in its own member order.
    #[test]
    fn every_value_is_read_as_its_own_kind_and_rendered_back_in_order() {
        // The rows span the JSON value kinds (object, array, string, integer, fractional
        // number, exponent, boolean, null), the nesting of them, and the escapes a string
        // carries.
        let rows: &[(&str, &str, &str)] = &[
            ("an object", r#"{ "b": 1, "a": 2 }"#, r#"{"b":1,"a":2}"#),
            ("an array", "[1, 2, 3]", "[1,2,3]"),
            ("a string", r#""text""#, r#""text""#),
            (
                "a string carrying escapes",
                r#""a \"quoted\" \\ line\nbreak""#,
                r#""a \"quoted\" \\ line\nbreak""#,
            ),
            ("an integer", "42", "42"),
            ("a fractional number", "1.5", "1.5"),
            ("a negative integer", "-7", "-7"),
            ("a boolean", "true", "true"),
            ("null", "null", "null"),
            (
                "a nested document",
                r#"{ "n": 42, "inner": { "s": "foo" }, "tags": ["a", "b"] }"#,
                r#"{"n":42,"inner":{"s":"foo"},"tags":["a","b"]}"#,
            ),
        ];
        for (case, text, rendered) in rows {
            let document = Document::read(text)
                .unwrap_or_else(|error| panic!("case {case:?}: expected a document, got {error}"));
            assert_eq!(
                document.to_string(),
                *rendered,
                "case {case:?}: expected {rendered:?}, got {:?}",
                document.to_string()
            );
            // Rendering is stable: reading the rendered text back renders the same text.
            let again = Document::read(&document.to_string())
                .unwrap_or_else(|error| panic!("case {case:?}: expected a document, got {error}"));
            assert_eq!(
                again, document,
                "case {case:?}: expected the rendered document to read back the same"
            );
        }
    }

    /// RULE: a value's class value carries that value's own CLASS — and, for a scalar, the
    /// value itself — so the shared readings of one value answer the same of it as of the
    /// document it was read from, while nothing beneath a list or an object is copied.
    ///
    /// The rows span every JSON kind a document holds, with a composite that does carry
    /// entries, so the two halves of the rule are both stated.
    #[test]
    fn a_values_class_value_states_its_class_and_carries_no_entries() {
        // (case, the document text, the class name the shared reading gives it)
        let rows: &[(&str, &str, &str)] = &[
            ("null", "null", "NULL_VALUE"),
            ("a flag", "true", "BOOLEAN_VALUE"),
            ("a whole number", "7", "NUMBER_VALUE"),
            ("a fraction", "1.5", "NUMBER_VALUE"),
            ("a string", r#""text""#, "STRING_VALUE"),
            ("an empty list", "[]", "ARRAY_VALUE"),
            ("a list with entries", "[1, 2, 3]", "ARRAY_VALUE"),
            ("an empty object", "{}", "OBJECT_VALUE"),
            ("an object with members", r#"{ "b": 1, "a": 2 }"#, "OBJECT_VALUE"),
        ];
        for (case, text, class) in rows {
            let document = Document::read(text)
                .unwrap_or_else(|error| panic!("case {case:?}: expected a document, got {error}"));
            let value = document.class_value();
            let named = crate::json_wire_values::json_value_class(&value);
            assert_eq!(
                named, *class,
                "case {case:?}: expected the class {class:?}, got {named:?}"
            );
            // A scalar keeps its own value; a composite carries none of its entries.
            match &value {
                ::serde_json::Value::Array(entries) => assert!(
                    entries.is_empty(),
                    "case {case:?}: expected no entries beneath the class value, got {value}"
                ),
                ::serde_json::Value::Object(members) => assert!(
                    members.is_empty(),
                    "case {case:?}: expected no members beneath the class value, got {value}"
                ),
                scalar => assert_eq!(
                    scalar.to_string(),
                    document.to_string(),
                    "case {case:?}: expected the scalar's own value, got {scalar}"
                ),
            }
        }
    }

    /// A text that is not a JSON document is reported as one that does not read, rather
    /// than as some value.
    #[test]
    fn a_text_that_is_not_a_document_does_not_read() {
        for case in ["", "{", "{ \"a\": }", "not json", "{ 'a': 1 }"] {
            assert!(
                Document::read(case).is_err(),
                "case {case:?}: expected no document, got {:?}",
                Document::read(case).map(|document| document.to_string())
            );
        }
    }

    /// A pointer addresses what RFC 6901 says it addresses, within the document's own
    /// order.
    #[test]
    fn a_pointer_addresses_the_value_it_names() {
        let document = Document::read(
            r#"{
                "definitions": { "Pet": { "type": "object" } },
                "list": [{ "type": "string" }, { "type": "integer" }],
                "a/b": 1,
                "a~b": 2
            }"#,
        )
        .expect("a document the case states");
        // The empty pointer addresses the document itself (RFC 6901 section 5).
        assert!(
            document.pointer("").is_some_and(Document::is_object),
            "case \"the whole document\": expected the document itself"
        );
        // The rows span what a pointer may address: an object member, a nested member, an
        // array element, the two escaped characters, and tokens that resolve to nothing.
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "an object member",
                "/definitions/Pet",
                Some(r#"{"type":"object"}"#),
            ),
            ("a nested member", "/definitions/Pet/type", Some("\"object\"")),
            ("an array element", "/list/1", Some(r#"{"type":"integer"}"#)),
            ("an escaped solidus", "/a~1b", Some("1")),
            ("an escaped tilde", "/a~0b", Some("2")),
            ("a member no document declares", "/definitions/Absent", None),
            ("an element past the array", "/list/7", None),
            ("an index that is no index", "/list/first", None),
            ("a step into a scalar", "/a~1b/deeper", None),
            ("a pointer with no leading solidus", "definitions", None),
        ];
        for (case, pointer, expected) in rows {
            let addressed = document.pointer(pointer);
            match expected {
                Some(text) => assert_eq!(
                    addressed.map(Document::to_string).as_deref(),
                    Some(*text),
                    "case {case:?}: expected {text:?}, got {addressed:?}"
                ),
                None => assert!(
                    addressed.is_none(),
                    "case {case:?}: expected nothing, got {addressed:?}"
                ),
            }
        }
    }
}
