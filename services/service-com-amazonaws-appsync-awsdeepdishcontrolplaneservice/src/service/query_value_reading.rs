// SPDX-License-Identifier: CC0-1.0

//! This service's request-DESERIALIZATION layer for values bound to the QUERY STRING: how a
//! query value that cannot become the modelled type of the member it is bound to is
//! refused.
//!
//! Two refusals happen before a handler runs, and they are not the same thing:
//!
//! * a value bound to the request (`@httpQuery`) that cannot be CONVERTED to its member's
//!   modelled type — `maxResults=abc` where the member targets an integer,
//!   `includeModelsSDL=maybe` where it targets a boolean — never becomes a value at all.
//!   The request cannot be read into the operation's input, so no operation runs and
//!   nothing of the request is weighed: AppSync answers it with its own
//!   `BadRequestException` (HTTP 400) carrying the fixed sentence
//!   [`REQUEST_UNREADABLE_MESSAGE`], which states that the request could not be parsed and
//!   nothing else — no member, no expression and nothing of the submitted value;
//! * a value that WAS converted and then broke a rule the model declares (an absent
//!   `@required` member, a `@length` / `@range` / `@pattern` / enum violation) is a
//!   CONSTRAINT refusal, worded by `crate::service::EmulatedService::override_refusal` and,
//!   for the members whose operation weighs them itself, by that handler.
//!
//! The framework renders the first of those as `400 ValidationException` with the Rust
//! integer parser's own diagnostic as the message (`invalid i32 \`abc\`: invalid digit found
//! in string`, from `vendor/smithy-schema-server/src/http_binding.rs`, rendered by
//! `vendor/smithy-server-runtime/src/pre_dispatch.rs`, where every `ProtocolError::Serde`
//! takes that code). `ValidationException` is a shape NO operation of this service models,
//! so a client dispatching on the modelled error type never matches it, and the message
//! leaks an internal parser diagnostic that echoes the submitted value. The vendored tree
//! is read-only from a service crate, so the separation is made here, at the one seam this
//! service has in front of dispatch ([`crate::service::authorization::Gated`]).
//!
//! # Where it runs
//!
//! [`unreadable_query_value`] is asked at the head of that wrapper's `run`, after IAM's
//! decision (AWS authorizes the caller before it reads the request) and BEFORE the
//! constraint refusals that wrapper words: a value that cannot be converted never becomes a
//! value, so there is nothing of it left to weigh. The wrapper is generic over the
//! operation it serves, so `Op::INPUT_SCHEMA` is already in hand — which is why nothing
//! here names an operation of this service and this layer cannot drift from one.
//!
//! # Which members it answers for, and how it decides
//!
//! The members are read off the operation's own input schema
//! ([`convertible_query_members`]): every member with an `@httpQuery` binding whose target
//! is one of the scalar types a query value is CONVERTED into. A member whose conversion
//! has no such form (a string, a timestamp, a blob, an enum, a list) is left to the
//! framework.
//!
//! The conversion test mirrors the framework's own query-value reader
//! (`StringValueDeserializer`: `"true"` / `"false"` for a boolean, `str::parse` at each
//! numeric width), and the query string is read with the framework's own
//! `parse_form_urlencoded`, so the two cannot disagree about which values convert. The unit
//! test below pins that agreement against the vendored reader itself.

use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::aws_smithy_schema::{Schema, ShapeType};

/// The sentence AppSync answers a request it cannot read into an operation's input with:
/// fixed text with no variable part, so nothing of the submitted value reaches the message.
pub const REQUEST_UNREADABLE_MESSAGE: &str = "Request can't be parsed";

/// Whether `req` carries a query value that cannot become the modelled type of the member
/// it is bound to, for the operation whose input `input_schema` describes.
///
/// The schema comes from the CALLER, so this module needs no list of the service's
/// operations. The query string is parsed ONCE, with the framework's own reader, and the
/// members are walked in the input schema's own order — the order the framework's
/// HTTP-binding reader walks them in — so the verdict is the one that reader would reach,
/// and only the FIRST value bound to a name is read, as it reads it.
pub fn unreadable_query_value(input_schema: &'static Schema, req: &RtRequest) -> bool {
    let Some((_, query)) = req.uri().split_once('?') else {
        return false;
    };
    let bound = ::aws_smithy_schema_server::parse_form_urlencoded(query.as_bytes());
    convertible_query_members(input_schema).any(|(name, target)| {
        first_value(&bound, name).is_some_and(|value| !converts(value, target))
    })
}

/// The `@httpQuery` name and modelled target type of each member of `schema` whose query
/// value is CONVERTED into a scalar — the members this layer answers for. Read off the
/// schema, so the model decides which they are.
fn convertible_query_members(
    schema: &'static Schema,
) -> impl Iterator<Item = (&'static str, ShapeType)> {
    schema
        .members()
        .iter()
        .filter(|member| converted_from_text(member.shape_type()))
        .filter_map(|member| {
            member
                .http_query()
                .map(|query| (query.value(), member.shape_type()))
        })
}

