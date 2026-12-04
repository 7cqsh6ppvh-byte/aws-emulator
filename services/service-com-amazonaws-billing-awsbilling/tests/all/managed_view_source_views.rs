// SPDX-License-Identifier: CC0-1.0

//! Whose source-view list `ListSourceViewsForBillingView` reports, end to end
//! over the awsJson1_0 wire.
//!
//! One rule: this read reports the source-view list PERSISTED on the billing
//! view the `arn` names, whatever that view's `BillingViewType` is — a view the
//! service maintains on the account's behalf is answered with the list it holds,
//! the empty one included, rather than refused for the kind of view it is. Only
//! an ARN no view is stored under is refused (the modeled
//! `ResourceNotFoundException`), so the type of a stored view never changes
//! whether its list is served.
//!
//! Source for the type catalogue: `smithy_query(query="shape",
//! shape="BillingViewType")` — `["PRIMARY", "BILLING_GROUP", "CUSTOM",
//! "BILLING_TRANSFER", "BILLING_TRANSFER_SHOWBACK"]`, which the crate exposes as
//! `ops::types::BILLING_VIEW_TYPE_VALUES`; source for the output member:
//! `smithy_query(query="shape",
//! shape="BillingViewSourceViewsList,ListSourceViewsForBillingViewResponse")`.
//!
//! The rows span what the rule generalises over: every `BillingViewType` the
//! model declares (not only the one an account starts with), how many source
//! views the stored record holds (none, one, the modeled maximum of ten), and
//! what the request asks for (no page size, the smallest and the largest the
//! model admits, and a `nextToken` this store itself minted for this very walk).
//! The control is the SAME stored record while its type is `CUSTOM`: the type
//! alone changes nothing.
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
use crate::source_view_disassociation::create_view;

/// A pattern-valid `BillingViewArn` for a source view with resource id `id`.
fn source_arn(id: &str) -> String {
    format!("arn:aws:billing::{ACCOUNT_ID}:billingview/{id}")
}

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

/// The source views `ListSourceViewsForBillingView` reports for `arn`, with the
/// request body `request`, asserting the answer is a served page.
async fn served(router: &MultiServiceRouter, case: &str, request: &Value) -> Vec<String> {
    let (status, page) = call(router, "ListSourceViewsForBillingView", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200, got {status} {page:?}"
    );
    page.get("sourceViews")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| entry.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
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
        // walk resumes strictly after the entry the token names.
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

/// What a page of `held` asked for with `request` must carry: the entries after
/// the cut point when the request resumes a walk, and a prefix of the stored
/// list otherwise.
fn expected_page(held: &[String], request: &Value, limit: usize) -> Vec<String> {
    let resumed = request.get("nextToken").is_some();
    let pending: Vec<String> = if resumed {
        held.iter().skip(1).cloned().collect()
    } else {
        held.to_vec()
    };
    pending.into_iter().take(limit).collect()
}

/// The page size a request asks for, and the largest page the read serves when
/// it names none.
fn limit_of(request: &Value) -> usize {
    request
        .get("maxResults")
        .and_then(Value::as_u64)
        .map_or(100, |asked| asked as usize)
}

#[tokio::test]
async fn a_stored_view_is_served_its_own_list_whatever_type_it_is() {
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
                assert_eq!(
                    listed,
                    expected_page(&created, &request, limit_of(&request)),
                    "case {control:?}: expected a page of the stored sources in stored \
                     order, got {listed:?}"
                );
            }

            if held.is_empty() {
                clear_source_views(&engine, &arn);
            }
            set_view_type(&engine, &arn, view_type);

            // And once the very same record is a view the service maintains, the
            // answer is the same: the list it holds, the empty one included.
            for (what, request) in requests(&engine, &arn, held) {
                let managed = format!("{case}, {what}");
                let listed = served(&router, &managed, &request).await;
                assert_eq!(
                    listed,
                    expected_page(held, &request, limit_of(&request)),
                    "case {managed:?}: expected the stored list to be served, got {listed:?}"
                );
                // A read writes nothing: the record keeps the list it held.
                assert_eq!(
                    stored_source_views(&engine, &arn),
                    *held,
                    "case {case:?} ({what}): a read leaves the stored list alone"
                );
            }
        }
    }

    // The managed view every account stands up with, which no test set up: it
    // draws from no other view, so the page it answers carries no entry — and it
    // is a page, not a refusal.
    for (what, request) in requests(&engine, PRIMARY_ARN, &[]) {
        let case = format!("the account's PRIMARY view, {what}");
        let listed = served(&router, &case, &request).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: expected the empty stored list, got {listed:?}"
        );
    }
}

#[tokio::test]
async fn the_view_type_never_changes_what_the_list_reports() {
    let (router, engine) = emulator_with_engine();
    let held: Vec<String> = (0..3).map(|i| source_arn(&format!("flip-{i}"))).collect();
    let arn = create_view(&router, &engine, "flipping types", "flip-view", &held).await;

    // One record, one stored list: it reads back the same while the view is
    // `CUSTOM` and while it is any managed type, because nothing about the
    // record itself changes between the two.
    for view_type in managed_types() {
        let case = format!("flipped to {view_type}");
        let listed = served(&router, &format!("{case}, before"), &json!({ "arn": arn })).await;
        assert_eq!(
            listed, held,
            "case {case:?}: expected the stored sources while CUSTOM, got {listed:?}"
        );

        set_view_type(&engine, &arn, view_type);
        let listed = served(&router, &case, &json!({ "arn": arn })).await;
        assert_eq!(
            listed, held,
            "case {case:?}: expected the same sources once it is managed, got {listed:?}"
        );
        assert_eq!(
            stored_source_views(&engine, &arn),
            held,
            "case {case:?}: the read leaves the stored list alone"
        );

        set_view_type(&engine, &arn, "CUSTOM");
        let listed = served(&router, &format!("{case}, after"), &json!({ "arn": arn })).await;
        assert_eq!(
            listed, held,
            "case {case:?}: expected the same sources once it is CUSTOM again, got {listed:?}"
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
    let listed = served(&router, "a stored managed view", &json!({ "arn": arn })).await;
    assert_eq!(
        listed, held,
        "case \"a stored managed view\": expected the stored list, got {listed:?}"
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
