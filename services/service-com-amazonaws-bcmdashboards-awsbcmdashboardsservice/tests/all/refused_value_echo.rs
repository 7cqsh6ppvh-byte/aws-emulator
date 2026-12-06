// SPDX-License-Identifier: CC0-1.0

//! What the VALUE half of a boundary constraint clause states, over the whole numeric
//! domain a member's declared `@range` refuses.
//!
//! The rule: a refusal of a numeric value outside its member's modelled `@range` quotes the
//! number the request wrote there, then names the member it sat at and the bound it broke —
//! whatever the magnitude or sign of that number, the sentence is the one template with that
//! number in its value half. The rule is the constraint CLASS's: it holds for every `@range`
//! member of this service's surface, as it does for every other scalar class, each of which
//! quotes what it was given.
//!
//! This suite is the domain sweep behind the sibling table in
//! `tests/all/range_refusal_wording.rs`, whose helpers it states the clause with: that table
//! pins the clause (value half, member path, bound, envelope) once per `@range` member and
//! pins the published bounds as still served. Here the member is held fixed and the SUBMITTED
//! VALUE varies — exhaustively through the integers either side of each bound, then out to
//! the extremes an `integer` member admits — at a top-level member of both listings and at a
//! member nested under a list element. The bound check widens a value to compare it, so an
//! extreme magnitude is where a rendering of it could reach the sentence in some OTHER
//! spelling than the decimal the request carried, while the neighbourhood of the bound still
//! looked right; here every magnitude is quoted back as it was submitted.
//!
//! Sources for the bounds: `smithy_query(query="closure",
//! operation="ListDashboards,ListScheduledReports,CreateDashboard")` — `MaxResults` range
//! 1..100 on both listings, `WidgetWidth` 2..6 and `WidgetHeight` 4..10 on a widget.
//!
//! The rule is about the CLASS and not about the layer that applies it, so the last test
//! varies the LAYER: the page-size range is applied once at the boundary and once more by the
//! listing's own guard, and both have to state the one sentence. That guard is reached
//! directly, because the boundary refuses such a page size before any handler runs.
//!
//! Every call goes through the real router, so what these tests assert is what an SDK
//! client sees.

use std::collections::BTreeMap;

use serde_json::json;

use service_com_amazonaws_bcmdashboards_awsbcmdashboardsservice::state::{
    listing_page, DASHBOARD_RESOURCE_TYPE, SCHEDULED_REPORT_RESOURCE_TYPE,
};

use super::dashboard_lifecycle::{call, error_code, router};
use super::range_refusal_wording::{
    at_least, at_most, error_message, one_error, range_clause, widget, VALUELESS_OPENING,
    VALUE_HALF_OPENING, WELL_FORMED_DASHBOARD_ARN,
};

/// Every integer this sweep submits at a member whose range is `min..max`, paired with the
/// requirement it breaks: exhaustively the four integers below the minimum and the four
/// above the maximum, then the magnitudes an `integer` member reaches at either end.
///
/// Shared with the sibling table's invariant test
/// (`tests/all/range_refusal_wording.rs`), which states the same spread ONE sentence has to
/// serve, so both read the class from one place.
pub(crate) fn outside(min: i64, max: i64) -> Vec<(i64, String)> {
    let mut cases: Vec<(i64, String)> = Vec::new();
    for step in 1..=4 {
        cases.push((min - step, at_least(min)));
        cases.push((max + step, at_most(max)));
    }
    for far in [
        i64::from(i32::MIN),
        -1_000_000,
        -1_000,
        1_000,
        1_000_000,
        i64::from(i32::MAX),
    ] {
        if far < min {
            cases.push((far, at_least(min)));
        } else if far > max {
            cases.push((far, at_most(max)));
        }
    }
    cases
}

