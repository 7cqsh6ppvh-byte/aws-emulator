// SPDX-License-Identifier: CC0-1.0

//! What a page token binds itself to where the walk COMPARES a caller-supplied
//! value after reading something out of it: the comparand, never the spelling
//! the request carried it in.
//!
//! The rule under test: a filter value arrives as a string, but a filter over a
//! member that is not one is not compared as a string — `LookBackPeriodInDays`
//! "matches when the lookback period of the recommended action equals the
//! value", spelled as "a number of days", and `RestartNeeded` is spelled `true`
//! or `false`
//! (`smithy_query(query="doc",shape="RecommendedActionFilter",member="values")`)
//! — so the one compares the number the value names and the other the boolean it
//! names, while every other filter name compares the string itself, exactly and
//! "including case". A page token therefore digests each value as its own filter
//! compares it: two requests whose filters compare the same values perform the
//! identical selection over the identical sequence and so continue ONE walk,
//! while a request that really compares differently is still refused the token.
//! The same rule holds for a criterion compared without regard to case, which
//! reads two differently cased values as one comparand.
//!
//! The table spans what the rule generalises over rather than one request: which
//! reading normalises the value (a boolean's case, a number's padding and
//! leading zeros, a case-insensitive criterion's case), the form of the
//! re-spelling (upper case, mixed case, surrounding whitespace, a leading zero,
//! an explicit sign, the same comparand repeated in both spellings, a value the
//! comparison can read nothing from), how many filters carry it, and the
//! operation it is driven through — the listing whose pages are the selected
//! actions, the one that reduces them to a summary row, and the preview that
//! selects by criteria. Each row is driven the way a client drives it: an
//! awsJson1_0 `POST /` through the same [`MultiServiceRouter`] the emulator
//! binary mounts.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::ops::types::RecommendedAction;
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_rule_lifecycle::{call, call_ok, emulator_with_engine, is_next_token};
use crate::page_token_refusals::{assert_token_refused, paginated_operations};
use crate::recommended_actions::{record, stored};

/// The two `RecommendedActionType` values the model declares
/// (`smithy_query(query="shape",shape="RecommendedActionType")`).
const UPGRADE: &str = "UpgradeEbsVolumeType";
const SNAPSHOT_AND_DELETE: &str = "SnapshotAndDeleteUnattachedEbsVolume";

/// The listing whose pages are the selected actions, as `(operation, the output
/// member its page lands in)`.
const PAGED_ACTIONS: (&str, &str) = ("ListRecommendedActions", "recommendedActions");

/// The listing that reduces one selection of those actions to summary rows.
const ACTION_SUMMARIES: (&str, &str) = (
    "ListRecommendedActionSummaries",
    "recommendedActionSummaries",
);

/// The preview whose pages are the selected actions of a rule that does not
/// exist yet, selected by `criteria` rather than by filters.
const PAGED_PREVIEW: (&str, &str) = ("ListAutomationRulePreview", "previewResults");

/// The page size every walk below is taken at: the smallest one, so a selection
/// of more than one item leaves a token on its first page.
const ONE_ITEM: i32 = 1;

/// A page size above every total this fixture leaves, inside the modelled
/// `maxResults` range (`range(min: 1, max: 100)`), so one request serves a whole
/// selection.
const WHOLE_SELECTION: i32 = 100;

/// A ceiling on the pages of one walk, so a non-advancing token fails a case
/// instead of hanging it.
const MAX_PAGES: usize = 50;

/// The analysis inventory every case below selects over: five actions in the
/// calling account, spanning both lookback periods, both restart flags, both
/// action types and two regions, so every selection a row takes a token under
/// holds more than one action and more than one selection is possible.
fn inventory() -> Vec<RecommendedAction> {
    vec![
        stored(
            1,
            "vol-aaa1",
            engine::EMULATOR_ACCOUNT_ID,
            "us-east-1",
            14,
            UPGRADE,
            Some("gp2"),
            false,
            &[("env", "prod")],
        ),
        stored(
            2,
            "vol-aaa2",
            engine::EMULATOR_ACCOUNT_ID,
            "us-east-1",
            14,
            SNAPSHOT_AND_DELETE,
            Some("gp2"),
            true,
            &[("env", "test")],
        ),
        stored(
            3,
            "vol-aaa3",
            engine::EMULATOR_ACCOUNT_ID,
            "us-east-1",
            14,
            UPGRADE,
            Some("io1"),
            true,
            &[],
        ),
        stored(
            4,
            "vol-aaa4",
            engine::EMULATOR_ACCOUNT_ID,
            "eu-west-1",
            7,
            UPGRADE,
            Some("gp3"),
            false,
            &[("env", "prod")],
        ),
        stored(
            5,
            "vol-aaa5",
            engine::EMULATOR_ACCOUNT_ID,
            "eu-west-1",
            7,
            SNAPSHOT_AND_DELETE,
            Some("gp2"),
            true,
            &[],
        ),
    ]
}

