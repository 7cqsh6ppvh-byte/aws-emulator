// SPDX-License-Identifier: CC0-1.0

//! How this service answers a request whose `ClientToken` is longer than the member's
//! modelled maximum.
//!
//! Every operation that takes one — `DisconnectParticipant`, `SendMessage`, `SendEvent`,
//! `StartAttachmentUpload` and `CompleteAttachmentUpload` — carries it in the request BODY,
//! bounded at 500 characters (`ClientToken` / `NonEmptyClientToken`, `@length` max 500).
//! A value past that bound is rejected where the body is read, ahead of the member-level
//! validation the rest of the request goes through, so it is answered as a malformed
//! request body: [`INVALID_REQUEST_EXCEPTION`] with the fixed sentence
//! [`INVALID_REQUEST_BODY`], and nothing of the request in it.
//!
//! That is a different ANSWER from the one the framework's own report of a bound gives —
//! a different error code, which is what a client branches on, and a sentence that names
//! no member, no value and no bound where the report names all three. Nothing is acted on
//! either way: the refusal happens before any handler runs, so the session the request
//! named is left exactly as it was.
//!
//! Only this member's own maximum is answered this way. Another member's violation, or
//! another kind of violation of this one, keeps the framework's report: what this service
//! says about a body it could not read is not what it says about every value.

use ::smithy_server_runtime::{Violation, ViolationKind};

/// The error code a request body this service could not read is refused with. It is not a
/// shape of this service's model: the refusal comes from the frontend that reads the body,
/// ahead of the modelled operation, so it names no modelled error.
pub const INVALID_REQUEST_EXCEPTION: &str = "InvalidRequestException";

/// What the service answers such a request: entirely fixed text, with nothing of the
/// request interpolated — no member, no value, no bound.
pub const INVALID_REQUEST_BODY: &str = "Invalid request body";

/// The input member whose over-length refusal this service answers itself, as the restJson1
/// boundary names it. Every operation of this service that takes a client token names it
/// this way, so the member path alone identifies the refusal.
const CLIENT_TOKEN_MEMBER: &str = "clientToken";

/// Whether `violations` say the request carried a `ClientToken` longer than its modelled
/// maximum — the refusal [`INVALID_REQUEST_BODY`] words.
#[must_use]
pub fn overlong_client_token(violations: &[Violation]) -> bool {
    violations.iter().any(|violation| {
        violation.path.eq_ignore_ascii_case(CLIENT_TOKEN_MEMBER)
            && matches!(violation.kind, ViolationKind::MaxLength(_))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn violation(path: &str, kind: ViolationKind) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: Some("x".repeat(8)),
            sensitive: false,
        }
    }

    #[test]
    fn only_an_overlong_client_token_is_answered_as_an_unreadable_body() {
        // The rows span the refusal this service answers itself, the same member failing
        // another way, and the other members a request carrying a client token holds.
        let cases: Vec<(&str, Vec<Violation>, bool)> = vec![
            (
                "a ClientToken past its maximum",
                vec![violation("clientToken", ViolationKind::MaxLength(500))],
                true,
            ),
            (
                "a ClientToken past its maximum beside another member's violation",
                vec![
                    violation("clientToken", ViolationKind::MaxLength(500)),
                    violation("content", ViolationKind::MinLength(1)),
                ],
                true,
            ),
            (
                "an empty ClientToken, which is a value the body carried rather than one \
                 it could not",
                vec![violation("clientToken", ViolationKind::MinLength(1))],
                false,
            ),
            (
                "an absent ClientToken",
                vec![violation("clientToken", ViolationKind::MissingRequiredMember)],
                false,
            ),
            (
                "another member past ITS maximum",
                vec![violation("content", ViolationKind::MaxLength(16384))],
                false,
            ),
            (
                "a connection token past its maximum",
                vec![violation("connectionToken", ViolationKind::MaxLength(1000))],
                false,
            ),
            ("no violations", Vec::new(), false),
        ];
        for (case, violations, expected) in cases {
            let answered = overlong_client_token(&violations);
            assert_eq!(
                answered, expected,
                "case {case:?}: expected {expected}, got {answered}"
            );
        }
    }

    #[test]
    fn the_sentence_carries_nothing_of_the_request() {
        // What the framework's own report of the bound would state: the member path as the
        // boundary spells it, the rejected value, and the declared bound.
        for fragment in ["clientToken", "500", "validation error", "length", "Value"] {
            assert!(
                !INVALID_REQUEST_BODY.contains(fragment),
                "case {fragment:?}: the sentence must not carry it, got \
                 {INVALID_REQUEST_BODY:?}"
            );
        }
    }
}
