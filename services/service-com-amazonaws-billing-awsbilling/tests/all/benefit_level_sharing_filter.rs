// SPDX-License-Identifier: CC0-1.0

//! The per-feature filter rule of `GetBillingPreferences`, end to end over the
//! awsJson1_0 wire.
//!
//! ONE rule, asserted over a table: the preferences of a feature that belong to
//! a RESOURCE rather than to the account are read by NAMING that resource, so
//! for such a feature the single filter value is required and has to identify
//! the resource in the form the model states — a request that names no such
//! value, or more than one, or one outside that form, is refused 400
//! `ValidationException` before anything is read, and a value that does identify
//! the resource selects exactly that resource's preference keys. The feature the
//! model states it for is `BENEFIT_LEVEL_SHARING`, whose preferences belong to
//! one Reserved Instance or Savings Plan: "For `BENEFIT_LEVEL_SHARING`, this
//! filter is required. Specify exactly one value that identifies the Reserved
//! Instance (RI) or Savings Plan (SP), in the form
//! `benefit/{ri|sp}/{benefitId}`"
//! (`smithy_query(query="shape", shape="GetBillingPreferencesRequest")`, member
//! `filters`), whose keys the write documents as
//! `benefit/{ri|sp}/{benefitId}/sharing/…`
//! (`smithy_query(query="shape", shape="UpdateBillingPreferencesRequest")`,
//! member `billingPreferencesPerKey`).
//!
//! The rows span what the rule generalises over: how a request fails to name one
//! benefit (no `filters` member, a filter carrying no value, a filter carrying
//! several), the FORM a value takes (the prefix alone, a missing or empty id, a
//! kind the form does not admit, one differing only in case, a whole preference
//! key, a value naming something else entirely), which benefit is named (both
//! kinds the form admits, one id that extends another's, a benefit nothing is
//! stored for), and how much of the selection one page takes. The control rows
//! are the features whose preferences are the account's own: for those a request
//! that names no key still reports everything the feature holds.
//!
//! The harness (`call`, `error_code`, …) is the one `billing_views.rs` owns.

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::ops::types::BILLING_FEATURE_VALUES;
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code, standalone_emulator_with_engine};
use crate::rejection_fidelity::message;

/// The feature whose preferences belong to one Reserved Instance or Savings
/// Plan (`BILLING_FEATURE_VALUES`, and the `filters` doc's own sentence).
const FEATURE: &str = "BENEFIT_LEVEL_SHARING";

/// The form the modelled `filters` doc states a value of this feature takes,
/// which every refusal below names.
const IDENTIFIER_FORM: &str = "benefit/{ri|sp}/{benefitId}";

/// A ceiling on the pages one walk below may take, so a walk that fails to make
/// progress fails the test instead of running forever.
const MAX_PAGES: usize = 32;

/// The Cost Category rule one documented key names, and the Cost Category of
/// another: the keys below are the documented forms
/// `benefit/{ri|sp}/{benefitId}/sharing/ruleName/{ruleName}` and
/// `…/sharing/costCategoryArn/{costCategoryArn}`.
const RULE_NAME: &str = "Engineering";
const COST_CATEGORY_ARN: &str = "arn:aws:ce::000000000000:costcategory/Teams";

/// The benefits this suite stores preferences for. They span both kinds the
/// documented form admits (`ri`, `sp`), one id that is a PREFIX of another's
/// (`AAA` against `AAAB`), and two benefits sharing an id across kinds.
const STORED_BENEFITS: &[&str] = &[
    "benefit/ri/AAA",
    "benefit/ri/AAAB",
    "benefit/sp/AAA",
    "benefit/sp/0-9",
];

/// A benefit of the documented form that nothing is stored for.
const UNUSED_BENEFIT: &str = "benefit/sp/ZZZ";

/// The features the model marks read-only, whose entries are the recorded
/// changes to the feature behind them rather than keys a write sets: "The
/// history features (RI_SHARING_HISTORY and CREDIT_SHARING_HISTORY) are
/// read-only and cannot be updated" (`UpdateBillingPreferences$feature` doc).
const HISTORY_FEATURES: &[&str] = &["CREDIT_SHARING_HISTORY", "RI_SHARING_HISTORY"];

/// The three keys the model documents for sharing ONE benefit with the accounts
/// of one Cost Category rule, in the order the store reports them (key order).
/// Source: the `billingPreferencesPerKey` doc quoted in this file's header.
fn sharing_keys(benefit: &str) -> Vec<String> {
    vec![
        format!("{benefit}/sharing/costCategoryArn/{COST_CATEGORY_ARN}"),
        format!("{benefit}/sharing/mode/prioritized"),
        format!("{benefit}/sharing/ruleName/{RULE_NAME}"),
    ]
}

/// A `GetBillingPreferences` body naming `feature` and carrying `filters`
/// verbatim.
fn read_body(feature: &str, filters: Value) -> Value {
    json!({ "features": [feature], "filters": filters })
}

