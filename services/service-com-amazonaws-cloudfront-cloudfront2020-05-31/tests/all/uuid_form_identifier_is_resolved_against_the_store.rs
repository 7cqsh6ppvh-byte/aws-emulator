// SPDX-License-Identifier: CC0-1.0

//! A value that only LOOKS like the UUID form CloudFront issues identifiers in, submitted where
//! an identifier of a kind minted under its OWN namespace letter belongs, end to end over HTTP.
//!
//! RULE under test: the operations addressed by a public key `Id` and by a field-level
//! encryption profile `Id` model ONE not-found error each for an `Id` they cannot resolve
//! (`smithy_query(query="operation",operation="GetPublicKey,GetPublicKeyConfig,UpdatePublicKey,\
//! DeletePublicKey,GetFieldLevelEncryptionProfile")` reports each kind's not-found error and
//! `AccessDenied` and no argument error, over an `Id` that is a plain `string` `@httpLabel` with
//! no `@pattern` and no `@length`), so the MESSAGE is the whole of what tells two conditions
//! apart — and a value of NEITHER form CloudFront issues an identifier in says nothing that
//! rules the addressed kind out, so the public key's routes, which read the namespace a value of
//! the identifier alphabet CLAIMS and the forms the kinds of the other mint are issued in, carry
//! it through to the STORE and report the key it holds none under as ABSENT. The field-level
//! encryption profile's routes read the identifier ALPHABET besides, so the same value is the
//! identifier they report they cannot READ unless it is written in that alphabet.
//!
//! The half of the rule where the value IS of the UUID form is
//! [`crate::uuid_form_identifier_names_another_kinds_record`]'s, whose records, request helpers
//! and assertions this suite drives rather than spelling a second copy of them.
//!
//! The rows span the BOUNDARY of the form: a UUID in upper case, one with its separators
//! removed, one with a group of the wrong width, one carrying a sixth group no UUID has, and one
//! recased AND stripped of its separators, which lands inside the identifier alphabet under a
//! leading digit — so it claims no namespace of this mint and both kinds resolve it against
//! their store.
//!
//! Both sentences are fixed text, so no row may see its value echoed back, and the records this
//! account really holds are read at their own identifiers afterwards: these are reporting calls
//! and one refused update and delete per row, so nothing above may change what a later caller
//! sees.

use crate::distribution_lifecycle::{emulator, is_minted_uuid};
use crate::uuid_form_identifier_names_another_kinds_record::{
    address, assert_held_records_survived, assert_refusal, hold, NO_SUCH_PROFILE,
    NO_SUCH_PUBLIC_KEY, UNREADABLE_IDENTIFIER,
};

/// The sentence the kind behind `code` answers a value that is of NEITHER form CloudFront issues
/// an identifier in — written outside the alphabet it writes an entity identifier in, while
/// being no UUID either.
///
/// How much of such a value a route reads before it resolves it is that resource kind's own
/// recorded contract: the field-level encryption profile's routes read whether the value could be
/// an identifier of this mint at all, so one that could not is the identifier they report they
/// cannot READ, while the public key's routes read the namespace a value of the alphabet claims
/// and the forms the kinds of the other mint are issued in, so a value that is neither — these
/// included — is resolved against the store and reported as the key that is ABSENT.
fn unreadable_or_absent(code: &str) -> &'static str {
    match code {
        "NoSuchPublicKey" => NO_SUCH_PUBLIC_KEY,
        _ => UNREADABLE_IDENTIFIER,
    }
}

/// The sentence the kind behind `code` answers a value it carries through to the store and holds
/// no record under — the ABSENT record, whichever kind is addressed.
fn absent(code: &str) -> &'static str {
    match code {
        "NoSuchPublicKey" => NO_SUCH_PUBLIC_KEY,
        _ => NO_SUCH_PROFILE,
    }
}

/// The RULE's boundary: a value that only LOOKS like a UUID is of neither form CloudFront issues
/// an identifier in, and what each route does with it is its kind's own contract — a value
/// carrying lower case or a separator claims no namespace of this mint, so the route that reads
/// the ALPHABET reports the identifier it cannot read for it while the public key's routes
/// resolve it against the store, and the same characters written in the identifier alphabet are
/// resolved against the store by both.
#[tokio::test]
async fn a_value_that_is_no_uuid_earns_the_sentence_its_own_form_decides() {
    let router = emulator();
    let held = hold(&router).await;

    // One real UUID, broken one way per row: recased, with its separators removed, with a group
    // of the wrong width, and with a sixth group no UUID carries — then the row that lands
    // inside the identifier alphabet, recased AND with its separators removed, which claims no
    // namespace of this mint (it opens with a digit) and is therefore resolved against the store
    // by both kinds. `(case, the `Id` submitted, whether it lands inside the identifier
    // alphabet)`.
    let uuid = "3f2504e0-4f89-41d3-9a0c-0305e82c3301";
    let rows: Vec<(String, String, bool)> = vec![
        (
            "a UUID in upper case".to_string(),
            uuid.to_uppercase(),
            false,
        ),
        (
            "a UUID with its separators removed".to_string(),
            uuid.replace('-', ""),
            false,
        ),
        (
            "a UUID with a group one character short".to_string(),
            "3f2504e0-4f89-41d3-9a0c-0305e82c330".to_string(),
            false,
        ),
        (
            "a UUID carrying a sixth group".to_string(),
            format!("{uuid}-0305e82c3301"),
            false,
        ),
        (
            "a UUID in upper case with its separators removed, of the identifier alphabet"
                .to_string(),
            uuid.to_uppercase().replace('-', ""),
            true,
        ),
    ];

    for (case, id, in_the_alphabet) in &rows {
        assert!(
            !is_minted_uuid(id),
            "case {case:?}: the value submitted must NOT be of the UUID form, got {id:?}"
        );
        for (operation, code, answer) in address(&router, id, &held).await {
            let expected = if *in_the_alphabet {
                absent(code)
            } else {
                unreadable_or_absent(code)
            };
            assert_refusal(
                &answer,
                &format!("{operation} with {case} ({id:?})"),
                code,
                expected,
                id,
            );
        }
    }

    assert_held_records_survived(&router, &held).await;
}
