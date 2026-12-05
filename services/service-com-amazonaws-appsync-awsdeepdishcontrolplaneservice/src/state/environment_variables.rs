// SPDX-License-Identifier: CC0-1.0

//! The environmental-variable map `PutGraphqlApiEnvironmentVariables` writes, judged as the
//! MAP the request carried.
//!
//! A map KEY is not checked by the request boundary — only a map's own `@length` and its
//! VALUES are — so the key shape's bounds and alphabet are enforced here
//! ([`crate::state::is_environment_variable_key`]). What the refusal SAYS is the same report
//! the boundary states for the same member: one clause naming the map member, quoting the map
//! the request carried and listing the KEY shape's whole declared constraint set, inside the
//! framework's envelope
//! (`::service_common::validation_message::map_key_refusal_quoting`) — so a client reading
//! the constraint text of a refused tag map ([`crate::state::added_tags_refusal`]) reads the
//! same form here, and nothing of this service's own vocabulary is invented for it.
//!
//! The map is quoted the way a clause quotes one — `{<key>=<value>, …}` — in the ORDER the
//! layer asking holds the entries in:
//!
//! * the layer in front of the handler ([`submitted_environment_variable_keys_refusal`])
//!   holds the REQUEST, so it states the order the caller's own body wrote its entries in,
//!   which is the order every other clause of this service quotes a map in
//!   (`crate::service::authorization`);
//! * the handler ([`environment_variable_keys_refusal`]) holds the built input, whose map
//!   arrived unordered, so the only order it can state is KEY order — the same reading
//!   [`crate::state::added_tags_refusal`] makes of a tag map.
//!
//! Either way the rendering is bounded by the largest value one clause quotes
//! (`::service_common::validation::quoted_echo`), so a caller cannot size the message it is
//! refused with.

use std::collections::HashMap;

use super::{
    is_environment_variable_key, ENVIRONMENT_VARIABLE_KEY_MAX_LEN,
    ENVIRONMENT_VARIABLE_KEY_MIN_LEN,
};

/// The member the environmental-variable map arrives on, as a constraint clause names it.
pub const ENVIRONMENT_VARIABLES_MEMBER: &str = "environmentVariables";

/// The expression `EnvironmentVariableKey` declares, as a requirement sentence renders it.
///
/// Source: the `EnvironmentVariableKey` shape's `@pattern`
/// (`smithy_query(query="shape", shape="EnvironmentVariableKey")`), written as the model
/// writes it — the rendering every other clause of this service gives a `@pattern`.
pub const ENVIRONMENT_VARIABLE_KEY_PATTERN: &str = r"^[A-Za-z]+\w*$";

/// The report a map holding a key that is not an `EnvironmentVariableKey` is refused with,
/// quoting `entries` in the order they are given, or `None` for a map whose every key is one
/// — an empty map included.
///
/// ONE clause for the map member whatever key got it wrong and however many keys did, which
/// is what a clause about map keys states: the requirements are the key shape's whole
/// declared set as the judgement applies it, not the one bound or the one expression a key
/// crossed.
pub fn environment_variable_keys_report(entries: &[(&str, &str)]) -> Option<String> {
    if entries
        .iter()
        .all(|(key, _)| is_environment_variable_key(key))
    {
        return None;
    }
    let quoted = ::service_common::validation::quoted_echo(
        &::service_common::validation::rendered_map(entries),
    )
    .into_owned();
    Some(::service_common::validation_message::map_key_refusal_quoting(
        ENVIRONMENT_VARIABLES_MEMBER,
        Some(&quoted),
        ENVIRONMENT_VARIABLE_KEY_MIN_LEN as i64,
        ENVIRONMENT_VARIABLE_KEY_MAX_LEN as i64,
        Some(ENVIRONMENT_VARIABLE_KEY_PATTERN),
    ))
}

/// [`environment_variable_keys_report`] over the map the REQUEST carried at the member, read
/// out of `body` in the order that body wrote its entries — `None` for a body carrying no
/// such map of strings, which says nothing about the keys.
///
/// For the layer in front of the handler, which is where the entry ORDER still is: the map
/// reaches the handler as the built input's own unordered map, so the clause has to be worded
/// where the request can still be read (`crate::service::authorization`).
pub fn submitted_environment_variable_keys_refusal(body: &[u8]) -> Option<String> {
    let entries = ::service_common::submitted_collections::submitted_map_entries(
        body,
        ENVIRONMENT_VARIABLES_MEMBER,
    )?;
    let submitted: Vec<(&str, &str)> = entries
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    environment_variable_keys_report(&submitted)
}