/// The harness with that inventory recorded where Compute Optimizer's analysis
/// would have left it.
fn emulator_with_inventory() -> MultiServiceRouter {
    let (router, engine): (MultiServiceRouter, Arc<engine::InMemoryEngine>) =
        emulator_with_engine();
    record(&engine, inventory());
    router
}

/// A filtered listing's request.
fn filtered(filters: Value) -> Value {
    json!({ "filters": filters })
}

/// One filter.
fn filter(name: &str, values: Value) -> Value {
    json!({ "name": name, "values": values })
}

/// An account-scoped preview of both action types, under `criteria`.
fn preview(criteria: Value) -> Value {
    json!({
        "ruleType": "AccountRule",
        "recommendedActionTypes": [UPGRADE, SNAPSHOT_AND_DELETE],
        "criteria": criteria,
    })
}

/// A `region` criterion comparing `values` with `comparison`.
fn region_criteria(comparison: &str, values: Value) -> Value {
    json!({ "region": [{ "comparison": comparison, "values": values }] })
}

/// Two FILTER spellings of one selection, as `(case, one spelling, the other)`.
///
/// Every row names filters that compare the same values, so each pair selects
/// the identical actions: the boolean filter re-cased, padded and repeated in
/// both spellings; the integer filter re-spelled with padding, a leading zero,
/// an explicit sign and a repeat; a value neither comparison can read anything
/// out of, which the filter matches nothing by and so adds no alternative; and
/// two filters carrying both readings at once.
fn equivalent_filter_spellings() -> Vec<(&'static str, Value, Value)> {
    vec![
        (
            "a boolean filter value in upper case",
            filtered(json!([filter("RestartNeeded", json!(["true"]))])),
            filtered(json!([filter("RestartNeeded", json!(["TRUE"]))])),
        ),
        (
            "a boolean filter value in mixed case",
            filtered(json!([filter("RestartNeeded", json!(["true"]))])),
            filtered(json!([filter("RestartNeeded", json!(["True"]))])),
        ),
        (
            "a boolean filter value surrounded by whitespace",
            filtered(json!([filter("RestartNeeded", json!(["true"]))])),
            filtered(json!([filter("RestartNeeded", json!([" true "]))])),
        ),
        (
            "a boolean filter value repeated in another case",
            filtered(json!([filter("RestartNeeded", json!(["true"]))])),
            filtered(json!([filter("RestartNeeded", json!(["true", "TRUE"]))])),
        ),
        (
            "the other boolean filter value in upper case",
            filtered(json!([filter("RestartNeeded", json!(["false"]))])),
            filtered(json!([filter("RestartNeeded", json!(["FALSE"]))])),
        ),
        (
            "both boolean alternatives re-cased and permuted",
            filtered(json!([filter("RestartNeeded", json!(["true", "false"]))])),
            filtered(json!([filter("RestartNeeded", json!(["False", "TRUE"]))])),
        ),
        (
            "a boolean filter value the comparison reads nothing from",
            filtered(json!([filter("RestartNeeded", json!(["true"]))])),
            filtered(json!([filter("RestartNeeded", json!(["true", "yes"]))])),
        ),
        (
            "an integer filter value with leading whitespace",
            filtered(json!([filter("LookBackPeriodInDays", json!(["14"]))])),
            filtered(json!([filter("LookBackPeriodInDays", json!([" 14"]))])),
        ),
        (
            "an integer filter value with a leading zero",
            filtered(json!([filter("LookBackPeriodInDays", json!(["14"]))])),
            filtered(json!([filter("LookBackPeriodInDays", json!(["014"]))])),
        ),
        (
            // The filter value member admits whitespace and no sign
            // (`^[a-zA-Z0-9\-_\.\*\?\s]+$`, which the boundary enforces before
            // the handler runs), so the padding spans the whitespace class
            // rather than a `+` the protocol refuses.
            "an integer filter value padded with a tab",
            filtered(json!([filter("LookBackPeriodInDays", json!(["14"]))])),
            filtered(json!([filter("LookBackPeriodInDays", json!(["\t14"]))])),
        ),
        (
            "an integer filter value repeated with padding",
            filtered(json!([filter("LookBackPeriodInDays", json!(["14"]))])),
            filtered(json!([filter(
                "LookBackPeriodInDays",
                json!(["14", "014", " 14 "])
            )])),
        ),
        (
            "both integer alternatives re-spelled and permuted",
            filtered(json!([filter("LookBackPeriodInDays", json!(["7", "14"]))])),
            filtered(json!([filter(
                "LookBackPeriodInDays",
                json!(["014", " 7 "])
            )])),
        ),
        (
            "an integer filter value the comparison reads nothing from",
            filtered(json!([filter("LookBackPeriodInDays", json!(["14"]))])),
            filtered(json!([filter(
                "LookBackPeriodInDays",
                json!(["14", "fourteen"])
            )])),
        ),
        (
            "both readings re-spelled, in two filters, reordered",
            filtered(json!([
                filter("RestartNeeded", json!(["true"])),
                filter("LookBackPeriodInDays", json!(["14"])),
            ])),
            filtered(json!([
                filter("LookBackPeriodInDays", json!(["014"])),
                filter("RestartNeeded", json!(["TRUE"])),
            ])),
        ),
        (
            "a re-spelled reading beside a filter compared as the string it is",
            filtered(json!([
                filter("RestartNeeded", json!(["true"])),
                filter("ResourceType", json!(["EbsVolume"])),
            ])),
            filtered(json!([
                filter("ResourceType", json!(["EbsVolume"])),
                filter("RestartNeeded", json!([" TRUE"])),
            ])),
        ),
    ]
}

