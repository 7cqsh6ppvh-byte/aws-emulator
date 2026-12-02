// SPDX-License-Identifier: CC0-1.0

//! The billing views of an account follow the billing groups a client creates in
//! Billing Conductor, over the wire.
//!
//! RULE under test: "Accounts that use Billing Conductor also have BILLING_GROUP
//! billing views representing pro forma costs associated with each created
//! billing group" (`ListBillingViews`), so a billing group is reported by the
//! billing-view plane as one view of that type for as long as Billing Conductor
//! holds the group — and by none once a delete has taken it.
//!
//! Only a cross-service suite can pin this: the Billing crate's own
//! `tests/all/billing_group_billing_views.rs` tables every shape of the
//! projection, but it establishes each world by writing Billing Conductor's
//! records; here a client that speaks only HTTP calls
//! `BillingConductor:CreatePricingPlan`/`CreateBillingGroup`/`DeleteBillingGroup`
//! and the billing-view reads answer differently after each.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::billingconductor_payer_account::link_account_to_the_organization;

/// The region every request below is signed for; no assertion depends on it.
const REGION: &str = "us-east-1";

/// The `BillingViewType` of the view a billing group has
/// (`smithy_query(query="shape", shape="BillingViewType")`: "BILLING_GROUP - The
/// billing view for an Billing Conductor billing group").
const BILLING_GROUP: &str = "BILLING_GROUP";

/// A linked account of the consolidated billing family, which the second billing
/// group below holds: an account belongs to at most one billing group, so a
/// second group needs a second account.
const MEMBER_ACCOUNT: &str = "000000000007";

/// The account every emulated service presents.
fn account_id() -> &'static str {
    engine::emulator_account_id()
}

/// The ARN of the `PRIMARY` billing view the account owns by default.
fn primary_arn() -> String {
    format!("arn:aws:billing::{}:billingview/primary", account_id())
}

/// Billing, Organizations and Billing Conductor mounted on ONE engine, as
/// `core/router/src/lib.rs` mounts them, over the state a freshly booted
/// emulator holds.
fn build_router() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_billing_awsbilling::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_organizations_awsorganizationsv20161128::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_billingconductor_awsbillingconductor::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (engine, router)
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which
/// is the routing key the front door reads. The signature is never checked: the
/// router here runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0"
    )
}

/// One Billing call, over its awsJson1_0 wire.
async fn billing(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("billing.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AWSBilling.{operation}"))
        .header("authorization", authorization("billing"))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let decoded = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, decoded)
}

/// One Billing Conductor call, over its `restJson1` wire: the operation IS the
/// path.
async fn billingconductor(router: &MultiServiceRouter, path: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://billingconductor.{REGION}.amazonaws.com{path}"
        ))
        .header("host", format!("billingconductor.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("billingconductor"))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let decoded = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, decoded)
}

/// Create a pricing plan through Billing Conductor's own operation and answer
/// its ARN — a billing group's computation preference must name one.
async fn create_pricing_plan(router: &MultiServiceRouter, name: &str) -> String {
    let (status, plan) =
        billingconductor(router, "/create-pricing-plan", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "setup: expected CreatePricingPlan to answer 200, got {status} {plan:?}"
    );
    plan["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreatePricingPlan reports an Arn, got {plan:?}"))
        .to_string()
}

