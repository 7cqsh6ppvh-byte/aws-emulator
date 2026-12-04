// SPDX-License-Identifier: CC0-1.0

//! What `GetResourcePolicy` treats as an existing resource, end to end over the
//! awsJson1_0 wire.
//!
//! RULE under test: the read of the resource-based policy attached to a billing
//! view refuses with its modeled `ResourceNotFoundException` (404) exactly the
//! ARNs that name no billing view of this account — the error is documented for
//! "the specified ARN in the request doesn't exist"
//! (`smithy_query(query="shape", shape="ResourceNotFoundException")`) — and
//! answers every ARN that names one with 200 reporting that ARN, carrying the
//! `policy` member only while a document is attached to it:
//! `GetResourcePolicyResponse$resourceArn` is `@required` and `policy` is not
//! (`smithy_query(query="operation", operation="GetResourcePolicy")`), so "this
//! resource carries no document" is a 200 with that member absent.
//!
//! Existence is the same question `GetBillingView` answers over the same ARN, so
//! every row here is cross-checked against that read: the two agree on which
//! ARNs name a view, and refuse the ones that do not with the identical payload.
//!
//! The rows span what the rule generalises over: which `BillingViewType` owns
//! the ARN (the managed `PRIMARY` view, a `CUSTOM` view a caller created, a
//! `BILLING_GROUP` view projected from a Billing Conductor group, which this
//! service stores no record of), how the view was reached (created directly,
//! derived from another custom view), the form of a resource id no view answers
//! to (the shortest and longest the member's pattern admits, a nested one, one
//! spelling its punctuation, another partition, another resource-type segment),
//! and how an ARN stops naming a view (the view is deleted, the projected
//! group's record is removed).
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

/// The whole sentence a refusal of an ARN naming no billing view must serialize,
/// written out here independently of the service code that builds it.
fn expected_message(arn: &str) -> String {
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

/// The `GetBillingView` answer for `arn` — the read that says whether a billing
/// view exists, used here as the oracle the policy read must agree with.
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

/// Assert the policy read answers `arn` as an EXISTING resource carrying no
/// attached document, and that the existence oracle agrees.
async fn assert_exists_without_document(router: &MultiServiceRouter, case: &str, arn: &str) {
    let (status, body) = get_policy(router, arn).await;
    assert_eq!(
        status, 200,
        "case {case:?}: an ARN that names a billing view is answered, got {status} {body:?}"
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

    let (oracle_status, oracle_body) = get_view(router, arn).await;
    assert_eq!(
        oracle_status, 200,
        "case {case:?}: GetBillingView must resolve the same ARN, got {oracle_status} \
         {oracle_body:?}"
    );
}

/// Assert the policy read refuses `arn` as naming no billing view at all, in
/// this service's one form for that case.
async fn assert_does_not_exist(router: &MultiServiceRouter, case: &str, arn: &str) {
    let (status, body) = get_policy(router, arn).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (404, "ResourceNotFoundException"),
        "case {case:?}: expected 404 ResourceNotFoundException, got {status} {body:?}"
    );
    assert_eq!(
        message(&body),
        expected_message(arn),
        "case {case:?}: expected {:?}, got {:?}",
        expected_message(arn),
        message(&body)
    );
    assert_eq!(
        body["resourceId"].as_str(),
        Some(arn),
        "case {case:?}: expected the unresolvable ARN as resourceId, got {body:?}"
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
async fn every_billing_view_of_this_account_is_answered_whether_it_carries_a_document_or_not() {
    let (router, engine) = emulator_with_engine();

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
    let projected = record_group(&engine, "1000000001", "finance-group");

    let rows = [
        ("the account's managed PRIMARY view", PRIMARY_ARN.to_string()),
        ("a CUSTOM view drawing from the PRIMARY view", custom.clone()),
        ("a CUSTOM view derived from another CUSTOM view", derived),
        ("a CUSTOM view whose name spells punctuation", punctuated),
        (
            "a BILLING_GROUP view projected from a billing group",
            projected.clone(),
        ),
    ];

    for (case, arn) in rows {
        assert_exists_without_document(&router, case, &arn).await;
    }
}

#[tokio::test]
async fn an_arn_naming_no_billing_view_is_the_only_resource_not_found() {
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
    let forgotten = record_group(&engine, "2000000002", "ops-group");
    forget_group(&engine, "2000000002");

    // The resource-id forms come from the `ResourceArn` pattern quoted in this
    // suite's module docs: its character class repeated 0..70 times followed by
    // one alphanumeric character, so the shortest resource part it admits is one
    // character and the longest 71.
    let longest = format!("billingview/{}abcd", "long-".repeat(11));
    let rows = [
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
        assert_does_not_exist(&router, case, &arn).await;
    }

    // The oracle agrees for every one of those ARNs the `BillingViewArn` member
    // admits — the two reads cannot disagree about whether a view exists.
    for arn in [
        billing_arn("billingview/never-created"),
        deleted,
        billing_arn("billingview/custom/nested/never-created"),
    ] {
        let (status, body) = get_view(&router, &arn).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {arn:?}: GetBillingView must refuse the same ARN, got {status} {body:?}"
        );
        assert_eq!(
            message(&body),
            expected_message(&arn),
            "case {arn:?}: both reads refuse an unresolvable ARN identically, got {:?}",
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

    let first = get_policy(&router, &view).await;
    let second = get_policy(&router, &view).await;
    assert_eq!(
        first, second,
        "two identical reads must answer the same, got {first:?} then {second:?}"
    );
    assert_eq!(
        first.0, 200,
        "a view that exists and carries no document is answered, got {first:?}"
    );
    assert_eq!(
        snapshot(),
        before,
        "the read must leave the store untouched:\nbefore {before}\nafter  {}",
        snapshot()
    );
}
