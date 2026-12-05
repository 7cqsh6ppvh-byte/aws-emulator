// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SPELLING a `DescribeReportDefinitions` continuation token is
//! honoured in.
//!
//! The rule under test: a `NextToken` is honoured only when it is what this store's mint
//! WRITES for the position it names, character for character — the set of values the read
//! accepts is the set of strings the mint emits and nothing wider. Reading is more
//! permissive than writing (the hex reader takes upper- and mixed-case digits the writer
//! never emits), so a respelling of a minted token's own bytes denotes the same position
//! while being a string this operation never handed out, and it is refused with the
//! operation's 400 `ValidationException` exactly as any other unissued value is.
//!
//! The rows span what the rule generalises over: which of a token's digits are respelt
//! (all of them, the first letter alone, the last letter alone, every other letter — the
//! mixed-case spellings as well as the fully upper-cased one), which page of a walk minted
//! the token, and how many reports the account holds. Each row also checks the respelling
//! really does denote the SAME bytes as the issued token, so the refusal is about the
//! rendering and not about a different value, and that the issued spelling still resumes
//! the walk.

use serde_json::{json, Value};

use crate::report_definition_lifecycle::{error_code, stored, Cur};

/// The status and error code a page request carrying a value this store did not mint is
/// answered with: `ValidationException` is this service's only client-input error, and 400
/// is its modelled status.
const REFUSED: (u16, &str) = (400, "ValidationException");

/// The page size every walk here is paged by: the model pins `MaxResults` to 5
/// (`smithy_query(operation="DescribeReportDefinitions")`: range 5..5).
const PAGE_SIZE: usize = 5;

/// How many reports the account holds in each row: just over one page, over two pages, and
/// a count that does not divide by the page size.
const STORED_COUNTS: [usize; 3] = [6, 11, 13];

/// The names of `count` seeded reports, in creation order.
fn seeded_names(count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("spelling-report-{index}"))
        .collect()
}

/// An emulator holding `count` report definitions, seeded directly because the
/// five-report cap is `PutReportDefinition`'s rule and paging is only interesting above it.
fn emulator_holding(count: usize) -> Cur {
    let cur = Cur::new();
    cur.seed(
        seeded_names(count)
            .iter()
            .map(|name| stored(name.as_str()))
            .collect(),
    );
    cur
}

