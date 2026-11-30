// SPDX-License-Identifier: CC0-1.0

//! WHICH submitted value a field-level encryption route reports as an identifier it cannot READ,
//! and which one it resolves against the store, end to end over HTTP.
//!
//! The rule under test: an operation addressed by a field-level encryption `Id` models that
//! kind's ONE not-found code and no argument error
//! (`smithy_query(query="operation",operation="GetFieldLevelEncryptionConfig,GetFieldLevelEncryptionProfile,DeleteFieldLevelEncryptionConfig,DeleteFieldLevelEncryptionProfile")`
//! reports the kind's not-found error and `AccessDenied` and nothing else, over an `Id` that is a
//! plain `string` `@httpLabel` with no `@pattern` and no `@length`), so the MESSAGE is the whole
//! of what tells two conditions apart, and it is decided from the VALUE alone, before the store
//! is consulted:
//!
//! * only a value written in the alphabet CloudFront writes an identifier in — decimal digits
//!   and uppercase letters, no separator and no lower case — makes a claim about this mint for a
//!   route to read, and within it two things say the value could never be an identifier issued
//!   for the addressed kind: it runs WIDER than the width an identifier of this mint is issued
//!   at, so it is longer than any identifier the kind carries, or it is written exactly the way
//!   an identifier is ISSUED — that alphabet at the issued width — under the NAMESPACE LETTER of
//!   another kind this service issues identifiers under, which makes it that kind's identifier.
//!   Either is the identifier the route reports it cannot READ ("Id format is invalid");
//! * every other value is carried through to the STORE, and the record the store holds none
//!   under is the one reported ABSENT: a value of the alphabet at the issued width or NARROWER,
//!   whatever letter it opens with, since WHICH identifier of the kind was ever issued is a
//!   property of the store rather than of the value and the width this service issues at is one
//!   width CloudFront writes an identifier in rather than the only one; and a value written
//!   OUTSIDE that alphabet — in lower case, around a separator, as a UUID, as a caller reference
//!   — which claims no namespace of this mint at all.
//!
//! Both sentences are fixed text for their class: neither interpolates anything from the request
//! or from the store, so no row's value appears in the answer.
//!
//! The rows span what the rule generalises over, and each one spells the sentence it expects
//! rather than computing it, so a change of the rule in either direction fails this suite:
//!
//! * the WIDTH of a value of the alphabet: one character past the issued width, four past it,
//!   twice it and a word well above it — each unreadable — against the issued width itself, one
//!   character short of it, and a single character — each resolved against the store;
//! * the LEADING LETTER at each of those widths: the addressed kind's own, the sibling
//!   field-level encryption kind's, a letter no kind of this service issues an identifier under,
//!   and a leading digit — so the letter decides only at the issued width, where it makes the
//!   value another kind's identifier;
//! * the values written OUTSIDE the alphabet: a lower-cased hyphenated name, the minted
//!   identifier recased, a UUID, the record's own caller reference and a body broken by a
//!   separator — each resolved against the store;
//! * both RESOURCE KINDS of this surface — the configuration and the profile — each through
//!   every operation addressed by one of its identifiers: both readers, the update and the
//!   delete, so the configuration's `/config` read and its delete and the profile's read and its
//!   delete are each driven over every row;
//! * and the one route of this surface whose recorded contract reads NO form at all, the
//!   configuration's RESOURCE read, which reports the configuration absent for every row.
//!
//! The issued width and every namespace letter are read off identifiers this emulator really
//! issued, so no width and no letter here is written out by hand; the seeded records are read
//! back at their own identifiers afterwards, and the configuration is then really deleted under
//! the version token its create handed back, so none of the refusals above stood between a
//! caller and its own record.
//!
//! The harness is the one `field_level_encryption_identifier_width_and_namespace.rs` publishes
//! ([`Kind`], [`seed`], [`address`], [`assert_refusal`], [`reads_the_form`]), reused rather than
//! copied.

use crate::distribution_lifecycle::{call, emulator, API_VERSION};
use crate::field_level_encryption_config_lifecycle::get_config;
use crate::field_level_encryption_identifier_width_and_namespace::{
    address, assert_refusal, namespace_letter_of, reads_the_form, seed, Kind, Seeded,
    CONFIG_REFERENCE, PROFILE_REFERENCE, UNREADABLE_IDENTIFIER,
};
use crate::field_level_encryption_profile_lifecycle::get_profile;

/// A letter no kind of this service issues an identifier under, so a value carrying it is of the
/// identifier alphabet without being any kind's issued identifier.
const UNISSUED_NAMESPACE: char = 'W';

