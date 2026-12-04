// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SPELLING of the `NextToken` envelope on every paginated
//! listing of this service: `ListGateways`, `ListHypervisors` and `ListVirtualMachines`.
//!
//! Every case drives a real `POST /` awsJson1_0 request through the `MultiServiceRouter`
//! — the harness of `gateway_lifecycle` — so what is asserted is the wire behaviour.
//!
//! The rule under test: a listing resumes a `NextToken` only when the token is BYTE FOR
//! BYTE the string a page of that listing handed out, so a re-spelling of an issued token
//! — one that carries the same payload written with characters the mint does not emit — is
//! a string this service never issued and is refused with HTTP 400 `ValidationException`,
//! never served as a page. It is the envelope half of the provenance rule the sibling
//! `page_token_provenance` suite pins for the boundary INSIDE the token, where a re-spelling
//! of a minted id is likewise not an id this service minted.
//!
//! The table spans that class rather than one forged string: all three listings, the
//! filtered listing as well as the unfiltered ones, and several re-spellings of the token
//! each one really issued (every digit re-cased, alternating digits, a single digit) —
//! each asserted to carry the very payload of the issued token, so what the refusal turns
//! on is the spelling and nothing else. The issued token itself is replayed in every case
//! as the control, and must still resume.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_backupgateway_backuponpremises_v20210101 as backup_gateway;

use backup_gateway::state::PAGE_TOKEN_INVALID_MESSAGE;

use crate::gateway_lifecycle::{build_engine, build_router, REGION};
use crate::page_token_provenance::{list, listed_arns, seed, Listing, LISTINGS};

/// `token` with the first character the mint writes as a letter re-cased, or the token
/// unchanged when it carries no letter at all.
fn upper_case_one_digit(token: &str, from_the_end: bool) -> String {
    let letters: Vec<usize> = token
        .char_indices()
        .filter(|(_, c)| c.is_ascii_alphabetic())
        .map(|(index, _)| index)
        .collect();
    let at = if from_the_end {
        letters.last().copied()
    } else {
        letters.first().copied()
    };
    let Some(at) = at else {
        return token.to_string();
    };
    token
        .char_indices()
        .map(|(index, c)| {
            if index == at {
                c.to_ascii_uppercase()
            } else {
                c
            }
        })
        .collect()
}

/// Re-spellings of `issued`: strings carrying the SAME payload written with hex digits the
/// mint never emits, `hex::encode` rendering a byte in lower case only.
///
/// Rows differ along HOW MUCH of the token is re-cased — all of it, every other digit, one
/// digit at either end — which is what the rule generalises over: the token is the mint's
/// own rendering or it is not. Each row is checked below to decode to the issued token's
/// bytes, so a row that merely garbled the token cannot pass for a re-spelling.
fn respellings(issued: &str) -> Vec<(String, String)> {
    let mut rows = vec![
        ("every digit upper-cased".to_string(), issued.to_uppercase()),
        (
            "every other digit upper-cased".to_string(),
            issued
                .char_indices()
                .map(|(index, c)| {
                    if index % 2 == 0 {
                        c.to_ascii_uppercase()
                    } else {
                        c
                    }
                })
                .collect(),
        ),
        (
            "the leading letter digit upper-cased".to_string(),
            upper_case_one_digit(issued, false),
        ),
        (
            "the trailing letter digit upper-cased".to_string(),
            upper_case_one_digit(issued, true),
        ),
    ];
    // A row equal to the issued token is no re-spelling: it would assert the opposite.
    rows.retain(|(_, respelt)| respelt != issued);
    rows
}

