// SPDX-License-Identifier: CC0-1.0

//! The request id of a service that spells one as ONE UNBROKEN TOKEN rather than as a UUID.
//!
//! An AWS request id is opaque to a client, so each service is free to spell it its own way,
//! and not every service spells it the way most do. Amazon DynamoDB is the one this emulator
//! relays answers from: every sample response in its API reference names the request by a
//! single fixed-width run of uppercase letters and digits — no hyphen, no lowercase
//! character — which is the value an SDK hands the caller as `ResponseMetadata.RequestId` and
//! as `ServiceError::request_id()`. A client that parses the id it was given (a support
//! reference, a log key, a correlation column of a fixed width) sees that form only if the
//! emulator mints that form.
//!
//! WHERE a response states its id, and the plumbing that puts it there, belong to
//! [`crate::query_error_envelope`], which owns that rule for every emulated service and mints
//! the hyphenated-UUID form most of them report. What this module owns is the OTHER form, so
//! the two services that need it — the one that ANSWERS under it, and one RELAYING an answer
//! of that service inside a refusal of its own
//! ([`crate::relayed_refusal::caught_exception_message`]) — cannot spell one identifier two
//! ways. `service-com-amazonaws-dynamodb-dynamodb-20120810`'s own `service::request_id`
//! predates this module and states the same form; it is to be MIGRATED onto this one in the
//! change that owns that service, and nothing new should spell the form by hand.

use rand::Rng;

/// The characters one id of this form is written with: the uppercase letters and the digits.
/// Nothing else appears in one, which is what makes the id a single token rather than the
/// hyphenated groups of a UUID.
pub const ALPHABET: &[u8; 36] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// How many of those characters one id carries. A service that spells its ids this way reports
/// every one of them at the same width, so the width is a constant of the form rather than
/// something drawn per response.
pub const WIDTH: usize = 52;

/// One freshly drawn request id in that form.
///
/// A correlation id rather than a secret or a name: two answers must be distinguishable —
/// that is what a client logs, what it quotes, and what an SDK's retry and telemetry layers
/// read — so every character is drawn independently and uniformly, and no part of the id is
/// derived from the request, the caller or the state. Drawing per character rather than
/// formatting one number keeps every position uniform: a fixed-width rendering of a 64-bit
/// value would always begin with the padding the value cannot reach.
#[must_use]
pub fn new_unbroken_request_id() -> String {
    let mut generator = rand::rng();
    (0..WIDTH)
        .map(|_| char::from(ALPHABET[generator.random_range(0..ALPHABET.len())]))
        .collect()
}

/// Whether `id` has that form: one unbroken run of [`WIDTH`] uppercase letters and digits.
///
/// Public so a service's own test can assert the FORM of an id it reports, or relays, without
/// restating it — the counterpart of [`crate::query_error_envelope::is_request_id`] for the
/// hyphenated form.
#[must_use]
pub fn is_unbroken_request_id(id: &str) -> bool {
    id.len() == WIDTH
        && id
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// How many draws the form is asserted over: enough that a single mis-mapped index or a
    /// character outside the alphabet shows up, and cheap enough to run on every build.
    const DRAWS: usize = 256;

    #[test]
    fn every_drawn_id_is_one_fixed_width_uppercase_alphanumeric_token() {
        let mut drawn: BTreeSet<String> = BTreeSet::new();
        for draw in 0..DRAWS {
            let id = new_unbroken_request_id();
            assert_eq!(
                id.chars().count(),
                WIDTH,
                "case draw {draw}: expected {WIDTH} characters, got {id:?}"
            );
            assert!(
                is_unbroken_request_id(&id),
                "case draw {draw}: expected uppercase letters and digits alone, got {id:?}"
            );
            assert!(
                drawn.insert(id.clone()),
                "case draw {draw}: every answer names its OWN request, and {id} was already \
                 drawn"
            );
        }
        // The alphabet is reached, not just a corner of it: over this many draws every
        // character of it is overwhelmingly likely, so a mapping that can only produce
        // letters (or only digits) is caught.
        let used: BTreeSet<char> = drawn.iter().flat_map(|id| id.chars()).collect();
        assert_eq!(
            used.len(),
            ALPHABET.len(),
            "case the alphabet an id is drawn from: expected all {} characters to occur over \
             {DRAWS} draws, got {used:?}",
            ALPHABET.len()
        );
    }

    /// The hyphenated form MOST services report is not this one, and neither is a token of
    /// another width or carrying a lowercase character.
    #[test]
    fn a_hyphenated_or_mis_cased_id_is_not_of_this_form() {
        // (case, the id, whether it is of this form)
        let rows: [(&str, String, bool); 8] = [
            (
                "a v4 UUID",
                "aa6810d0-04d8-4a23-b3e6-47f1846f0dac".to_string(),
                false,
            ),
            ("an empty id", String::new(), false),
            ("one character short", "A".repeat(WIDTH - 1), false),
            ("one character long", "A".repeat(WIDTH + 1), false),
            (
                "a lowercase character",
                format!("a{}", "B".repeat(WIDTH - 1)),
                false,
            ),
            (
                "a hyphen at the full width",
                format!("-{}", "B".repeat(WIDTH - 1)),
                false,
            ),
            ("the full width, uppercase", "A".repeat(WIDTH), true),
            ("the full width, digits", "7".repeat(WIDTH), true),
        ];
        for (case, id, expected) in rows {
            let decided = is_unbroken_request_id(&id);
            assert_eq!(
                decided, expected,
                "case {case:?}: expected {expected}, got {decided} for {id:?}"
            );
        }
    }
}
