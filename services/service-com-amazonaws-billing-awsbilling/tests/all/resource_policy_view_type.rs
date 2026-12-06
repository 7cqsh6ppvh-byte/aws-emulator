// SPDX-License-Identifier: CC0-1.0

//! Which billing views are resources of the resource-policy surface at all, end
//! to end over the awsJson1_0 wire.
//!
//! One rule: a resource-based policy is attached to a `CUSTOM` billing view and
//! to nothing else — every other `BillingViewType` names a view the service
//! maintains on the account's behalf, whose sharing is the service's own — so
//! `GetResourcePolicy` answers an ARN naming a custom view of the caller's
//! account and refuses every other ARN with the modeled
//! `ResourceNotFoundException` (404), reporting the ARN in the error's
//! `resourceId`/`resourceType` members and never in its message.
//!
//! Source for the type catalogue: `smithy_query(query="shape",
//! shape="BillingViewType")` — `["PRIMARY", "BILLING_GROUP", "CUSTOM",
//! "BILLING_TRANSFER", "BILLING_TRANSFER_SHOWBACK"]`, which the crate exposes as
//! `ops::types::BILLING_VIEW_TYPE_VALUES`; source for the error's members:
//! `smithy_query(query="shape", shape="ResourceNotFoundException")`.
//!
//! The rows span what the rule generalises over: EVERY managed type the model
//! declares, not only the one type an account starts with, and the ARN form the
//! refusal is asked about (a minted view's ARN, the account's default view, a
//! resource id nothing answers to). The control is the SAME stored record while
//! its type is `CUSTOM` — the type alone decides — and the ARNs that name a view
//! are read back through `GetBillingView`, whose resource is every billing view,
//! so each refusal is shown to be about this surface's resource rather than
//! about the ARN.
//!
//! The harness (`call`, `emulator_with_engine`, `error_code`, `PRIMARY_ARN`) is
//! the one `billing_views.rs` owns; the create is `source_view_disassociation.rs`'s
//! and the view-type write `refusal_message_text.rs`'s.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, emulator_with_engine, error_code, ACCOUNT_ID, PRIMARY_ARN};
use crate::managed_view_source_views::managed_types;
use crate::refusal_message_text::set_view_type;
use crate::rejection_fidelity::message;
use crate::source_view_disassociation::create_view;

/// `CUSTOM`, the one `BillingViewType` a caller's own view carries — the control
/// every row is compared against.
const CUSTOM: &str = "CUSTOM";

/// The whole sentence this surface refuses an ARN that is no custom billing view
/// with, written out here independently of the service code that builds it.
const NO_POLICY_RESOURCE_MESSAGE: &str = "The custom billing view does not exist.";

/// The `resourceType` a billing-view refusal of this service reports.
const BILLING_VIEW_RESOURCE_TYPE: &str = "billingview";

/// The `GetResourcePolicy` answer for `resource_arn`.
async fn get_policy(router: &MultiServiceRouter, resource_arn: &str) -> (u16, Value) {
    call(
        router,
        "GetResourcePolicy",
        &json!({ "resourceArn": resource_arn }),
    )
    .await
}

/// Assert the read answers `arn` as one of its resources, carrying no attached
/// document.
fn assert_answered(case: &str, arn: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 200,
        "case {case:?}: a custom billing view is a resource of this surface, got {status} \
         {body:?}"
    );
    assert_eq!(
        body["resourceArn"].as_str(),
        Some(arn),
        "case {case:?}: the answer must report the ARN it resolved, got {body:?}"
    );
    assert!(
        body.get("policy").is_none(),
        "case {case:?}: nothing has attached a document, so no policy is reported, got {body:?}"
    );
}