/// The FIRST value bound to `name` among the request's decoded query pairs; `None` when the
/// request binds `name` no value at all, which leaves the member absent rather than
/// unreadable.
///
/// `bound` comes from the FRAMEWORK's own reader
/// (`aws_smithy_schema_server::parse_form_urlencoded`), so this layer cannot decode a value
/// differently from the reader whose verdict it has to agree with. First, not last: that
/// reader keeps the first value bound to a name for a non-list member, so a later duplicate
/// is never converted and must not be refused.
fn first_value<'a>(bound: &'a [(String, String)], name: &str) -> Option<&'a str> {
    bound
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// Whether `value` converts to `target`, by the same rule the framework's query-value
/// reader applies: exactly `true` or `false` for a boolean, and `str::parse` at the modelled
/// width for a number. Anything this layer does not answer for converts vacuously — it is
/// not this layer's refusal to make.
fn converts(value: &str, target: ShapeType) -> bool {
    match target {
        ShapeType::Boolean => matches!(value, "true" | "false"),
        ShapeType::Byte => value.parse::<i8>().is_ok(),
        ShapeType::Short => value.parse::<i16>().is_ok(),
        ShapeType::Integer => value.parse::<i32>().is_ok(),
        ShapeType::Long => value.parse::<i64>().is_ok(),
        ShapeType::Float => value.parse::<f32>().is_ok(),
        ShapeType::Double => value.parse::<f64>().is_ok(),
        _ => true,
    }
}

