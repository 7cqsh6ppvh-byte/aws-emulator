// SPDX-License-Identifier: CC0-1.0

//! Which billing views `ListSourceViewsForBillingView` reports a view as drawing
//! its data from, end to end over the awsJson1_0 wire.
//!
//! One rule: a view the service maintains on the account's behalf — every
//! `BillingViewType` but `CUSTOM` — draws its data from ITSELF, so this read
//! answers 200 with a list naming that view's own ARN, while a view a CALLER
//! created is reported with exactly the sources persisted on it. A managed view
//! is therefore neither refused for the kind of view it is nor answered with an
//! empty list, which the modeled output admits no answer of. Only an ARN no view
//! is stored under is refused (the modeled `ResourceNotFoundException`).
//!
//! Source for the type catalogue: `smithy_query(query="shape",
//! shape="BillingViewType")` — `["PRIMARY", "BILLING_GROUP", "CUSTOM",
//! "BILLING_TRANSFER", "BILLING_TRANSFER_SHOWBACK"]`, which the crate exposes as
//! `ops::types::BILLING_VIEW_TYPE_VALUES`; source for the output member:
//! `smithy_query(query="shape",
//! shape="BillingViewSourceViewsList,ListSourceViewsForBillingViewResponse")` —
//! `sourceViews` is `@required` and `@length(min:1,max:10)`, and `maxResults` is
//! `@range(min:1,max:100)`.
//!
//! The rows span what the rule generalises over: every managed
//! `BillingViewType` the model declares (not only the one an account starts
//! with), the account's own `PRIMARY` view that no test set up, how many sources
//! a caller-created record holds (one, two, the modeled maximum of ten), and what
//! the request asks for (no page size, the smallest and the largest the model
//! admits, and the `nextToken` of a walk the read itself offered).
//!
//! The harness (`call`, `error_code`, …) is the one `billing_views.rs` owns; the
//! create is `source_view_disassociation.rs`'s.

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::BILLING_VIEW_TYPE_VALUES;
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use crate::billing_views::{call, emulator_with_engine, error_code, ACCOUNT_ID, PRIMARY_ARN};
use crate::refusal_message_text::{set_view_type, stored_source_views};
use crate::source_view_disassociation::create_view;

/// A pattern-valid `BillingViewArn` for a source view with resource id `id`.
fn source_arn(id: &str) -> String {
    format!("arn:aws:billing::{ACCOUNT_ID}:billingview/{id}")
}

/// The page sizes the rows ask with: none at all, and both bounds of the
/// modeled `maxResults` range (1..100).
const PAGE_SIZES: [Option<u64>; 3] = [None, Some(1), Some(100)];

/// More pages than the longest walk this read can serve: a view draws from at
/// most ten views (`BillingViewSourceViewsList` `@length` max) and the smallest
/// page carries one, so a walk that has not ended by here is not ending.
const PAGE_BUDGET: usize = 12;

/// Every `BillingViewType` the model declares except `CUSTOM` — the views the
/// service maintains on the account's behalf.
pub(crate) fn managed_types() -> Vec<&'static str> {
    let managed: Vec<&'static str> = BILLING_VIEW_TYPE_VALUES
        .iter()
        .copied()
        .filter(|view_type| *view_type != "CUSTOM")
        .collect();
    assert!(
        managed.len() > 1,
        "case \"model types\": expected several managed types, got {managed:?}"
    );
    managed
}

/// The request body that asks for `arn`'s source views with `page_size` and,
/// when the walk is being resumed, `token`.
fn request_for(arn: &str, page_size: Option<u64>, token: Option<&str>) -> Value {
    let mut request = json!({ "arn": arn });
    if let Some(size) = page_size {
        request["maxResults"] = json!(size);
    }
    if let Some(token) = token {
        request["nextToken"] = json!(token);
    }
    request
}

/// One served page: the source views it carries and the `nextToken` it offers.
async fn page_of(
    router: &MultiServiceRouter,
    case: &str,
    request: &Value,
) -> (Vec<String>, Option<String>) {
    let (status, page) = call(router, "ListSourceViewsForBillingView", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200, got {status} {page:?}"
    );
    let entries: Vec<String> = page
        .get("sourceViews")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: sourceViews is a list, got {page:?}"))
        .iter()
        .map(|entry| entry.as_str().unwrap_or_default().to_string())
        .collect();
    assert!(
        !entries.is_empty(),
        "case {case:?}: the modeled sourceViews admits no empty answer, got {page:?}"
    );
    let token = page
        .get("nextToken")
        .filter(|token| !token.is_null())
        .map(|token| token.as_str().unwrap_or_default().to_string());
    (entries, token)
}

/// Every source view the read reports for `arn` at `page_size`, following the
/// `nextToken`s it offers until the walk ends.
async fn walked(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
    page_size: Option<u64>,
) -> Vec<String> {
    let mut collected: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..PAGE_BUDGET {
        let request = request_for(arn, page_size, token.as_deref());
        let (page, next) = page_of(router, case, &request).await;
        collected.extend(page);
        match next {
            Some(next) => token = Some(next),
            None => return collected,
        }
    }
    panic!("case {case:?}: the walk never ended, collected {collected:?}")
}