/// Assert the read refuses `arn` as no resource of this surface, and answer the
/// message it refused with so a caller can compare it across ARNs.
fn assert_refused(case: &str, arn: &str, status: u16, body: &Value) -> String {
    assert_eq!(
        (status, error_code(body).as_str()),
        (404, "ResourceNotFoundException"),
        "case {case:?}: expected 404 ResourceNotFoundException, got {status} {body:?}"
    );
    assert_eq!(
        message(body),
        NO_POLICY_RESOURCE_MESSAGE,
        "case {case:?}: expected {NO_POLICY_RESOURCE_MESSAGE:?}, got {:?}",
        message(body)
    );
    assert_eq!(
        body["resourceId"].as_str(),
        Some(arn),
        "case {case:?}: the ARN is reported as resourceId, got {body:?}"
    );
    assert_eq!(
        body["resourceType"].as_str(),
        Some(BILLING_VIEW_RESOURCE_TYPE),
        "case {case:?}: expected the billing-view resourceType, got {body:?}"
    );
    message(body)
}

#[tokio::test]
async fn only_a_custom_billing_view_is_a_resource_of_the_resource_policy_surface() {
    let (router, engine) = emulator_with_engine();

    for (index, view_type) in managed_types().iter().enumerate() {
        let arn = create_view(
            &router,
            &engine,
            view_type,
            &format!("policy-type-view-{index}"),
            &[PRIMARY_ARN.to_string()],
        )
        .await;

        // The control: the record as the create made it, a CUSTOM view, is a
        // resource of this surface.
        let case = format!("{view_type} view, while still CUSTOM");
        let (status, body) = get_policy(&router, &arn).await;
        assert_answered(&case, &arn, status, &body);

        // The same record, with nothing changed but its type: no longer a
        // resource of this surface.
        set_view_type(&engine, &arn, view_type);
        let case = format!("{view_type} view");
        let (status, body) = get_policy(&router, &arn).await;
        assert_refused(&case, &arn, status, &body);

        // The ARN still names a billing view, which is the read whose resource
        // every type is: the refusal above is about this surface's resource.
        let (status, body) = call(&router, "GetBillingView", &json!({ "arn": arn })).await;
        assert_eq!(
            (status, body["billingView"]["billingViewType"].as_str()),
            (200, Some(*view_type)),
            "case {case:?}: GetBillingView must still report the view and its type, got \
             {status} {body:?}"
        );

        // And back: the type alone decides, so restoring it makes the same
        // record a resource again.
        set_view_type(&engine, &arn, CUSTOM);
        let case = format!("{view_type} view, restored to CUSTOM");
        let (status, body) = get_policy(&router, &arn).await;
        assert_answered(&case, &arn, status, &body);
    }
}

#[tokio::test]
async fn the_refusal_sentence_is_the_same_whatever_arn_was_asked_about() {
    let (router, engine) = emulator_with_engine();

    // One managed view per ARN, plus the account's default view and two ARNs no
    // view answers to: the sentence is fixed text, so none of these resource ids
    // may reach it.
    let mut asked: Vec<(String, String)> = vec![
        ("the account's default view".to_string(), PRIMARY_ARN.to_string()),
        (
            "a resource id nothing answers to".to_string(),
            format!("arn:aws:billing::{ACCOUNT_ID}:billingview/absent-one"),
        ),
        (
            "a longer resource id nothing answers to".to_string(),
            format!("arn:aws:billing::{ACCOUNT_ID}:billingview/absent/two/deeper"),
        ),
    ];
    for (index, view_type) in managed_types().iter().enumerate() {
        let arn = create_view(
            &router,
            &engine,
            view_type,
            &format!("policy-sentence-view-{index}"),
            &[PRIMARY_ARN.to_string()],
        )
        .await;
        set_view_type(&engine, &arn, view_type);
        asked.push((format!("a {view_type} view"), arn));
    }

    for (case, arn) in &asked {
        let (status, body) = get_policy(&router, arn).await;
        let refused = assert_refused(case, arn, status, &body);
        let resource_id = arn.rsplit(':').next().unwrap_or_default();
        assert!(
            !refused.contains(resource_id),
            "case {case:?}: the sentence must carry nothing from the request, got {refused:?}"
        );
    }
}
