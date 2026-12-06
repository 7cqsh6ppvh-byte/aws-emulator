// SPDX-License-Identifier: CC0-1.0

//! What `GetResourcePolicy` treats as a resource of the resource-policy surface,
//! end to end over the awsJson1_0 wire.
//!
//! RULE under test: the read of the resource-based policy attached to a billing
//! view has one kind of resource — a `CUSTOM` billing view of the caller's
//! account, the only view a document can be attached to, since a view the
//! service manages is shared by the service itself. So every ARN that names no
//! such view is refused with the modeled `ResourceNotFoundException` (404),
//! whether it names a managed view or no view at all, and every ARN that names
//! one is answered 200 reporting that ARN, carrying the `policy` member only
//! while a document is attached to it:
//! `GetResourcePolicyResponse$resourceArn` is `@required` and `policy` is not
//! (`smithy_query(query="operation", operation="GetResourcePolicy")`), so "this
//! resource carries no document" is a 200 with that member absent.
//!
//! Whether a billing VIEW exists is a different question, and the one
//! `GetBillingView` answers — its resource is every billing view, managed ones
//! included — so every row here is cross-checked against that read: an ARN this
//! surface refuses may still resolve there, and the refusals of an ARN naming
//! nothing are each in their own surface's form.
//!
//! The rows span what the rule generalises over: which `BillingViewType` owns
//! the ARN (the managed `PRIMARY` view, a `CUSTOM` view a caller created, a
//! `BILLING_GROUP` view projected from a Billing Conductor group, which this
//! service stores no record of), how the view was reached (created directly,
//! derived from another custom view), the form of a resource id no view answers
//! to (the shortest and longest the member's pattern admits, a nested one, one
//! spelling its punctuation, another partition, another resource-type segment),
//! and how an ARN stops naming a view (the view is deleted, the projected
//! group's record is removed). The whole `BillingViewType` catalogue is spanned
//! by `resource_policy_view_type.rs`.
//!
//! The `ResourceArn` member's pattern
//! (`^arn:aws[a-z-]*:(billing)::[0-9]{12}:[a-zA-Z0-9/:_\+=\.\@-]{0,70}[a-zA-Z0-9]$`)
//! is what bounds the resource-id forms below, so every row reaches the handler
//! rather than the boundary validator.
//!
//! The harness (`call`, `emulator_with_engine`, `error_code`, `ACCOUNT_ID`,
//! `PRIMARY_ARN`) is the one `billing_views.rs` owns; the document a SHARED view
//! carries is `shared_view_resource_policy.rs`.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_billingconductor_awsbillingconductor::state as billing_conductor;
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, emulator_with_engine, error_code, ACCOUNT_ID, PRIMARY_ARN};
use crate::rejection_fidelity::message;

/// The `resourceType` every billing-view refusal of this service reports.
const BILLING_VIEW_RESOURCE_TYPE: &str = "billingview";

/// The whole sentence a refusal of the policy surface must serialize, written
/// out here independently of the service code that builds it: fixed text, so an
/// ARN is reported in the error's modeled members and never in the message.
const NO_POLICY_RESOURCE_MESSAGE: &str = "The custom billing view does not exist.";

/// The whole sentence the reads of the view PLANE refuse an ARN naming no
/// billing view with — a different surface, with its own form, which is why the
/// policy refusal above is asserted separately.
fn view_plane_message(arn: &str) -> String {
    format!("[{arn}] is an invalid billing view arn")
}

/// A `billing` ARN of this account over the resource part `resource`.
fn billing_arn(resource: &str) -> String {
    format!("arn:aws:billing::{ACCOUNT_ID}:{resource}")
}

/// The `GetResourcePolicy` answer for `resource_arn`.
async fn get_policy(router: &MultiServiceRouter, resource_arn: &str) -> (u16, Value) {
    call(
        router,
        "GetResourcePolicy",
        &json!({ "resourceArn": resource_arn }),
    )
    .await
}

/// The `GetBillingView` answer for `arn` — the read whose resource is every
/// billing view, used here as the control the policy read is compared against.
async fn get_view(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    call(router, "GetBillingView", &json!({ "arn": arn })).await
}

/// Create one `CUSTOM` billing view named `name`, drawing from `sources`, and
/// return its ARN. `token` is the request's `clientToken`, whose own pattern
/// (`^[a-zA-Z0-9-]+$`) admits less than a view name does.
async fn create_view(
    router: &MultiServiceRouter,
    name: &str,
    token: &str,
    sources: &[String],
) -> String {
    let (status, body) = call(
        router,
        "CreateBillingView",
        &json!({ "name": name, "sourceViews": sources, "clientToken": token }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup {name:?}: expected CreateBillingView to answer 200, got {status} {body:?}"
    );
    body["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup {name:?}: CreateBillingView answered no arn: {body:?}"))
        .to_string()
}