/// A body of `width` characters of the identifier alphabet, cycling its digits and uppercase
/// letters so no row is a value this emulator ever minted.
fn body(width: usize) -> String {
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .chars()
        .cycle()
        .take(width)
        .collect()
}

/// One row: what it is a case of, the value submitted where an identifier of the addressed kind
/// belongs, and the sentence every route that READS the identifier's form owes it.
struct Row {
    case: String,
    id: String,
    expected: &'static str,
}

/// The values of the IDENTIFIER ALPHABET this suite submits where an identifier of `kind`
/// belongs, each paired with the sentence its form earns it: wider than the issued width is the
/// identifier that cannot be read, the issued width and below is resolved against the store, and
/// at the issued width the leading letter decides.
fn values_of_the_alphabet(kind: Kind, seeded: &Seeded) -> Vec<Row> {
    let minted = seeded.minted(kind);
    let letter = namespace_letter_of(minted);
    let sibling_letter = namespace_letter_of(seeded.minted(match kind {
        Kind::Config => Kind::Profile,
        Kind::Profile => Kind::Config,
    }));
    let issued = minted.len();
    let absent = kind.absent();

    let mut rows = Vec::new();

    // The WIDTH, under every leading character this suite reads: above the issued width no value
    // of this alphabet could be an identifier of the kind, at it and below it the store answers.
    for (opening, opening_case) in [
        (letter, "the kind's own letter"),
        (sibling_letter, "the sibling kind's letter"),
        (
            UNISSUED_NAMESPACE,
            "a letter no kind of this service issues an identifier under",
        ),
        ('7', "a leading digit"),
    ] {
        for (width, width_case, wider) in [
            (issued + 1, "one character past the issued width", true),
            (issued + 4, "four characters past the issued width", true),
            (issued * 2, "twice the issued width", true),
            (issued, "the issued width", false),
            (issued - 1, "one character short of the issued width", false),
            (1, "a single character", false),
        ] {
            let id = format!("{opening}{}", body(width - 1));
            // At the ISSUED width a letter another kind issues an identifier under makes the
            // value that kind's identifier; away from it the letter says nothing.
            let another_kinds = !wider && width == issued && opening == sibling_letter;
            rows.push(Row {
                case: format!("{opening_case} over a body of {width_case}"),
                expected: if wider || another_kinds {
                    UNREADABLE_IDENTIFIER
                } else {
                    absent
                },
                id,
            });
        }
    }

    // An uppercase word of the alphabet well above the issued width, the shape a caller writes
    // when it makes an identifier up.
    rows.push(Row {
        case: "an uppercase word wider than any identifier is issued at".to_string(),
        id: format!("NONEXISTENTRECORD{}", body(issued - 1)),
        expected: UNREADABLE_IDENTIFIER,
    });
    // The sibling record's really-minted identifier: another kind's issued identifier, whatever
    // the store holds under it.
    rows.push(Row {
        case: "the sibling field-level encryption kind's really-minted identifier".to_string(),
        id: seeded
            .minted(match kind {
                Kind::Config => Kind::Profile,
                Kind::Profile => Kind::Config,
            })
            .to_string(),
        expected: UNREADABLE_IDENTIFIER,
    });
    // The kind's own really-minted identifier with its last character changed: of the kind's own
    // issued form, so only the store can say nothing answers to it.
    let mut changed: Vec<char> = minted.chars().collect();
    if let Some(last) = changed.last_mut() {
        *last = if *last == 'A' { 'B' } else { 'A' };
    }
    rows.push(Row {
        case: "the minted identifier with its last character changed".to_string(),
        id: changed.into_iter().collect(),
        expected: absent,
    });

    rows
}

/// The values written OUTSIDE the identifier alphabet this suite submits where an identifier of
/// `kind` belongs: each claims no namespace of this mint, so every route resolves it against the
/// store.
fn values_outside_the_alphabet(kind: Kind, seeded: &Seeded) -> Vec<Row> {
    let minted = seeded.minted(kind);
    let letter = namespace_letter_of(minted);
    let issued = minted.len();
    let absent = kind.absent();
    let reference = match kind {
        Kind::Config => CONFIG_REFERENCE,
        Kind::Profile => PROFILE_REFERENCE,
    };

    vec![
        Row {
            case: "a lower-case hyphenated name of no identifier form".to_string(),
            id: "nonexistent-record-id-000".to_string(),
            expected: absent,
        },
        Row {
            case: "the minted identifier in lower case".to_string(),
            id: minted.to_lowercase(),
            expected: absent,
        },
        Row {
            case: "a UUID, the other form CloudFront issues an identifier in".to_string(),
            id: "3f2504e0-4f89-41d3-9a0c-0305e82c3301".to_string(),
            expected: absent,
        },
        Row {
            case: "the record's caller reference rather than its identifier".to_string(),
            id: reference.to_string(),
            expected: absent,
        },
        Row {
            case: "a body of the issued width broken by a separator".to_string(),
            id: format!("{letter}{}-A", body(issued - 3)),
            expected: absent,
        },
        Row {
            case: "a word of the alphabet wider than the issued width, lower-cased".to_string(),
            id: format!("{letter}{}", body(issued + 4).to_lowercase()),
            expected: absent,
        },
    ]
}

