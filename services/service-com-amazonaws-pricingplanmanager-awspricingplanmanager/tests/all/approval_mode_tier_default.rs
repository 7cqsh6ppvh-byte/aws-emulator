// SPDX-License-Identifier: CC0-1.0

//! What `CreateSubscription` does when the request states no `approvalMode`.
//!
//! The rule: the default this operation applies to an absent `approvalMode` is a function
//! of the tier the request buys — "For paid tier plans, this defaults to `MANUAL` if not
//! specified. For the `FREE` plan tier, only `IMMEDIATE` is supported, and it is the
//! default"
//! (`smithy_query(query="doc", shape="CreateSubscriptionInput", member="approvalMode")`).
//! So a request for any tier other than the free one that leaves the member out is held
//! for `ApprovePaidSubscription` in `PENDING_APPROVAL`, and only the free tier — "always
//! activated immediately regardless of approval mode" — is activated by the create.
//!
//! The rows span every tier the service publishes (`FREE`, `PRO`, `BUSINESS`, `PREMIUM`,
//! the ladder the `planTier` doc names) crossed with the member absent, `IMMEDIATE` and
//! `MANUAL`, in both plan families and over resource sets of differing size, so neither
//! the default nor the status it decides is keyed to one request's shape. The three
//! consequences the default decides are each asserted: the status the create reports and a
//! read reports back, whether `ApprovePaidSubscription` is reachable, and which replay of
//! a `clientToken` is "the same request".
//!
//! The HTTP harness and the request builder are `subscription_wire_form`'s, so this suite
//! adds no second copy of either.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pricingplanmanager_awspricingplanmanager::state::{
    FREE_PLAN_TIER, PLAN_TIERS_ASCENDING,
};

use super::approve_status_admission::expected_approval_refusal;
use super::subscription_wire_form::{call, create, create_body, router, Answer};

/// The modelled statuses this suite distinguishes (`smithy_query(query="shape",
/// shape="Subscription")`'s `status`).
const ACTIVE: &str = "ACTIVE";
const PENDING_APPROVAL: &str = "PENDING_APPROVAL";

/// One `CreateSubscription` request and the status it must be minted in.
struct Row {
    family: &'static str,
    tier: &'static str,
    /// The `approvalMode` the request states, or `None` for a request that omits it — the
    /// case the per-tier default decides.
    approval: Option<&'static str>,
    /// How many resource ARNs the request names, within the modelled 1..10 bound.
    resources: usize,
    expected_status: &'static str,
}