/// Record one billing group in Billing Conductor's own store, the way its
/// `CreateBillingGroup` records one, and answer the ARN of the `BILLING_GROUP`
/// billing view that group projects onto this plane.
fn record_group(engine: &Arc<engine::InMemoryEngine>, group_id: &str, name: &str) -> String {
    let state =
        engine.state::<billing_conductor::ComAmazonawsBillingconductorAwsbillingconductorState>();
    let arn = billing_conductor::billing_group_arn(group_id);
    {
        let mut state = state.lock();
        state.billing_groups.insert(
            arn.clone(),
            billing_conductor::BillingGroupRecord {
                arn: arn.clone(),
                name: name.to_string(),
                creation_time_millis: 1_735_689_600_000,
                last_modified_time_millis: 1_735_689_600_000,
                ..Default::default()
            },
        );
    }
    service_com_amazonaws_billing_awsbilling::state::billing_group_view_arn(&arn).unwrap_or_else(
        || panic!("setup: the group {group_id:?} must project a billing view ARN"),
    )
}

/// Remove a billing group from Billing Conductor's store, the way its
/// `DeleteBillingGroup` removes one: the view it projected is then no resource of
/// this plane either.
fn forget_group(engine: &Arc<engine::InMemoryEngine>, group_id: &str) {
    let state =
        engine.state::<billing_conductor::ComAmazonawsBillingconductorAwsbillingconductorState>();
    let mut state = state.lock();
    state
        .billing_groups
        .remove(&billing_conductor::billing_group_arn(group_id));
}

/// Assert the policy read answers `arn` as one of its resources, carrying no
/// attached document, and that the view-plane read resolves it too.
async fn assert_is_a_policy_resource(router: &MultiServiceRouter, case: &str, arn: &str) {
    let (status, body) = get_policy(router, arn).await;
    assert_eq!(
        status, 200,
        "case {case:?}: an ARN that names a custom billing view is answered, got {status} \
         {body:?}"
    );
    assert_eq!(
        body["resourceArn"].as_str(),
        Some(arn),
        "case {case:?}: the answer must report the ARN it resolved, got {body:?}"
    );
    assert!(
        body.get("policy").is_none(),
        "case {case:?}: a resource nothing has attached a document to reports no policy, \
         got {body:?}"
    );

    let (control_status, control_body) = get_view(router, arn).await;
    assert_eq!(
        control_status, 200,
        "case {case:?}: GetBillingView must resolve the same ARN, got {control_status} \
         {control_body:?}"
    );
}

/// Assert the policy read refuses `arn` as naming no resource of its own, in
/// this surface's one form for that case.
async fn assert_is_no_policy_resource(router: &MultiServiceRouter, case: &str, arn: &str) {
    let (status, body) = get_policy(router, arn).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (404, "ResourceNotFoundException"),
        "case {case:?}: expected 404 ResourceNotFoundException, got {status} {body:?}"
    );
    assert_eq!(
        message(&body),
        NO_POLICY_RESOURCE_MESSAGE,
        "case {case:?}: expected {NO_POLICY_RESOURCE_MESSAGE:?}, got {:?}",
        message(&body)
    );
    assert_eq!(
        body["resourceId"].as_str(),
        Some(arn),
        "case {case:?}: expected the requested ARN as resourceId, got {body:?}"
    );
    assert_eq!(
        body["resourceType"].as_str(),
        Some(BILLING_VIEW_RESOURCE_TYPE),
        "case {case:?}: expected the billing-view resourceType, got {body:?}"
    );
    assert!(
        body.get("policy").is_none(),
        "case {case:?}: a refusal reports no policy, got {body:?}"
    );
}

#[tokio::test]
async fn every_custom_billing_view_of_this_account_is_answered_whether_it_carries_a_document_or_not()
{
    let (router, _engine) = emulator_with_engine();

    let custom = create_view(
        &router,
        "policy-existence-custom",
        "policy-existence-custom",
        &[PRIMARY_ARN.to_string()],
    )
    .await;
    let derived = create_view(
        &router,
        "policy-existence-derived",
        "policy-existence-derived",
        std::slice::from_ref(&custom),
    )
    .await;
    // A name spelling the punctuation `BillingViewName` admits
    // (`^[ a-zA-Z0-9_\+=\.\-@]+$`, 1..128), so the row is not about one name form.
    let punctuated = create_view(
        &router,
        "policy.existence_name+=@-1",
        "policy-existence-punctuated",
        &[PRIMARY_ARN.to_string()],
    )
    .await;

    let rows = [
        ("a CUSTOM view drawing from the PRIMARY view", custom),
        ("a CUSTOM view derived from another CUSTOM view", derived),
        ("a CUSTOM view whose name spells punctuation", punctuated),
    ];

    for (case, arn) in rows {
        assert_is_a_policy_resource(&router, case, &arn).await;
    }
}

