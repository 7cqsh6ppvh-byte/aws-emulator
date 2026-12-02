// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH request starts a `DescribeReportDefinitions` walk.
//!
//! The rule under test: the first page is named by the `NextToken` member being ABSENT,
//! never by a value it carries — so every request that DOES carry one names a position,
//! and a value this store did not mint names no position and is refused with the
//! operation's 400 `ValidationException`, identically however little it carries. The
//! empty string is one such value: the modelled member is length 0..256 with pattern
//! `^[A-Za-z0-9_\.\-=]*$` (`smithy_query(operation="DescribeReportDefinitions")`), so the
//! boundary check passes it through, and a minted token is an authenticator followed by a
//! position, which no rendering of leaves empty.
//!
//! The rows span what the rule generalises over: how much the carried value holds (nothing
//! at all, one hex digit, one byte, a byte short of an authenticator, exactly an
//! authenticator's width, an authenticator's width plus a position), whether it is hex at
//! all, whether another store minted it, and how many reports the account holds (none, a
//! partial page, several pages).

use serde_json::{json, Value};

use crate::report_definition_lifecycle::{error_code, stored, Cur};

/// The width of the authenticator a minted token carries, from the shared page-token
/// module, so a value can be given a minted token's exact shape without this suite
/// restating the width.
const AUTHENTICATOR_BYTES: usize = ::service_common::page_tokens::AUTHENTICATOR_BYTES;

/// The status and error code a page request carrying a value this service did not mint is
/// answered with: `ValidationException` is this service's only client-input error, and 400
/// is its modelled status.
const REFUSED: (u16, &str) = (400, "ValidationException");

/// The page size every walk here is paged by: the model pins `MaxResults` to 5
/// (`smithy_query(operation="DescribeReportDefinitions")`: range 5..5), so it is the only
/// size this operation pages by.
const PAGE_SIZE: usize = 5;

/// How many reports the account holds in each row: none at all, fewer than one page, and
/// more than two pages.
const STORED_COUNTS: [usize; 3] = [0, 3, 11];

/// The names of `count` seeded reports, in creation order.
fn seeded_names(count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("presence-report-{index}"))
        .collect()
}

/// An emulator holding `count` report definitions, seeded directly because the
/// five-report cap is `PutReportDefinition`'s rule and paging is only interesting above
/// it.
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

/// The values a caller can put on `NextToken` that this store cannot have minted, each
/// with the case naming it. `elsewhere_minted` is a token another store issued for a
/// position this one also holds.
fn unminted_values(elsewhere_minted: String) -> Vec<(String, String)> {
    vec![
        (
            "the empty string, which the member's 0 length minimum admits".to_string(),
            String::new(),
        ),
        ("one hex digit".to_string(), "0".to_string()),
        ("one hex byte".to_string(), "00".to_string()),
        (
            "hex one byte short of an authenticator".to_string(),
            hex::encode(vec![0_u8; AUTHENTICATOR_BYTES - 1]),
        ),
        (
            "hex of exactly an authenticator's width, carrying no position".to_string(),
            hex::encode(vec![0_u8; AUTHENTICATOR_BYTES]),
        ),
        (
            "an authenticator a caller chose, over the first position".to_string(),
            hex::encode([vec![0_u8; AUTHENTICATOR_BYTES], b"0".to_vec()].concat()),
        ),
        (
            "in-pattern punctuation that is not hex".to_string(),
            "_.-=".to_string(),
        ),
        (
            "a token another store minted for a position this one holds".to_string(),
            elsewhere_minted,
        ),
    ]
}

#[tokio::test]
async fn a_present_next_token_this_store_did_not_mint_is_refused_however_little_it_carries() {
    for stored_count in STORED_COUNTS {
        // Another store holding the same reports: its tokens are authenticated under its
        // own secret, so they name no position here.
        let elsewhere = emulator_holding(11);
        let (status, body) = elsewhere.describe(&json!({})).await;
        assert_eq!(status, 200, "case another store's first page: got {body:?}");
        let elsewhere_minted = body["NextToken"]
            .as_str()
            .unwrap_or_else(|| panic!("case another store's first page: expected a token, got {body:?}"))
            .to_string();

        let cur = emulator_holding(stored_count);
        // The baseline: a value every one of this operation's own docs already classes as
        // a token it never issued. Every other unminted value must be answered with the
        // very same refusal, bodies included — the whole point is that one classification
        // covers them all.
        let (status, baseline) = cur.describe(&json!({ "NextToken": "zzz" })).await;
        assert_eq!(
            (status, error_code(&baseline)),
            REFUSED,
            "case {stored_count} stored, a value that is not hex at all: expected {REFUSED:?}, \
             got {status} {baseline:?}"
        );

        for (value_case, value) in unminted_values(elsewhere_minted) {
            let case = format!("{stored_count} stored, {value_case}");
            let (status, body) = cur.describe(&json!({ "NextToken": value })).await;
            assert_eq!(
                (status, error_code(&body)),
                REFUSED,
                "case {case:?}: value {value:?} expected {REFUSED:?}, got {status} {body:?}"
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

            // A refusal leaves the walk where it was: the next caller that asks for the
            // first page the way the operation names it still gets it.
            let (status, after) = cur.describe(&json!({})).await;
            assert_eq!(
                (status, page_names(&after, &case)),
                (200, seeded_names(stored_count.min(PAGE_SIZE))),
                "case {case:?}: expected the first page after a refusal, got {status} {after:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_absent_next_token_is_what_starts_the_walk() {
    for stored_count in STORED_COUNTS {
        let case = format!("{stored_count} stored");
        let cur = emulator_holding(stored_count);
        let names = seeded_names(stored_count);

        // Asking with no `NextToken` member at all is the first page, and asking again is
        // the same first page: nothing about the store changed.
        let (status, first) = cur.describe(&json!({})).await;
        assert_eq!(status, 200, "case {case:?}: got {first:?}");
        assert_eq!(
            page_names(&first, &case),
            names.iter().take(PAGE_SIZE).cloned().collect::<Vec<String>>(),
            "case {case:?}: expected the first page, got {first:?}"
        );
        let (status, again) = cur.describe(&json!({})).await;
        assert_eq!(
            (status, again),
            (200, first.clone()),
            "case {case:?}: expected the same first page twice"
        );

        // And a token this store DID mint resumes after that page, so refusing every
        // value it did not mint still leaves the walk walkable to its end.
        let mut seen = page_names(&first, &case);
        let mut token = first["NextToken"].as_str().map(str::to_string);
        while let Some(carried) = token {
            let (status, body) = cur.describe(&json!({ "NextToken": carried })).await;
            assert_eq!(status, 200, "case {case:?}: a minted token got {body:?}");
            seen.extend(page_names(&body, &case));
            token = body["NextToken"].as_str().map(str::to_string);
        }
        assert_eq!(
            seen, names,
            "case {case:?}: expected every stored report once in creation order, got {seen:?}"
        );
    }
}
