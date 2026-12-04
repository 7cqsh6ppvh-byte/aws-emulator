// SPDX-License-Identifier: CC0-1.0

//! Which billing views the ARN-addressed source-view writers consider to EXIST,
//! end to end over the awsJson1_0 wire.
//!
//! One rule: a handler of this plane that identifies a billing view by ARN
//! decides existence against every view a read of this plane reports — the ones
//! this service stores and the `BILLING_GROUP` ones it derives from the billing
//! groups Billing Conductor holds — so a view it reports that is not `CUSTOM` is
//! refused for the KIND of view it is (the modeled `ValidationException`, HTTP
//! 400, naming `arn`), and the modeled `ResourceNotFoundException` (HTTP 404) is
//! reserved for an ARN no view of the account answers to at all. One ARN
//! therefore gets one existence answer from the whole service, and the two halves
//! of a source-view association — `AssociateSourceViews` and
//! `DisassociateSourceViews` — refuse the same ARN the same way.
//!
//! The rows differ along what the rule generalises over: whether the view at the
//! ARN is stored or derived, which `BillingViewType` it carries (every managed
//! value the model declares, source
//! `smithy_query(query="shape", shape="BillingViewType")`, exposed as
//! `ops::types::BILLING_VIEW_TYPE_VALUES`), the shape of the derived view's
//! resource id, how many source views the request names, and whether it names
//! ones the view holds, ones another view holds, or ones nothing is stored under.
//! The controls are a `CUSTOM` view, whose sources are still removed, and the
//! ARNs that genuinely name nothing — including a derived ARN of a billing group
//! the other service never held and one it no longer holds.
//!
//! The harness (`call`, `error_code`, `plant_view`, …) is the one
//! `billing_views.rs` owns, the billing-group world is
//! `billing_group_billing_views.rs`'s, and the create is
//! `source_view_disassociation.rs`'s.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

use crate::billing_group_billing_views::{
    forget_group, group_view_arn, groups, record_group, Group,
};
use crate::billing_views::{
    call, emulator_with_engine, error_code, plant_view, ABSENT_ARN, PRIMARY_ARN,
};
use crate::managed_view_source_views::managed_types;
use crate::rejection_fidelity::message;
use crate::source_view_disassociation::{create_view, source_arn};

/// AWS's sentence for disassociating source views from a view that is not
/// `CUSTOM`: fixed text for the error class, carrying nothing of the request.
const NOT_CUSTOM_SENTENCE: &str = "Only custom billing views can have source views disassociated";

/// The `BillingViewType` a billing group's view carries.
const BILLING_GROUP: &str = "BILLING_GROUP";

// The managed `BillingViewType` catalogue — every value the model declares except
// `CUSTOM`, read off `ops::types::BILLING_VIEW_TYPE_VALUES` — is
// `managed_view_source_views.rs`'s `managed_types`, reused here.

/// The world every row is asserted in: the billing groups of
/// `billing_group_billing_views.rs` recorded in Billing Conductor's own store,
/// so this account has one derived `BILLING_GROUP` view per group, plus one
/// stored view per managed `BillingViewType` beside the `PRIMARY` view the
/// account stands up with.
///
/// A stored managed view is planted the way the service would hold one: no
/// modelled operation of this service mints a view of a type it manages.
fn world() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>, Vec<Group>) {
    let (router, engine) = emulator_with_engine();
    let held = groups();
    for group in &held {
        record_group(&engine, group);
    }
    for view_type in managed_types() {
        if view_type == "PRIMARY" {
            // The account already stands up holding exactly one of these.
            continue;
        }
        let arn = stored_managed_arn(view_type);
        plant_view(&engine, &arn, |view| {
            view.billing_view_type = view_type.to_string();
            view.name = format!("stored-{}", view_type.to_lowercase());
            view.description = None;
            view.source_views.clear();
            view.tags.clear();
        });
    }
    (router, engine, held)
}

/// The ARN the stored view of managed type `view_type` is planted under.
fn stored_managed_arn(view_type: &str) -> String {
    source_arn(&format!("stored-{}", view_type.to_lowercase()))
}

/// Every ARN of this world that a read of the plane reports and that is not
/// `CUSTOM`: each derived billing-group view, and each stored managed view.
fn views_this_plane_reports(held: &[Group]) -> Vec<(String, String)> {
    let mut reported: Vec<(String, String)> = held
        .iter()
        .map(|group| {
            (
                format!("the derived view of billing group {}", group.id),
                group_view_arn(group.id),
            )
        })
        .collect();
    for view_type in managed_types() {
        let (what, arn) = if view_type == "PRIMARY" {
            (
                "the account's stored PRIMARY view".to_string(),
                PRIMARY_ARN.to_string(),
            )
        } else {
            (
                format!("a stored {view_type} view"),
                stored_managed_arn(view_type),
            )
        };
        reported.push((what, arn));
    }
    reported
}

