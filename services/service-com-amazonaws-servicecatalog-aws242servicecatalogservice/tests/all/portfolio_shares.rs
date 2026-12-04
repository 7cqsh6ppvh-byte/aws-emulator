// SPDX-License-Identifier: CC0-1.0

//! Portfolio SHARES: the offer, the acceptance, and what the list of accepted shares
//! reports.
//!
//! The rule under test: a portfolio share is one OFFER of one portfolio to one recipient
//! account; `ListAcceptedPortfolioShares` reports exactly those stored portfolios the
//! calling account holds an ACCEPTED share of, under the `PortfolioShareType` the stored
//! share reads as, and pages over them the way every other paged list of this service
//! does. Owning a portfolio is not holding a share of it, and an offer nobody accepted is
//! not an accepted share.
//!
//! Every row is one portfolio in a different share state, so the suite spans the class
//! rather than the one shape of request a client happens to send.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::harness::{call, create_portfolio, emulator, error_code, message, ACCOUNT_ID};

/// An account id that is NOT the one this emulator presents — a recipient a share can be
/// addressed to and that no request of this emulator ever speaks for. It satisfies the
/// modelled `AccountId` pattern `^[0-9]{12}$`
/// (`smithy_query query="operation" operation="CreatePortfolioShare"`).
const OTHER_ACCOUNT_ID: &str = "123456789012";

/// The `PortfolioShareType` values the model declares
/// (`smithy_query query="shape" shape="PortfolioShareType"`): `AWS_ORGANIZATIONS`,
/// `AWS_SERVICECATALOG` and `IMPORTED`.
const SHARE_TYPES: [&str; 3] = ["AWS_ORGANIZATIONS", "AWS_SERVICECATALOG", "IMPORTED"];

/// Share `portfolio_id` with `account_id` and answer the response, so a case can assert
/// what the share answered as well as what it stored.
async fn share_portfolio(
    router: &smithy_server_runtime::MultiServiceRouter,
    portfolio_id: &str,
    account_id: &str,
) -> (u16, Value) {
    call(
        router,
        "CreatePortfolioShare",
        &json!({"PortfolioId": portfolio_id, "AccountId": account_id}),
    )
    .await
}

/// Accept the share of `portfolio_id` this account holds, under `share_type` when a case
/// names one.
async fn accept_share(
    router: &smithy_server_runtime::MultiServiceRouter,
    portfolio_id: &str,
    share_type: Option<&str>,
) -> (u16, Value) {
    let mut request = json!({"PortfolioId": portfolio_id});
    if let Some(share_type) = share_type {
        request["PortfolioShareType"] = json!(share_type);
    }
    call(router, "AcceptPortfolioShare", &request).await
}

