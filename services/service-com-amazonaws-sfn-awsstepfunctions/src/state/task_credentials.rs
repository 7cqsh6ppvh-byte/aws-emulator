// SPDX-License-Identifier: CC0-1.0

//! What a `Task` state's `Credentials` RESOLVE to: the role the state's work is made
//! under, and the EXTERNAL ID the assume of that role presents.
//!
//! "Credentials … Specify a target role that the state machine's execution role can
//! assume" is one half of the member; the other is the external id that assume carries,
//! which is what a target role's own `sts:ExternalId` trust condition is written
//! against — the confused-deputy guard AWS documents for a cross-account task role. Two
//! rules live here, because both are about the VALUE rather than about the decision the
//! documents then take ([`super::task_authorization`]):
//!
//! 1. the DEFAULT. A state that declares no external id of its own still makes an assume
//!    that presents one: the state machine's own ARN. So a role whose trust is narrowed
//!    to that ARN is assumable for that state machine's executions and for nothing else,
//!    and a value the state DOES declare REPLACES the default rather than adding to it.
//! 2. the BOUND. The value is presented to the token service, whose own
//!    `AssumeRole$ExternalId` is `externalIdType`, `@length 2..1224` with
//!    `@pattern ^[\w+=,.@:\/-]*$`, so a resolved value outside it is one no assume could
//!    be made with: the task fails BEFORE the assume is attempted, with this service's
//!    own sentence for a `Credentials` it could not start the task with
//!    ([`unusable_credentials`]).

use ::std::collections::BTreeMap;

use ::serde_json::Value;

/// The condition key a trust policy tests the external id of an assume through, as the
/// token service's own store names it
/// ([`::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state::EXTERNAL_ID_CONDITION_KEY`]):
/// read from there rather than spelled again here, so this service and the service that
/// owns the key cannot disagree about it.
pub const EXTERNAL_ID_CONDITION_KEY: &str =
    ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state::EXTERNAL_ID_CONDITION_KEY;

/// WHO one `Task` state's work is made as, resolved from that state's `Credentials`.
///
/// The two travel together because one assume presents both: the role to take on, and
/// the external id it is taken on with. A state declaring no `Credentials` resolves to
/// none of it at all, which is what makes the call the execution role's own.
#[derive(Debug, Clone)]
pub struct ActingAs {
    /// The role the call is made under, as the member resolved it.
    pub role_arn: String,
    /// The external id the assume of that role presents: the value the state declared,
    /// or the state machine's own ARN where it declared none. `None` only where neither
    /// is known — a trial of a single state, which belongs to no state machine — and a
    /// clause over the key then stays undecided, as every key an assume does not carry
    /// does.
    pub external_id: Option<String>,
}

/// How long the external id of an assume may be: `AssumeRole$ExternalId` is
/// `@length 2..1224`.
const EXTERNAL_ID_LENGTH: ::std::ops::RangeInclusive<usize> = 2..=1224;

/// The characters that member admits: its `@pattern ^[\w+=,.@:\/-]*$` — the word
/// characters plus these eight punctuation marks.
const EXTERNAL_ID_PUNCTUATION: &[char] = &['+', '=', ',', '.', '@', ':', '/', '-'];

/// Whether `value` is outside the bound the token service's own `ExternalId` carries
/// ([`EXTERNAL_ID_LENGTH`], [`EXTERNAL_ID_PUNCTUATION`]), which makes it a value no
/// assume could be made with.
#[must_use]
pub fn external_id_outside_its_bound(value: &str) -> bool {
    !EXTERNAL_ID_LENGTH.contains(&value.chars().count())
        || !value
            .chars()
            .all(|glyph| is_word_character(glyph) || EXTERNAL_ID_PUNCTUATION.contains(&glyph))
}

/// One character of the `\w` class the member's pattern opens with: a letter, a digit or
/// an underscore.
fn is_word_character(glyph: char) -> bool {
    glyph.is_ascii_alphanumeric() || glyph == '_'
}

/// What the token service states about an `ExternalId` outside its own bound, which is
/// what the task's failure quotes.
///
/// RECORDED text, the whole sentence fixed: it names the member and states the bound and
/// the characters it admits, and echoes no value — WHICH value broke the rule is what the
/// `Credentials` the sentence is wrapped in carries ([`unusable_credentials`]).
pub const EXTERNAL_ID_CONSTRAINT: &str =
    "'ExternalId' must be between 2 and 1224 characters, containing only letters, numbers, \
     plus (+), equals (=), comma (,), period (.), at (@), colon (:), forward slash (/), and \
     hyphen (-)";

