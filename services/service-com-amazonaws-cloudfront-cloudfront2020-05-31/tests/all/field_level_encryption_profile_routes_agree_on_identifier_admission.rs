// SPDX-License-Identifier: CC0-1.0

//! Whether the four operations addressed by a field-level encryption PROFILE `Id` agree about
//! which of the two sentences their one not-found code carries, end to end over HTTP.
//!
//! The rule under test: every operation addressed by a field-level encryption profile `Id`
//! models that kind's ONE not-found code and no argument error
//! (`smithy_query(query="operation",operation="GetFieldLevelEncryptionProfile,\
//! GetFieldLevelEncryptionProfileConfig,UpdateFieldLevelEncryptionProfile,\
//! DeleteFieldLevelEncryptionProfile")` reports `NoSuchFieldLevelEncryptionProfile` and
//! `AccessDenied` and nothing else, over an `Id` that is a plain `string` `@httpLabel` with no
//! `@pattern` and no `@length`), so the MESSAGE is the whole of what tells two conditions apart,
//! it is decided from the submitted VALUE alone before the store is consulted, and it is decided
//! the SAME WAY on every one of those routes:
//!
//! * a value that could be an identifier CloudFront ISSUED FOR A PROFILE — written in the
//!   alphabet it writes
//!   an identifier in (decimal digits and uppercase letters, no separator and no lower case)
//!   under a letter no kind of this service issues an identifier under, at ANY width, or the
//!   profile kind's own letter over a body of the issued width — is carried through to the STORE
//!   and the profile it
//!   holds none under is the profile reported ABSENT: WHICH identifier
//!   of the kind was ever issued is a property of the store rather than of the value;
//! * a value that could be none — written OUTSIDE that alphabet, or in it CLAIMING a namespace
//!   of this mint the profile does not own (another kind's letter, or its own letter at a width
//!   no identifier is issued at) — could never have named a profile, so the route reports the
//!   identifier it cannot READ ("Id format
//!   is invalid"), and neither could a value this account really HOLDS another kind's record
//!   under, which names that record.
//!
//! What this suite adds to the siblings that state the same rule is the AGREEMENT: the profile's
//! CONFIGURATION read (`GET /2020-05-31/field-level-encryption-profile/{Id}/config`) is driven
//! beside the profile's resource read, its update and its delete over one table, and every row
//! asserts the four answers are the same status, the same code and the same sentence. A route
//! that stops reading the identifier's form — or starts reading one the others do not — fails
//! here even where its own class of value is still spelled correctly by a sibling suite.
//!
//! The rows span what the rule generalises over, derived from identifiers this emulator really
//! issued so no width and no letter is written out by hand:
//!
//! * the WIDTH of a value of the identifier alphabet under the profile kind's OWN letter: one
//!   character past the issued width, twice
//!   it, one character short of it and a single character — each the identifier the routes cannot
//!   read, since no identifier of this kind is issued at those widths — against the
//!   issued width itself, resolved against the store;
//! * the LEADING CHARACTER: each other
//!   namespace letter this service issues an identifier under, at the issued width, which names
//!   that kind's namespace — the identifier the routes cannot read — against a letter no kind
//!   issues under and
//!   a leading digit, each resolved against the store at the issued width, one character short of
//!   it and wider than it, and an uppercase word above the issued width;
//! * an identifier another kind of this account REALLY holds (an uploaded public key's), which
//!   names that key's record, so the routes report the identifier they cannot read;
//! * and the forms written outside the alphabet: the minted identifier recased, a UUID, a
//!   lower-case hyphenated name, a body broken by a separator and a lower-cased word wider than
//!   the issued width — each the identifier the routes report they cannot read.
//!
//! Both sentences are fixed text, so no row may see its value echoed back. All four routes are
//! driven at values the store holds no profile under, so the update writes nothing and the delete
//! removes nothing: the seeded profile is read back at its own identifier afterwards, through
//! both readers, and the two reads are asserted to report one configuration and one version
//! token.
//!
//! The harness, the refusal assertion, the namespace letters and the profile create path are the
//! crate's own, reused rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{call, emulator, Answer, API_VERSION};
use crate::field_level_encryption_identifier_width_and_namespace::{
    assert_refusal, in_the_identifier_alphabet, namespace_letter_of, NAMESPACE_LETTERS,
    UNREADABLE_IDENTIFIER,
};
use crate::field_level_encryption_profile_lifecycle::{
    create_profile, get_profile, get_profile_config, upload_key, Entity, Profile,
};

