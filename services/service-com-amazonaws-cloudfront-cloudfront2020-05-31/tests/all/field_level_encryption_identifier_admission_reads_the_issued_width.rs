// SPDX-License-Identifier: CC0-1.0

//! The WIDTH axis of a field-level encryption path identifier, in isolation: how wide a value of
//! the identifier alphabet runs is what decides which of the one not-found code's two sentences a
//! route answers, end to end over HTTP.
//!
//! The rule under test: an operation addressed by a field-level encryption `Id` models that
//! kind's ONE not-found code and no argument error, over an `Id` that is a plain `string`
//! `@httpLabel` with no `@pattern` and no `@length`
//! (`smithy_query(query="operation",operation="GetFieldLevelEncryptionConfig,GetFieldLevelEncryptionProfile,UpdateFieldLevelEncryptionConfig,DeleteFieldLevelEncryptionProfile")`),
//! and what it reads of the value before the lookup is whether the value could be an identifier
//! CloudFront ISSUED at all
//! (`field_level_encryption_identifier_admission_reads_the_alphabet.rs` drives the ALPHABET half
//! of that reading). An identifier of this mint is a namespace letter over a body of that
//! alphabet written at ONE width, so a value of the alphabet is carried through to the STORE at
//! that width and below it — the record the store holds none under being the record reported
//! ABSENT — while a value written WIDER than any identifier this service issues could never have
//! been one, and is the identifier the route reports it cannot READ.
//!
//! The rows span the axis: ONE body of the alphabet, submitted at a single character, one
//! character short of the width this service issues, at it, one character past it, four past it
//! and twice it — under the addressed kind's own namespace letter, through every operation
//! addressed by an identifier of either kind, and for both resource kinds of this surface. The
//! issued width is read off an identifier this emulator really issued, so no width here is
//! written out by hand, and the seeded records are read back at their own identifiers afterwards
//! so every refusal answered an identifier rather than a store this suite broke.
//!
//! The harness is the one `field_level_encryption_identifier_width_and_namespace.rs` publishes
//! ([`Kind`], [`seed`], [`address`], [`assert_refusal`], [`unresolved_answer`]), reused rather
//! than copied.

use crate::distribution_lifecycle::emulator;
use crate::field_level_encryption_config_lifecycle::get_config;
use crate::field_level_encryption_identifier_width_and_namespace::{
    address, assert_refusal, namespace_letter_of, seed, unresolved_answer, Kind,
};
use crate::field_level_encryption_profile_lifecycle::get_profile;

/// A body of `width` characters of the identifier alphabet, cycling its digits and uppercase
/// letters so no row is a value this emulator ever minted.
fn body(width: usize) -> String {
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .chars()
        .cycle()
        .take(width)
        .collect()
}

/// RULE: a value of the identifier alphabet is resolved against the store at the width an
/// identifier of this mint is issued at and at every narrower one — so every route addressed by
/// an identifier of either kind answers the one absent-record sentence for it there — and is the
/// identifier the route cannot read above that width, because no identifier of this mint is
/// written that wide.
#[tokio::test]
async fn the_issued_width_decides_the_sentence() {
    let router = emulator();
    let seeded = seed(&router).await;

    for kind in [Kind::Config, Kind::Profile] {
        let minted = seeded.minted(kind).to_string();
        let letter = namespace_letter_of(&minted);
        let issued = minted.len();
        for (width, case) in [
            (1, "a single character"),
            (issued - 1, "one character short of the issued width"),
            (issued, "the issued width"),
            (issued + 1, "one character past the issued width"),
            (issued + 4, "four characters past the issued width"),
            (issued * 2, "twice the issued width"),
        ] {
            let id = format!("{letter}{}", body(width - 1));
            assert_ne!(
                id, minted,
                "case {case:?}: the value submitted must not be the identifier the store holds"
            );
            for (operation, answer) in address(&router, kind, &id, &seeded).await {
                assert_refusal(
                    &answer,
                    &format!("{operation} with {case} ({id:?})"),
                    kind.code(),
                    unresolved_answer(operation, kind, &id, &minted),
                );
            }
        }
    }

    // Both seeded records are still served at the identifiers this service issued them, so every
    // refusal above answered an identifier rather than a store this suite broke.
    for (case, answer) in [
        (
            "the seeded configuration",
            get_config(&router, &seeded.config_id).await,
        ),
        (
            "the seeded profile",
            get_profile(&router, &seeded.profile_id).await,
        ),
    ] {
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected it to survive every refusal, got {} with {}",
            answer.status, answer.raw
        );
    }
}
