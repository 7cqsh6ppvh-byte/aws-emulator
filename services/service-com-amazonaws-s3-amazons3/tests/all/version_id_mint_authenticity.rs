// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the ONE thing that tells an ALTERED version id from a version that
//! is gone.
//!
//! The rule under test: an opaque version id is read by the issuer that wrote it, so a token
//! written in the form this service's own issuer mints an id in but carrying anything other
//! than what that mint wrote — a character of an issued id changed, or a token of that form
//! invented — names no version of any object and is refused as a bad ARGUMENT (HTTP 400
//! `InvalidArgument`, `Invalid version id specified`, naming the `versionId` parameter and the
//! token it rejected), while HTTP 404 `NoSuchVersion` stays for a token this service can still
//! read: one it issued whose version the bucket no longer holds, the literal `null` where no
//! such version was ever made, and a token of another issuer's published form.
//!
//! Why the two cannot share an answer: a 400 says "the request is wrong, never retry it" and a
//! 404 says "that version is gone", which is an ordinary lifecycle outcome. A client that
//! corrupts an id it stored (a truncated database column, a transcription) must learn the
//! first, and a client whose version was deleted the second.
//!
//! The rows differ along what the rule generalises over: WHERE an issued id is altered (its
//! first character, a character of its stem, its last one, a whole span of it, two characters
//! transposed), WHAT it is altered to (every replacement stays inside the minted alphabet, so
//! nothing here is caught by the published shape rule [`super::version_id_classification`]
//! already pins), and a token of the minted form that no write ever produced. Every row is
//! driven through each operation that takes one `versionId` argument and classifies it.

use service_com_amazonaws_s3_amazons3::state::VERSION_ID_CHARS;
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{router, Answer};
use super::object_and_tagging_roundtrip::{bucket, get_object, put_object, text};
use super::object_versioning::{delete_object, head_object, set_versioning};

/// The key every row addresses.
const KEY: &str = "mint-authenticity.bin";

/// The bytes the stored version holds, so a served read is recognisable.
const HELD: &[u8] = b"the one issued version";

/// What a refused ARGUMENT answers: HTTP 400 `InvalidArgument` with the sentence S3 sends for
/// a `versionId` that is not a version id.
const MALFORMED: (u16, &str, &str) = (400, "InvalidArgument", "Invalid version id specified");

/// What a token this service can still READ, naming a version it does not hold, answers.
const ABSENT: (u16, &str, &str) = (404, "NoSuchVersion", "The specified version does not exist.");

/// Every character a minted id's characters are drawn from.
const MINTED_ALPHABET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// The characters a minted id's FIRST one is drawn from, which is part of what makes a token
/// recognisable as one of this issuer's: the upper-case letters past `F`.
const MINTED_LEAD_ALPHABET: &str = "GHIJKLMNOPQRSTUVWXYZ";

/// How many characters the row that rewrites a whole SPAN of an issued id replaces, rather
/// than altering one character of it.
const REPLACED_TAIL_CHARS: usize = 8;

/// `id` with the character at `index` replaced by `replacement`.
fn altered(id: &str, index: usize, replacement: char) -> String {
    id.chars()
        .enumerate()
        .map(|(at, character)| match at == index {
            true => replacement,
            false => character,
        })
        .collect()
}

/// `id` with the characters at `index` and `index + 1` exchanged.
fn transposed(id: &str, index: usize) -> String {
    let mut characters: Vec<char> = id.chars().collect();
    characters.swap(index, index + 1);
    characters.into_iter().collect()
}

/// The index of the first character of `id` PAST ITS LEAD that differs from the one after it,
/// so exchanging the two really does make another token — and one still led by the character
/// the mint led it with, which is part of the form under test.
fn transposable(id: &str) -> usize {
    let characters: Vec<char> = id.chars().collect();
    characters
        .windows(2)
        .enumerate()
        .skip(1)
        .find(|(_, pair)| pair[0] != pair[1])
        .map(|(index, _)| index)
        .expect("a minted id carries two neighbouring characters that differ")
}

/// The character of `alphabet` to put in place of `character`: the one after it, wrapping — so
/// the replacement is always a character the minted form admits and never the one already
/// there.
fn another_character_of(character: char, alphabet: &str) -> char {
    let position = alphabet
        .chars()
        .position(|candidate| candidate == character)
        .unwrap_or(0);
    alphabet
        .chars()
        .nth((position + 1) % alphabet.chars().count())
        .expect("the alphabet is not empty")
}

