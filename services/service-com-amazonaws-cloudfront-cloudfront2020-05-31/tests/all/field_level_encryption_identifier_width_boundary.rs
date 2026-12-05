// SPDX-License-Identifier: CC0-1.0

//! The BOUNDARY of the identifier admission a field-level encryption route makes, driven end to
//! end over HTTP against the resources this emulator really minted.
//!
//! The rule under test: an operation addressed by a field-level encryption `Id` models that
//! kind's ONE not-found code and no argument error over an `Id` that is a plain `string`
//! `@httpLabel` with no `@pattern` and no `@length`
//! (`smithy_query(query="operation",operation="GetFieldLevelEncryptionConfig,GetFieldLevelEncryptionProfile,GetFieldLevelEncryptionProfileConfig,UpdateFieldLevelEncryptionConfig,DeleteFieldLevelEncryptionConfig,UpdateFieldLevelEncryptionProfile,DeleteFieldLevelEncryptionProfile")`
//! reports each kind's not-found error and `AccessDenied` and nothing else), so the MESSAGE is
//! all that tells two conditions apart, and what decides it is whether the submitted value could
//! be an identifier CloudFront ISSUED FOR THE ADDRESSED KIND: an identifier of this family is a
//! namespace letter over a body of the id alphabet written at ONE width, so
//!
//! * a value of that alphabet under a letter NO kind of this service issues an identifier under
//!   could be one at ANY width — WHICH identifier was ever issued is a property of the STORE, and
//!   the width this service mints at is one width CloudFront writes an identifier in rather than
//!   the only one — so it is carried
//!   through to the lookup and the record the store holds none under is reported ABSENT, as is
//!   the addressed kind's own letter over a body of the issued width;
//! * a value of that alphabet CLAIMING a namespace the addressed kind does not own — another
//!   kind's letter, or its own letter at any other width — could be none, so
//!   the route reports the identifier it cannot READ.
//!
//! What this suite pins, beside the sibling suites that span each axis in full, is where the
//! BOUNDARY sits: the WIDTH is not it. Values either side of the issued width are built from ONE
//! body so nothing but the width differs, over
//!
//! * both RESOURCE KINDS of this surface and every operation addressed by one of their
//!   identifiers — both readers, the update and the delete;
//! * the NAMESPACE LETTER the pair opens with: the addressed kind's own, the sibling kind's, and
//!   one no kind of this service issues an identifier under;
//! * and the widths further out, one and two characters past the issued one, so what each row
//!   earns follows the namespace it claims rather than one value's spelling.
//!
//! The width is read off the identifier each create really answered with, so no width here is
//! written out by hand, and both records are read back at their own identifiers afterwards —
//! these are reporting calls and refused mutations, so none of them may change what a later
//! caller sees.
//!
//! The harness is the one `field_level_encryption_identifier_width_and_namespace.rs` publishes
//! ([`Kind`], [`seed`], [`address`], [`assert_refusal`]), reused rather than copied.

use crate::distribution_lifecycle::emulator;
use crate::field_level_encryption_config_lifecycle::get_config;
use crate::field_level_encryption_identifier_width_and_namespace::{
    address, assert_refusal, namespace_letter_of, reads_the_form, seed, Kind,
    UNREADABLE_IDENTIFIER,
};
use crate::field_level_encryption_profile_lifecycle::get_profile;

/// A body of `width` characters of the identifier alphabet, cycling its digits and uppercase
/// letters so no value built from it is one this emulator ever minted.
fn body(width: usize) -> String {
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .chars()
        .cycle()
        .take(width)
        .collect()
}

/// RULE: within the alphabet it is the NAMESPACE a value claims, not its WIDTH, that decides what
/// a field-level encryption route admits to its store — under a letter no kind of this service
/// issues an identifier under every width is resolved and the record reported ABSENT, under a
/// letter one kind does only that kind's own issued width is, and the one route whose recorded
/// contract reads no form at all reports the record absent for every row.
#[tokio::test]
async fn the_claimed_namespace_rather_than_the_width_decides_what_a_route_admits() {
    let router = emulator();
    let seeded = seed(&router).await;

    for kind in [Kind::Config, Kind::Profile] {
        let minted = seeded.minted(kind).to_string();
        let issued = minted.len();
        let own = namespace_letter_of(&minted);
        let sibling = namespace_letter_of(seeded.minted(match kind {
            Kind::Config => Kind::Profile,
            Kind::Profile => Kind::Config,
        }));

        for (letter, letter_case, claims_a_namespace) in [
            (own, "the addressed kind's own namespace letter", true),
            (sibling, "the sibling kind's namespace letter", true),
            ('W', "a letter no kind of this service issues one under", false),
        ] {
            // ONE body, cut to each width, so the only thing that differs between the rows of a
            // pair is how wide the value runs.
            for (width, width_case) in [
                (issued - 1, "one character short of the issued width"),
                (issued, "the issued width"),
                (issued + 1, "one character past the issued width"),
                (issued + 2, "two characters past the issued width"),
            ] {
                // A value claiming a namespace of this mint could have named the addressed
                // record only where it is written exactly as that kind's identifiers are issued.
                let admitted =
                    !claims_a_namespace || (letter == own && width == issued);
                let id = format!("{letter}{}", body(width - 1));
                assert_eq!(
                    id.len(),
                    width,
                    "case {letter_case} at {width_case}: expected a value of {width} \
                     character(s), got {id:?}"
                );
                assert_ne!(
                    id, minted,
                    "case {letter_case} at {width_case}: the value submitted must not be the \
                     identifier the store holds"
                );
                for (operation, answer) in address(&router, kind, &id, &seeded).await {
                    // Only the routes that read the identifier's form split the two sentences;
                    // the configuration's RESOURCE read reports the record absent for every
                    // value, which is its own recorded contract.
                    let expected = if admitted || !reads_the_form(operation) {
                        kind.absent()
                    } else {
                        UNREADABLE_IDENTIFIER
                    };
                    assert_refusal(
                        &answer,
                        &format!("{operation} with {letter_case} at {width_case} ({id:?})"),
                        kind.code(),
                        expected,
                    );
                }
            }
        }
    }

    // Every refusal above answered an identifier rather than a store this suite broke: both
    // seeded records are still served at the identifiers this service issued them, so the
    // refused updates and deletes changed nothing.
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