/// Filters whose comparisons really DIFFER, as `(case, the request a token is
/// taken under, the request it is then presented to)`.
///
/// The counterpart of the table above: reading a value as the comparand it names
/// must not collapse two selections that are not one. The rows span the other
/// boolean, a dropped and an added numeric alternative, and the two filter names
/// documented as comparing the string itself — case included — where a re-cased
/// value is a DIFFERENT selection and not another spelling of one.
fn different_filter_selections() -> Vec<(&'static str, Value, Value)> {
    vec![
        (
            "the other boolean value",
            filtered(json!([filter("RestartNeeded", json!(["true"]))])),
            filtered(json!([filter("RestartNeeded", json!(["false"]))])),
        ),
        (
            "both booleans against one of them",
            filtered(json!([filter("RestartNeeded", json!(["true", "false"]))])),
            filtered(json!([filter("RestartNeeded", json!(["TRUE"]))])),
        ),
        (
            "another lookback period",
            filtered(json!([filter("LookBackPeriodInDays", json!(["14"]))])),
            filtered(json!([filter("LookBackPeriodInDays", json!(["7"]))])),
        ),
        (
            "a lookback alternative added",
            filtered(json!([filter("LookBackPeriodInDays", json!(["14"]))])),
            filtered(json!([filter(
                "LookBackPeriodInDays",
                json!(["14", "07"])
            )])),
        ),
        (
            "an exactly compared value re-cased",
            filtered(json!([filter("ResourceType", json!(["EbsVolume"]))])),
            filtered(json!([filter("ResourceType", json!(["ebsvolume"]))])),
        ),
        (
            "a substring compared value re-cased",
            filtered(json!([filter(
                "CurrentResourceDetailsEbsVolumeType",
                json!(["gp"])
            )])),
            filtered(json!([filter(
                "CurrentResourceDetailsEbsVolumeType",
                json!(["GP"])
            )])),
        ),
    ]
}

/// The requirement a listing reports for a token not taken for this call's
/// query, from the one table of this service's paginated operations.
fn token_requirement(operation: &str) -> &'static str {
    // The id only fills the step listing's request, which no row below drives;
    // it has the modelled `EventId` form (`^[0-9A-Za-z]{16}$`).
    paginated_operations("Ev0000000000000a")
        .into_iter()
        .find(|(name, _, _)| *name == operation)
        .map(|(_, _, requirement)| requirement)
        .unwrap_or_else(|| panic!("{operation:?} must be a paginated operation of this service"))
}