/// The error code of an answer, or the empty string for one that carries no document at all
/// (the 204 a delete answers with).
fn code(answer: &Answer) -> String {
    match answer.body.is_empty() {
        true => String::new(),
        false => answer.error_code(),
    }
}

/// Drive one `versionId` through each operation that takes it as a single argument and
/// classifies it, and hold every answer to `expected`.
async fn each_operation_answers(
    router: &MultiServiceRouter,
    name: &str,
    case: &str,
    version_id: &str,
    expected: (u16, &str, &str),
) {
    let (status, wire_code, message) = expected;
    let query = format!("?versionId={version_id}");
    let read = get_object(router, name, KEY, &query, &[]).await;
    assert_eq!(
        read.status, status,
        "case {case:?}/GetObject: expected HTTP {status} for {version_id:?}, got {} with body \
         {:?}",
        read.status,
        text(&read)
    );
    assert_eq!(
        read.error_code(),
        wire_code,
        "case {case:?}/GetObject: expected {wire_code:?}, got {:?}",
        read.error_code()
    );
    assert_eq!(
        read.error_message(),
        message,
        "case {case:?}/GetObject: expected the message {message:?}, got {:?}",
        read.error_message()
    );

    // A HEAD carries no body, so the status is the whole answer there.
    let headed = head_object(router, name, KEY, &query).await;
    assert_eq!(
        headed.status, status,
        "case {case:?}/HeadObject: expected HTTP {status} for {version_id:?}, got {}",
        headed.status
    );

    // `DeleteObject` models no error for an address that holds nothing
    // (`smithy_query(query="operation",operation="DeleteObject")` reports `errors: []` and
    // `code: 204`), so the ARGUMENT half of the rule is the only one visible there: a token
    // that is no version id is the same refusal, while a readable id naming no version is
    // that delete's own no-op success.
    let deleted = delete_object(router, name, KEY, &query).await;
    match expected == MALFORMED {
        true => {
            assert_eq!(
                deleted.status, status,
                "case {case:?}/DeleteObject: expected HTTP {status} for {version_id:?}, got {} \
                 with body {:?}",
                deleted.status,
                text(&deleted)
            );
            assert_eq!(
                code(&deleted),
                wire_code,
                "case {case:?}/DeleteObject: expected {wire_code:?}, got {:?}",
                code(&deleted)
            );
        }
        false => {
            assert_eq!(
                deleted.status, 204,
                "case {case:?}/DeleteObject: a readable id naming no version is deleted rather \
                 than refused, got {} with body {:?}",
                deleted.status,
                text(&deleted)
            );
            assert!(
                deleted.body.is_empty(),
                "case {case:?}/DeleteObject: that success carries no body, got {:?}",
                text(&deleted)
            );
        }
    }
}

/// Read the stored version back by the id the write reported, which must be served whatever
/// a refused call named.
async fn issued_version_is_served(router: &MultiServiceRouter, name: &str, case: &str, id: &str) {
    let served = get_object(router, name, KEY, &format!("?versionId={id}"), &[]).await;
    assert_eq!(
        served.status, 200,
        "case {case:?}: the issued version must still be served, got {} with body {:?}",
        served.status,
        text(&served)
    );
    assert_eq!(
        served.body.as_ref(),
        HELD,
        "case {case:?}: the issued version must still carry its own bytes"
    );
}