/// Every published tier against every `approvalMode` a request can carry, plus the same
/// absent-member rows in the other plan family and over other resource counts.
///
/// The tier list is the published ladder — "the tier level for the subscription, such as
/// `FREE`, `PRO`, `BUSINESS`, or `PREMIUM`"
/// (`smithy_query(query="doc", shape="CreateSubscriptionInput", member="planTier")`) — and
/// [`every_published_tier_is_covered_without_the_member`] holds this table to it, so a
/// tier the catalogue comes to publish cannot be left untested.
const ROWS: &[Row] = &[
    // The free tier: `IMMEDIATE` is its default and its only supported mode, and it is
    // activated at once however the member reads.
    Row {
        family: "CloudFront",
        tier: "FREE",
        approval: None,
        resources: 2,
        expected_status: ACTIVE,
    },
    Row {
        family: "CloudFront",
        tier: "FREE",
        approval: Some("IMMEDIATE"),
        resources: 3,
        expected_status: ACTIVE,
    },
    Row {
        family: "CloudFront",
        tier: "FREE",
        approval: Some("MANUAL"),
        resources: 2,
        expected_status: ACTIVE,
    },
    // The paid tiers: the member absent means `MANUAL`, so the subscription waits.
    Row {
        family: "CloudFront",
        tier: "PRO",
        approval: None,
        resources: 2,
        expected_status: PENDING_APPROVAL,
    },
    Row {
        family: "CloudFront",
        tier: "PRO",
        approval: Some("IMMEDIATE"),
        resources: 4,
        expected_status: ACTIVE,
    },
    Row {
        family: "CloudFront",
        tier: "PRO",
        approval: Some("MANUAL"),
        resources: 2,
        expected_status: PENDING_APPROVAL,
    },
    Row {
        family: "CloudFront",
        tier: "BUSINESS",
        approval: None,
        resources: 5,
        expected_status: PENDING_APPROVAL,
    },
    Row {
        family: "CloudFront",
        tier: "BUSINESS",
        approval: Some("IMMEDIATE"),
        resources: 2,
        expected_status: ACTIVE,
    },
    Row {
        family: "CloudFront",
        tier: "BUSINESS",
        approval: Some("MANUAL"),
        resources: 3,
        expected_status: PENDING_APPROVAL,
    },
    Row {
        family: "CloudFront",
        tier: "PREMIUM",
        approval: None,
        resources: 10,
        expected_status: PENDING_APPROVAL,
    },
    Row {
        family: "CloudFront",
        tier: "PREMIUM",
        approval: Some("IMMEDIATE"),
        resources: 2,
        expected_status: ACTIVE,
    },
    Row {
        family: "CloudFront",
        tier: "PREMIUM",
        approval: Some("MANUAL"),
        resources: 2,
        expected_status: PENDING_APPROVAL,
    },
    // The other plan family: the default is the tier's, not the family's.
    Row {
        family: "Route53",
        tier: "FREE",
        approval: None,
        resources: 1,
        expected_status: ACTIVE,
    },
    Row {
        family: "Route53",
        tier: "PRO",
        approval: None,
        resources: 1,
        expected_status: PENDING_APPROVAL,
    },
    Row {
        family: "Route53",
        tier: "BUSINESS",
        approval: None,
        resources: 2,
        expected_status: PENDING_APPROVAL,
    },
    Row {
        family: "Route53",
        tier: "PREMIUM",
        approval: None,
        resources: 4,
        expected_status: PENDING_APPROVAL,
    },
];

/// The status a created subscription is minted in, and reads back in, follows the tier
/// when the request states no `approvalMode`.
#[tokio::test]
async fn the_default_approval_mode_is_the_tier_default() {
    let router = router();
    for row in ROWS {
        let label = label(row);
        let created = create(
            &router,
            create_body(row.family, row.tier, row.resources, None, row.approval),
        )
        .await;
        assert_eq!(
            created.string("status"),
            row.expected_status,
            "case {label}: expected the subscription to be minted {}, got {:?}",
            row.expected_status,
            created.body
        );

        let arn = created.string("arn");
        let fetched = call(&router, "GetSubscription", json!({"arn": arn}), None).await;
        assert_eq!(
            fetched.status, 200,
            "case {label}: GetSubscription must find the subscription, got {} {:?}",
            fetched.status, fetched.body
        );
        assert_eq!(
            fetched.string("status"),
            row.expected_status,
            "case {label}: the stored status must be the one the create reported, got {:?}",
            fetched.body
        );
    }
}

/// Every tier the service publishes is exercised with the member absent, so the table
/// above cannot fall behind the published ladder.
#[test]
fn every_published_tier_is_covered_without_the_member() {
    for tier in PLAN_TIERS_ASCENDING {
        let covered = ROWS
            .iter()
            .filter(|row| row.tier == *tier && row.approval.is_none())
            .count();
        assert!(
            covered > 0,
            "case {tier}: the published tier has no row with approvalMode absent, got \
             {covered} rows"
        );
    }
}

