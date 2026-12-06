// SPDX-License-Identifier: CC0-1.0

//! A `ListConfigurationSets` `NextToken` is honoured only in the exact spelling this
//! service handed out.
//!
//! A continuation token is a value the service MINTS and the caller hands back verbatim,
//! so the values that name a position in a listing are exactly the strings the minter
//! writes — nothing wider. A rendering generally reads back more spellings than it emits
//! (hexadecimal reads upper- and mixed-case digits; only one case is ever written), and
//! every one of those extra spellings is a string this service never handed out, so it
//! names no position and is refused like any other unissued token rather than resuming
//! the listing somewhere.
//!
//! The suites below are TABLES over what the rule generalises over: which digits of an
//! issued token are respelt (all of them, the first, the last, every other one) and WHICH
//! issued token is respelt — a token minted at every page boundary of the collection,
//! under more than one page bound, so no row depends on the particular bytes one cursor
//! happened to carry. Each respelling is checked to carry the SAME cursor bytes as the
//! issued token first, so what the service refuses it for is the spelling and nothing
//! else; the token as issued is the positive control in the same loop.
//!
//! The emulator, the stored collection and the refusal sentence are the sibling
//! `next_token_authentication` suite's: the other half of this rule is asserted there, so
//! both halves drive the service through ONE front door and hold it to ONE sentence.

use crate::next_token_authentication::{Harness, INVALID_NEXT_TOKEN, STORED_SETS};

/// Respell `token` by upper-casing the digits whose letter positions `select` accepts,
/// leaving every other character exactly as issued.
fn respell(token: &str, select: impl Fn(usize) -> bool) -> String {
    let mut letters = 0_usize;
    token
        .chars()
        .map(|digit| {
            if digit.is_ascii_alphabetic() {
                let position = letters;
                letters += 1;
                if select(position) {
                    return digit.to_ascii_uppercase();
                }
            }
            digit
        })
        .collect()
}

/// How many of `token`'s digits are letters, i.e. have a second spelling at all.
fn letter_count(token: &str) -> usize {
    token.chars().filter(char::is_ascii_alphabetic).count()
}

/// Every respelling of `token` these suites hold the service to: the case, and the token
/// as respelt.
///
/// The rows vary HOW MUCH of the token is respelt and WHERE, so the rule is asserted over
/// the class of respellings rather than over one picked by hand.
fn respellings(token: &str) -> Vec<(String, String)> {
    let letters = letter_count(token);
    assert!(
        letters >= 2,
        "case respellings of {token:?}: an issued token must carry letter digits to \
         respell (carries {letters})"
    );
    vec![
        ("every digit respelt".to_string(), token.to_ascii_uppercase()),
        (
            "the first letter digit respelt".to_string(),
            respell(token, |position| position == 0),
        ),
        (
            "the last letter digit respelt".to_string(),
            respell(token, |position| position == letters - 1),
        ),
        (
            "every other letter digit respelt".to_string(),
            respell(token, |position| position % 2 == 0),
        ),
    ]
}

/// Every `NextToken` this store issues while walking the whole collection at `page_size`,
/// each with the names the page it followed carried.
async fn issued_tokens(harness: &Harness, page_size: usize) -> Vec<(Vec<String>, String)> {
    let mut issued = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let query = match &token {
            Some(next) => format!("?PageSize={page_size}&NextToken={next}"),
            None => format!("?PageSize={page_size}"),
        };
        let answer = harness.list_sets(&query).await;
        assert_eq!(
            answer.status, 200,
            "case page_size={page_size}: expected HTTP 200, got {} {}",
            answer.status, answer.body
        );
        let page = answer.listed();
        match answer.next_token() {
            Some(next) => {
                issued.push((page, next.clone()));
                token = Some(next);
            }
            None => break,
        }
        assert!(
            issued.len() <= STORED_SETS.len(),
            "case page_size={page_size}: the listing did not terminate after {} tokens",
            issued.len()
        );
    }
    assert!(
        !issued.is_empty(),
        "case page_size={page_size}: the stored collection must span more than one page"
    );
    issued
}

/// The names of [`STORED_SETS`] that follow `page`, i.e. the page an issued token resumes.
fn after(page: &[String], page_size: usize) -> Vec<String> {
    let last = page.last().expect("an issued token follows a non-empty page");
    STORED_SETS
        .iter()
        .copied()
        .filter(|name| *name > last.as_str())
        .take(page_size)
        .map(str::to_string)
        .collect()
}

