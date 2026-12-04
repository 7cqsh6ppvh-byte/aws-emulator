// SPDX-License-Identifier: CC0-1.0

//! The SPELLING half of this service's one pagination-token rule, driven
//! end-to-end over the wire (`awsJson1_0`) through every paginated read it
//! serves.
//!
//! The rule: a `nextToken` is an opaque cursor, so the only value a read
//! resumes at is one of its own list's tokens exactly as that list handed it
//! out; a string that carries the same cursor in a spelling this service never
//! writes was never issued, names no row to resume at, and is refused with HTTP
//! 400 `ValidationException` attributed to `nextToken` like any other value the
//! read did not issue.
//!
//! The table below spans that class along the two things a spelling of a token
//! can vary in without changing the cursor it carries — the case of the digits
//! the cursor is encoded in, and how the row it names is written — against every
//! paginated read of the service, each of which judges a token through the one
//! shared gate. Each case asserts the whole refusal body and, for the two halves
//! of the rule to stay joined, that the one spelling the read really minted
//! resumes exactly where its page stopped.

use serde_json::{json, Value};

use crate::cost_optimization_hub::{call, enrolled_router, monthly_period, ok};
// The rule's two halves are driven against the same state, through the same
// request builder, over the same paginated members, and assert the same refusal
// body, so this suite reaches for the harness the suite that pins WHICH list a
// token belongs to already has rather than keeping a second copy of it.
use crate::page_token_rule::{
    assert_refused, paged_router, request, respelled_row, rows, EFFICIENCY_ITEMS, ITEMS,
};

/// Which store a read is driven against: the enrolled caller's catalog, or the
/// organization whose enrollment records make the enrollment read page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fixture {
    Catalog,
    Organization,
}

/// One paginated read, with the request that makes it answer more than one row —
/// so a page size of one issues a token whose spelling a case can vary.
struct Read {
    operation: &'static str,
    items: &'static str,
    base: Value,
    fixture: Fixture,
}

/// Every paginated read this service serves: the three that page over records
/// and groups of records, and the one that pages over the groups of a time
/// series.
fn reads() -> Vec<Read> {
    let (start, end) = monthly_period(2, 2);
    vec![
        Read {
            operation: "ListRecommendations",
            items: ITEMS,
            base: json!({"includeAllRecommendations": true}),
            fixture: Fixture::Catalog,
        },
        Read {
            operation: "ListRecommendationSummaries",
            items: ITEMS,
            base: json!({"groupBy": "ResourceType"}),
            fixture: Fixture::Catalog,
        },
        Read {
            operation: "ListEfficiencyMetrics",
            items: EFFICIENCY_ITEMS,
            base: json!({
                "granularity": "Monthly",
                "timePeriod": {"start": start, "end": end},
                "groupBy": "ResourceType",
            }),
            fixture: Fixture::Catalog,
        },
        Read {
            operation: "ListEnrollmentStatuses",
            items: ITEMS,
            base: json!({"includeOrganizationInfo": true}),
            fixture: Fixture::Organization,
        },
    ]
}

/// One spelling case: how it rewrites a token the read really issued, and
/// whether the rewriting leaves the cursor's bytes untouched.
struct Spelling {
    form: &'static str,
    spell: fn(&str) -> String,
    /// True when the case only re-spells the encoding, so the value carries
    /// byte for byte the cursor the issued token carries — which is what makes
    /// it a spelling the service never minted rather than a different cursor.
    same_bytes: bool,
}

/// The first letter of `token` in upper case: the smallest difference from the
/// issued spelling there is.
fn first_letter_upper_cased(token: &str) -> String {
    let mut raised = false;
    token
        .chars()
        .map(|digit| {
            if !raised && digit.is_ascii_alphabetic() {
                raised = true;
                digit.to_ascii_uppercase()
            } else {
                digit
            }
        })
        .collect()
}

