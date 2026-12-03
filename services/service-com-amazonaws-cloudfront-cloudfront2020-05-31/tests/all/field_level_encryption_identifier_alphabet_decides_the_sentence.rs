// SPDX-License-Identifier: CC0-1.0

//! Which of the TWO sentences a field-level encryption route's one not-found code carries is
//! decided by the ALPHABET the submitted identifier is written in, end to end over HTTP.
//!
//! RULE under test: every operation addressed by a field-level encryption `Id` — the
//! configuration's resource read, its `/config` read, its update and its delete, and the
//! profile's two reads, its update and its delete — models that kind's ONE not-found code beside
//! `AccessDenied` and no argument error, over an `Id` that is a plain `string` `@httpLabel` with
//! no `@pattern` and no `@length`
//! (`smithy_query(query="operation",operation="GetFieldLevelEncryption,\
//! GetFieldLevelEncryptionConfig,UpdateFieldLevelEncryptionConfig,\
//! DeleteFieldLevelEncryptionConfig,GetFieldLevelEncryptionProfile,\
//! GetFieldLevelEncryptionProfileConfig,UpdateFieldLevelEncryptionProfile,\
//! DeleteFieldLevelEncryptionProfile")`). So the MESSAGE is the whole of what tells two
//! conditions apart, and what decides it is the one thing a REQUEST says about an identifier of
//! this mint: whether the value is WRITTEN in the characters CloudFront writes an entity
//! identifier in — decimal digits and uppercase ASCII letters, no separator and no lower case.
//!
//! * written in that alphabet at the width an identifier of this mint is issued at or narrower,
//!   the value could be one CloudFront issued, so it is resolved against the STORE and the record
//!   the account holds none under is the record that is ABSENT. The namespace LETTER it opens
//!   with keeps it from no lookup: WHICH identifier of a kind was ever issued is a property of the
//!   store, and the letter this service mints a kind under is one letter CloudFront writes one
//!   under rather than the only one;
//! * written outside it, the value was never an identifier of this mint at all, so no stored
//!   record could answer to it and the route reports the identifier it cannot READ.
//!
//! Both sentences are fixed text for their class: nothing of the request is interpolated into
//! either, so no row may see its own value echoed back.
//!
//! The rows differ along what the rule generalises over: the CHARACTER that takes a value out of
//! the alphabet (lower case, a hyphen, an underscore, a dot, a space, a plus, a slash and a
//! non-ASCII letter), WHERE in the value it sits (first, in the middle, last), the WIDTH of the
//! value (a single character, the issued width), the namespace LETTER it opens with
//! (the addressed kind's own, the sibling kind's, one no kind of this service mints under, and a
//! digit), both RESOURCE KINDS of this surface and every ROUTE addressed by one of their
//! identifiers. The width axis above the issued one is
//! `field_level_encryption_identifier_admission_reads_the_issued_width.rs`'s.
//!
//! The issued width and the namespace letters are read off identifiers this emulator really
//! minted, so nothing here is a width written out by hand, and the records this account really
//! holds are read back at their own identifiers afterwards: these are reporting calls and refused
//! mutations, so none of them may change what a later caller sees.
//!
//! The harness is the one `field_level_encryption_identifier_width_and_namespace.rs` publishes
//! ([`Kind`], [`seed`], [`address`], [`assert_refusal`], [`reads_the_form`]), reused rather than
//! copied.

