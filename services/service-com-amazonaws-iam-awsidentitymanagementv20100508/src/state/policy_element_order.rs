// SPDX-License-Identifier: CC0-1.0

//! The ORDER a policy document's elements are written in once IAM holds it.
//!
//! A policy document is handed over as a string, and the members of its JSON objects arrive in
//! whatever order the caller's serializer wrote them. What IAM holds is its own writing of the
//! policy, whose elements stand in the order the policy language states them — the document's
//! `Version` before its `Statement`, and inside a statement its `Sid`, then the `Effect`, the
//! `Principal` it names, the `Action` it covers, the `Resource` it is taken against and the
//! `Condition` it holds under. RECORDED behaviour (the wire corpus `simparity-wire-aws-v1`): a
//! role created from a trust document whose statement arrived with its members in another order
//! is read back with them in that one, which is also the order AWS's own reference states the
//! elements of a JSON policy in.
//!
//! So a read of a role reports the document ordered rather than the caller's own sequence, and
//! two callers that submit the same policy with their members written in different orders read
//! back the same text — which is what lets a client hash or diff the document it read to detect
//! drift.
//!
//! The order is applied by MOVING the document's members, never by re-serialising a parsed value:
//! every element keeps the bytes it arrived with — the spelling of each value, the escapes and
//! the inner whitespace of every string literal, and the list form of every element — so the
//! ordering changes which member stands where and nothing about any member's own text. The
//! three objects it rebuilds (the policy, the statement list and each statement) are written
//! with no whitespace between their tokens, which is the form the rendering hands it
//! ([`super::trust_policy::stored_trust_policy`], the one caller, orders what
//! [`::service_common::iam_policy_rendering`] rendered). A text that is no policy object at all
//! (one that does not parse, or whose top-level value is not an object) is left exactly as it
//! stands, the way every other reading of a document this crate takes leaves one
//! ([`super::statement_positions`]).

use jsonc_parser::ast::{ObjectProp, Value as JsonValue};
use jsonc_parser::common::Ranged;

use ::service_common::iam_policy::{POLICY_ELEMENTS, STATEMENT_ELEMENTS};

use super::statement_positions::STRICT_JSON;

/// The element carrying the document's statements, which are ordered too.
const STATEMENT_ELEMENT: &str = "Statement";

/// `document` with its policy elements in the order a held document states them — the orders the
/// policy language itself defines them in ([`::service_common::iam_policy::POLICY_ELEMENTS`],
/// [`::service_common::iam_policy::STATEMENT_ELEMENTS`]) — and every byte of every element as it
/// arrived.
///
/// An element the orders above do not name keeps its place after those they do, in the order the
/// document wrote it, so nothing is dropped and nothing is invented. Ordering what was ordered
/// changes nothing.
#[must_use]
pub fn canonically_ordered(document: &str) -> String {
    let Ok(parsed) = jsonc_parser::parse_to_ast(
        document,
        &jsonc_parser::CollectOptions::default(),
        &STRICT_JSON,
    ) else {
        return document.to_string();
    };
    let Some(JsonValue::Object(policy)) = parsed.value else {
        return document.to_string();
    };
    ordered_object(document, &policy.properties, &POLICY_ELEMENTS, true)
}

