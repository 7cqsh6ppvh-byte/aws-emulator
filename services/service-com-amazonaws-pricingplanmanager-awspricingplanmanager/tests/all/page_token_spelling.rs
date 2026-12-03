// SPDX-License-Identifier: CC0-1.0

//! The SPELLING half of `ListSubscriptions`' cursor rule.
//!
//! `subscription_refusal_surface` pins how a `nextToken` carrying something no page could
//! have issued is refused. This suite pins the other half of the same rule, which that
//! table does not reach: the set of tokens the service HONOURS is exactly the set its one
//! mint emits, so a token whose bytes are a resume point this service could name but whose
//! SPELLING the mint cannot produce is still a token this service did not issue — HTTP 400
//! `ValidationException` with `The nextToken provided is invalid.` — while the issued
//! spelling resumes the walk.
//!
//! The mint is hex of the resume ARN, which emits lower-case digits only, so the rows below
//! differ along which alphabetic hex digits of an issued token are re-spelt in upper case:
//! all of them, the first, the last, every other one, and all but the first. Each row's
//! bytes are asserted to decode to the SAME resume point as the issued token, so what is
//! being refused is the spelling and nothing else. The rule is carried over every token a
//! whole multi-page walk issues (HTTP) and over resume ARNs minted at differing sequences
//! and instants (the codec itself).
//!
//! The HTTP harness is `subscription_wire_form`'s, so this file adds no second copy of it.

use std::collections::BTreeSet;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pricingplanmanager_awspricingplanmanager::state::{
    decode_page_token, encode_page_token, mint_subscription_arn, parse_date_time, LIST_PAGE_SIZE,
};

use super::subscription_wire_form::{call, create, create_body, router};

/// One way of re-spelling an issued token: which of its alphabetic hex digits, by index
/// among them, are written in upper case.
struct Respelling {
    label: &'static str,
    select: fn(usize, usize) -> bool,
}

/// The re-spellings. Each one is a string the mint (`hex::encode`, lower-case digits only)
/// can never emit, and each carries the same bytes as the token it is derived from.
const RESPELLINGS: &[Respelling] = &[
    Respelling {
        label: "every alphabetic hex digit upper-cased",
        select: |_, _| true,
    },
    Respelling {
        label: "the first alphabetic hex digit upper-cased",
        select: |index, _| index == 0,
    },
    Respelling {
        label: "the last alphabetic hex digit upper-cased",
        select: |index, total| index + 1 == total,
    },
    Respelling {
        label: "every other alphabetic hex digit upper-cased",
        select: |index, _| index % 2 == 0,
    },
    Respelling {
        label: "all but the first alphabetic hex digit upper-cased",
        select: |index, _| index > 0,
    },
];

/// `token` with the alphabetic hex digits `select` admits written in upper case.
fn respell(token: &str, select: fn(usize, usize) -> bool) -> String {
    let total = token.chars().filter(char::is_ascii_alphabetic).count();
    let mut index = 0;
    token
        .chars()
        .map(|digit| {
            if digit.is_ascii_alphabetic() {
                let position = index;
                index += 1;
                if select(position, total) {
                    return digit.to_ascii_uppercase();
                }
            }
            digit
        })
        .collect()
}

/// Assert `token` is refused with the service's fixed sentence for a cursor it did not
/// issue.
async fn assert_refused(router: &MultiServiceRouter, case: &str, token: &str) {
    let refused = call(router, "ListSubscriptions", json!({"nextToken": token}), None).await;
    assert_eq!(
        refused.status, 400,
        "case {case}: a nextToken spelling this service cannot mint must be refused 400, \
         got {} {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_code.as_deref(),
        Some("ValidationException"),
        "case {case}: unexpected error code for {:?}",
        refused.body
    );
    assert_eq!(
        refused.message(case),
        "The nextToken provided is invalid.",
        "case {case}: unexpected message for {:?}",
        refused.body
    );
}

