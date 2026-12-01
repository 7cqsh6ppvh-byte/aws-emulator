// SPDX-License-Identifier: CC0-1.0

//! What the two writers of a billing view's own lifecycle disclose about the ARN
//! they refuse, end to end over the awsJson1_0 wire.
//!
//! One rule: an operation whose contract is to EDIT or to END the life of a
//! `CUSTOM` billing view decides ELIGIBILITY before existence, so every
//! own-account ARN that names no `CUSTOM` view of the account — one a view of a
//! type the service manages is stored under, and one nothing is stored under at
//! all — draws the SAME refusal: 400 `ValidationException` stating which views
//! admit that action, carrying the request's own ARN in its one `fieldList`
//! entry and none of the members the not-found payload reports. So the two
//! inputs are indistinguishable on these operations, and a caller cannot learn
//! from them whether an own-account billing-view id resolves.
//!
//! The rows vary the operation, the members the request carries beside the
//! `arn`, the shape and length of the absent resource id, and the stored view's
//! `BillingViewType`, so neither the refusal nor its indistinguishability is
//! keyed to one request. The reads of the same ARNs are the contrast: a read
//! resolves the ARN to report the view, so it still answers the modelled
//! `ResourceNotFoundException` (404).
//!
//! The harness (`call`, `emulator_with_engine`, `plant_view`, …) is the one
//! `billing_views.rs` owns.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{
    call, emulator_with_engine, error_code, plant_view, ACCOUNT_ID, PRIMARY_ARN,
};
use crate::rejection_fidelity::message;

/// The one request member a lifecycle refusal names in its `fieldList`: the ARN
/// the request identified the view by. Source: the `arn` member of
/// `smithy_query(query="operation", operation="UpdateBillingView,DeleteBillingView")`.
const ARN_MEMBER: &str = "arn";

/// The modelled `ValidationException$reason` this service reports for a refusal
/// about a request member (`state::VALIDATION_REASON_FIELD`).
const FIELD_VALIDATION_FAILED: &str = "fieldValidationFailed";

/// The members the modelled `ResourceNotFoundException` reports and the
/// eligibility refusal must not: they would say that the ARN resolved to
/// nothing.
const NOT_FOUND_MEMBERS: [&str; 2] = ["resourceId", "resourceType"];

/// The sentence pair a lifecycle writer refuses an ineligible ARN with, for the
/// past participle of the action the request asked for
/// (`state::not_a_custom_view`).
fn eligibility_sentence(participle: &str) -> String {
    format!(
        "The Billing View ARN does not correspond to a Custom Billing View. \
         Only Custom Billing Views may be {participle}."
    )
}

/// Own-account ARNs no view is stored under, spanning the shape of the modelled
/// `BillingViewArn` resource id (`[a-zA-Z0-9/:_\+=\.\-@]{0,75}[a-zA-Z0-9]`, as
/// `smithy_query(query="operation", operation="UpdateBillingView")` reports the
/// `arn` member's pattern): the shortest id it admits, a plain one, a nested
/// path, every allowed punctuation character, and the longest id it admits.
fn absent_arns() -> Vec<(String, String)> {
    [
        "x",
        "lifecycle-probe-7",
        "nested/path:segment_2",
        "every.allowed+punctuation=is-here_@ok",
        // 75 body characters plus the closing alphanumeric one.
        "qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq9",
    ]
    .into_iter()
    .map(|resource_id| {
        (
            format!("nothing stored under {resource_id:?}"),
            format!("arn:aws:billing::{ACCOUNT_ID}:billingview/{resource_id}"),
        )
    })
    .collect()
}

/// Every `BillingViewType` beside `CUSTOM` names a view the service itself
/// maintains, so none of them may be edited or deleted by a caller. Source:
/// `smithy_query(query="shape", shape="BillingViewType")` — PRIMARY,
/// BILLING_GROUP, CUSTOM, BILLING_TRANSFER, BILLING_TRANSFER_SHOWBACK.
const MANAGED_VIEW_TYPES: [&str; 3] = [
    "BILLING_GROUP",
    "BILLING_TRANSFER",
    "BILLING_TRANSFER_SHOWBACK",
];