/// The items one response reports under `member_name`, as the cases below
/// compare them: everything each item carries except the window a summary says
/// it was computed over, whose open end is the instant of the CALL and so
/// differs between two requests by design.
fn reported_items(body: &Value, member_name: &str) -> Vec<Value> {
    body.get(member_name)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| {
            let mut item = item.clone();
            if let Some(members) = item.as_object_mut() {
                members.remove("timePeriod");
            }
            item
        })
        .collect()
}

/// The `nextToken` a response carries, asserting its modelled form.
fn token_of(body: &Value, case: &str) -> Option<String> {
    let token = body.get("nextToken").and_then(Value::as_str)?;
    assert!(
        is_next_token(token),
        "case {case:?}: nextToken must match ^[A-Za-z0-9+/=]+$, got {token:?}"
    );
    Some(token.to_string())
}

/// Everything `request` selects, in one page.
async fn whole_selection(
    router: &MultiServiceRouter,
    operation: &str,
    items: &str,
    request: &Value,
    case: &str,
) -> Vec<Value> {
    let mut whole = request.clone();
    whole["maxResults"] = json!(WHOLE_SELECTION);
    let body = call_ok(router, operation, &whole, case).await;
    assert_eq!(
        token_of(&body, case),
        None,
        "case {case:?}: the fixture must leave this selection fewer than {WHOLE_SELECTION} items, \
         got {body}"
    );
    reported_items(&body, items)
}

/// Walk `operation` one item at a time, taking the first page with `first` and
/// every later page with `resumed_with`, and answer the items served.
async fn walk_resuming_with(
    router: &MultiServiceRouter,
    operation: &str,
    items: &str,
    first: &Value,
    resumed_with: &Value,
    case: &str,
) -> Vec<Value> {
    let mut served: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    let mut pages = 0usize;
    loop {
        let mut request = if token.is_none() {
            first.clone()
        } else {
            resumed_with.clone()
        };
        request["maxResults"] = json!(ONE_ITEM);
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let (status, body) = call(router, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: page {} of the walk must be served, got {status} and {body}",
            pages + 1
        );
        served.extend(reported_items(&body, items));
        pages += 1;
        assert!(
            pages <= MAX_PAGES,
            "case {case:?}: the walk must terminate, got {} items over {pages} pages",
            served.len()
        );
        token = token_of(&body, case);
        if token.is_none() {
            break;
        }
    }
    served
}

/// Two spellings of one selection are ONE walk: a walk that switches spelling
/// after its first page serves exactly the items the selection holds, in order,
/// none served twice and none skipped — and both spellings select the same items
/// to begin with, so the walk is over one sequence.
#[tokio::test]
async fn one_compared_selection_spelled_two_ways_continues_one_page_walk() {
    let router = emulator_with_inventory();
    let (operation, items) = PAGED_ACTIONS;

    for (spellings, one, other) in equivalent_filter_spellings() {
        // Both directions: either spelling may be the one that minted the token
        // the other resumes with.
        for (first, resumed_with) in [(&one, &other), (&other, &one)] {
            let case = format!("{operation}: {spellings}");
            let case = case.as_str();
            let expected = whole_selection(&router, operation, items, first, case).await;
            assert!(
                expected.len() > 1,
                "case {case:?}: the fixture must leave this selection more than one item, so its \
                 first page carries a token, got {expected:?}"
            );
            let also_expected =
                whole_selection(&router, operation, items, resumed_with, case).await;
            assert_eq!(
                also_expected, expected,
                "case {case:?}: the two spellings compare the same values, so they must select \
                 the same items; expected {expected:?}, got {also_expected:?}"
            );

            let served =
                walk_resuming_with(&router, operation, items, first, resumed_with, case).await;
            assert_eq!(
                served, expected,
                "case {case:?}: a walk that switches spelling after its first page must serve the \
                 selection exactly once, in order; expected {expected:?}, got {served:?}"
            );
        }
    }
}