/// Every token a multi-page walk issues is honoured in the spelling it was issued in and in
/// no other, and the refusals are inert: the walk still reports every stored subscription
/// exactly once.
#[tokio::test]
async fn a_respelt_cursor_is_refused_on_every_page_of_a_walk() {
    let router = router();
    // Two full pages and one row over, so the walk issues more than one cursor.
    let store_size = 2 * LIST_PAGE_SIZE + 1;
    for index in 0..store_size {
        let mut body = create_body("CloudFront", "PRO", 2, None, Some("IMMEDIATE"));
        body["clientToken"] = json!(format!("page-token-spelling-{index}"));
        create(&router, body).await;
    }

    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut cursors = 0usize;
    let mut next: Option<String> = None;
    loop {
        let page = match next {
            None => call(&router, "ListSubscriptions", json!({}), None).await,
            Some(ref token) => {
                call(&router, "ListSubscriptions", json!({"nextToken": token}), None).await
            }
        };
        let case = format!("page {cursors}");
        assert_eq!(
            page.status, 200,
            "case {case}: the issued spelling must be accepted, got {} {:?}",
            page.status, page.body
        );
        let summaries = page.body["subscriptionSummaries"]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {case}: subscriptionSummaries is required, got {:?}", page.body)
            })
            .clone();
        for summary in &summaries {
            let arn = summary["arn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: a summary without an arn: {summary:?}"))
                .to_string();
            assert!(
                seen.insert(arn.clone()),
                "case {case}: a paged walk reports each subscription once, got {arn} again"
            );
        }

        let Some(issued) = page.opt_string("nextToken") else {
            break;
        };
        assert!(
            issued
                .chars()
                .all(|digit| digit.is_ascii_hexdigit() && !digit.is_ascii_uppercase()),
            "case {case}: the one mint emits lower-case hex only, got {issued:?}"
        );

        for respelling in RESPELLINGS {
            let case = format!("{case}, {}", respelling.label);
            let respelt = respell(&issued, respelling.select);
            assert_ne!(
                respelt, issued,
                "case {case}: the row must actually re-spell the issued token"
            );
            assert_eq!(
                hex::decode(&respelt).ok(),
                hex::decode(&issued).ok(),
                "case {case}: the row must differ from the issued token in spelling only"
            );
            assert_refused(&router, &case, &respelt).await;
        }

        cursors += 1;
        next = Some(issued);
    }

    assert!(
        cursors >= 2,
        "case \"walk\": a store of {store_size} over a {LIST_PAGE_SIZE}-row page must issue \
         more than one cursor, got {cursors}"
    );
    assert_eq!(
        seen.len(),
        store_size,
        "case \"walk\": every stored subscription must be reported, got {} of {store_size}",
        seen.len()
    );
}

/// The codec itself: the decoder's acceptance set is the encoder's output set and nothing
/// wider, over resume ARNs minted at differing sequences and instants.
#[test]
fn the_decoder_accepts_exactly_the_spelling_the_encoder_mints() {
    // (case, the sequence the ARN was minted at, the minting instant)
    let resume_points = [
        ("the first subscription of a store", 0, "1970-01-01T00:00:01Z"),
        ("a later subscription", 7, "2026-01-01T00:00:00Z"),
        ("a subscription minted at a sub-second offset", 1_234, "2026-12-02T19:44:51.250Z"),
        ("a store deep into its sequence", u64::MAX, "2038-01-19T03:14:07Z"),
    ];

    for (label, sequence, instant) in resume_points {
        let minted_at = parse_date_time(instant)
            .unwrap_or_else(|| panic!("case {label}: {instant} is an RFC 3339 instant"));
        let arn = mint_subscription_arn(sequence, minted_at);
        let issued = encode_page_token(&arn);
        assert_eq!(
            decode_page_token(&issued).as_deref(),
            Some(arn.as_str()),
            "case {label}: the issued spelling must decode back to the resume point"
        );

        for respelling in RESPELLINGS {
            let case = format!("{label}, {}", respelling.label);
            let respelt = respell(&issued, respelling.select);
            assert_ne!(
                respelt, issued,
                "case {case}: the row must actually re-spell the issued token"
            );
            assert_eq!(
                hex::decode(&respelt).ok(),
                hex::decode(&issued).ok(),
                "case {case}: the row must differ from the issued token in spelling only"
            );
            assert_eq!(
                decode_page_token(&respelt),
                None,
                "case {case}: a spelling the encoder cannot mint is not a token this \
                 service issued, got {:?}",
                decode_page_token(&respelt)
            );
        }
    }
}