/// Store one view of `view_type` under its own ARN, as the service would hold a
/// view it manages (`CreateBillingView` mints `CUSTOM` views only), and hand
/// back the case name and the ARN.
fn plant_managed_views(engine: &Arc<engine::InMemoryEngine>) -> Vec<(String, String)> {
    let mut stored = vec![("a stored PRIMARY view".to_string(), PRIMARY_ARN.to_string())];
    for view_type in MANAGED_VIEW_TYPES {
        let arn = format!(
            "arn:aws:billing::{ACCOUNT_ID}:billingview/managed-{}",
            view_type.to_lowercase().replace('_', "-")
        );
        plant_view(engine, &arn, |view| {
            view.billing_view_type = view_type.to_string();
            view.name = format!("{view_type} view");
            view.description = Some(format!("a {view_type} view this account holds"));
            view.source_views.clear();
            view.tags.clear();
        });
        stored.push((format!("a stored {view_type} view"), arn));
    }
    stored
}

/// A well-formed `Expression` for the `dataFilterExpression` member: a billing
/// view's filter supports `LINKED_ACCOUNT`, tags and cost categories.
fn filter_expression() -> Value {
    json!({
        "dimensions": { "key": "LINKED_ACCOUNT", "values": [ACCOUNT_ID] },
        "timeRange": { "beginDateInclusive": 1, "endDateInclusive": 2 },
    })
}

/// One group of requests: the operation, the past participle its refusal names,
/// the case, and the members the request carries beside the `arn`.
fn lifecycle_requests() -> Vec<(&'static str, &'static str, &'static str, Value)> {
    vec![
        ("UpdateBillingView", "edited", "the arn alone", json!({})),
        (
            "UpdateBillingView",
            "edited",
            "a name",
            json!({ "name": "renamed" }),
        ),
        (
            "UpdateBillingView",
            "edited",
            "a description",
            json!({ "description": "mine now" }),
        ),
        (
            "UpdateBillingView",
            "edited",
            "a data filter expression",
            json!({ "dataFilterExpression": filter_expression() }),
        ),
        (
            "UpdateBillingView",
            "edited",
            "every member at once",
            json!({
                "name": "renamed",
                "description": "mine now",
                "dataFilterExpression": filter_expression(),
            }),
        ),
        ("DeleteBillingView", "deleted", "the arn alone", json!({})),
        (
            "DeleteBillingView",
            "deleted",
            "force withheld",
            json!({ "force": false }),
        ),
        (
            "DeleteBillingView",
            "deleted",
            "force asked for",
            json!({ "force": true }),
        ),
    ]
}

/// The request body for `arn` and the members a row carries beside it.
fn request_body(arn: &str, members: &Value) -> Value {
    let mut body = members.clone();
    body[ARN_MEMBER] = json!(arn);
    body
}

/// The refusal with the requested ARN replaced wherever it appears, so two
/// refusals of two different ARNs can be compared for everything BUT the ARN
/// each one echoes — the single variable part this refusal carries.
fn without_the_arn(body: &Value, arn: &str) -> Value {
    let rendered = serde_json::to_string(body).expect("the refusal body re-serializes");
    serde_json::from_str(&rendered.replace(arn, "<the requested arn>"))
        .expect("the rewritten refusal body parses")
}

/// The type, name and description `GetBillingView` reports for `arn`, or `None`
/// when the read is refused — the control that a refused lifecycle call wrote
/// nothing.
async fn read_view(router: &MultiServiceRouter, arn: &str) -> Option<(String, String, String)> {
    let (status, read) = call(router, "GetBillingView", &json!({ "arn": arn })).await;
    if status != 200 {
        return None;
    }
    let view = &read["billingView"];
    let member = |name: &str| view[name].as_str().unwrap_or_default().to_string();
    Some((
        member("billingViewType"),
        member("name"),
        member("description"),
    ))
}