/// The object whose members are `properties` written out with those members in `order`, and each
/// member's own text as it arrived.
///
/// `statements` says whether the [`STATEMENT_ELEMENT`] member's value is itself ordered, which is
/// true of the document's own object and of nothing inside it: a statement named `Statement` is a
/// value, not a statement list.
fn ordered_object(
    document: &str,
    properties: &[ObjectProp<'_>],
    order: &[&str],
    statements: bool,
) -> String {
    // (where the element stands in the order, where the document wrote it, its text) — so a sort
    // by the first two keeps the elements the order does not name in the sequence they arrived.
    let mut members: Vec<(usize, usize, String)> = properties
        .iter()
        .enumerate()
        .map(|(wrote, property)| {
            let name = property.name.as_str();
            let rank = order
                .iter()
                .position(|element| *element == name)
                .unwrap_or(order.len());
            let written = if statements && name == STATEMENT_ELEMENT {
                format!(
                    "{}{}",
                    &document[property.range().start..property.value.range().start],
                    ordered_statement_element(document, &property.value)
                )
            } else {
                document[property.range().start..property.value.range().end].to_string()
            };
            (rank, wrote, written)
        })
        .collect();
    members.sort_by_key(|(rank, wrote, _)| (*rank, *wrote));
    let written: Vec<String> = members.into_iter().map(|(_, _, text)| text).collect();
    format!("{{{}}}", written.join(","))
}

/// The `Statement` element's value with each statement's own elements ordered: the statements a
/// list holds, or the single statement an object states, which is the other spelling of the
/// element ([`super::statement_positions`]). A value that is neither is written as it arrived.
fn ordered_statement_element(document: &str, element: &JsonValue<'_>) -> String {
    match element {
        JsonValue::Array(statements) => {
            let written: Vec<String> = statements
                .elements
                .iter()
                .map(|statement| ordered_statement(document, statement))
                .collect();
            format!("[{}]", written.join(","))
        }
        statement => ordered_statement(document, statement),
    }
}

/// One statement with its elements in [`STATEMENT_ELEMENTS`] order, or the value as it arrived
/// where the statement is not an object.
fn ordered_statement(document: &str, statement: &JsonValue<'_>) -> String {
    match statement {
        JsonValue::Object(members) => {
            ordered_object(document, &members.properties, &STATEMENT_ELEMENTS, false)
        }
        other => {
            let range = other.range();
            document[range.start..range.end].to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a held document states its elements in the policy language's order — `Version`,
    /// `Id`, `Statement`, and inside a statement `Sid`, `Effect`, the principal, the action, the
    /// resource and the condition — with every element's own bytes as they arrived and an element
    /// the order does not name after the ones it does.
    #[test]
    fn a_documents_elements_are_written_in_the_order_a_held_policy_states_them() {
        // The rows differ along what the rule generalises over: how far the submitted order is
        // from the held one (already held, alphabetical, backwards), which elements the document
        // carries (the complement spellings, a condition, the document's own `Id`, an element no
        // order names), how `Statement` is spelled (a list, several statements, the single
        // object), and what is no policy object at all.
        let rows: [(&str, &str, &str); 12] = [
            (
                "a document already in the held order",
                r#"{"Version":"2012-10-17","Statement":[{"Sid":"","Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#,
                r#"{"Version":"2012-10-17","Statement":[{"Sid":"","Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#,
            ),
            (
                "the alphabetical order a key-sorting serializer writes",
                r#"{"Statement":[{"Action":"sts:AssumeRole","Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Sid":""}],"Version":"2012-10-17"}"#,
                r#"{"Version":"2012-10-17","Statement":[{"Sid":"","Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#,
            ),
            (
                "the elements written backwards",
                r#"{"Statement":[{"Condition":{"StringEquals":{"sts:ExternalId":"x"}},"Resource":"*","Action":"sts:AssumeRole","Principal":{"AWS":"*"},"Effect":"Allow","Sid":"s"}],"Id":"i","Version":"2012-10-17"}"#,
                r#"{"Version":"2012-10-17","Id":"i","Statement":[{"Sid":"s","Effect":"Allow","Principal":{"AWS":"*"},"Action":"sts:AssumeRole","Resource":"*","Condition":{"StringEquals":{"sts:ExternalId":"x"}}}]}"#,
            ),
            (
                "the complement spellings stand where their counterparts do",
                r#"{"Statement":[{"NotResource":"*","NotAction":"sts:TagSession","NotPrincipal":{"Service":"ec2.amazonaws.com"},"Effect":"Deny"}]}"#,
                r#"{"Statement":[{"Effect":"Deny","NotPrincipal":{"Service":"ec2.amazonaws.com"},"NotAction":"sts:TagSession","NotResource":"*"}]}"#,
            ),
            (
                "an element no order names keeps its place after the ones they do",
                r#"{"Comment":"why","Statement":[{"Note":"n","Action":"sts:AssumeRole","Effect":"Allow"}]}"#,
                r#"{"Statement":[{"Effect":"Allow","Action":"sts:AssumeRole","Note":"n"}],"Comment":"why"}"#,
            ),
            (
                "several statements keep the order the list holds them in",
                r#"{"Statement":[{"Action":"sts:AssumeRole","Sid":"first"},{"Effect":"Deny","Sid":"second"}],"Version":"2012-10-17"}"#,
                r#"{"Version":"2012-10-17","Statement":[{"Sid":"first","Action":"sts:AssumeRole"},{"Sid":"second","Effect":"Deny"}]}"#,
            ),
            (
                "the single statement an object states is ordered too",
                r#"{"Statement":{"Action":"sts:AssumeRole","Effect":"Allow","Sid":"s"},"Version":"2012-10-17"}"#,
                r#"{"Version":"2012-10-17","Statement":{"Sid":"s","Effect":"Allow","Action":"sts:AssumeRole"}}"#,
            ),
            (
                "a nested object's own members are not reordered",
                r#"{"Statement":[{"Condition":{"StringNotEquals":{"b":"2","a":"1"}},"Effect":"Allow"}]}"#,
                r#"{"Statement":[{"Effect":"Allow","Condition":{"StringNotEquals":{"b":"2","a":"1"}}}]}"#,
            ),
            (
                "a statement that is no object at all is written as it arrived",
                r#"{"Statement":["Allow",17],"Version":"2012-10-17"}"#,
                r#"{"Version":"2012-10-17","Statement":["Allow",17]}"#,
            ),
            (
                "a number and a string keep their spelling",
                r#"{"Statement":[{"Effect":"Allow","Age":1e3,"Sid":"a\tb \u00e9"}]}"#,
                r#"{"Statement":[{"Sid":"a\tb \u00e9","Effect":"Allow","Age":1e3}]}"#,
            ),
            (
                "a text whose top-level value is not an object",
                r#"["Statement"]"#,
                r#"["Statement"]"#,
            ),
            (
                "a text that is no JSON at all",
                r#"{"Statement":["#,
                r#"{"Statement":["#,
            ),
        ];

        for (case, document, held) in rows {
            let actual = canonically_ordered(document);
            assert_eq!(
                actual, held,
                "case {case:?}: expected {held:?}, got {actual:?}"
            );
            let again = canonically_ordered(&actual);
            assert_eq!(
                again, actual,
                "case {case:?}: the held order must be a fixed point, got {again:?}"
            );
        }
    }

    /// RULE: ordering a document moves its members and changes nothing else, so the policy it
    /// states is the same policy — every element, with the same value, is still there.
    #[test]
    fn ordering_a_document_states_the_same_policy() {
        let rows: [&str; 4] = [
            r#"{"Statement":[{"Action":"sts:AssumeRole","Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Sid":""}],"Version":"2012-10-17"}"#,
            r#"{"Statement":[{"Condition":{"StringEquals":{"sts:ExternalId":"x"}},"Action":["sts:AssumeRole","sts:TagSession"],"Principal":{"AWS":["a","b"]},"Effect":"Allow"}]}"#,
            r#"{"Statement":{"Effect":"Deny","NotPrincipal":{"Service":"ec2.amazonaws.com"}},"Id":"i"}"#,
            r#"{"Version":"2012-10-17","Statement":[],"Comment":"none"}"#,
        ];

        for document in rows {
            let ordered = canonically_ordered(document);
            let before: ::serde_json::Value = ::serde_json::from_str(document)
                .unwrap_or_else(|error| panic!("case {document:?}: not JSON ({error})"));
            let after: ::serde_json::Value = ::serde_json::from_str(&ordered)
                .unwrap_or_else(|error| panic!("case {ordered:?}: not JSON ({error})"));
            assert_eq!(
                after, before,
                "case {document:?}: ordering must state the same policy, got {ordered:?}"
            );
        }
    }
}

