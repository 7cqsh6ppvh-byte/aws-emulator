// SPDX-License-Identifier: CC0-1.0

//! The client token a schedule-group write has to CARRY.
//!
//! `CreateScheduleGroup$ClientToken` and `DeleteScheduleGroup$ClientToken` are the
//! `@idempotencyToken` of this service's two schedule-group writes. Each targets
//! `ClientToken` (`@length 1..64`, `@pattern ^[a-zA-Z0-9-_]+$`) and each is OPTIONAL in the
//! model — one travels in the body, the other in the `clientToken` query parameter
//! (`smithy_query(query="operation",
//! operation="CreateScheduleGroup,DeleteScheduleGroup")`) — so the request boundary admits a
//! request that carries no token at all. EventBridge Scheduler does not: a schedule-group
//! write that reaches it carrying none is REFUSED, with the operations' modelled 400
//! `ValidationException`, and the group is neither created nor deleted. The sentence is fixed
//! text ([`MISSING_CLIENT_TOKEN_REFUSAL`]): the request carried no value, so there is nothing
//! of the request's to state in it.
//!
//! A token the request DOES carry is a different matter, and not this module's: it is held to
//! the member's own modelled constraints, which the boundary applies before any handler runs,
//! so an empty one is refused as the `@length`/`@pattern` violations it is, in the counted
//! envelope every broken constraint of this service is stated in
//! ([`crate::service::validation`]).
//!
//! The requirement is the schedule-GROUP writes'. The three operations that write a SCHEDULE
//! carry the same member, and for them the model's own documentation states the opposite rule
//! — "If you do not specify a client token, EventBridge Scheduler uses a randomly generated
//! token for the request to ensure idempotency"
//! (`smithy_query(query="doc", shape="com.amazonaws.scheduler#CreateScheduleInput",
//! member="ClientToken")`) — so a schedule write carrying no token is served, and nothing here
//! is reached from one.

/// The whole `ValidationException` message a schedule-group write carrying no client token is
/// refused with.
///
/// Fixed text: no part of it comes from the request or from what this service holds, because
/// the member the refusal is about is the one the request did not carry.
pub const MISSING_CLIENT_TOKEN_REFUSAL: &str = "ClientToken cannot be empty.";

/// Refuse a schedule-group write that carries no client token; `None` for one that carries a
/// token.
///
/// `client_token` is the member as the request bound it — `None` for a body that omits it, or
/// a `clientToken` query parameter that is not there. A value the request DID carry is not
/// judged here at all, not even an empty one: the member's `@length min 1` and `@pattern` are
/// the boundary's, applied ahead of every handler, so what reaches this is only the question
/// of whether the service was given a token.
pub fn missing_client_token_refusal(client_token: Option<&str>) -> Option<String> {
    client_token
        .is_none()
        .then(|| MISSING_CLIENT_TOKEN_REFUSAL.to_string())
}

#[cfg(test)]
mod tests {
    //! The requirement over a SET of tokens rather than one. The same rule is driven through
    //! real requests, on both operations that write a schedule group, in
    //! `tests/all/schedule_group_client_token.rs`.

    use super::*;

    /// Every token a request can carry is accepted here: the rule is about the token being
    /// THERE, not about what it says, and what it says is the boundary's business. The rows
    /// span the `@length` bounds (1 and 64), the character classes the `@pattern`
    /// `^[a-zA-Z0-9-_]+$` admits, and a value the boundary would have refused before a
    /// handler ever saw it.
    #[test]
    fn a_token_the_request_carries_is_accepted() {
        let longest = "t".repeat(64);
        let rows: [(&str, &str); 7] = [
            ("a single character, the length minimum", "a"),
            ("the length maximum", longest.as_str()),
            ("a generated identifier", "8f7a1b2c-4d5e-6f70-8192-a3b4c5d6e7f8"),
            ("underscores", "retry_token_1"),
            ("digits alone", "19700101"),
            ("mixed case", "AbCdEf"),
            (
                "a value the member's own constraints refuse at the boundary",
                "",
            ),
        ];

        for (case, token) in rows {
            let refusal = missing_client_token_refusal(Some(token));
            assert!(
                refusal.is_none(),
                "case {case:?}: expected the token {token:?} to be accepted, got {refusal:?}"
            );
        }
    }

    /// A request the service was given no token by is refused in the one fixed sentence,
    /// whichever of the two group writes bound the member.
    #[test]
    fn a_request_carrying_no_token_is_refused_in_fixed_text() {
        let refusal = missing_client_token_refusal(None);
        assert_eq!(
            refusal.as_deref(),
            Some(MISSING_CLIENT_TOKEN_REFUSAL),
            "case \"a request that omits the member\": expected the fixed refusal, got \
             {refusal:?}"
        );
    }
}