#[tokio::test]
async fn a_page_size_outside_its_range_is_stated_with_the_number_submitted() {
    let router = router();

    // The same member on both listings: the value half belongs to the class, not to one
    // operation's reading of it.
    for operation in ["ListDashboards", "ListScheduledReports"] {
        for (submitted, requirement) in outside(1, 100) {
            let (status, body) = call(&router, operation, &json!({"maxResults": submitted})).await;
            assert_eq!(
                status, 400,
                "case {operation} maxResults {submitted}: expected HTTP 400, got {status}: \
                 {body}"
            );
            assert!(
                error_code(&body).ends_with("ValidationException"),
                "case {operation} maxResults {submitted}: expected ValidationException, got \
                 {:?}: {body}",
                error_code(&body)
            );
            let message = error_message(&body);
            assert_eq!(
                message,
                one_error(&range_clause(submitted, "maxResults", &requirement)),
                "case {operation} maxResults {submitted}: expected the clause to quote the \
                 number beside the member and the bound, got {message:?}"
            );
            assert!(
                message.contains(&format!("{VALUE_HALF_OPENING}{submitted}' at 'maxResults'")),
                "case {operation} maxResults {submitted}: the clause must quote the number it \
                 refused at the member it sat at, got {body}"
            );
            assert!(
                !message.contains(VALUELESS_OPENING),
                "case {operation} maxResults {submitted}: the refusal must state a value half, \
                 got {body}"
            );
        }
    }
}

#[tokio::test]
async fn a_nested_member_outside_its_range_states_its_number_too() {
    let router = router();

    // The rule holds wherever a `@range` member sits: a widget's `width` (2..6) and
    // `height` (4..10) are nested under a list element, on a create and on an update.
    let members = [("width", 2_i64, 6_i64), ("height", 4, 10)];
    for (member, min, max) in members {
        for (submitted, requirement) in outside(min, max) {
            let requests = [
                (
                    "CreateDashboard",
                    json!({
                        "name": format!("Nested {member} {submitted}"),
                        "widgets": [widget("Spend", json!({member: submitted}))]
                    }),
                ),
                (
                    "UpdateDashboard",
                    json!({
                        "arn": WELL_FORMED_DASHBOARD_ARN,
                        "name": "Updated Dashboard",
                        "widgets": [widget("Spend", json!({member: submitted}))]
                    }),
                ),
            ];
            for (operation, request) in requests {
                let (status, body) = call(&router, operation, &request).await;
                assert_eq!(
                    status, 400,
                    "case {operation} {member} {submitted}: expected HTTP 400, got {status}: \
                     {body}"
                );
                let message = error_message(&body);
                let path = format!("widgets.1.member.{member}");
                assert_eq!(
                    message,
                    one_error(&range_clause(submitted, &path, &requirement)),
                    "case {operation} {member} {submitted}: expected the clause to quote the \
                     number beside the nested member and the bound, got {message:?}"
                );
                assert!(
                    message.contains(&format!("{VALUE_HALF_OPENING}{submitted}' at '{path}'")),
                    "case {operation} {member} {submitted}: the clause must quote the number \
                     it refused at the member it sat at, got {body}"
                );
                assert!(
                    !message.contains(VALUELESS_OPENING),
                    "case {operation} {member} {submitted}: the refusal must state a value \
                     half, got {body}"
                );
            }
        }
    }
}

/// The records a page of the shared listing guard is taken over, keyed by ARN the way every
/// resource map of this service is. Three of them, so a page size the range admits is a page
/// with records on it and a cursor behind it.
fn stored_records() -> BTreeMap<String, String> {
    (1..=3)
        .map(|index| {
            let arn = format!("arn:aws:bcm-dashboards::000000000000:dashboard/{index:08x}");
            (arn.clone(), arn)
        })
        .collect()
}

/// The page sizes below the modelled minimum this test submits at BOTH layers: the integers
/// just under it and the magnitude an `integer` member reaches at that end.
const PAGE_SIZES_BELOW_THE_MINIMUM: [i32; 5] = [0, -1, -4, -1_000_000, i32::MIN];