/// Create a billing group holding `account` through Billing Conductor's own
/// `CreateBillingGroup`, and answer the ARN it minted.
async fn create_billing_group(
    router: &MultiServiceRouter,
    name: &str,
    description: &str,
    account: &str,
    plan_arn: &str,
) -> String {
    let (status, group) = billingconductor(
        router,
        "/create-billing-group",
        &json!({
            "Name": name,
            "Description": description,
            "AccountGrouping": { "LinkedAccountIds": [account] },
            "ComputationPreference": { "PricingPlanArn": plan_arn },
            "PrimaryAccountId": account,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected CreateBillingGroup to answer 200, got {status} {group:?}"
    );
    group["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateBillingGroup reports an Arn, got {group:?}"))
        .to_string()
}

/// The ARN of the billing view the group `group_arn` names has: the group's own
/// id, which that ARN carries, inside a `billingview` resource id.
fn group_view_arn(group_arn: &str) -> String {
    let group_id = group_arn
        .rsplit('/')
        .next()
        .unwrap_or_else(|| panic!("a billing group ARN names the group: {group_arn}"));
    format!(
        "arn:aws:billing::{}:billingview/billing-group-{group_id}",
        account_id()
    )
}

/// Every billing view `request` lists, as (ARN, name, type), in the order the
/// answer carries them.
async fn listed(
    router: &MultiServiceRouter,
    case: &str,
    request: &Value,
) -> Vec<(String, String, String)> {
    let (status, body) = billing(router, "ListBillingViews", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListBillingViews, got {status} {body:?}"
    );
    body["billingViews"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the answer carries no billingViews: {body:?}"))
        .iter()
        .map(|view| {
            (
                view["arn"].as_str().unwrap_or_default().to_string(),
                view["name"].as_str().unwrap_or_default().to_string(),
                view["billingViewType"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// The ARNs of the views a listing reported.
fn arns(listed: &[(String, String, String)]) -> Vec<String> {
    listed.iter().map(|view| view.0.clone()).collect()
}

#[tokio::test]
async fn the_billing_views_follow_the_billing_groups_a_client_creates() {
    let (engine, router) = build_router();

    // A freshly booted emulator uses no billing group, so the account has its
    // default view alone — the account the `ListBillingViews` doc describes.
    let case = "before any billing group exists";
    let standalone = listed(&router, case, &json!({})).await;
    assert_eq!(
        arns(&standalone),
        vec![primary_arn()],
        "case {case:?}: expected the default view alone, got {standalone:?}"
    );
    let group_views = listed(&router, case, &json!({ "billingViewTypes": [BILLING_GROUP] })).await;
    assert!(
        group_views.is_empty(),
        "case {case:?}: an account that uses no billing group has no {BILLING_GROUP} view, \
         got {group_views:?}"
    );

    // The family's roster is the organization's, so the member account the
    // second group holds joins the organization first — the only way an account
    // enters a consolidated billing family.
    link_account_to_the_organization(&engine, MEMBER_ACCOUNT);
    let plan_arn = create_pricing_plan(&router, "BillingViewsPlan").await;

    // The one request that creates a billing group.
    let first_arn = create_billing_group(
        &router,
        "ViewsGroupOne",
        "the first group",
        account_id(),
        &plan_arn,
    )
    .await;
    let first_view = group_view_arn(&first_arn);

    let case = "after one billing group is created over the wire";
    let with_one = listed(&router, case, &json!({})).await;
    let mut want = vec![first_view.clone(), primary_arn()];
    want.sort();
    assert_eq!(
        arns(&with_one),
        want,
        "case {case:?}: expected {want:?}, got {with_one:?}"
    );
    assert!(
        with_one.contains(&(
            first_view.clone(),
            "ViewsGroupOne".to_string(),
            BILLING_GROUP.to_string()
        )),
        "case {case:?}: the group's view carries the group's own name and type, got {with_one:?}"
    );
    assert_ne!(
        arns(&with_one),
        arns(&standalone),
        "case {case:?}: the same request must answer differently once the group exists"
    );

    // The view is addressable by the ARN the listing reported.
    let (status, got) = billing(&router, "GetBillingView", &json!({ "arn": first_view })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetBillingView({first_view}), got {status} {got:?}"
    );
    assert_eq!(
        got["billingView"]["billingViewType"].as_str(),
        Some(BILLING_GROUP),
        "case {case:?}: expected a {BILLING_GROUP} view, got {got:?}"
    );
    assert_eq!(
        got["billingView"]["description"].as_str(),
        Some("the first group"),
        "case {case:?}: the view carries the group's own description, got {got:?}"
    );

    // A second group, over the member account: one view per created group.
    let second_arn = create_billing_group(
        &router,
        "ViewsGroupTwo",
        "the second group",
        MEMBER_ACCOUNT,
        &plan_arn,
    )
    .await;
    let second_view = group_view_arn(&second_arn);

    let case = "after a second billing group is created over the wire";
    let with_two = listed(&router, case, &json!({ "billingViewTypes": [BILLING_GROUP] })).await;
    let mut want = vec![first_view.clone(), second_view.clone()];
    want.sort();
    assert_eq!(
        arns(&with_two),
        want,
        "case {case:?}: expected one view per created group, {want:?}, got {with_two:?}"
    );

    // Deleting the group through Billing Conductor's own operation takes its
    // billing view with it: nothing of it is left behind in the billing plane.
    let (status, deleted) =
        billingconductor(&router, "/delete-billing-group", &json!({ "Arn": first_arn })).await;
    assert_eq!(
        status, 200,
        "setup: expected DeleteBillingGroup to answer 200, got {status} {deleted:?}"
    );

    let case = "after the first billing group is deleted over the wire";
    let after_delete = listed(&router, case, &json!({})).await;
    let mut want = vec![second_view.clone(), primary_arn()];
    want.sort();
    assert_eq!(
        arns(&after_delete),
        want,
        "case {case:?}: expected {want:?}, got {after_delete:?}"
    );

    let (status, gone) = billing(&router, "GetBillingView", &json!({ "arn": first_view })).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected 404 from GetBillingView({first_view}), got {status} {gone:?}"
    );
}