/// The portfolio ids `ListAcceptedPortfolioShares` reports for `share_type` (the default
/// when a case names none), read over every page.
async fn accepted_portfolio_ids(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    share_type: Option<&str>,
    page_size: Option<u32>,
) -> Vec<String> {
    let mut ids = Vec::new();
    let mut page_token: Option<String> = None;
    loop {
        let mut request = json!({});
        if let Some(share_type) = share_type {
            request["PortfolioShareType"] = json!(share_type);
        }
        if let Some(page_size) = page_size {
            request["PageSize"] = json!(page_size);
        }
        if let Some(token) = &page_token {
            request["PageToken"] = json!(token);
        }
        let (status, body) = call(router, "ListAcceptedPortfolioShares", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the accepted shares, got {status} with {body}"
        );
        let page = body["PortfolioDetails"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: no PortfolioDetails in {body}"));
        ids.extend(page.iter().map(|detail| {
            detail["Id"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a detail has no Id: {detail}"))
                .to_string()
        }));
        match body["NextPageToken"].as_str() {
            Some(token) => page_token = Some(token.to_string()),
            None => break,
        }
        assert!(
            ids.len() <= 50,
            "case {case:?}: the cursor must terminate, got {ids:?}"
        );
    }
    ids
}

/// RULE: only a portfolio this account holds an ACCEPTED share of is reported. A portfolio
/// it owns and never shared, an offer still outstanding, and an offer addressed to another
/// account are each not an accepted share of this account's.
#[tokio::test]
async fn only_an_accepted_share_of_this_account_is_reported() {
    let router = emulator();

    // Rows differ along the share state a portfolio is in: who it is offered to, and
    // whether this account accepted the offer.
    let rows: [(&str, Option<&str>, usize, bool); 5] = [
        ("owned and never shared", None, 0, false),
        ("offered to this account, outstanding", Some(ACCOUNT_ID), 0, false),
        ("offered to this account and accepted", Some(ACCOUNT_ID), 1, true),
        ("offered to this account and accepted twice", Some(ACCOUNT_ID), 2, true),
        ("offered to another account", Some(OTHER_ACCOUNT_ID), 0, false),
    ];

    let mut expected: BTreeSet<String> = BTreeSet::new();
    let mut seeded = Vec::new();
    for (index, (case, offered_to, accepts, reported)) in rows.into_iter().enumerate() {
        let portfolio_id =
            create_portfolio(&router, case, "acme", &[], &format!("tok-state-{index}")).await;
        if let Some(account_id) = offered_to {
            let (status, body) = share_portfolio(&router, &portfolio_id, account_id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the share to be made, got {status} with {body}"
            );
        }
        for accept in 0..accepts {
            let (status, body) = accept_share(&router, &portfolio_id, None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected acceptance {accept} to be served, got {status} with \
                 {body}"
            );
        }
        if reported {
            expected.insert(portfolio_id.clone());
        }
        seeded.push((case, portfolio_id, reported));
    }

    let reported: Vec<String> = accepted_portfolio_ids(&router, "every share state", None, None)
        .await;
    let reported_set: BTreeSet<String> = reported.iter().cloned().collect();
    assert_eq!(
        reported_set.len(),
        reported.len(),
        "a portfolio is reported once however many times its share was accepted, got {reported:?}"
    );
    for (case, portfolio_id, expected_reported) in &seeded {
        assert_eq!(
            reported_set.contains(portfolio_id),
            *expected_reported,
            "case {case:?}: expected {portfolio_id} reported = {expected_reported}, got \
             {reported_set:?}"
        );
    }

    // Every portfolio of the account is still in the catalog, accepted share or not: the
    // list of accepted shares narrows what it REPORTS and changes nothing.
    let (status, listed) = call(&router, "ListPortfolios", &json!({})).await;
    assert_eq!(
        status, 200,
        "expected the catalog's own portfolios, got {status} with {listed}"
    );
    assert_eq!(
        listed["PortfolioDetails"]
            .as_array()
            .map(|details| details.len()),
        Some(seeded.len()),
        "every created portfolio is still in the catalog, got {listed}"
    );
}

/// RULE: an accepted share is reported only under the `PortfolioShareType` the share was
/// MADE with. An account-to-account share reads as `IMPORTED`, which is also the default
/// when a request names no type; the other declared types name kinds of share this account
/// holds none of.
#[tokio::test]
async fn an_accepted_share_is_reported_under_the_type_it_was_made_with() {
    let router = emulator();
    let portfolio_id = create_portfolio(&router, "shared catalog", "acme", &[], "tok-type").await;
    let (status, body) = share_portfolio(&router, &portfolio_id, ACCOUNT_ID).await;
    assert_eq!(
        status, 200,
        "expected the share to be made, got {status} with {body}"
    );
    let (status, body) = accept_share(&router, &portfolio_id, None).await;
    assert_eq!(
        status, 200,
        "expected the share to be accepted, got {status} with {body}"
    );

    // Rows: every declared `PortfolioShareType`, plus the request that names none.
    let mut rows: Vec<(String, Option<&str>, bool)> = vec![(
        "no type, which is the default".to_string(),
        None,
        true,
    )];
    rows.extend(SHARE_TYPES.map(|share_type| {
        (
            format!("the {share_type} type"),
            Some(share_type),
            share_type == "IMPORTED",
        )
    }));

    for (case, share_type, reported) in rows {
        let ids = accepted_portfolio_ids(&router, &case, share_type, None).await;
        assert_eq!(
            ids.contains(&portfolio_id),
            reported,
            "case {case:?}: expected the account-to-account share reported = {reported}, got \
             {ids:?}"
        );
        if !reported {
            assert!(
                ids.is_empty(),
                "case {case:?}: this account holds no share of that kind, got {ids:?}"
            );
        }
    }
}

/// RULE: what the list reports for an accepted share is the portfolio's own stored record —
/// the same `PortfolioDetail` every other read of that portfolio reports.
#[tokio::test]
async fn an_accepted_share_reports_the_stored_portfolio_detail() {
    let router = emulator();
    let portfolio_id = create_portfolio(
        &router,
        "imported catalog",
        "acme-provider",
        &[("team", "platform")],
        "tok-detail",
    )
    .await;
    let (status, body) = share_portfolio(&router, &portfolio_id, ACCOUNT_ID).await;
    assert_eq!(
        status, 200,
        "expected the share to be made, got {status} with {body}"
    );
    assert!(
        body.get("PortfolioShareToken").is_none() || body["PortfolioShareToken"].is_null(),
        "an account-to-account share mints no PortfolioShareToken, got {body}"
    );
    let (status, body) = accept_share(&router, &portfolio_id, None).await;
    assert_eq!(
        status, 200,
        "expected the share to be accepted, got {status} with {body}"
    );

    let (status, listed) = call(&router, "ListAcceptedPortfolioShares", &json!({})).await;
    assert_eq!(
        status, 200,
        "expected the accepted shares, got {status} with {listed}"
    );
    let reported = &listed["PortfolioDetails"][0];
    let (status, described) = call(&router, "DescribePortfolio", &json!({"Id": portfolio_id})).await;
    assert_eq!(
        status, 200,
        "expected the portfolio read back, got {status} with {described}"
    );
    assert_eq!(
        reported, &described["PortfolioDetail"],
        "the accepted share reports the stored record: expected {}, got {reported}",
        described["PortfolioDetail"]
    );
}

/// RULE: the accepted shares are paged like every other paged list of this service — each
/// page holds at most `PageSize` records, the token resumes where the page stopped, the
/// last page carries none, and a token this service did not mint is a bad parameter.
#[tokio::test]
async fn the_accepted_shares_are_paged_by_the_requested_page_size() {
    let router = emulator();
    let mut accepted = BTreeSet::new();
    for seed in 0..5 {
        let case = format!("portfolio-{seed}");
        let portfolio_id = create_portfolio(&router, &case, "acme", &[], &case).await;
        let (status, body) = share_portfolio(&router, &portfolio_id, ACCOUNT_ID).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the share to be made, got {status} with {body}"
        );
        let (status, body) = accept_share(&router, &portfolio_id, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the share to be accepted, got {status} with {body}"
        );
        accepted.insert(portfolio_id);
    }

    // Rows: a page size smaller than the set, one that is exactly it, one larger, and the
    // published bounds of the modelled `PageSizeMax100` range `0..100` — 0 asks for no
    // caller-imposed bound.
    for page_size in [None, Some(0), Some(1), Some(2), Some(5), Some(6), Some(100)] {
        let case = format!("PageSize {page_size:?}");
        let walked = accepted_portfolio_ids(&router, &case, None, page_size).await;
        let walked_set: BTreeSet<String> = walked.iter().cloned().collect();
        assert_eq!(
            walked_set, accepted,
            "case {case:?}: every accepted share is reported exactly once over the pages, got \
             {walked:?}"
        );
        assert_eq!(
            walked.len(),
            accepted.len(),
            "case {case:?}: no page may repeat a record, got {walked:?}"
        );
    }

    // One page of 2 of the 5 stops with a cursor; the request that resumes at it answers
    // the records the first page did not.
    let (status, first) = call(
        &router,
        "ListAcceptedPortfolioShares",
        &json!({"PageSize": 2}),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the first page, got {status} with {first}"
    );
    assert_eq!(
        first["PortfolioDetails"].as_array().map(Vec::len),
        Some(2),
        "a PageSize of 2 bounds the page at 2, got {first}"
    );
    let token = first["NextPageToken"]
        .as_str()
        .unwrap_or_else(|| panic!("5 accepted shares do not fit one page of 2: {first}"))
        .to_string();
    let (status, second) = call(
        &router,
        "ListAcceptedPortfolioShares",
        &json!({"PageSize": 3, "PageToken": token}),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the resumed page, got {status} with {second}"
    );
    assert!(
        second["NextPageToken"].is_null(),
        "the last page carries no cursor, got {second}"
    );

    // Rows: values no page token of this service decodes to a key, and the empty token
    // that asks for the first page.
    let rows: [(&str, &str, bool); 5] = [
        ("the empty token", "", true),
        ("a token that is not hex", "not-a-token", false),
        ("hex of a value no id can be", "2a2a2a", false),
        ("an odd number of hex digits", "abc", false),
        ("hex of a key no map of this service holds", "6e6f742d6d696e652f", false),
    ];
    for (case, token, served) in rows {
        let (status, body) = call(
            &router,
            "ListAcceptedPortfolioShares",
            &json!({"PageToken": token}),
        )
        .await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the first page, got {status} with {body}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: a token this service did not mint is a bad parameter, got {status} \
             with {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidParametersException",
            "case {case:?}: unexpected error in {body}"
        );
    }

    // `PageSize` past the modelled `0..100` range is refused before the handler.
    let (status, body) = call(
        &router,
        "ListAcceptedPortfolioShares",
        &json!({"PageSize": 101}),
    )
    .await;
    assert_eq!(
        status, 400,
        "a PageSize past the modelled bound is refused, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "a PageSize past the modelled bound is a validation refusal, got {body}"
    );
}

/// RULE: an acceptance addresses an OFFER. A portfolio nothing stored offers this account
/// under the type the request names — an unknown id, a portfolio never shared, one offered
/// to another account, or the deprecated type, which is "not supported" — is refused with
/// the modelled not-found naming the portfolio the request addressed.
#[tokio::test]
async fn accepting_a_share_nothing_offers_this_account_is_refused() {
    let router = emulator();
    let never_shared = create_portfolio(&router, "never shared", "acme", &[], "tok-never").await;
    let shared_elsewhere =
        create_portfolio(&router, "shared elsewhere", "acme", &[], "tok-elsewhere").await;
    let (status, body) = share_portfolio(&router, &shared_elsewhere, OTHER_ACCOUNT_ID).await;
    assert_eq!(
        status, 200,
        "expected the share to another account to be made, got {status} with {body}"
    );
    let offered = create_portfolio(&router, "offered here", "acme", &[], "tok-offered").await;
    let (status, body) = share_portfolio(&router, &offered, ACCOUNT_ID).await;
    assert_eq!(
        status, 200,
        "expected the share to be made, got {status} with {body}"
    );

    // Rows differ along WHY no offer answers: the portfolio, and the share type named.
    let rows: [(&str, &str, Option<&str>); 6] = [
        ("an id nothing stored carries", "port-aaaaaaaaaaaaa", None),
        ("a portfolio never shared", never_shared.as_str(), None),
        (
            "a portfolio shared with another account",
            shared_elsewhere.as_str(),
            None,
        ),
        (
            "an offer of another kind",
            offered.as_str(),
            Some("AWS_ORGANIZATIONS"),
        ),
        (
            "the deprecated type on an offered portfolio",
            offered.as_str(),
            Some("AWS_SERVICECATALOG"),
        ),
        (
            "the deprecated type on an unshared portfolio",
            never_shared.as_str(),
            Some("AWS_SERVICECATALOG"),
        ),
    ];
    for (case, portfolio_id, share_type) in rows {
        let (status, body) = accept_share(&router, portfolio_id, share_type).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the modelled not-found, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: unexpected error in {body}"
        );
        assert_eq!(
            message(&body),
            format!("Portfolio {portfolio_id} not found."),
            "case {case:?}: the refusal names the portfolio the request addressed, got {body}"
        );
    }

    // None of the refusals accepted anything: the offer is still outstanding, so the list
    // of accepted shares is still empty.
    let ids = accepted_portfolio_ids(&router, "after the refusals", None, None).await;
    assert!(
        ids.is_empty(),
        "a refused acceptance stores nothing, got {ids:?}"
    );
}