/// The `name`s a refusal's `fieldList` carries.
fn field_names(body: &Value) -> Vec<String> {
    body["fieldList"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| entry["name"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The `billingViewType` `GetBillingView` reports for `arn`, asserted to be
/// served: the read that says the view exists on this plane at all.
async fn reported_type(router: &MultiServiceRouter, case: &str, arn: &str) -> String {
    let (status, body) = call(router, "GetBillingView", &json!({ "arn": arn })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetBillingView({arn}), got {status} {body:?}"
    );
    body["billingView"]["billingViewType"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn a_view_this_plane_reports_is_refused_for_its_kind_and_never_as_absent() {
    let (router, engine, held) = world();
    // The sources the requests name exist as views of their own, so no row's
    // answer can turn on a source that is missing rather than on the target.
    let sources: Vec<String> = (0..3).map(|i| source_arn(&format!("pvr-src-{i}"))).collect();
    let other = create_view(
        &router,
        &engine,
        "a custom view holding the named sources",
        "pvr-other",
        &sources,
    )
    .await;

    // The requests differ in how many source views they name and in whether any
    // view holds them: none of that may reach the decision, which is about the
    // KIND of view the ARN names.
    let requests: Vec<(&str, Vec<String>)> = vec![
        ("one stored source view", vec![sources[0].clone()]),
        ("three stored source views", sources.clone()),
        (
            "a source view another view holds",
            vec![other.clone(), sources[1].clone()],
        ),
        (
            "a source view nothing is stored under",
            vec![source_arn("pvr-never-stored")],
        ),
    ];

    for (what, arn) in views_this_plane_reports(&held) {
        // The plane reports this view, and reports it as one the service
        // maintains: that is the premise of every row below.
        let view_type = reported_type(&router, &what, &arn).await;
        assert_ne!(
            view_type, "CUSTOM",
            "case {what:?}: this row is about a view the service maintains, got {view_type:?}"
        );

        for (asked, named) in &requests {
            let case = format!("{what}, {asked}");
            let request = json!({ "arn": arn, "sourceViews": named });

            let (status, body) = call(&router, "DisassociateSourceViews", &request).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ValidationException"),
                "case {case:?}: a view this plane reports must be refused for its kind, \
                 got {status} {body:?}"
            );
            assert_eq!(
                message(&body),
                NOT_CUSTOM_SENTENCE,
                "case {case:?}: expected {NOT_CUSTOM_SENTENCE:?}, got {:?}",
                message(&body)
            );
            assert_eq!(
                field_names(&body),
                vec!["arn".to_string()],
                "case {case:?}: the refusal names the member it was decided from, got {body:?}"
            );

            // The other half of the same association answers the same existence
            // answer for the same ARN: a caller that discovered the refusal
            // shape from one is not handed a 404 by the other.
            let (status, mirror) = call(&router, "AssociateSourceViews", &request).await;
            assert_eq!(
                (status, error_code(&mirror).as_str()),
                (400, "ValidationException"),
                "case {case:?}: AssociateSourceViews must refuse the same ARN the same way, \
                 got {status} {mirror:?}"
            );
        }

        // Nothing any refused call did changed what the next caller reads.
        let after = reported_type(&router, &format!("{what}, after every refusal"), &arn).await;
        assert_eq!(
            after, view_type,
            "case {what:?}: a refused write leaves the view as it was, got {after:?}"
        );
    }
}

#[tokio::test]
async fn only_an_arn_no_view_answers_to_is_the_modeled_not_found() {
    let (router, engine, held) = world();
    let removed = &held[1];
    let gone = group_view_arn(removed.id);

    // While the other service holds the group, its derived view is reported and
    // refused for its kind — the control for the rows below.
    let view_type = reported_type(&router, "the group's view while it is held", &gone).await;
    assert_eq!(
        view_type, BILLING_GROUP,
        "case \"the group's view while it is held\": expected a {BILLING_GROUP} view, \
         got {view_type:?}"
    );
    forget_group(&engine, removed);

    // (case, an ARN no view of this account answers to)
    let absent: Vec<(&str, String)> = vec![
        ("an arn nothing is stored under", ABSENT_ARN.to_string()),
        (
            "the derived arn of a billing group that service never held",
            group_view_arn("9000000009"),
        ),
        (
            "the derived arn of a billing group that service no longer holds",
            gone.clone(),
        ),
    ];

    for (case, arn) in absent {
        // The read of the plane agrees: no view answers to this ARN.
        let (status, body) = call(&router, "GetBillingView", &json!({ "arn": arn })).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected GetBillingView to report no such view, got {status} {body:?}"
        );

        for operation in ["DisassociateSourceViews", "AssociateSourceViews"] {
            let (status, body) = call(
                &router,
                operation,
                &json!({ "arn": arn, "sourceViews": [PRIMARY_ARN] }),
            )
            .await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (404, "ResourceNotFoundException"),
                "case {case:?}: expected 404 ResourceNotFoundException from {operation}, \
                 got {status} {body:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_custom_view_still_has_exactly_the_sources_it_names_removed() {
    let (router, engine, held) = world();
    let derived = group_view_arn(held[0].id);
    let sources: Vec<String> = (0..3).map(|i| source_arn(&format!("pvk-src-{i}"))).collect();
    let arn = create_view(
        &router,
        &engine,
        "the custom control view",
        "pvk-view",
        &sources,
    )
    .await;

    // The widened existence check changes nothing for the view whose association
    // the caller does own: the removal is still the set difference.
    let (status, answer) = call(
        &router,
        "DisassociateSourceViews",
        &json!({ "arn": arn, "sourceViews": [sources[0].clone(), source_arn("pvk-not-held")] }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the custom control view\": expected 200, got {status} {answer:?}"
    );
    let (status, listed) =
        call(&router, "ListSourceViewsForBillingView", &json!({ "arn": arn })).await;
    assert_eq!(
        status, 200,
        "case \"the custom control view\": expected the list to answer, got {status} {listed:?}"
    );
    let kept: Vec<String> = listed["sourceViews"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| entry.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        kept,
        sources[1..].to_vec(),
        "case \"the custom control view\": expected the set difference, got {kept:?}"
    );

    // And the derived view beside it is still reported, unchanged by any of it.
    let view_type = reported_type(&router, "the derived view afterwards", &derived).await;
    assert_eq!(
        view_type, BILLING_GROUP,
        "case \"the derived view afterwards\": expected a {BILLING_GROUP} view, got {view_type:?}"
    );
}