/// The sentence `NoSuchFieldLevelEncryptionProfile` carries for a readable identifier the store
/// holds no profile under — spelled out here rather than read off the crate under test, so a
/// reworded refusal fails this suite.
const NO_SUCH_PROFILE: &str = "The specified field level encryption profile does not exist.";

/// The modelled error code every route below answers an identifier it cannot resolve.
const PROFILE_CODE: &str = "NoSuchFieldLevelEncryptionProfile";

/// The caller reference the profile this suite seeds is held under.
const REFERENCE: &str = "fle-profile-routes-agree";

/// A letter no kind of this service issues an identifier under, so a value carrying it is of the
/// identifier alphabet without being any kind's issued identifier.
const UNISSUED_NAMESPACE: char = 'W';

/// The profile this account really holds, the version token its create handed back, the
/// configuration document a well-formed update submits, and an identifier of another kind this
/// account really holds.
struct Seeded {
    id: String,
    etag: String,
    document: String,
    public_key_id: String,
}

/// Upload a public key and store one profile that encrypts with it, through the service's own
/// create paths, and report what the creates handed back.
async fn seed(router: &MultiServiceRouter) -> Seeded {
    let public_key_id = upload_key(router, 0).await;
    let row = Profile::new(
        "the profile these routes address",
        REFERENCE,
        Some("the profile these routes address"),
        vec![Entity::new(&public_key_id, "provider-one", &["CreditCard"])],
    );
    let created = create_profile(router, &row.xml()).await;
    assert_eq!(
        created.status, 201,
        "case seeding the profile: expected HTTP 201, got {} with {}",
        created.status, created.raw
    );
    let id = created.root().text_at("Id").unwrap_or_default().to_string();
    assert!(
        in_the_identifier_alphabet(&id),
        "case seeding the profile: expected a minted identifier of the identifier alphabet, got \
         {id:?}"
    );
    let etag = created.header("etag").to_string();
    assert!(
        !etag.is_empty(),
        "case seeding the profile: expected a version token in the ETag header, got {}",
        created.raw
    );
    assert_eq!(
        public_key_id.len(),
        id.len(),
        "case seeding: expected the public key and the profile to be issued at one width, got \
         {public_key_id:?} and {id:?}"
    );
    Seeded {
        id,
        etag,
        document: row.xml(),
        public_key_id,
    }
}

/// Send every operation addressed by a profile `Id` at `id`, each answer labelled with the
/// operation's name.
///
/// The update carries the seeded profile's own configuration document and the delete the version
/// token its create handed back, so neither refusal below is a refusal of the payload or of the
/// precondition.
async fn address(
    router: &MultiServiceRouter,
    id: &str,
    seeded: &Seeded,
) -> Vec<(&'static str, Answer)> {
    let resource = get_profile(router, id).await;
    let configuration = get_profile_config(router, id).await;
    let updated = call(
        router,
        "PUT",
        &format!("/{API_VERSION}/field-level-encryption-profile/{id}/config"),
        Some(&seeded.document),
        Some(&seeded.etag),
    )
    .await;
    let deleted = call(
        router,
        "DELETE",
        &format!("/{API_VERSION}/field-level-encryption-profile/{id}"),
        None,
        Some(&seeded.etag),
    )
    .await;
    vec![
        ("GetFieldLevelEncryptionProfile", resource),
        ("GetFieldLevelEncryptionProfileConfig", configuration),
        ("UpdateFieldLevelEncryptionProfile", updated),
        ("DeleteFieldLevelEncryptionProfile", deleted),
    ]
}

/// One row: what it is a case of, the value submitted where a profile identifier belongs, and the
/// sentence every route addressed by one owes it — spelled out rather than computed, so a change
/// of the rule in either direction fails this suite.
struct Row {
    case: String,
    id: String,
    expected: &'static str,
}

/// A body of `width` characters of the identifier alphabet, cycling its digits and uppercase
/// letters so no row is a value this emulator ever minted.
fn body(width: usize) -> String {
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .chars()
        .cycle()
        .take(width)
        .collect()
}