/// RULE: a share is made to exactly ONE recipient the request names, of a portfolio that
/// exists; a share already offered to that recipient "will have no effect", acceptance
/// included; and a share to an organization node needs an Organizations access this
/// emulator holds none of.
#[tokio::test]
async fn a_share_is_made_to_one_named_recipient_of_a_stored_portfolio() {
    let router = emulator();
    let portfolio_id = create_portfolio(&router, "sharable", "acme", &[], "tok-share").await;

    // Rows differ along which recipient members the request carries.
    let rows: [(&str, Value, u16, &str); 4] = [
        (
            "neither recipient member",
            json!({"PortfolioId": portfolio_id}),
            400,
            "InvalidParametersException",
        ),
        (
            "both recipient members",
            json!({
                "PortfolioId": portfolio_id,
                "AccountId": ACCOUNT_ID,
                "OrganizationNode": {"Type": "ORGANIZATION", "Value": "o-aaaaaaaaaa"},
            }),
            400,
            "InvalidParametersException",
        ),
        (
            "an organization node",
            json!({
                "PortfolioId": portfolio_id,
                "OrganizationNode": {"Type": "ORGANIZATIONAL_UNIT", "Value": "ou-aaaa-aaaaaaaa"},
            }),
            400,
            "OperationNotSupportedException",
        ),
        (
            "an id nothing stored carries",
            json!({"PortfolioId": "port-aaaaaaaaaaaaa", "AccountId": ACCOUNT_ID}),
            400,
            "ResourceNotFoundException",
        ),
    ];
    for (case, request, status_wanted, code) in rows {
        let (status, body) = call(&router, "CreatePortfolioShare", &request).await;
        assert_eq!(
            status, status_wanted,
            "case {case:?}: expected {status_wanted}, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            code,
            "case {case:?}: unexpected error in {body}"
        );
    }

    // A share offered and accepted, then offered AGAIN: the repeat is served and has no
    // effect, so the acceptance it already carries survives it.
    let (status, body) = share_portfolio(&router, &portfolio_id, ACCOUNT_ID).await;
    assert_eq!(
        status, 200,
        "expected the share to be made, got {status} with {body}"
    );
    let (status, body) = accept_share(&router, &portfolio_id, None).await;
    assert_eq!(
        status, 200,
        "expected the share to be accepted, got {status} with {body}"
    );
    let (status, body) = share_portfolio(&router, &portfolio_id, ACCOUNT_ID).await;
    assert_eq!(
        status, 200,
        "a share that already exists is no error, got {status} with {body}"
    );
    let ids = accepted_portfolio_ids(&router, "after the repeated share", None, None).await;
    assert_eq!(
        ids,
        vec![portfolio_id.clone()],
        "the repeated share has no effect, so the acceptance stands, got {ids:?}"
    );
}