/// RULE: a respelling of an issued token names the SAME cursor bytes, so the only thing
/// separating it from the issued token is how its digits are written — and the service
/// writes exactly one spelling of them.
#[tokio::test]
async fn a_respelt_token_differs_from_the_issued_one_only_in_its_spelling() {
    let harness = Harness::with_stored_sets().await;
    for page_size in [1_usize, 2, 3] {
        for (page, issued) in issued_tokens(&harness, page_size).await {
            // The minter's one spelling: a token this service hands out carries no digit
            // the lowercase rendering never writes.
            assert_eq!(
                issued,
                issued.to_ascii_lowercase(),
                "case page_size={page_size} after {page:?}: an issued token must carry \
                 only the spelling the service writes, got {issued:?}"
            );
            let issued_bytes = ::hex::decode(&issued).unwrap_or_else(|error| {
                panic!("case page_size={page_size} after {page:?}: an issued token is hexadecimal ({error})")
            });
            for (case, respelt) in respellings(&issued) {
                assert_ne!(
                    respelt, issued,
                    "case page_size={page_size} after {page:?} {case}: the respelling \
                     must differ from the issued token"
                );
                let respelt_bytes = ::hex::decode(&respelt).unwrap_or_else(|error| {
                    panic!("case page_size={page_size} after {page:?} {case}: a respelling is still hexadecimal ({error})")
                });
                assert_eq!(
                    respelt_bytes, issued_bytes,
                    "case page_size={page_size} after {page:?} {case}: expected the \
                     issued cursor bytes, got {respelt_bytes:?}"
                );
            }
        }
    }
}

/// RULE: a `NextToken` names a position in this listing only in the spelling the service
/// minted, so a respelling is refused (HTTP 400 `BadRequestException`) exactly like any
/// other token this store never issued — while the token as issued still resumes the page
/// that follows.
#[tokio::test]
async fn a_respelt_next_token_is_refused_and_the_issued_spelling_resumes() {
    let harness = Harness::with_stored_sets().await;
    for page_size in [1_usize, 2, 3] {
        for (page, issued) in issued_tokens(&harness, page_size).await {
            for (case, respelt) in respellings(&issued) {
                let answer = harness
                    .list_sets(&format!("?PageSize={page_size}&NextToken={respelt}"))
                    .await;
                assert_eq!(
                    answer.status, 400,
                    "case page_size={page_size} after {page:?} {case}: expected HTTP 400, \
                     got {} {}",
                    answer.status, answer.body
                );
                assert_eq!(
                    answer.error_code(),
                    "BadRequestException",
                    "case page_size={page_size} after {page:?} {case}: expected \
                     BadRequestException, got {}",
                    answer.body
                );
                assert_eq!(
                    answer.message(),
                    INVALID_NEXT_TOKEN,
                    "case page_size={page_size} after {page:?} {case}: expected the \
                     unusable-parameter sentence, got {:?}",
                    answer.message()
                );
                assert!(
                    answer.listed().is_empty(),
                    "case page_size={page_size} after {page:?} {case}: a refusal must \
                     carry no page, got {:?}",
                    answer.listed()
                );
            }

            // The positive control: the token as the service spelt it resumes exactly
            // after the page it was handed out with.
            let resumed = harness
                .list_sets(&format!("?PageSize={page_size}&NextToken={issued}"))
                .await;
            let expected = after(&page, page_size);
            assert_eq!(
                resumed.status, 200,
                "case page_size={page_size} after {page:?} \"the issued spelling\": \
                 expected HTTP 200, got {} {}",
                resumed.status, resumed.body
            );
            assert_eq!(
                resumed.listed(),
                expected,
                "case page_size={page_size} after {page:?} \"the issued spelling\": \
                 expected {expected:?}, got {:?}",
                resumed.listed()
            );
        }
    }

    // None of those refusals moved anything: the listing still answers the whole
    // collection from the beginning.
    let all: Vec<String> = STORED_SETS.iter().map(|name| (*name).to_string()).collect();
    let answer = harness.list_sets("").await;
    assert_eq!(
        answer.listed(),
        all,
        "case \"the listing after every refusal\": expected {all:?}, got {:?}",
        answer.listed()
    );
}