/// How the sentence [`unusable_credentials`] words OPENS, and the clause it joins the
/// resolved members to what is wrong with them by.
///
/// Spelled as the two parts the sentence is built from, because the wrapper that names the
/// STATE a diagnosis belongs to reads a diagnosis back by its own opening
/// (`super::asl::names_its_state`): the sentence is this module's, so what identifies it
/// is stated here once rather than matched on again.
pub const UNUSABLE_CREDENTIALS_OPENING: &str = "The Credentials '";
/// See [`UNUSABLE_CREDENTIALS_OPENING`].
pub const UNUSABLE_CREDENTIALS_CLAUSE: &str = "' could not be used to start the Task: [";

/// The diagnosis this service fails a `Task` state with when the `Credentials` it
/// resolved could not be used to start the task: the resolved members, and in brackets
/// what is wrong with them.
///
/// Every word outside the two filled parts is fixed. The `Credentials` are stated as the
/// JSON of what the member RESOLVED to — the values the assume would have been made with,
/// not the template the definition wrote — with the members in name order, so one
/// definition's `Credentials` are reported the same way whichever order it wrote them in.
/// The state names itself around the whole of it (`super::asl::executing_state`).
#[must_use]
pub fn unusable_credentials(resolved: &Value, constraint: &str) -> String {
    let stated = match resolved.as_object() {
        Some(members) => {
            let sorted: BTreeMap<&String, &Value> = members.iter().collect();
            ::serde_json::to_string(&sorted)
        }
        None => ::serde_json::to_string(resolved),
    }
    .unwrap_or_else(|_| "{}".to_string());
    format!("{UNUSABLE_CREDENTIALS_OPENING}{stated}{UNUSABLE_CREDENTIALS_CLAUSE}{constraint}]")
}

/// Whether `cause` is the diagnosis [`unusable_credentials`] words, which is what the
/// wrapper naming the state a diagnosis belongs to reads it back by.
#[must_use]
pub fn states_unusable_credentials(cause: &str) -> bool {
    cause.starts_with(UNUSABLE_CREDENTIALS_OPENING) && cause.contains(UNUSABLE_CREDENTIALS_CLAUSE)
}

#[cfg(test)]
mod tests {
    use ::serde_json::Map;

    use super::*;

    /// The bound is the token service's own: the two lengths that bracket it, the
    /// characters the pattern admits, and the ones it does not.
    #[test]
    fn the_external_id_bound_is_the_token_services_own() {
        // (case, the value, whether it is outside the bound)
        let rows: &[(&str, String, bool)] = &[
            (
                "the shortest value the member admits",
                "ab".to_string(),
                false,
            ),
            ("one character, under the minimum", "a".to_string(), true),
            ("no characters at all", String::new(), true),
            (
                "every punctuation mark the pattern admits",
                "a+=,.@:/-_".to_string(),
                false,
            ),
            (
                "a state machine ARN, which is the default",
                "arn:aws:states:us-west-2:000000000000:stateMachine:m".to_string(),
                false,
            ),
            (
                "the longest value the member admits",
                "a".repeat(1224),
                false,
            ),
            ("one character past the maximum", "a".repeat(1225), true),
            (
                "a space, which the pattern does not admit",
                "a b".to_string(),
                true,
            ),
            (
                "a character outside the pattern",
                "a*b".to_string(),
                true,
            ),
        ];
        for (case, value, outside) in rows {
            assert_eq!(
                external_id_outside_its_bound(value),
                *outside,
                "case {case:?}: expected outside={outside} for a value of {} characters",
                value.chars().count()
            );
        }
    }

    /// The sentence states the resolved members in NAME order, whichever order the
    /// definition wrote them in.
    #[test]
    fn the_resolved_credentials_are_stated_in_name_order() {
        let mut resolved = Map::new();
        resolved.insert("RoleArn".to_string(), Value::String("arn:role".to_string()));
        resolved.insert("ExternalId".to_string(), Value::String("a".to_string()));
        let said = unusable_credentials(&Value::Object(resolved), EXTERNAL_ID_CONSTRAINT);
        assert!(
            said.starts_with(
                "The Credentials '{\"ExternalId\":\"a\",\"RoleArn\":\"arn:role\"}' could not be \
                 used to start the Task: ['ExternalId' must be between 2 and 1224 characters"
            ),
            "expected the members in name order inside the fixed sentence, got {said:?}"
        );
    }
}