/// The values this suite submits where the seeded profile's identifier belongs.
fn rows(seeded: &Seeded) -> Vec<Row> {
    let minted = &seeded.id;
    let letter = namespace_letter_of(minted);
    let issued = minted.len();
    let mut rows = Vec::new();

    // The WIDTH, under the profile kind's own namespace letter: a value under a letter this
    // service issues identifiers under names that namespace, so the profile could have answered
    // to it only at the width an identifier of this mint is issued at.
    for (width, width_case, expected) in [
        (
            issued + 1,
            "one character past the issued width",
            UNREADABLE_IDENTIFIER,
        ),
        (issued * 2, "twice the issued width", UNREADABLE_IDENTIFIER),
        (issued, "the issued width", NO_SUCH_PROFILE),
        (
            issued - 1,
            "one character short of the issued width",
            UNREADABLE_IDENTIFIER,
        ),
        (1, "a single character", UNREADABLE_IDENTIFIER),
    ] {
        rows.push(Row {
            case: format!("the kind's own letter over a body of {width_case}"),
            id: format!("{letter}{}", body(width - 1)),
            expected,
        });
    }
    rows.push(Row {
        // A word of the alphabet under a letter no kind of this service issues an identifier
        // under claims no namespace for the route to read, so the store answers for it however
        // wide it runs.
        case: "an uppercase word wider than any identifier is issued at".to_string(),
        id: format!("NONEXISTENTPROFILE{}", body(issued - 1)),
        expected: NO_SUCH_PROFILE,
    });

    // The LEADING CHARACTER at the issued width: a letter ANOTHER kind issues an identifier
    // under names that kind's namespace, which no profile identifier comes from, while a letter
    // no kind issues under and a digit claim no namespace at all and leave the store to answer.
    for other in NAMESPACE_LETTERS.into_iter().filter(|other| *other != letter) {
        rows.push(Row {
            case: format!("an identifier of the issued form under {other:?}, another kind's \
                           namespace letter"),
            id: format!("{other}{}", body(issued - 1)),
            expected: UNREADABLE_IDENTIFIER,
        });
    }
    rows.push(Row {
        // A public key this account really holds: the value NAMES that key's record, and an
        // identifier CloudFront issued names exactly one, so no profile could ever have answered
        // to it.
        case: "a public key identifier this account really holds".to_string(),
        id: seeded.public_key_id.clone(),
        expected: UNREADABLE_IDENTIFIER,
    });
    for (opening, opening_case) in [
        (
            UNISSUED_NAMESPACE,
            "a letter no kind of this service issues an identifier under",
        ),
        ('7', "a leading digit"),
    ] {
        for (width, width_case) in [
            (issued, "at the issued width"),
            (issued - 1, "one character short of the issued width"),
            (issued + 4, "wider than the issued width"),
        ] {
            rows.push(Row {
                case: format!("{opening_case}, {width_case}"),
                id: format!("{opening}{}", body(width - 1)),
                expected: NO_SUCH_PROFILE,
            });
        }
    }
    // The kind's own issued form, so only the store can say nothing answers to it.
    let mut changed: Vec<char> = minted.chars().collect();
    if let Some(last) = changed.last_mut() {
        *last = if *last == 'A' { 'B' } else { 'A' };
    }
    rows.push(Row {
        case: "the minted identifier with its last character changed".to_string(),
        id: changed.into_iter().collect(),
        expected: NO_SUCH_PROFILE,
    });

    // Written OUTSIDE the identifier alphabet: each claims no namespace of this mint, so every
    // route reports the identifier it cannot read.
    rows.push(Row {
        case: "the minted identifier in lower case".to_string(),
        id: minted.to_lowercase(),
        expected: UNREADABLE_IDENTIFIER,
    });
    rows.push(Row {
        case: "a UUID, the other form CloudFront issues an identifier in".to_string(),
        id: "3f2504e0-4f89-41d3-9a0c-0305e82c3301".to_string(),
        expected: UNREADABLE_IDENTIFIER,
    });
    rows.push(Row {
        case: "a lower-case hyphenated name of no identifier form".to_string(),
        id: "nonexistent-profile-id-000".to_string(),
        expected: UNREADABLE_IDENTIFIER,
    });
    rows.push(Row {
        case: "a body of the issued width broken by a separator".to_string(),
        id: format!("{letter}{}-A", body(issued - 3)),
        expected: UNREADABLE_IDENTIFIER,
    });
    rows.push(Row {
        case: "a word of the alphabet wider than the issued width, lower-cased".to_string(),
        id: format!("{letter}{}", body(issued + 4).to_lowercase()),
        expected: UNREADABLE_IDENTIFIER,
    });

    for row in &rows {
        assert_ne!(
            &row.id, minted,
            "case {:?}: the value submitted must not be the identifier the store holds",
            row.case
        );
    }
    rows
}