/// Every other letter of `token` in upper case: a spelling mixing both cases.
fn alternate_letters_upper_cased(token: &str) -> String {
    let mut seen = 0_usize;
    token
        .chars()
        .map(|digit| {
            if digit.is_ascii_alphabetic() {
                seen += 1;
                if seen % 2 == 1 {
                    return digit.to_ascii_uppercase();
                }
            }
            digit
        })
        .collect()
}

/// The spellings of a cursor this service never writes: the case of the digits
/// its encoding is carried in (raised throughout, in one digit, and in every
/// other one), and the row it names written with a redundant leading zero or an
/// explicit sign.
fn spellings() -> Vec<Spelling> {
    vec![
        Spelling {
            form: "its every hex digit upper-cased",
            spell: |token| token.to_uppercase(),
            same_bytes: true,
        },
        Spelling {
            form: "its first hex letter upper-cased",
            spell: first_letter_upper_cased,
            same_bytes: true,
        },
        Spelling {
            form: "its every other hex letter upper-cased",
            spell: alternate_letters_upper_cased,
            same_bytes: true,
        },
        Spelling {
            form: "the row it names written with a leading zero",
            spell: |token| respelled_row(token, |row| format!("0{row}")),
            same_bytes: false,
        },
        Spelling {
            form: "the row it names written with a plus sign",
            spell: |token| respelled_row(token, |row| format!("+{row}")),
            same_bytes: false,
        },
    ]
}

/// A spelling of a token no page of this service ever wrote is a token the read
/// did not issue, whichever paginated read it is presented to: it is refused
/// with the one refusal body and not served as a page, while the one spelling
/// the read really minted resumes where its page stopped.
#[tokio::test]
async fn a_spelling_of_a_cursor_this_service_never_minted_is_refused_by_every_paginated_read() {
    let catalog = enrolled_router().await;
    let organization = paged_router();

    for read in reads() {
        let router = match read.fixture {
            Fixture::Catalog => &catalog,
            Fixture::Organization => &organization,
        };
        let operation = read.operation;

        let whole = rows(&ok(router, operation, &read.base).await, read.items);
        assert!(
            whole.len() > 1,
            "case {operation}: expected more than one row to page over, got {whole:?}"
        );

        // A token this read genuinely issued, so every case below differs from
        // an accepted value in its spelling alone.
        let minted = ok(router, operation, &request(&read.base, Some(1), None)).await;
        let issued = minted["nextToken"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {operation}: expected a token after a page of one row, got {minted}")
            })
            .to_string();
        assert_eq!(
            issued,
            issued.to_lowercase(),
            "case {operation}: expected the issued token in the one spelling this service \
             writes, got {issued:?}"
        );
        assert!(
            issued.chars().any(|digit| digit.is_ascii_alphabetic()),
            "case {operation}: expected the issued token to carry a letter whose case a case \
             below can raise, got {issued:?}"
        );

        for spelling in spellings() {
            let case = format!("{operation} given {}", spelling.form);
            let variant = (spelling.spell)(&issued);
            assert_ne!(
                variant, issued,
                "case {case:?}: expected a spelling other than the issued token, got {variant:?}"
            );
            if spelling.same_bytes {
                assert_eq!(
                    hex::decode(&variant).ok(),
                    hex::decode(&issued).ok(),
                    "case {case:?}: expected the case variant to carry the issued cursor's \
                     bytes, got {variant:?}"
                );
            }

            let (status, payload) =
                call(router, operation, &request(&read.base, None, Some(&variant))).await;
            assert_refused(&case, operation, status, &payload);
            assert!(
                payload[read.items].is_null(),
                "case {case:?}: expected a refusal rather than a page of rows, got {payload}"
            );
        }

        // The complement, from the same table: the one spelling this read handed
        // out resumes at the row its page stopped at, so what refuses the cases
        // above is their spelling and nothing else.
        let resumed = rows(
            &ok(router, operation, &request(&read.base, None, Some(&issued))).await,
            read.items,
        );
        assert_eq!(
            resumed,
            whole[1..].to_vec(),
            "case {operation} given the token it issued: expected the rows from the second on \
             ({:?}), got {resumed:?}",
            &whole[1..]
        );
    }
}