#[tokio::test]
async fn an_absent_arn_and_a_stored_managed_view_draw_one_indistinguishable_lifecycle_refusal() {
    let (router, engine) = emulator_with_engine();
    let mut arns = absent_arns();
    arns.extend(plant_managed_views(&engine));

    for (operation, participle, members_case, members) in lifecycle_requests() {
        let expected_message = eligibility_sentence(participle);
        let mut normalised: Option<(String, Value)> = None;

        for (arn_case, arn) in &arns {
            let case = format!("{operation} with {members_case} on {arn_case}");
            let (status, body) = call(&router, operation, &request_body(arn, &members)).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected 400 ValidationException, got {status} {body:?}"
            );
            assert_eq!(
                message(&body),
                expected_message,
                "case {case:?}: expected the eligibility sentence, got {:?}",
                message(&body)
            );
            assert_eq!(
                (
                    body["reason"].as_str(),
                    body["fieldList"].as_array().map(Vec::len),
                    body["fieldList"][0]["name"].as_str(),
                ),
                (Some(FIELD_VALIDATION_FAILED), Some(1), Some(ARN_MEMBER)),
                "case {case:?}: expected one fieldList entry naming the arn member, got {body:?}"
            );
            assert!(
                body["fieldList"][0]["message"]
                    .as_str()
                    .is_some_and(|stated| stated.contains(arn.as_str())),
                "case {case:?}: the fieldList entry carries the requested ARN, got {:?}",
                body["fieldList"][0]["message"]
            );
            for member in NOT_FOUND_MEMBERS {
                assert!(
                    body.get(member).is_none(),
                    "case {case:?}: the refusal must not report {member:?}, got {body:?}"
                );
            }

            // Everything but the echoed ARN is the same refusal, whether this
            // account holds a view of another type under the ARN or holds
            // nothing there at all.
            let stripped = without_the_arn(&body, arn);
            match &normalised {
                None => normalised = Some((case, stripped)),
                Some((first_case, first)) => assert_eq!(
                    &stripped, first,
                    "case {case:?}: expected the refusal of {first_case:?}, got {stripped:?}"
                ),
            }
        }
    }
}

#[tokio::test]
async fn the_lifecycle_refusals_change_nothing_and_a_custom_view_still_takes_both_calls() {
    let (router, engine) = emulator_with_engine();
    let absent = absent_arns();
    let stored = plant_managed_views(&engine);

    let mut before = Vec::new();
    for (arn_case, arn) in &stored {
        let read = read_view(&router, arn).await;
        assert!(
            read.is_some(),
            "case {arn_case:?}: the view must read back before the refusals"
        );
        before.push(read);
    }

    for (operation, _, members_case, members) in lifecycle_requests() {
        for (arn_case, arn) in absent.iter().chain(stored.iter()) {
            let case = format!("{operation} with {members_case} on {arn_case}");
            let (status, body) = call(&router, operation, &request_body(arn, &members)).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected the eligibility refusal, got {status} {body:?}"
            );
        }
    }

    // Nothing the refusals touched moved: each stored view reports the type,
    // name and description it reported before, and no ARN the refusals named
    // came into existence.
    for ((arn_case, arn), expected) in stored.iter().zip(before) {
        let read = read_view(&router, arn).await;
        assert_eq!(
            read, expected,
            "case {arn_case:?}: a refused lifecycle call changes nothing, got {read:?}"
        );
    }
    for (arn_case, arn) in &absent {
        let (status, read) = call(&router, "GetBillingView", &json!({ "arn": arn })).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (404, "ResourceNotFoundException"),
            "case {arn_case:?}: the read of the same ARN resolves it, got {status} {read:?}"
        );
        assert_eq!(
            message(&read),
            format!("[{arn}] is an invalid billing view arn"),
            "case {arn_case:?}: the read states this service's ARN-validation sentence, got {:?}",
            message(&read)
        );
    }

    // The positive control: the ARN of a view that IS eligible takes both calls,
    // so the refusal above is about eligibility and not about the requests.
    let (status, created) = call(
        &router,
        "CreateBillingView",
        &json!({
            "name": "eligible-view",
            "sourceViews": [PRIMARY_ARN],
            "clientToken": "eligible-view",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"create a CUSTOM view\": got {status} {created:?}"
    );
    let custom_arn = created["arn"].as_str().unwrap_or_default().to_string();

    let (status, updated) = call(
        &router,
        "UpdateBillingView",
        &json!({ "arn": custom_arn, "name": "edited", "description": "mine now" }),
    )
    .await;
    assert_eq!(
        (status, updated["arn"].as_str()),
        (200, Some(custom_arn.as_str())),
        "case \"update a CUSTOM view\": got {status} {updated:?}"
    );
    assert_eq!(
        read_view(&router, &custom_arn).await,
        Some((
            "CUSTOM".to_string(),
            "edited".to_string(),
            "mine now".to_string()
        )),
        "case \"update a CUSTOM view\": the edit reads back"
    );

    let (status, deleted) = call(&router, "DeleteBillingView", &json!({ "arn": custom_arn })).await;
    assert_eq!(
        (status, deleted["arn"].as_str()),
        (200, Some(custom_arn.as_str())),
        "case \"delete a CUSTOM view\": got {status} {deleted:?}"
    );
    assert_eq!(
        read_view(&router, &custom_arn).await,
        None,
        "case \"delete a CUSTOM view\": the view is gone for the next caller"
    );
}