/// The report names on one page of a `DescribeReportDefinitions` response.
fn page_names(body: &Value, case: &str) -> Vec<String> {
    body["ReportDefinitions"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a list of definitions, got {body:?}"))
        .iter()
        .map(|definition| {
            definition["ReportName"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a name, got {definition:?}"))
                .to_string()
        })
        .collect()
}

/// Every `NextToken` this store hands out while the whole collection is walked, in page
/// order: the token after page 0 first.
async fn issued_tokens(cur: &Cur) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut request = json!({});
    loop {
        let (status, body) = cur.describe(&request).await;
        assert_eq!(
            status, 200,
            "case walking the store: page {} got {body:?}",
            tokens.len()
        );
        match body["NextToken"].as_str() {
            Some(token) => {
                tokens.push(token.to_string());
                request = json!({ "NextToken": token });
            }
            None => return tokens,
        }
    }
}

/// The positions of `token`'s lower-case hex letters — the only digits a hex rendering can
/// be respelt at, since `0`-`9` have one spelling each.
fn letter_positions(token: &str) -> Vec<usize> {
    token
        .char_indices()
        .filter(|(_, digit)| digit.is_ascii_lowercase())
        .map(|(index, _)| index)
        .collect()
}

/// `token` with the letters at `respell_at` upper-cased and every other character left as
/// issued.
fn respelt_at(token: &str, respell_at: &[usize]) -> String {
    token
        .char_indices()
        .map(|(index, digit)| {
            if respell_at.contains(&index) {
                digit.to_ascii_uppercase()
            } else {
                digit
            }
        })
        .collect()
}

/// The spellings of `token`'s own bytes that this store's mint never writes: the fully
/// upper-cased rendering and the mixed-case ones, each with the case naming it.
fn respellings(token: &str) -> Vec<(String, String)> {
    let letters = letter_positions(token);
    // A 32-byte authenticator renders as 64 hex digits, so a token without a single letter
    // to respell is not a token this mint produces.
    assert!(
        !letters.is_empty(),
        "case {token:?}: expected an issued token to carry hex letters to respell"
    );
    let first = letters[..1].to_vec();
    let last = letters[letters.len() - 1..].to_vec();
    let alternating: Vec<usize> = letters
        .iter()
        .copied()
        .enumerate()
        .filter(|(ordinal, _)| ordinal % 2 == 0)
        .map(|(_, index)| index)
        .collect();
    vec![
        ("every hex digit upper-cased".to_string(), token.to_uppercase()),
        (
            "the first hex letter upper-cased".to_string(),
            respelt_at(token, &first),
        ),
        (
            "the last hex letter upper-cased".to_string(),
            respelt_at(token, &last),
        ),
        (
            "every other hex letter upper-cased".to_string(),
            respelt_at(token, &alternating),
        ),
    ]
}

#[tokio::test]
async fn a_respelling_of_an_issued_next_token_is_refused() {
    for stored_count in STORED_COUNTS {
        let cur = emulator_holding(stored_count);
        let names = seeded_names(stored_count);

        // The baseline refusal: a value this operation's own contract already classes as a
        // token it never issued. Every respelling must be answered with the very same
        // refusal, body included — a respelling is a value this mint never wrote, so there
        // is nothing to tell the two apart by.
        let (status, baseline) = cur.describe(&json!({ "NextToken": "zzz" })).await;
        assert_eq!(
            (status, error_code(&baseline)),
            REFUSED,
            "case {stored_count} stored, a value that is not hex at all: expected {REFUSED:?}, \
             got {status} {baseline:?}"
        );

        for (page_index, issued) in issued_tokens(&cur).await.into_iter().enumerate() {
            for (spelling_case, respelt) in respellings(&issued) {
                let case =
                    format!("{stored_count} stored, the token after page {page_index}, {spelling_case}");
                // The respelling denotes the same bytes as the issued token, so what is
                // under test is the rendering and not a different value.
                assert_ne!(
                    respelt, issued,
                    "case {case:?}: expected a spelling the mint does not write, got the issued one"
                );
                assert_eq!(
                    hex::decode(&respelt).ok(),
                    hex::decode(&issued).ok(),
                    "case {case:?}: expected the issued token's own bytes, got {respelt:?}"
                );

                let (status, body) = cur.describe(&json!({ "NextToken": &respelt })).await;
                assert_eq!(
                    (status, error_code(&body)),
                    REFUSED,
                    "case {case:?}: token {respelt:?} expected {REFUSED:?}, got {status} {body:?}"
                );
                assert_eq!(
                    body, baseline,
                    "case {case:?}: expected the same refusal as a value that is not hex at all, \
                     got {body:?}"
                );
                assert!(
                    body["ReportDefinitions"].is_null(),
                    "case {case:?}: a refused page request reports no definitions, got {body:?}"
                );

                // The refusal leaves the walk where it was: the token in the spelling this
                // store wrote still answers the page it names.
                let (status, resumed) = cur.describe(&json!({ "NextToken": &issued })).await;
                let expected: Vec<String> = names
                    .iter()
                    .skip((page_index + 1) * PAGE_SIZE)
                    .take(PAGE_SIZE)
                    .cloned()
                    .collect();
                assert_eq!(
                    (status, page_names(&resumed, &case)),
                    (200, expected),
                    "case {case:?}: expected the issued spelling to answer its page, \
                     got {status} {resumed:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_spelling_this_store_writes_walks_the_whole_collection() {
    // Refusing every other spelling of a minted token's bytes still leaves the walk
    // walkable to its end, token by token, in the spelling the store handed back.
    for stored_count in STORED_COUNTS {
        let case = format!("{stored_count} stored");
        let cur = emulator_holding(stored_count);
        let names = seeded_names(stored_count);

        let mut seen: Vec<String> = Vec::new();
        let mut request = json!({});
        loop {
            let (status, body) = cur.describe(&request).await;
            assert_eq!(status, 200, "case {case:?}: got {body:?}");
            seen.extend(page_names(&body, &case));
            let Some(token) = body["NextToken"].as_str() else {
                break;
            };
            // Every digit of an issued token is one the mint writes: lower-case hex, which
            // is what makes a respelling detectable as a value it never wrote.
            assert!(
                token
                    .chars()
                    .all(|digit| digit.is_ascii_digit() || digit.is_ascii_lowercase()),
                "case {case:?}: expected a lower-case hex token, got {token:?}"
            );
            request = json!({ "NextToken": token });
        }

        assert_eq!(
            seen, names,
            "case {case:?}: expected every stored report once in creation order, got {seen:?}"
        );
    }
}