/// The approval step the default decides: a subscription the create held is activated by
/// `ApprovePaidSubscription`, and one the create activated is not in the state that call
/// requires, so it answers the modelled business-rule refusal. So the documented approval
/// flow is reachable for a request that simply omitted `approvalMode` on a paid tier.
#[tokio::test]
async fn the_approval_step_is_reachable_exactly_for_the_rows_the_create_held() {
    let router = router();
    for row in ROWS {
        let label = label(row);
        let created = create(
            &router,
            create_body(row.family, row.tier, row.resources, None, row.approval),
        )
        .await;
        let arn = created.string("arn");
        let etag = created.require_etag(&label);

        let approved = call(
            &router,
            "ApprovePaidSubscription",
            json!({"arn": arn.clone()}),
            Some(&etag),
        )
        .await;

        if row.expected_status == PENDING_APPROVAL {
            assert_eq!(
                approved.status, 200,
                "case {label}: a subscription held for approval must be approvable, got {} \
                 {:?}",
                approved.status, approved.body
            );
            assert_eq!(
                approved.string("status"),
                ACTIVE,
                "case {label}: the approval must activate the subscription, got {:?}",
                approved.body
            );
            let fetched = call(&router, "GetSubscription", json!({"arn": arn}), None).await;
            assert_eq!(
                fetched.string("status"),
                ACTIVE,
                "case {label}: the activation must be stored, got {:?}",
                fetched.body
            );
        } else {
            assert_eq!(
                (approved.status, approved.error_code.as_deref()),
                (400, Some("ValidationException")),
                "case {label}: an already active subscription has nothing to approve, got \
                 {} {:?}",
                approved.status,
                approved.body
            );
            let expected = expected_approval_refusal(&arn, ACTIVE);
            let message = approved.message(&label);
            assert_eq!(
                message, expected,
                "case {label}: expected {expected:?}, got {message:?}"
            );
            assert_eq!(
                approved.opt_string("resourceId"),
                Some(arn),
                "case {label}: the refusal must name the subscription, got {:?}",
                approved.body
            );
        }
    }
}

/// A `clientToken` names ONE request, and a request that omits `approvalMode` is the same
/// request as one stating that tier's DEFAULT: replaying the token with the default spelled
/// out answers the subscription the token minted, while replaying it with the other mode
/// asks for a different subscription and is the modelled conflict.
#[tokio::test]
async fn an_absent_approval_mode_identifies_the_request_as_the_tier_default() {
    // (the tier, the mode its absent member means, the other mode).
    const CASES: &[(&str, &str, &str)] = &[
        ("FREE", "IMMEDIATE", "MANUAL"),
        ("PRO", "MANUAL", "IMMEDIATE"),
        ("BUSINESS", "MANUAL", "IMMEDIATE"),
        ("PREMIUM", "MANUAL", "IMMEDIATE"),
    ];

    for (tier, default_mode, other_mode) in CASES {
        // An account of its own per case: a resource is covered by at most one
        // subscription.
        let router = router();
        let mut first = create_body("CloudFront", tier, 2, None, None);
        first["clientToken"] = json!("tier-default-token");
        let created = create(&router, first.clone()).await;
        let arn = created.string("arn");
        let etag = created.require_etag(tier);

        let same = replay(&router, &first, default_mode).await;
        assert_eq!(
            same.status, 200,
            "case {tier}/{default_mode}: stating the tier's default is the same request, \
             got {} {:?}",
            same.status, same.body
        );
        assert_eq!(
            same.body, created.body,
            "case {tier}/{default_mode}: the replay must answer the subscription the token \
             minted, got {:?}",
            same.body
        );
        assert_eq!(
            same.require_etag(tier),
            etag,
            "case {tier}/{default_mode}: a replay creates nothing, so the token does not move"
        );

        let differing = replay(&router, &first, other_mode).await;
        assert_eq!(
            differing.status, 409,
            "case {tier}/{other_mode}: the other mode is another request, got {} {:?}",
            differing.status, differing.body
        );
        assert_eq!(
            differing.error_code.as_deref(),
            Some("ConflictException"),
            "case {tier}/{other_mode}: unexpected error code for {:?}",
            differing.body
        );
        assert_eq!(
            differing.opt_string("resourceId"),
            Some(arn),
            "case {tier}/{other_mode}: the conflict must name the subscription the token \
             stands for, got {:?}",
            differing.body
        );
    }
}

/// `body` again, with `approvalMode` spelled out as `mode` — the same request in every
/// other member, token included.
async fn replay(router: &MultiServiceRouter, body: &Value, mode: &str) -> Answer {
    let mut replayed = body.clone();
    replayed["approvalMode"] = json!(mode);
    call(router, "CreateSubscription", replayed, None).await
}

/// How a row names itself in an assertion.
fn label(row: &Row) -> String {
    let free = if row.tier == FREE_PLAN_TIER {
        "free tier"
    } else {
        "paid tier"
    };
    format!(
        "{}/{} ({free})/{:?}/{} resources",
        row.family, row.tier, row.approval, row.resources
    )
}
