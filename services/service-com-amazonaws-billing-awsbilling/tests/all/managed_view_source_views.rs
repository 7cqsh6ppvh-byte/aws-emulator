// SPDX-License-Identifier: CC0-1.0

//! Whose source-view list `ListSourceViewsForBillingView` reports, end to end
//! over the awsJson1_0 wire.
//!
//! One rule: a billing view's source-view list is metadata of a view a CALLER
//! created, so this read serves it for a `CUSTOM` view only; a view of any other
//! `BillingViewType` is one the service maintains on the account's behalf, which
//! carries no such list, and naming one is refused with the modeled
//! `ValidationException` (400) — the answer this service's other source-view
//! operations give for the same target, and the only one the model admits, since
//! the `@required` output member `sourceViews` targets
//! `BillingViewSourceViewsList`, whose `@length` is `min: 1, max: 10`.
//!
//! Source for the type catalogue: `smithy_query(query="shape",
//! shape="BillingViewType")` — `["PRIMARY", "BILLING_GROUP", "CUSTOM",
//! "BILLING_TRANSFER", "BILLING_TRANSFER_SHOWBACK"]`, which the crate exposes as
//! `ops::types::BILLING_VIEW_TYPE_VALUES`; source for the output member:
//! `smithy_query(query="shape",
//! shape="BillingViewSourceViewsList,ListSourceViewsForBillingViewResponse")`.
//!
//! The rows span what the rule generalises over: every managed
//! `BillingViewType` the model declares (not only the one an account starts
//! with), how many source views the stored record holds (none, one, the modeled
//! maximum of ten — so the refusal tracks the KIND of view and not the
//! emptiness of its list), and what the request asks for (no page size, the
//! smallest and the largest the model admits, and a `nextToken` this store
//! itself minted for this very walk). The control is the SAME stored record
//! while its type is `CUSTOM`: the type alone decides.
//!
//! The harness (`call`, `error_code`, …) is the one `billing_views.rs` owns; the
//! create is `source_view_disassociation.rs`'s and the token minting
//! `page_token_codec.rs`'s.

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::BILLING_VIEW_TYPE_VALUES;
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use crate::billing_views::{call, emulator_with_engine, error_code, ACCOUNT_ID, PRIMARY_ARN};
use crate::refusal_message_text::{set_view_type, stored_source_views};
use crate::rejection_fidelity::message;
use crate::source_view_disassociation::create_view;

/// The sentence this read answers for a view that is not `CUSTOM`: fixed text
/// for the error class, interpolating no ARN, name or account — the form
/// `DisassociateSourceViews` answers for the same target, naming this
/// operation's own action.
const NOT_A_CUSTOM_VIEW_SENTENCE: &str = "Only custom billing views can have source views listed";

/// The `reason` every field-level `ValidationException` of this service reports.
const FIELD_VALIDATION_FAILED: &str = "fieldValidationFailed";

/// A pattern-valid `BillingViewArn` for a source view with resource id `id`.
fn source_arn(id: &str) -> String {
    format!("arn:aws:billing::{ACCOUNT_ID}:billingview/{id}")
}

/// Every `BillingViewType` the model declares except `CUSTOM` — the views the
/// service maintains on the account's behalf.
fn managed_types() -> Vec<&'static str> {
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

/// The source views `ListSourceViewsForBillingView` reports for `arn`, with the
/// request body `request`, asserting the answer is a served page.
async fn served(router: &MultiServiceRouter, case: &str, request: &Value) -> Vec<String> {
    let (status, page) = call(router, "ListSourceViewsForBillingView", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200, got {status} {page:?}"
    );
    page["sourceViews"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the answer carries no sourceViews: {page:?}"))
        .iter()
        .map(|entry| entry.as_str().unwrap_or_default().to_string())
        .collect()
}

/// Assert `request` is refused as a read of a view whose source list is not the
/// caller's, in the whole shape of that refusal.
async fn refused(router: &MultiServiceRouter, case: &str, request: &Value) {
    let (status, body) = call(router, "ListSourceViewsForBillingView", request).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected 400 ValidationException, got {status} {body:?}"
    );
    assert_eq!(
        message(&body),
        NOT_A_CUSTOM_VIEW_SENTENCE,
        "case {case:?}: expected this read's own fixed sentence, got {:?}",
        message(&body)
    );
    assert_eq!(
        (
            body["reason"].as_str(),
            body["fieldList"][0]["name"].as_str(),
            body["fieldList"][0]["message"].as_str(),
        ),
        (
            Some(FIELD_VALIDATION_FAILED),
            Some("arn"),
            Some(NOT_A_CUSTOM_VIEW_SENTENCE),
        ),
        "case {case:?}: expected the refusal to name arn, got {body:?}"
    );
    assert!(
        body.get("sourceViews").is_none(),
        "case {case:?}: a refusal carries no sourceViews, got {body:?}"
    );
}