/// Assert that every re-spelling of `issued` is refused by `listing`, and that `issued`
/// itself still resumes after its boundary and hands back exactly `expected`.
///
/// `body` is the request the listing is driven with beside its token — the filters a
/// filtered listing carries — so one rule is asserted over the filtered and the unfiltered
/// listings alike.
async fn assert_only_the_issued_spelling_resumes(
    router: &MultiServiceRouter,
    listing: &Listing,
    body: &serde_json::Value,
    issued: &str,
    expected: &[String],
) {
    let rows = respellings(issued);
    assert!(
        !rows.is_empty(),
        "case {}: an issued token must admit a re-spelling for this rule to mean \
         anything, got {issued:?}",
        listing.operation
    );

    for (case, respelt) in rows {
        assert_ne!(
            respelt, issued,
            "case {} / {case}: a re-spelling must differ from the issued token",
            listing.operation
        );
        assert_eq!(
            hex::decode(&respelt).ok(),
            hex::decode(issued).ok(),
            "case {} / {case}: a re-spelling must carry the issued token's payload, so \
             only its spelling differs ({respelt:?} vs {issued:?})",
            listing.operation
        );

        let mut request = body.clone();
        request["NextToken"] = json!(respelt);
        let refused = list(router, REGION, listing, &request).await;
        assert_eq!(
            (refused.status, refused.code.as_deref()),
            (400, Some("ValidationException")),
            "case {} / {case}: a token spelling this service never issued must be refused \
             with 400 ValidationException, got {} {:?}",
            listing.operation,
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.str_at("/Message"),
            Some(PAGE_TOKEN_INVALID_MESSAGE),
            "case {} / {case}: the refusal must state the pagination-token sentence, got \
             {:?}",
            listing.operation,
            refused.body
        );
        let served = listed_arns(&refused, listing);
        assert!(
            served.is_empty(),
            "case {} / {case}: a refused listing must serve no records — least of all page \
             one — got {served:?}",
            listing.operation
        );
        assert_eq!(
            refused.next_token(),
            None,
            "case {} / {case}: a refused listing must promise no successor, got {:?}",
            listing.operation,
            refused.body
        );
    }

    // The control: the spelling this listing really handed out still resumes, so the
    // refusals above are about the spelling and not about the listing.
    let mut request = body.clone();
    request["NextToken"] = json!(issued);
    let resumed = list(router, REGION, listing, &request).await;
    assert_eq!(
        (resumed.status, listed_arns(&resumed, listing)),
        (200, expected.to_vec()),
        "case {}: the token this listing issued must resume after the boundary it encodes, \
         got {} {:?}",
        listing.operation,
        resumed.status,
        resumed.body
    );
}

/// A re-spelling of the `NextToken` an unfiltered listing issued is refused on every
/// listing of this service, while the issued spelling resumes.
#[tokio::test]
async fn a_respelling_of_an_issued_page_token_is_refused() {
    let engine = build_engine();
    let router = build_router(&engine);
    let seeded = seed(&engine, &router, REGION, 2).await;

    for listing in LISTINGS {
        let mut records = seeded.of(&listing).to_vec();
        records.sort();
        assert!(
            records.len() >= 2,
            "case {}: the seed must store at least two records for a token to mean \
             anything, got {records:?}",
            listing.operation
        );

        let body = json!({ "MaxResults": 1 });
        let page_one = list(&router, REGION, &listing, &body).await;
        assert_eq!(
            (page_one.status, listed_arns(&page_one, &listing)),
            (200, vec![records[0].clone()]),
            "case {}: page one must hold the first record in ARN order, got {} {:?}",
            listing.operation,
            page_one.status,
            page_one.body
        );
        let issued = page_one.next_token().unwrap_or_else(|| {
            panic!(
                "case {}: a truncated page must carry a NextToken, got {:?}",
                listing.operation, page_one.body
            )
        });
        assert!(
            issued.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "case {}: the token this service mints is lower-case hex, got {issued:?}",
            listing.operation
        );

        assert_only_the_issued_spelling_resumes(
            &router,
            &listing,
            &body,
            &issued,
            &records[1..2],
        )
        .await;
    }
}

/// The same rule on the listing that takes a FILTER: a token minted under a filter resumes
/// that filtered listing only in the spelling it was minted in, the filters being encoded
/// inside the very envelope whose spelling is at stake.
#[tokio::test]
async fn a_respelling_of_a_filtered_listings_token_is_refused() {
    let engine = build_engine();
    let router = build_router(&engine);
    let seeded = seed(&engine, &router, REGION, 2).await;
    let listing = LISTINGS[2];
    let hypervisor = seeded
        .hypervisors
        .first()
        .expect("the seed imported a hypervisor")
        .clone();
    let mut machines = seeded.machines.clone();
    machines.sort();

    let body = json!({ "MaxResults": 1, "HypervisorArn": hypervisor });
    let page_one = list(&router, REGION, &listing, &body).await;
    assert_eq!(
        (page_one.status, listed_arns(&page_one, &listing)),
        (200, vec![machines[0].clone()]),
        "case filtered page one: the first machine of the hypervisor must be served, got \
         {} {:?}",
        page_one.status,
        page_one.body
    );
    let issued = page_one.next_token().unwrap_or_else(|| {
        panic!(
            "case filtered page one: a truncated page must carry a NextToken, got {:?}",
            page_one.body
        )
    });

    assert_only_the_issued_spelling_resumes(&router, &listing, &body, &issued, &machines[1..2])
        .await;
}