/// A page size outside the modelled range is stated with the one sentence of its class
/// whichever LAYER refused it — the boundary walk over the wire, or the page-size guard the
/// listings share, which applies the same `@range` minimum itself.
///
/// The guard is exercised directly ([`listing_page`] is the shared implementation both
/// listings page through): the boundary refuses a page size under the minimum before any
/// handler runs, so no request reaches it, and a sentence of its own there would be a second
/// wording of this class waiting for the day one does. Each number submitted is read back from
/// the boundary's own refusal of the SAME number, so the two layers are compared against each
/// other rather than against a sentence spelled twice.
#[tokio::test]
async fn both_layers_applying_the_page_size_range_state_one_sentence() {
    let router = router();
    let records = stored_records();

    // `maxResults` is the same member with the same range on both listings
    // (`smithy_query(query="operation",operation="ListDashboards,ListScheduledReports")` —
    // `MaxResults`, range {min 1, max 100}), and one guard serves both resource maps.
    let listings = [
        ("ListDashboards", DASHBOARD_RESOURCE_TYPE),
        ("ListScheduledReports", SCHEDULED_REPORT_RESOURCE_TYPE),
    ];
    for (operation, resource_type) in listings {
        for submitted in PAGE_SIZES_BELOW_THE_MINIMUM {
            let (status, body) = call(&router, operation, &json!({"maxResults": submitted})).await;
            assert_eq!(
                status, 400,
                "case {operation} maxResults {submitted}: expected HTTP 400, got {status}: {body}"
            );
            assert!(
                error_code(&body).ends_with("ValidationException"),
                "case {operation} maxResults {submitted}: expected ValidationException, got \
                 {:?}: {body}",
                error_code(&body)
            );
            let at_the_boundary = error_message(&body);

            let refusal = listing_page(&records, None, submitted, resource_type, String::clone)
                .err()
                .unwrap_or_else(|| {
                    panic!(
                        "case {operation} maxResults {submitted}: a page size under the minimum \
                         is no page any listing can serve"
                    )
                });
            let at_the_guard = refusal.message(operation);

            assert_eq!(
                at_the_guard, at_the_boundary,
                "case {operation} maxResults {submitted}: both layers must state one sentence, \
                 the guard stated {at_the_guard:?} and the boundary {at_the_boundary:?}"
            );
            assert_eq!(
                at_the_guard,
                one_error(&range_clause(
                    i64::from(submitted),
                    "maxResults",
                    &at_least(1)
                )),
                "case {operation} maxResults {submitted}: expected the clause to quote the \
                 number beside the member and the bound, got {at_the_guard:?}"
            );
            assert!(
                at_the_guard.contains(&format!("{VALUE_HALF_OPENING}{submitted}' at 'maxResults'"))
                    && !at_the_guard.contains(VALUELESS_OPENING),
                "case {operation} maxResults {submitted}: the refusal must quote the number it \
                 refused, got {at_the_guard:?}"
            );
        }

        // The positive control: every page size the range admits is a page the guard serves,
        // so what it refuses above is the class's own domain and not a page size.
        for admitted in [1_i32, 2, 100] {
            let page = listing_page(&records, None, admitted, resource_type, String::clone)
                .unwrap_or_else(|refusal| {
                    panic!(
                        "case {operation} maxResults {admitted}: {admitted} is inside the range, \
                         got {refusal:?}"
                    )
                });
            let expected = usize::try_from(admitted)
                .expect("a positive page size")
                .min(records.len());
            assert_eq!(
                page.items.len(),
                expected,
                "case {operation} maxResults {admitted}: expected {expected} of the {} stored \
                 records, got {:?}",
                records.len(),
                page.items
            );
            assert_eq!(
                page.next_token.is_some(),
                page.items.len() < records.len(),
                "case {operation} maxResults {admitted}: a cursor is owed exactly while records \
                 remain, got {:?}",
                page.next_token
            );
        }
    }
}