/// A read of [`FEATURE`] naming one benefit, the way the model says to.
fn benefit_body(benefit: &str) -> Value {
    read_body(
        FEATURE,
        json!([{ "name": "PREFERENCE_KEY", "value": [benefit] }]),
    )
}

/// The preference keys a successful read reports, in the order it reported them.
fn reported_keys(body: &Value) -> Vec<String> {
    body.get("billingPreferences")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    entry
                        .get("key")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Store the documented sharing keys of every benefit in [`STORED_BENEFITS`],
/// one write per benefit, so every read below has several benefits' keys to tell
/// apart.
async fn seeded_emulator() -> MultiServiceRouter {
    let (router, _engine) = standalone_emulator_with_engine();
    for benefit in STORED_BENEFITS {
        let keys: Vec<Value> = sharing_keys(benefit)
            .into_iter()
            .map(|key| json!({ "key": key, "value": "ENABLED" }))
            .collect();
        let (status, body) = call(
            &router,
            "UpdateBillingPreferences",
            &json!({ "feature": FEATURE, "billingPreferencesPerKey": keys }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case setup: expected the keys of {benefit:?} to be stored, got {status} {body:?}"
        );
    }
    router
}

/// Assert one read is the modeled 400 `ValidationException` that names the
/// member at fault and the documented form.
async fn assert_refused(router: &MultiServiceRouter, case: &str, body: &Value) {
    let (status, answer) = call(router, "GetBillingPreferences", body).await;
    assert_eq!(
        (status, error_code(&answer).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected 400 ValidationException, got {status} {answer:?}"
    );
    let stated = message(&answer);
    for expected in ["filters", IDENTIFIER_FORM] {
        assert!(
            stated.contains(expected),
            "case {case:?}: the refusal names {expected:?}, got {stated:?}"
        );
    }
    let field = answer["fieldList"][0]["name"].as_str().unwrap_or_default();
    assert_eq!(
        field, "filters",
        "case {case:?}: the refusal's fieldList names the member at fault, got {answer:?}"
    );
}

#[tokio::test]
async fn a_read_that_names_no_one_benefit_is_refused() {
    let router = seeded_emulator().await;
    // Each row is a way of naming no single benefit; the store holds keys
    // throughout, so the refusal cannot be "the feature holds nothing".
    let ten_values: Vec<String> = (0..10).map(|index| format!("benefit/ri/A{index}")).collect();
    let rows: Vec<(&str, Value)> = vec![
        ("no filters member at all", json!({ "features": [FEATURE] })),
        (
            "a filter naming nothing",
            read_body(FEATURE, json!([{}])),
        ),
        (
            "a filter carrying only its name",
            read_body(FEATURE, json!([{ "name": "PREFERENCE_KEY" }])),
        ),
        (
            "two benefits in one filter",
            read_body(
                FEATURE,
                json!([{ "name": "PREFERENCE_KEY", "value": ["benefit/ri/AAA", "benefit/sp/AAA"] }]),
            ),
        ),
        (
            "the modelled maximum of ten values",
            read_body(
                FEATURE,
                json!([{ "name": "PREFERENCE_KEY", "value": ten_values }]),
            ),
        ),
    ];
    for (case, body) in rows {
        assert_refused(&router, case, &body).await;
    }
}

#[tokio::test]
async fn a_value_outside_the_documented_form_is_refused() {
    let router = seeded_emulator().await;
    // Every row is inside the modelled `BillingFeatureFilterValue`
    // (`^[a-zA-Z0-9-/]+$`, 1..100 characters), so the boundary validator admits
    // it and the handler is what judges the FORM.
    for value in [
        "open-sharing",
        "benefit",
        "benefit/ri",
        "benefit/ri/",
        "benefit//AAA",
        "benefit/RI/AAA",
        "benefit/savingsplan/AAA",
        "ri/AAA",
        "AAA",
        "benefit/ri/AAA/sharing",
        "benefit/ri/AAA/sharing/mode/prioritized",
    ] {
        let body = benefit_body(value);
        assert_refused(&router, value, &body).await;
        // The refusal names the value the caller sent, so a caller can tell
        // WHICH value was not a benefit.
        let (_, answer) = call(&router, "GetBillingPreferences", &body).await;
        let stated = message(&answer);
        assert!(
            stated.contains(value),
            "case {value:?}: the refusal names the value sent, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn a_named_benefit_reports_exactly_its_own_keys() {
    let router = seeded_emulator().await;
    // One row per stored benefit, plus a benefit nothing is stored for: the
    // selection is the keys of the benefit NAMED, so neither the other kind's
    // benefit of the same id nor the benefit whose id merely extends this one's
    // appears in it.
    let mut rows: Vec<(&str, Vec<String>)> = STORED_BENEFITS
        .iter()
        .map(|benefit| (*benefit, sharing_keys(benefit)))
        .collect();
    rows.push((UNUSED_BENEFIT, Vec::new()));
    for (benefit, expected) in rows {
        let (status, answer) = call(&router, "GetBillingPreferences", &benefit_body(benefit)).await;
        assert_eq!(
            status, 200,
            "case {benefit:?}: expected the read to answer, got {status} {answer:?}"
        );
        let reported = reported_keys(&answer);
        assert_eq!(
            reported, expected,
            "case {benefit:?}: expected exactly that benefit's keys, got {reported:?}"
        );
        assert!(
            answer.get("nextToken").is_none() || answer["nextToken"].is_null(),
            "case {benefit:?}: a selection that fits one page has no next page, got {answer:?}"
        );
    }
}

#[tokio::test]
async fn a_benefit_selection_pages_through_its_own_keys() {
    let router = seeded_emulator().await;
    let benefit = STORED_BENEFITS[0];
    let expected = sharing_keys(benefit);
    for page_size in [1_u64, 2, 50] {
        let case = format!("{page_size} keys to a page");
        let mut body = benefit_body(benefit);
        body["maxResults"] = json!(page_size);
        let mut walked: Vec<String> = Vec::new();
        for taken in 0..MAX_PAGES {
            let (status, answer) = call(&router, "GetBillingPreferences", &body).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the page to succeed, got {status} {answer:?}"
            );
            walked.extend(reported_keys(&answer));
            match answer.get("nextToken").and_then(Value::as_str) {
                Some(token) => body["nextToken"] = json!(token),
                None => break,
            }
            assert!(
                taken + 1 < MAX_PAGES,
                "case {case:?}: the walk must terminate, got {MAX_PAGES} pages"
            );
        }
        assert_eq!(
            walked, expected,
            "case {case:?}: expected every key of the benefit exactly once in key order, \
             got {walked:?}"
        );
    }
}

#[tokio::test]
async fn a_token_of_one_benefit_does_not_continue_another_s_walk() {
    let router = seeded_emulator().await;
    // A cursor is a position among the entries one request selects, so a token
    // minted for one benefit's selection is not a boundary in another's.
    let mut first = benefit_body(STORED_BENEFITS[0]);
    first["maxResults"] = json!(1);
    let (status, answer) = call(&router, "GetBillingPreferences", &first).await;
    assert_eq!(
        status, 200,
        "case \"the first page\": expected the page to succeed, got {status} {answer:?}"
    );
    let token = answer["nextToken"]
        .as_str()
        .expect("three keys taken one to a page have a second page")
        .to_string();

    for other in &STORED_BENEFITS[1..] {
        let mut body = benefit_body(other);
        body["maxResults"] = json!(1);
        body["nextToken"] = json!(token.clone());
        let (status, answer) = call(&router, "GetBillingPreferences", &body).await;
        assert_eq!(
            (status, error_code(&answer).as_str()),
            (400, "ValidationException"),
            "case {other:?}: expected a token of another selection to be refused, \
             got {status} {answer:?}"
        );
    }

    // The same token DOES continue the walk it was minted for.
    first["nextToken"] = json!(token);
    let (status, answer) = call(&router, "GetBillingPreferences", &first).await;
    let reported = reported_keys(&answer);
    assert_eq!(
        (status, reported.as_slice()),
        (200, &sharing_keys(STORED_BENEFITS[0])[1..2]),
        "case \"the walk it was minted for\": expected the key after the boundary, \
         got {status} {answer:?}"
    );
}

#[tokio::test]
async fn every_other_feature_still_answers_a_read_that_names_no_key() {
    // The control for the rule: the filter is required exactly where the model
    // says it is. Every other feature's preferences are the account's own, so a
    // request carrying no `filters` reports what that feature holds.
    let (router, engine) = standalone_emulator_with_engine();
    crate::billing_feature_access::manage_an_organization(&engine);
    crate::billing_feature_access::seed_credit(&engine);
    let stored = "sharing";
    for feature in BILLING_FEATURE_VALUES {
        if *feature == FEATURE {
            continue;
        }
        if !HISTORY_FEATURES.contains(feature) {
            let key = if *feature == "CREDIT_PREFERENCE_OPTIONS" {
                "credit/1/status"
            } else {
                stored
            };
            let (status, written) = call(
                &router,
                "UpdateBillingPreferences",
                &json!({
                    "feature": feature,
                    "billingPreferencesPerKey": [{ "key": key, "value": "ENABLED" }],
                }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {feature:?}: expected the key to be stored, got {status} {written:?}"
            );
        }
        let (status, answer) = call(
            &router,
            "GetBillingPreferences",
            &json!({ "features": [feature] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {feature:?}: expected a read naming no key to answer, got {status} {answer:?}"
        );
        assert!(
            !reported_keys(&answer).is_empty(),
            "case {feature:?}: expected the feature's stored keys, got {answer:?}"
        );
    }
}