#[tokio::test]
async fn a_managed_view_is_reported_as_drawing_from_itself() {
    let (router, engine) = emulator_with_engine();

    // The account's own PRIMARY view, which no test set up, and one record per
    // other managed type the model declares. No modelled operation mints a
    // managed view, so those records are created the way the service creates a
    // view and then shaped into the state the service would hold one in: the
    // type it maintains, and no persisted source of its own.
    let mut subjects: Vec<(String, String)> = vec![(
        "PRIMARY (the account's own)".to_string(),
        PRIMARY_ARN.to_string(),
    )];
    for (index, view_type) in managed_types().iter().enumerate() {
        let case = format!("a {view_type} view");
        let seed = vec![source_arn(&format!("mv-seed-{index}"))];
        let arn = create_view(&router, &engine, &case, &format!("mv-{index}"), &seed).await;
        clear_source_views(&engine, &arn);
        set_view_type(&engine, &arn, view_type);
        subjects.push((case, arn));
    }

    for (subject, arn) in &subjects {
        for page_size in PAGE_SIZES {
            let case = format!("{subject}, maxResults {page_size:?}");
            let request = request_for(arn, page_size, None);
            let (page, token) = page_of(&router, &case, &request).await;
            assert_eq!(
                page,
                vec![arn.clone()],
                "case {case:?}: expected the view's own ARN as its only source, got {page:?}"
            );
            // One entry fits any page the model admits, so the walk is over.
            assert!(
                token.is_none(),
                "case {case:?}: a complete page offers no nextToken, got {token:?}"
            );
            // The read is `@readonly`: the record keeps the (empty) list it
            // persists, so the ARN it answers with is derived, not written.
            assert!(
                stored_source_views(&engine, arn).is_empty(),
                "case {case:?}: a read persists no source, got {:?}",
                stored_source_views(&engine, arn)
            );
        }
    }
}

#[tokio::test]
async fn a_caller_created_view_is_reported_with_the_sources_it_persists() {
    let (router, engine) = emulator_with_engine();

    // How many sources a caller-created record holds: one (the modeled
    // `BillingViewSourceViewsList` minimum), two, and ten (its maximum).
    let ten: Vec<String> = (0..10).map(|i| source_arn(&format!("cv-{i}"))).collect();
    let holdings: Vec<(&str, Vec<String>)> = vec![
        ("holding one source view", vec![ten[0].clone()]),
        ("holding two source views", ten[..2].to_vec()),
        ("holding ten source views", ten.clone()),
    ];

    for (index, (holding, held)) in holdings.iter().enumerate() {
        let case = format!("a CUSTOM view {holding}");
        let arn = create_view(&router, &engine, &case, &format!("cv-{index}"), held).await;
        for page_size in PAGE_SIZES {
            let case = format!("{case}, maxResults {page_size:?}");
            // Every page size walks the same sequence: the sources the record
            // persists, in the order it stores them, each reported once.
            let collected = walked(&router, &case, &arn, page_size).await;
            assert_eq!(
                collected, *held,
                "case {case:?}: expected the persisted sources in stored order, got \
                 {collected:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_view_type_decides_whose_sources_are_reported() {
    let (router, engine) = emulator_with_engine();
    let held: Vec<String> = (0..3).map(|i| source_arn(&format!("flip-{i}"))).collect();
    let arn = create_view(&router, &engine, "flipping types", "flip-view", &held).await;

    // One record, one persisted list: while the view is the caller's, the read
    // reports that list; while it is one the service maintains, it reports the
    // view itself — and the persisted list is never touched either way, so
    // flipping back reports it again.
    for view_type in managed_types() {
        let case = format!("flipped to {view_type}");
        let collected = walked(&router, &format!("{case}, while CUSTOM"), &arn, None).await;
        assert_eq!(
            collected, held,
            "case {case:?}: expected the persisted sources while CUSTOM, got {collected:?}"
        );

        set_view_type(&engine, &arn, view_type);
        let collected = walked(&router, &case, &arn, None).await;
        assert_eq!(
            collected,
            vec![arn.clone()],
            "case {case:?}: expected the view's own ARN once it is managed, got {collected:?}"
        );
        assert_eq!(
            stored_source_views(&engine, &arn),
            held,
            "case {case:?}: the read leaves the persisted list alone"
        );

        set_view_type(&engine, &arn, "CUSTOM");
        let collected = walked(&router, &format!("{case}, back to CUSTOM"), &arn, None).await;
        assert_eq!(
            collected, held,
            "case {case:?}: expected the persisted sources once it is CUSTOM again, got \
             {collected:?}"
        );
    }
}

#[tokio::test]
async fn an_arn_no_view_is_stored_under_is_still_the_only_refusal() {
    let (router, engine) = emulator_with_engine();
    let held = vec![source_arn("absent-probe")];
    let arn = create_view(&router, &engine, "absent probe", "absent-probe-view", &held).await;
    set_view_type(&engine, &arn, managed_types()[0]);

    // The stored managed view is served; the ARN beside it, which no view is
    // stored under, is the modeled 404 — the distinction the read still draws.
    let (page, _) = page_of(
        &router,
        "a stored managed view",
        &request_for(&arn, None, None),
    )
    .await;
    assert_eq!(
        page,
        vec![arn.clone()],
        "case \"a stored managed view\": expected the view's own ARN, got {page:?}"
    );

    let absent = source_arn("never-created");
    let (status, body) = call(
        &router,
        "ListSourceViewsForBillingView",
        &json!({ "arn": absent }),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (404, "ResourceNotFoundException"),
        "case \"an arn no view is stored under\": expected 404 ResourceNotFoundException, \
         got {status} {body:?}"
    );
}

/// Empty the stored view's source list — the state the service holds a view it
/// maintains in, which no writer of the list may produce for a caller's view
/// (`crate::source_view_minimum`).
fn clear_source_views(engine: &Arc<engine::InMemoryEngine>, arn: &str) {
    let state = engine
        .state::<service_com_amazonaws_billing_awsbilling::ComAmazonawsBillingAwsbillingState>();
    let mut state = state.lock();
    state
        .billing_views
        .get_mut(arn)
        .expect("the harness created this view")
        .source_views
        .clear();
}