/// WHICH targets this layer answers for: the scalar types a query value is converted into.
/// Every other modelled type — a string, a timestamp, a blob, an enum, a list — is left to
/// the framework rather than refused here.
fn converted_from_text(target: ShapeType) -> bool {
    matches!(
        target,
        ShapeType::Boolean
            | ShapeType::Byte
            | ShapeType::Short
            | ShapeType::Integer
            | ShapeType::Long
            | ShapeType::Float
            | ShapeType::Double
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::aws_smithy_schema::codec::Codec;
    use ::aws_smithy_schema_server::json::JsonCodec;
    use ::aws_smithy_schema_server::HttpBindingDeserializer;
    use ::smithy_server_runtime::DeserializableStruct;

    /// Whether the FRAMEWORK's own reader binds `query` to `GetDataSourceIntrospection`'s
    /// input.
    ///
    /// Drives the vendored `HttpBindingDeserializer` over that operation's real URI pattern
    /// and generated input shape — the same reader and the same `DeserializableStruct` the
    /// dispatch sequence uses — so its verdict here IS the verdict this layer has to agree
    /// with. The `introspectionId` label is filled from the path, so what the rows vary is
    /// the query value alone; the body is an empty JSON object because that request binds
    /// nothing to a body.
    fn reads_through_the_framework(query: &str) -> bool {
        let codec = JsonCodec::rest_json();
        let body = codec.create_deserializer(b"{}");
        let mut deserializer = HttpBindingDeserializer::new(
            Some("/v1/datasources/introspections/{introspectionId}"),
            "/v1/datasources/introspections/abc",
            query,
            Vec::new(),
            body,
        );
        crate::ops::types::GetDataSourceIntrospectionInput::deserialize(&mut deserializer).is_ok()
    }

    /// The agreement this layer stands on: for every query value, [`converts`] answers
    /// exactly what the vendored reader answers.
    ///
    /// This is the case that makes a change to that reader
    /// (`vendor/smithy-schema-server/src/http_binding.rs`'s `StringValueDeserializer`) fail
    /// loudly here instead of quietly sending an unreadable value back to the framework's
    /// own envelope — or, worse, refusing a value the framework would have read. The rows
    /// span both convertible types this operation binds to the query string, the boolean
    /// vocabulary, the integer width's bound and one past it.
    #[test]
    fn this_layer_and_the_frameworks_own_reader_agree_on_every_query_value() {
        // (case, query string, the value bound, its modelled target)
        let rows: &[(&str, &str, &str, ShapeType)] = &[
            ("a page size", "maxResults=25", "25", ShapeType::Integer),
            ("a negative page size", "maxResults=-1", "-1", ShapeType::Integer),
            (
                "the largest i32",
                "maxResults=2147483647",
                "2147483647",
                ShapeType::Integer,
            ),
            (
                "one past the largest i32",
                "maxResults=2147483648",
                "2147483648",
                ShapeType::Integer,
            ),
            ("a fractional page size", "maxResults=2.5", "2.5", ShapeType::Integer),
            ("a word as a page size", "maxResults=abc", "abc", ShapeType::Integer),
            ("an empty page size", "maxResults=", "", ShapeType::Integer),
            ("a valueless page-size key", "maxResults", "", ShapeType::Integer),
            (
                "the boolean true",
                "includeModelsSDL=true",
                "true",
                ShapeType::Boolean,
            ),
            (
                "the boolean false",
                "includeModelsSDL=false",
                "false",
                ShapeType::Boolean,
            ),
            (
                "a capitalised boolean",
                "includeModelsSDL=True",
                "True",
                ShapeType::Boolean,
            ),
            ("a numeric boolean", "includeModelsSDL=1", "1", ShapeType::Boolean),
            (
                "a word that is not one",
                "includeModelsSDL=maybe",
                "maybe",
                ShapeType::Boolean,
            ),
            // `+` is a SPACE in a query component and `%2B` is a literal plus, so these two
            // rows pin the decoding rule through the framework's own reader.
            ("a plus-encoded sign", "maxResults=%2B5", "+5", ShapeType::Integer),
            ("a plus read as a space", "maxResults=+5", " 5", ShapeType::Integer),
            // A string member converts from any text, so neither layer refuses it.
            ("a pagination token", "nextToken=abc", "abc", ShapeType::String),
        ];

        for (case, query, value, target) in rows.iter().copied() {
            let framework = reads_through_the_framework(query);
            let layer = converts(value, target);
            assert_eq!(
                layer, framework,
                "case {case:?} ({query:?}): this layer says converts == {layer}, the \
                 framework's own reader says {framework}"
            );
        }

        // Non-vacuity: the rows must cover BOTH answers, or the agreement proves nothing.
        assert!(
            rows.iter().any(|row| converts(row.2, row.3))
                && rows.iter().any(|row| !converts(row.2, row.3)),
            "the rows must span both converting and non-converting values"
        );
    }

    /// The conversion rule, over the vocabulary of a query value: the boolean words, each
    /// numeric width and one value past each width's bound.
    #[test]
    fn a_query_value_converts_exactly_where_its_modelled_type_accepts_it() {
        // (case, value, target, converts)
        let rows: &[(&str, &str, ShapeType, bool)] = &[
            ("the boolean true", "true", ShapeType::Boolean, true),
            ("the boolean false", "false", ShapeType::Boolean, true),
            ("a capitalised boolean", "True", ShapeType::Boolean, false),
            ("a numeric boolean", "1", ShapeType::Boolean, false),
            ("an empty boolean", "", ShapeType::Boolean, false),
            ("an integer", "25", ShapeType::Integer, true),
            ("a negative integer", "-1", ShapeType::Integer, true),
            ("the largest i32", "2147483647", ShapeType::Integer, true),
            ("one past the largest i32", "2147483648", ShapeType::Integer, false),
            ("a fractional integer", "2.5", ShapeType::Integer, false),
            ("a word as an integer", "abc", ShapeType::Integer, false),
            ("the largest i8", "127", ShapeType::Byte, true),
            ("one past the largest i8", "128", ShapeType::Byte, false),
            ("the largest i16", "32767", ShapeType::Short, true),
            ("one past the largest i16", "32768", ShapeType::Short, false),
            ("a long", "9223372036854775807", ShapeType::Long, true),
            ("one past the largest i64", "9223372036854775808", ShapeType::Long, false),
            ("a double", "2.5", ShapeType::Double, true),
            ("a word as a double", "abc", ShapeType::Double, false),
            // A type this layer does not answer for is never refused here.
            ("a string", "anything", ShapeType::String, true),
            ("a timestamp", "half past four", ShapeType::Timestamp, true),
        ];

        for (case, value, target, expected) in rows.iter().copied() {
            let actual = converts(value, target);
            assert_eq!(
                actual, expected,
                "case {case:?} ({value:?} as {target:?}): expected converts == {expected}, got \
                 {actual}"
            );
        }
    }

    /// Only the FIRST value bound to a name is read, and it is decoded as a query component
    /// — the two properties the framework's own reader has.
    #[test]
    fn the_first_bound_value_is_read_and_decoded() {
        // (case, query, name, value)
        let rows: &[(&str, &str, &str, Option<&str>)] = &[
            ("one value", "maxResults=5", "maxResults", Some("5")),
            (
                "the first of two",
                "maxResults=5&maxResults=abc",
                "maxResults",
                Some("5"),
            ),
            (
                "among other parameters",
                "nextToken=t&maxResults=5&includeModelsSDL=true",
                "maxResults",
                Some("5"),
            ),
            ("a percent escape", "nextToken=a%2Fb", "nextToken", Some("a/b")),
            ("a plus as a space", "nextToken=a+b", "nextToken", Some("a b")),
            ("no value at all", "maxResults", "maxResults", Some("")),
            ("an unbound name", "nextToken=t", "maxResults", None),
        ];

        for (case, query, name, expected) in rows.iter().copied() {
            let bound = ::aws_smithy_schema_server::parse_form_urlencoded(query.as_bytes());
            let actual = first_value(&bound, name);
            assert_eq!(
                actual, expected,
                "case {case:?} ({query:?}): expected {expected:?}, got {actual:?}"
            );
        }
    }
}