/// The listing that SUMMARISES one selection of the same actions reads the same
/// filters, so the same two spellings are one selection for it too: both must
/// report the same rows, with the same counts and totals.
#[tokio::test]
async fn one_compared_selection_spelled_two_ways_reports_one_summary() {
    let router = emulator_with_inventory();
    let (operation, items) = ACTION_SUMMARIES;

    for (spellings, one, other) in equivalent_filter_spellings() {
        let case = format!("{operation}: {spellings}");
        let case = case.as_str();
        let reported = whole_selection(&router, operation, items, &one, case).await;
        assert!(
            !reported.is_empty(),
            "case {case:?}: this selection must leave the summaries something to report, got \
             {reported:?}"
        );
        let also_reported = whole_selection(&router, operation, items, &other, case).await;
        assert_eq!(
            also_reported, reported,
            "case {case:?}: the two spellings compare the same values, so the summary must be the \
             same; expected {reported:?}, got {also_reported:?}"
        );
    }
}

/// A criterion compared WITHOUT REGARD TO CASE reads two differently cased
/// values as one comparand, so the preview's two spellings are one selection and
/// continue one walk — while the case-SENSITIVE comparison on the same values is
/// a different selection and is still refused the token.
#[tokio::test]
async fn a_case_insensitive_criterion_spelled_two_ways_continues_one_page_walk() {
    let router = emulator_with_inventory();
    let (operation, items) = PAGED_PREVIEW;
    let case = "ListAutomationRulePreview: a case-insensitive criterion value re-cased";

    let one = preview(region_criteria("StringEqualsIgnoreCase", json!(["us-east-1"])));
    let other = preview(region_criteria("StringEqualsIgnoreCase", json!(["US-EAST-1"])));
    for (first, resumed_with) in [(&one, &other), (&other, &one)] {
        let expected = whole_selection(&router, operation, items, first, case).await;
        assert!(
            expected.len() > 1,
            "case {case:?}: the fixture must leave this selection more than one item, so its \
             first page carries a token, got {expected:?}"
        );
        let served =
            walk_resuming_with(&router, operation, items, first, resumed_with, case).await;
        assert_eq!(
            served, expected,
            "case {case:?}: a walk that switches spelling after its first page must serve the \
             selection exactly once, in order; expected {expected:?}, got {served:?}"
        );
    }

    // The case-sensitive operator compares the value as written, so re-casing it
    // selects something else and the token does not carry over.
    let sensitive = "ListAutomationRulePreview: a case-sensitive criterion value re-cased";
    let mut first = preview(region_criteria("StringEquals", json!(["us-east-1"])));
    first["maxResults"] = json!(ONE_ITEM);
    let first_page = call_ok(&router, operation, &first, sensitive).await;
    let token = token_of(&first_page, sensitive).unwrap_or_else(|| {
        panic!("case {sensitive:?}: the first page must carry a token, got {first_page}")
    });
    let mut presented = preview(region_criteria("StringEquals", json!(["US-EAST-1"])));
    presented["maxResults"] = json!(ONE_ITEM);
    assert_token_refused(
        &router,
        operation,
        &presented,
        &token,
        token_requirement(operation),
        sensitive,
    )
    .await;
}

/// A token taken for filters that compare DIFFERENT values is still refused,
/// with the requirement that listing reports and without echoing the token —
/// while the selection that issued it resumes with it.
#[tokio::test]
async fn a_token_taken_for_a_differently_compared_selection_is_still_refused() {
    let router = emulator_with_inventory();

    for (operation, _) in [PAGED_ACTIONS, ACTION_SUMMARIES] {
        for (selections, issuing, other) in different_filter_selections() {
            let case = format!("{operation}: {selections}");
            let case = case.as_str();
            let mut first = issuing.clone();
            first["maxResults"] = json!(ONE_ITEM);
            let first_page = call_ok(&router, operation, &first, case).await;
            let Some(token) = token_of(&first_page, case) else {
                // A summary of this selection fits in one page, so there is no
                // token to present: the paged listing's row covers the refusal.
                continue;
            };

            let mut presented = other.clone();
            presented["maxResults"] = json!(ONE_ITEM);
            let message = assert_token_refused(
                &router,
                operation,
                &presented,
                &token,
                token_requirement(operation),
                case,
            )
            .await;
            assert!(
                !message.contains(&token),
                "case {case:?}: the refusal must not echo the rejected token, got {message:?}"
            );

            // The same token on the selection that issued it is served, so the
            // refusal above is the selection check and not a blanket rejection.
            let mut resumed = first.clone();
            resumed["nextToken"] = json!(token);
            let (status, body) = call(&router, operation, &resumed).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the issuing selection must resume with its own token, got {status} \
                 and {body}"
            );
        }
    }
}
