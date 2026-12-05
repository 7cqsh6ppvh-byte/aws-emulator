// SPDX-License-Identifier: CC0-1.0

//! WHICH of a grant's narrowing members may be stated TOGETHER, and how a combination that
//! narrows nothing coherently is refused.
//!
//! `AddPermission` takes several optional members that each narrow the grant it writes, and
//! each becomes a condition key on the statement stored
//! ([`super::PolicyStatement`]). Two of them narrow the SAME thing in two
//! incompatible ways, so a request stating both describes no grant at all:
//!
//! * `EventSourceToken` is "For Alexa Smart Home functions, a token that the invoker must
//!   supply" — the invocation is admitted on a secret the caller presents, whatever resource
//!   it comes from;
//! * `SourceArn` is "For Amazon Web Services services, the ARN of the Amazon Web Services
//!   resource that invokes the function" and `SourceAccount` "the ID of the Amazon Web
//!   Services account that owns the resource" — the invocation is admitted on where it comes
//!   from, whatever the caller presents.
//!
//! So the call that WRITES such a statement refuses the pair
//! ([`event_source_token_scope_refusal`]) before anything is looked up or stored, rather than
//! leaving a policy carrying a grant whose conditions AWS never evaluates together.
//!
//! A READ of the request: it decides, and changes nothing.

/// The refusal a grant stating `EventSourceToken` beside `SourceArn` or `SourceAccount` gets.
///
/// Entirely FIXED text — none of the three values is read back to the caller — stating both
/// which members may not be combined and which of them to drop, which is the only way a caller
/// learns what to send instead.
pub const EVENT_SOURCE_TOKEN_WITH_SOURCE_MESSAGE: &str =
    "Source account and source ARN should not be used together with event source token. If \
     specifying an event source token, do not specify a source ARN or source account.";

/// The refusal for a grant that states an event source token beside a source ARN or a source
/// account — and `None` for every request that states at most one of the two kinds of
/// narrowing, which includes a request stating none of these members at all.
///
/// Each member is read as NAMING something only when it carries a value: the empty string is
/// the one value that narrows nothing, which is the reading every other member of this crate
/// whose pattern admits it is given ([`super::kms_key_lookup::named_key`]), so a member sent
/// empty is not half of a combination.
#[must_use]
pub fn event_source_token_scope_refusal(
    event_source_token: Option<&str>,
    source_arn: Option<&str>,
    source_account: Option<&str>,
) -> Option<&'static str> {
    let stated = |value: Option<&str>| value.is_some_and(|value| !value.is_empty());
    (stated(event_source_token) && (stated(source_arn) || stated(source_account)))
        .then_some(EVENT_SOURCE_TOKEN_WITH_SOURCE_MESSAGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row: the token, the source ARN and the source account a grant states, and whether
    /// the combination is refused.
    type Row = (&'static str, Option<&'static str>, Option<&'static str>, Option<&'static str>, bool);

    /// RULE: a token and a source are two incompatible narrowings, so a grant stating one of
    /// each is refused and a grant stating at most one kind is not.
    ///
    /// The rows span what the rule generalises over: WHICH of the two source members is stated
    /// beside the token, both of them at once, each of the three on its own, none at all, and
    /// the empty value that narrows nothing in each position.
    #[test]
    fn a_token_may_not_be_stated_beside_a_source() {
        let rows: &[Row] = &[
            ("no narrowing at all", None, None, None, false),
            ("a token alone", Some("amzn1.ask.skill.abc"), None, None, false),
            (
                "a source ARN alone",
                None,
                Some("arn:aws:s3:::uploads"),
                None,
                false,
            ),
            ("a source account alone", None, None, Some("123456789012"), false),
            (
                "a source ARN beside a source account",
                None,
                Some("arn:aws:s3:::uploads"),
                Some("123456789012"),
                false,
            ),
            (
                "a token beside a source ARN",
                Some("amzn1.ask.skill.abc"),
                Some("arn:aws:s3:::uploads"),
                None,
                true,
            ),
            (
                "a token beside a source account",
                Some("amzn1.ask.skill.abc"),
                None,
                Some("123456789012"),
                true,
            ),
            (
                "a token beside both",
                Some("amzn1.ask.skill.abc"),
                Some("arn:aws:s3:::uploads"),
                Some("123456789012"),
                true,
            ),
            (
                "a token beside an empty source ARN, which narrows nothing",
                Some("amzn1.ask.skill.abc"),
                Some(""),
                None,
                false,
            ),
            (
                "an empty token beside a source account, which narrows nothing",
                Some(""),
                None,
                Some("123456789012"),
                false,
            ),
        ];

        for (case, token, source_arn, source_account, refused) in rows {
            let refusal = event_source_token_scope_refusal(*token, *source_arn, *source_account);
            assert_eq!(
                refusal.is_some(),
                *refused,
                "case {case:?}: expected refused {refused}, got {refusal:?}"
            );
            if *refused {
                assert_eq!(
                    refusal,
                    Some(EVENT_SOURCE_TOKEN_WITH_SOURCE_MESSAGE),
                    "case {case:?}: expected the one sentence this pair is refused with, got \
                     {refusal:?}"
                );
            }
        }
    }
}