/// [`environment_variable_keys_report`] over the map a HANDLER holds, in KEY order.
///
/// The enforcement the operation itself takes, so a key the key shape rules out is refused
/// whichever layer sees the request first; the clause it words quotes the map in key order,
/// because the built input's map carries no order of its own.
pub fn environment_variable_keys_refusal(variables: &HashMap<String, String>) -> Option<String> {
    let mut ordered: Vec<(&str, &str)> = variables
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    ordered.sort_by_key(|(key, _)| *key);
    environment_variable_keys_report(&ordered)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The report a refusal states for the map `quoted`.
    fn expected(quoted: &str) -> String {
        format!(
            "1 validation error detected: Value '{quoted}' at '{ENVIRONMENT_VARIABLES_MEMBER}' \
             failed to satisfy constraint: Map keys must satisfy constraint: [Member must have \
             length less than or equal to {ENVIRONMENT_VARIABLE_KEY_MAX_LEN}, Member must have \
             length greater than or equal to {ENVIRONMENT_VARIABLE_KEY_MIN_LEN}, Member must \
             satisfy regular expression pattern: {ENVIRONMENT_VARIABLE_KEY_PATTERN}]"
        )
    }

    /// `pairs` as an environmental-variable map.
    fn variables(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    /// One row of the refused table: what it exercises, the map's entries, and the map as the
    /// clause quotes it.
    type Row<'a> = (&'a str, Vec<(&'a str, &'a str)>, String);

    /// One row of the ACCEPTED table: what it exercises and the map's entries.
    type Accepted<'a> = (&'a str, Vec<(&'a str, &'a str)>);

    /// RULE: a key that is not an `EnvironmentVariableKey` refuses the write, with the report
    /// naming the map member, quoting the submitted map and listing the key shape's whole
    /// declared set.
    ///
    /// The rows differ along WHICH part of the key shape the key breaks (the length minimum,
    /// the maximum, the leading-letter rule and the alphabet), how many entries the map
    /// holds, and whether the offending key sits beside well-formed ones.
    #[test]
    fn a_key_outside_the_declared_key_shape_states_the_map_key_report() {
        let one_past = "K".repeat(ENVIRONMENT_VARIABLE_KEY_MAX_LEN + 1);
        let rows: &[Row<'_>] = &[
            (
                "a key beginning with a digit",
                vec![("9LIVES", "nine")],
                "{9LIVES=nine}".to_string(),
            ),
            (
                "a one-character key, under the length minimum",
                vec![("Q", "x")],
                "{Q=x}".to_string(),
            ),
            (
                "a key one character past the length maximum",
                vec![(one_past.as_str(), "v")],
                format!("{{{one_past}=v}}"),
            ),
            (
                "a hyphenated key outside the alphabet",
                vec![("STAGE-LABEL", "beta")],
                "{STAGE-LABEL=beta}".to_string(),
            ),
            (
                "an offending key beside well-formed ones, quoted in key order",
                vec![("1_BAD", "no"), ("GOOD", "yes"), ("ALSO_Good9", "yes")],
                "{1_BAD=no, ALSO_Good9=yes, GOOD=yes}".to_string(),
            ),
        ];
        for (case, pairs, quoted) in rows {
            let refusal = environment_variable_keys_refusal(&variables(pairs));
            assert_eq!(
                refusal.as_deref(),
                Some(expected(quoted).as_str()),
                "case {case:?}: expected the map-key report, got {refusal:?}"
            );
        }
    }

    /// RULE's order half: the layer that holds the REQUEST quotes the map in the order the
    /// body wrote its entries, whatever order their keys sort in.
    ///
    /// The rows differ along where the offending entry sits among the others and along how
    /// the submitted order relates to key order (reversed, interleaved, and already sorted).
    #[test]
    fn the_submitted_order_is_the_order_the_report_quotes() {
        let rows: &[(&str, &str, &str)] = &[
            (
                "the offending entry written last",
                r#"{"environmentVariables":{"GREETING":"hello","Tier2":"standard","9LIVES":"nine"}}"#,
                "{GREETING=hello, Tier2=standard, 9LIVES=nine}",
            ),
            (
                "the offending entry written first",
                r#"{"environmentVariables":{"9LIVES":"nine","GREETING":"hello"}}"#,
                "{9LIVES=nine, GREETING=hello}",
            ),
            (
                "entries written in descending key order",
                r#"{"environmentVariables":{"zz":"z","mm":"m","1bad":"b","AA":"a"}}"#,
                "{zz=z, mm=m, 1bad=b, AA=a}",
            ),
        ];
        for (case, body, quoted) in rows {
            let refusal = submitted_environment_variable_keys_refusal(body.as_bytes());
            assert_eq!(
                refusal.as_deref(),
                Some(expected(quoted).as_str()),
                "case {case:?}: expected the submitted order, got {refusal:?}"
            );
        }
    }

    /// RULE's other half: a map whose every key is an `EnvironmentVariableKey` — each
    /// published bound included — is nothing to refuse, and nor is a map with no entries or a
    /// body carrying no such member at all.
    #[test]
    fn a_map_whose_keys_are_all_well_formed_is_not_refused() {
        let at_minimum = "Ab".to_string();
        let at_maximum = format!("A{}", "b".repeat(ENVIRONMENT_VARIABLE_KEY_MAX_LEN - 1));
        let rows: &[Accepted<'_>] = &[
            ("no entries at all", Vec::new()),
            ("a key at the length minimum", vec![(at_minimum.as_str(), "")]),
            ("a key at the length maximum", vec![(at_maximum.as_str(), "v")]),
            (
                "keys holding digits and underscores after the first letter",
                vec![("A_1", "x"), ("zZ9_", "y")],
            ),
        ];
        for (case, pairs) in rows {
            let refusal = environment_variable_keys_refusal(&variables(pairs));
            assert_eq!(
                refusal, None,
                "case {case:?}: expected the map to be accepted, got {refusal:?}"
            );
        }
        for (case, body) in [
            ("a body carrying no such member", r#"{"apiId":"abc"}"#),
            (
                "a body whose map is well formed",
                r#"{"environmentVariables":{"GREETING":"hello"}}"#,
            ),
            ("a body that is not a structure", "[]"),
        ] {
            let refusal = submitted_environment_variable_keys_refusal(body.as_bytes());
            assert_eq!(
                refusal, None,
                "case {case:?}: expected nothing to refuse, got {refusal:?}"
            );
        }
    }
}