/// The tokens of the minted FORM that no write produced: an issued id altered in each of the
/// ways the rule generalises over, and one invented outright.
fn unminted_tokens_of_the_minted_form(issued: &str) -> Vec<(String, String)> {
    let last = VERSION_ID_CHARS - 1;
    let middle = VERSION_ID_CHARS / 2;
    let lead = issued.chars().next().expect("an issued id is not empty");
    let at = |index: usize| {
        issued
            .chars()
            .nth(index)
            .expect("an issued id is wider than that")
    };
    vec![
        (
            "its last character changed".to_string(),
            altered(
                issued,
                last,
                another_character_of(at(last), MINTED_ALPHABET),
            ),
        ),
        (
            "its first character changed to another lead character".to_string(),
            altered(issued, 0, another_character_of(lead, MINTED_LEAD_ALPHABET)),
        ),
        (
            "a character in the middle of it changed".to_string(),
            altered(
                issued,
                middle,
                another_character_of(at(middle), MINTED_ALPHABET),
            ),
        ),
        (
            // Neither character moves out of the token, so only their ORDER differs.
            "two neighbouring characters transposed".to_string(),
            transposed(issued, transposable(issued)),
        ),
        (
            // A whole span rewritten, rather than one character of it.
            "its last eight characters replaced".to_string(),
            format!(
                "{}{}",
                issued
                    .chars()
                    .take(VERSION_ID_CHARS - REPLACED_TAIL_CHARS)
                    .collect::<String>(),
                "Q7xK2bN9"
            ),
        ),
        (
            // A token of the minted form no write produced at all: a lead character, then
            // characters of the minted alphabet, invented rather than derived.
            "a token of the minted form that no write produced".to_string(),
            format!("Q{}", "aB3dE6gH9jK2mN5pQ8sT1vW4xY7z0".repeat(2))
                .chars()
                .take(VERSION_ID_CHARS)
                .collect::<String>(),
        ),
    ]
}

#[tokio::test]
async fn a_token_of_the_minted_form_that_was_not_minted_is_a_refused_argument() {
    let router = router();
    let name = "version-id-mint-authenticity";
    bucket(&router, name).await;
    set_versioning(&router, name, "Enabled").await;
    let written = put_object(&router, name, KEY, HELD, &[]).await;
    assert_eq!(
        written.status,
        200,
        "the version must be stored first, got {} with body {:?}",
        written.status,
        text(&written)
    );
    let issued = written
        .header("x-amz-version-id")
        .expect("a versioning-enabled bucket reports the version id it minted");
    assert_eq!(
        issued.chars().count(),
        VERSION_ID_CHARS,
        "an issued id carries the published width, got {issued:?}"
    );

    for (case, token) in unminted_tokens_of_the_minted_form(&issued) {
        assert_ne!(
            token, issued,
            "case {case:?}: every row must name a token other than the issued id"
        );
        assert_eq!(
            token.chars().count(),
            VERSION_ID_CHARS,
            "case {case:?}: every row stays the width of the minted form, got {token:?}"
        );
        assert!(
            token
                .chars()
                .all(|character| character.is_ascii_alphanumeric())
                && MINTED_LEAD_ALPHABET.contains(token.chars().next().expect("a row is not empty")),
            "case {case:?}: every row stays INSIDE the minted form, got {token:?}"
        );
        each_operation_answers(&router, name, &case, &token, MALFORMED).await;
        issued_version_is_served(&router, name, &case, &issued).await;
    }

    // The controls: a token this service can still READ answers about the VERSION instead. A
    // token of another issuer's published form it never minted, and the `null` version of a
    // key that has none, name no stored version.
    for (case, token) in [
        // Amazon S3's own published example of a version id, which carries a character the
        // minted form does not: not this issuer's to read, so not its argument to refuse.
        (
            "another issuer's published example",
            "3HL4kqtJlcpXroDTDmJ_RGrmHJ1PyFCY".to_string(),
        ),
        (
            "a token of the published shape outside the minted form",
            "z".repeat(VERSION_ID_CHARS),
        ),
        (
            "the null version of a key that has none",
            "null".to_string(),
        ),
    ] {
        each_operation_answers(&router, name, case, &token, ABSENT).await;
        issued_version_is_served(&router, name, case, &issued).await;
    }

    // And the id this service DID issue: served while the version is there, and that same id
    // is the absent version — not a refused argument — once the version is deleted. What the
    // mint wrote into the id is what keeps the two apart.
    let removed = delete_object(&router, name, KEY, &format!("?versionId={issued}")).await;
    assert_eq!(
        removed.status, 204,
        "the issued version must be deletable, got {} with body {:?}",
        removed.status,
        text(&removed)
    );
    let gone = get_object(&router, name, KEY, &format!("?versionId={issued}"), &[]).await;
    assert_eq!(
        (gone.status, gone.error_code(), gone.error_message()),
        (ABSENT.0, ABSENT.1.to_string(), ABSENT.2.to_string()),
        "an issued id whose version was deleted is the absent version, got {} with body {:?}",
        gone.status,
        text(&gone)
    );
}