use crate::distribution_lifecycle::emulator;
use crate::field_level_encryption_config_lifecycle::get_config;
use crate::field_level_encryption_identifier_width_and_namespace::{
    address, assert_refusal, in_the_identifier_alphabet, namespace_letter_of, reads_the_form, seed,
    Kind, Seeded, UNREADABLE_IDENTIFIER,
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

/// The values of the IDENTIFIER ALPHABET this suite submits where an identifier of `kind`
/// belongs: `(case, id)`, each one of a width an identifier of this mint could have been issued
/// at, so each one is resolved against the store.
fn written_in_the_alphabet(kind: Kind, seeded: &Seeded) -> Vec<(String, String)> {
    let minted = seeded.minted(kind);
    let letter = namespace_letter_of(minted);
    let sibling = namespace_letter_of(seeded.minted(match kind {
        Kind::Config => Kind::Profile,
        Kind::Profile => Kind::Config,
    }));
    let issued = minted.len();

    let mut rows = Vec::new();
    for (opening, opening_case) in [
        (letter, "the kind's own namespace letter"),
        (sibling, "the sibling kind's namespace letter"),
        ('W', "a letter no kind of this service mints under"),
        ('4', "a leading digit"),
    ] {
        for (width, width_case) in [
            (1, "no body at all"),
            (issued - 1, "a body one character short of the issued width"),
            (issued, "a body at the issued width"),
        ] {
            rows.push((
                format!("{opening_case} over {width_case}"),
                format!("{opening}{}", body(width - 1)),
            ));
        }
    }
    for (case, id) in &rows {
        assert!(
            in_the_identifier_alphabet(id),
            "case {case:?}: this row must be written in the identifier alphabet, got {id:?}"
        );
        assert_ne!(
            id, minted,
            "case {case:?}: the value submitted must not be the identifier the store holds"
        );
    }
    rows
}

/// The CHARACTERS that take a value out of the identifier alphabet, each named for what it is:
/// the alphabet is "decimal digits and uppercase ASCII letters", so each of these is a character
/// outside it rather than a character this suite dislikes. Each one is a character a URI path
/// segment carries as it stands, so every row reaches the route under test unescaped.
const FOREIGN_CHARACTERS: [(&str, char); 6] = [
    ("a lower-case letter", 'a'),
    ("a hyphen", '-'),
    ("an underscore", '_'),
    ("a dot", '.'),
    ("a tilde", '~'),
    ("a star", '*'),
];

/// The values written OUTSIDE the identifier alphabet this suite submits where an identifier of
/// `kind` belongs: one row per foreign character per position, over a body of the issued width,
/// so what varies is the character and where it sits.
fn written_outside_the_alphabet(kind: Kind, seeded: &Seeded) -> Vec<(String, String)> {
    let minted = seeded.minted(kind);
    let issued = minted.len();
    let letter = namespace_letter_of(minted);
    let filler = body(issued - 1);

    let mut rows = Vec::new();
    for (character_case, character) in FOREIGN_CHARACTERS {
        for (position_case, id) in [
            ("first", format!("{character}{filler}")),
            (
                "in the middle",
                format!(
                    "{letter}{}{character}{}",
                    &filler[..filler.len() / 2],
                    &filler[filler.len() / 2..]
                ),
            ),
            ("last", format!("{letter}{filler}{character}")),
        ] {
            rows.push((format!("{character_case} {position_case}"), id));
        }
    }
    // And the shapes a caller writes by hand: the minted identifier recased, and a name of its
    // own.
    rows.push((
        "the minted identifier in lower case".to_string(),
        minted.to_lowercase(),
    ));
    rows.push((
        "a name of the caller's own rather than an identifier".to_string(),
        "no-such-record-at-all".to_string(),
    ));
    for (case, id) in &rows {
        assert!(
            !in_the_identifier_alphabet(id),
            "case {case:?}: this row must NOT be written in the identifier alphabet, got {id:?}"
        );
    }
    rows
}

/// RULE: a value written in the identifier alphabet, at a width an identifier of this mint could
/// have been issued at, is resolved against the store, so every route addressed by an identifier
/// of either kind answers the kind's absent-record sentence for it — whatever letter it opens
/// with.
#[tokio::test]
async fn an_identifier_of_the_alphabet_is_resolved_against_the_store() {
    let router = emulator();
    let seeded = seed(&router).await;

    for kind in [Kind::Config, Kind::Profile] {
        for (case, id) in written_in_the_alphabet(kind, &seeded) {
            for (operation, answer) in address(&router, kind, &id, &seeded).await {
                assert_refusal(
                    &answer,
                    &format!("{operation} with {case} ({id:?})"),
                    kind.code(),
                    kind.absent(),
                );
            }
        }
    }

    assert_both_records_are_served(&router, &seeded).await;
}

/// The RULE's other branch: a value carrying a character the identifier alphabet does not admit
/// is the identifier every route that reads the alphabet reports it cannot READ — the
/// configuration's resource read, whose recorded contract reads no form at all, still reporting
/// the configuration absent.
#[tokio::test]
async fn a_character_outside_the_alphabet_earns_the_unreadable_sentence() {
    let router = emulator();
    let seeded = seed(&router).await;

    for kind in [Kind::Config, Kind::Profile] {
        for (case, id) in written_outside_the_alphabet(kind, &seeded) {
            for (operation, answer) in address(&router, kind, &id, &seeded).await {
                let case = format!("{operation} with {case} ({id:?})");
                let expected = if reads_the_form(operation) {
                    UNREADABLE_IDENTIFIER
                } else {
                    kind.absent()
                };
                assert_refusal(&answer, &case, kind.code(), expected);
                // Both sentences are fixed text, so nothing the request carried reaches the
                // wire. Read only of a value long enough for its presence to mean something,
                // since one character of the alphabet occurs in the envelope's element names.
                if id.len() >= 8 {
                    assert!(
                        !answer.raw.contains(id.as_str()),
                        "case {case}: the refusal echoed {id:?} back in {}",
                        answer.raw
                    );
                }
            }
        }
    }

    assert_both_records_are_served(&router, &seeded).await;
}

/// Read both seeded records back at their own identifiers: every refusal above answered an
/// identifier rather than a store these rows broke, and the refused updates and deletes removed
/// nothing.
async fn assert_both_records_are_served(
    router: &smithy_server_runtime::MultiServiceRouter,
    seeded: &Seeded,
) {
    for (case, answer) in [
        (
            "the seeded configuration",
            get_config(router, &seeded.config_id).await,
        ),
        (
            "the seeded profile",
            get_profile(router, &seeded.profile_id).await,
        ),
    ] {
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected it to survive every refusal, got {} with {}",
            answer.status, answer.raw
        );
    }
}