/// RULE: every operation addressed by a field-level encryption profile identifier answers the
/// kind's one not-found code and its 404 for an identifier it cannot resolve, the submitted
/// value's own form decides the sentence, and all four routes — the profile's resource read, its
/// configuration read, its update and its delete — decide it the same way.
#[tokio::test]
async fn every_route_addressed_by_a_profile_id_words_an_unresolved_id_the_same_way() {
    let router = emulator();
    let seeded = seed(&router).await;

    for row in rows(&seeded) {
        let answers = address(&router, &row.id, &seeded).await;
        let mut sentences: Vec<(&'static str, String)> = Vec::new();
        for (operation, answer) in &answers {
            let case = format!("{operation} with {} ({:?})", row.case, row.id);
            // The status, the code and the sentence, held to the crate's own refusal assertion
            // so this suite states a refusal the way its siblings do.
            assert_refusal(answer, &case, PROFILE_CODE, row.expected);
            // Both sentences are fixed text: nothing the request submitted reaches the wire.
            // Read only of a value long enough for its presence to mean something, since a
            // single character of the alphabet occurs in the envelope's own element names.
            if row.id.len() >= 8 {
                assert!(
                    !answer.raw.contains(row.id.as_str()),
                    "case {case}: the refusal echoed {:?} back in {}",
                    row.id,
                    answer.raw
                );
            }
            sentences.push((
                operation,
                answer
                    .root()
                    .find_text("Message")
                    .unwrap_or_default()
                    .to_string(),
            ));
        }
        // The AGREEMENT: one value, one sentence, whichever of the four routes carried it.
        let (first_operation, first_sentence) = &sentences[0];
        for (operation, sentence) in &sentences[1..] {
            assert_eq!(
                sentence, first_sentence,
                "case {} ({:?}): expected {operation} to word it as {first_operation} does \
                 ({first_sentence:?}), got {sentence:?}",
                row.case, row.id
            );
        }
    }

    // None of those calls stood between a caller and its own profile, and none of them changed
    // what a later caller sees: both readers still serve the seeded profile, at one version
    // token and over one configuration.
    let resource = get_profile(&router, &seeded.id).await;
    let configuration = get_profile_config(&router, &seeded.id).await;
    for (case, answer) in [
        ("the profile's resource read", &resource),
        ("the profile's configuration read", &configuration),
    ] {
        assert_eq!(
            answer.status, 200,
            "case {case} at the seeded identifier ({:?}): expected HTTP 200, got {} with {}",
            seeded.id, answer.status, answer.raw
        );
        assert_eq!(
            answer.header("etag"),
            seeded.etag,
            "case {case} at the seeded identifier ({:?}): expected the version token {:?}, got \
             {:?}",
            seeded.id,
            seeded.etag,
            answer.header("etag")
        );
    }
    for member in ["Name", "CallerReference", "Comment"] {
        let through_the_resource = resource
            .root()
            .text_at(&format!("FieldLevelEncryptionProfileConfig/{member}"));
        let through_the_configuration = configuration.root().text_at(member);
        assert_eq!(
            through_the_resource, through_the_configuration,
            "case the seeded profile's {member}: expected both reads to report one value, got \
             {through_the_resource:?} and {through_the_configuration:?}"
        );
    }
}

/// The RULE's boundary, isolated on the route this suite is about: ONE body, submitted to the
/// profile's CONFIGURATION read in the identifier alphabet and then with a single character of it
/// lower-cased, earns the two different sentences — and the profile's resource read answers each
/// of them identically, so neither branch has swallowed the other on either route.
#[tokio::test]
async fn one_character_outside_the_alphabet_changes_the_sentence_on_both_profile_reads() {
    let router = emulator();
    let seeded = seed(&router).await;

    let letter = namespace_letter_of(&seeded.id);
    let of_the_alphabet = format!("{letter}{}", body(seeded.id.len() - 1));
    let one_character_recased = format!("{}a", &of_the_alphabet[..of_the_alphabet.len() - 1]);

    for (case, id, expected) in [
        (
            "the kind's own letter over a body of the alphabet",
            of_the_alphabet,
            NO_SUCH_PROFILE,
        ),
        (
            "the same value with one character lower-cased",
            one_character_recased,
            UNREADABLE_IDENTIFIER,
        ),
    ] {
        for (reader, answer) in [
            (
                "GetFieldLevelEncryptionProfileConfig",
                get_profile_config(&router, &id).await,
            ),
            (
                "GetFieldLevelEncryptionProfile",
                get_profile(&router, &id).await,
            ),
        ] {
            assert_refusal(
                &answer,
                &format!("{reader} with {case} ({id:?})"),
                PROFILE_CODE,
                expected,
            );
        }
    }
}