/// The request bodies the rows ask with: no page size, the smallest and the
/// largest `maxResults` the model admits (1..100), and a `nextToken` this store
/// minted for this very walk of this very view.
fn requests(
    engine: &Arc<engine::InMemoryEngine>,
    arn: &str,
    held: &[String],
) -> Vec<(String, Value)> {
    let mut asked: Vec<(String, Value)> = vec![
        ("no page size".to_string(), json!({ "arn": arn })),
        (
            "the smallest page size".to_string(),
            json!({ "arn": arn, "maxResults": 1 }),
        ),
        (
            "the largest page size".to_string(),
            json!({ "arn": arn, "maxResults": 100 }),
        ),
    ];
    if let Some(first) = held.first() {
        // A cut point this read would have offered from a page of its own: the
        // eligibility of the view is decided before the token is read back, so
        // the answer is the same refusal.
        let token = crate::page_token_codec::page_token(
            engine,
            "ListSourceViewsForBillingView",
            &format!("{arn}#{first}"),
        );
        asked.push((
            "a nextToken of this walk".to_string(),
            json!({ "arn": arn, "nextToken": token }),
        ));
    }
    asked
}

#[tokio::test]
async fn a_managed_view_is_refused_whatever_it_holds_and_whatever_the_request_asks() {
    let (router, engine) = emulator_with_engine();

    // How many source views the stored record holds: none (the state the
    // account's own PRIMARY view stands up in), one, and the modeled maximum of
    // ten. A create needs at least one, so the empty record is made by clearing
    // what it was created with — which is also how a forced delete of a source
    // leaves a record behind.
    let ten: Vec<String> = (0..10).map(|i| source_arn(&format!("mv-{i}"))).collect();
    let holdings: Vec<(&str, Vec<String>)> = vec![
        ("holding ten source views", ten.clone()),
        ("holding one source view", vec![ten[0].clone()]),
        ("holding none", Vec::new()),
    ];

    for (view_type_index, view_type) in managed_types().iter().enumerate() {
        for (holding_index, (holding, held)) in holdings.iter().enumerate() {
            let case = format!("a {view_type} view {holding}");
            // The record is created the way the service creates one — a `CUSTOM`
            // view drawing from stored views — and then shaped: no modelled
            // operation mints a managed view, so the store is written the way
            // the service would hold one.
            let created: Vec<String> = if held.is_empty() {
                vec![ten[0].clone()]
            } else {
                held.clone()
            };
            let arn = create_view(
                &router,
                &engine,
                &case,
                &format!("mv-{view_type_index}-{holding_index}"),
                &created,
            )
            .await;

            // The control: while the record is `CUSTOM`, the read serves exactly
            // what it holds.
            for (what, request) in requests(&engine, &arn, &created) {
                let control = format!("{case}, still CUSTOM, {what}");
                let listed = served(&router, &control, &request).await;
                // A page that resumes after the last entry a one-source view
                // holds carries none, which is the walk ending rather than an
                // answer about the view.
                let resumed = request.get("nextToken").is_some();
                assert!(
                    (resumed && listed.is_empty())
                        || created.windows(listed.len().max(1)).any(|run| run == listed),
                    "case {control:?}: expected a page of the stored sources in stored \
                     order, got {listed:?}"
                );
            }

            if held.is_empty() {
                clear_source_views(&engine, &arn);
            }
            set_view_type(&engine, &arn, view_type);

            for (what, request) in requests(&engine, &arn, held) {
                refused(&router, &format!("{case}, {what}"), &request).await;
                // A refused read writes nothing: the record keeps the list it
                // held, which no caller of this surface can see at all.
                assert_eq!(
                    stored_source_views(&engine, &arn),
                    *held,
                    "case {case:?} ({what}): a refused read leaves the stored list alone"
                );
            }
        }
    }

    // The managed view every account stands up with, which no test set up.
    for (what, request) in requests(&engine, PRIMARY_ARN, &[]) {
        refused(&router, &format!("the account's PRIMARY view, {what}"), &request).await;
    }
}

#[tokio::test]
async fn the_view_type_alone_decides_whether_the_list_is_served() {
    let (router, engine) = emulator_with_engine();
    let held: Vec<String> = (0..3).map(|i| source_arn(&format!("flip-{i}"))).collect();
    let arn = create_view(&router, &engine, "flipping types", "flip-view", &held).await;

    // One record, one stored list: it is served while the view is `CUSTOM` and
    // refused while it is any managed type, and nothing about the record itself
    // changes between the two.
    for view_type in managed_types() {
        let case = format!("flipped to {view_type}");
        let listed = served(&router, &format!("{case}, before"), &json!({ "arn": arn })).await;
        assert_eq!(
            listed, held,
            "case {case:?}: expected the stored sources while CUSTOM, got {listed:?}"
        );

        set_view_type(&engine, &arn, view_type);
        refused(&router, &case, &json!({ "arn": arn })).await;
        assert_eq!(
            stored_source_views(&engine, &arn),
            held,
            "case {case:?}: the refusal leaves the stored list alone"
        );

        set_view_type(&engine, &arn, "CUSTOM");
        let listed = served(&router, &format!("{case}, after"), &json!({ "arn": arn })).await;
        assert_eq!(
            listed, held,
            "case {case:?}: expected the same sources once it is CUSTOM again, got {listed:?}"
        );
    }
}

/// Empty the stored view's source list — the state a forced delete of the only
/// view it drew from leaves behind, which no writer of the list may produce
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