/// RULE: every operation addressed by a field-level encryption identifier answers its kind's one
/// not-found code and 404 for an identifier it cannot resolve, and the identifier's own form
/// decides the sentence — the identifier it cannot read for a value of the alphabet wider than
/// an identifier is issued or written as another kind's issued identifier, the absent record for
/// every other value, including one written outside that alphabet.
#[tokio::test]
async fn the_issued_width_and_the_namespace_letter_decide_the_sentence_a_route_answers() {
    let router = emulator();
    let seeded = seed(&router).await;

    for kind in [Kind::Config, Kind::Profile] {
        let rows = values_of_the_alphabet(kind, &seeded)
            .into_iter()
            .chain(values_outside_the_alphabet(kind, &seeded));
        for row in rows {
            assert_ne!(
                row.id,
                seeded.minted(kind),
                "case {:?}: the value submitted must not be the identifier the store holds",
                row.case
            );
            for (operation, answer) in address(&router, kind, &row.id, &seeded).await {
                let case = format!("{operation} with {} ({:?})", row.case, row.id);
                // The configuration's RESOURCE read reads no form of the value at all, its own
                // recorded contract, so it reports the record absent for every row.
                let expected = if reads_the_form(operation) {
                    row.expected
                } else {
                    kind.absent()
                };
                assert_refusal(&answer, &case, kind.code(), expected);
                // Both sentences are fixed text, so nothing the request carried reaches the
                // wire. Read only of a value long enough for its presence to mean something,
                // since one character of the alphabet occurs in the envelope's element names.
                if row.id.len() >= 8 {
                    assert!(
                        !answer.raw.contains(row.id.as_str()),
                        "case {case}: the refusal echoed {:?} back in {}",
                        row.id,
                        answer.raw
                    );
                }
            }
        }
    }

    // None of those refusals stood between a caller and its own records: both are still served
    // at the identifiers this service issued them, and the configuration is really removed under
    // the version token its create handed back.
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

    let deleted = call(
        &router,
        "DELETE",
        &format!("/{API_VERSION}/field-level-encryption/{}", seeded.config_id),
        None,
        Some(seeded.etag(Kind::Config)),
    )
    .await;
    assert_eq!(
        deleted.status, 204,
        "case deleting the seeded configuration at its own identifier: expected HTTP 204, got {} \
         with {}",
        deleted.status, deleted.raw
    );
    let gone = get_config(&router, &seeded.config_id).await;
    assert_eq!(
        gone.status, 404,
        "case reading the deleted configuration: expected HTTP 404, got {} with {}",
        gone.status, gone.raw
    );
    assert_refusal(
        &gone,
        "the configuration deleted at its own identifier",
        Kind::Config.code(),
        Kind::Config.absent(),
    );
}

/// The RULE's boundary, isolated: ONE body, submitted at the issued width and then with a single
/// character appended, earns the two different sentences — so the width an identifier of this
/// mint is issued at is really what the routes read, and neither branch has swallowed the other.
#[tokio::test]
async fn one_character_past_the_issued_width_changes_the_sentence() {
    let router = emulator();
    let seeded = seed(&router).await;

    for kind in [Kind::Config, Kind::Profile] {
        let minted = seeded.minted(kind).to_string();
        let letter = namespace_letter_of(&minted);
        let at_the_issued_width = format!("{letter}{}", body(minted.len() - 1));
        let one_wider = format!("{at_the_issued_width}0");

        for (case, id, expected) in [
            (
                "the kind's own letter at the issued width",
                at_the_issued_width.clone(),
                kind.absent(),
            ),
            (
                "the same value with one character appended",
                one_wider,
                UNREADABLE_IDENTIFIER,
            ),
        ] {
            for (operation, answer) in address(&router, kind, &id, &seeded).await {
                let expected = if reads_the_form(operation) {
                    expected
                } else {
                    kind.absent()
                };
                assert_refusal(
                    &answer,
                    &format!("{operation} with {case} ({id:?})"),
                    kind.code(),
                    expected,
                );
            }
        }
    }
}