#[tokio::test]
async fn an_arn_that_is_no_custom_billing_view_is_refused_whether_it_names_a_view_or_nothing() {
    let (router, engine) = emulator_with_engine();

    // The ARN of a view that existed until it was deleted, and of a projected
    // view whose billing group its own service no longer holds: an ARN stops
    // naming a resource exactly when the resource stops existing.
    let deleted = create_view(
        &router,
        "policy-existence-deleted",
        "policy-existence-deleted",
        &[PRIMARY_ARN.to_string()],
    )
    .await;
    let (status, body) = call(&router, "DeleteBillingView", &json!({ "arn": deleted })).await;
    assert_eq!(
        status, 200,
        "setup: expected the delete to answer 200, got {status} {body:?}"
    );
    let projected = record_group(&engine, "1000000001", "finance-group");
    let forgotten = record_group(&engine, "2000000002", "ops-group");
    forget_group(&engine, "2000000002");

    // The resource-id forms come from the `ResourceArn` pattern quoted in this
    // suite's module docs: its character class repeated 0..70 times followed by
    // one alphanumeric character, so the shortest resource part it admits is one
    // character and the longest 71.
    let longest = format!("billingview/{}abcd", "long-".repeat(11));
    let rows = [
        // Views that DO exist, and are the service's own rather than the
        // account's: no document can be attached to either.
        ("the account's managed PRIMARY view", PRIMARY_ARN.to_string()),
        (
            "a BILLING_GROUP view projected from a billing group",
            projected.clone(),
        ),
        // ARNs no billing view answers to at all.
        (
            "a billingview resource id never created",
            billing_arn("billingview/never-created"),
        ),
        (
            "the shortest resource part the pattern admits",
            billing_arn("a"),
        ),
        ("the longest resource part the pattern admits", {
            assert_eq!(
                longest.len(),
                71,
                "setup: the longest resource part the pattern admits is 71 characters, \
                 got {longest:?}"
            );
            billing_arn(&longest)
        }),
        (
            "a nested billingview resource id",
            billing_arn("billingview/custom/nested/never-created"),
        ),
        (
            "every punctuation character the pattern admits",
            billing_arn("billingview/a_+=.-@:0"),
        ),
        (
            "a partition other than aws",
            format!("arn:aws-cn:billing::{ACCOUNT_ID}:billingview/never-created"),
        ),
        (
            "another resource-type segment of this service",
            billing_arn("budget/never-created"),
        ),
        ("the ARN of a view that was deleted", deleted.clone()),
        (
            "the ARN of a projected view whose group was removed",
            forgotten,
        ),
    ];

    for (case, arn) in rows {
        assert_is_no_policy_resource(&router, case, &arn).await;
    }

    // The control: the ARNs that name a VIEW still resolve through the read whose
    // resource is every billing view, so the refusals above are about the policy
    // surface's resource and not about the ARN being unresolvable.
    for (case, arn) in [
        ("the account's managed PRIMARY view", PRIMARY_ARN.to_string()),
        ("a BILLING_GROUP view projected from a billing group", projected),
    ] {
        let (status, body) = get_view(&router, &arn).await;
        assert_eq!(
            (status, body["billingView"]["arn"].as_str()),
            (200, Some(arn.as_str())),
            "case {case:?}: GetBillingView must resolve the ARN the policy read refused, \
             got {status} {body:?}"
        );
    }

    // And the ARNs that name NO view are refused by that read too, in its own
    // plane's form: each surface reports its own resource.
    for arn in [
        billing_arn("billingview/never-created"),
        deleted,
        billing_arn("billingview/custom/nested/never-created"),
    ] {
        let (status, body) = get_view(&router, &arn).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {arn:?}: GetBillingView must refuse an ARN naming no view, got {status} \
             {body:?}"
        );
        assert_eq!(
            message(&body),
            view_plane_message(&arn),
            "case {arn:?}: expected the view plane's own sentence, got {:?}",
            message(&body)
        );
    }
}

#[tokio::test]
async fn reading_the_policy_of_a_view_carrying_none_changes_nothing() {
    let (router, engine) = emulator_with_engine();
    let view = create_view(
        &router,
        "policy-existence-stable",
        "policy-existence-stable",
        &[PRIMARY_ARN.to_string()],
    )
    .await;

    let snapshot = || {
        let state = service_com_amazonaws_billing_awsbilling::state::service_state(&*engine)
            .expect("the billing state is reachable from the shared engine");
        let state = state.lock();
        format!("{:?}", state.billing_views)
    };
    let before = snapshot();

    for (case, arn) in [
        ("a custom view carrying no document", view.as_str()),
        ("the managed view this surface refuses", PRIMARY_ARN),
    ] {
        let first = get_policy(&router, arn).await;
        let second = get_policy(&router, arn).await;
        assert_eq!(
            first, second,
            "case {case:?}: two identical reads must answer the same, got {first:?} then \
             {second:?}"
        );
    }
    let (status, body) = get_policy(&router, &view).await;
    assert_eq!(
        status, 200,
        "a view that exists and carries no document is answered, got {status} {body:?}"
    );
    assert_eq!(
        snapshot(),
        before,
        "the read must leave the store untouched:\nbefore {before}\nafter  {}",
        snapshot()
    );
}
