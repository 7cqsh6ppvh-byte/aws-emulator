// SPDX-License-Identifier: CC0-1.0

//! The tier a subscription MOVES to has to cover the resources it already holds.
//!
//! RULE: which resources a subscription may hold is decided by the plan it is on, so the
//! pairing of a resource set with a plan tier is weighed whichever side of it a request
//! changes — a tier change is admitted only while the tier asked for covers every resource
//! the subscription already holds, and a tier that does not is the same business-rule
//! refusal (`ValidationException`, HTTP 400) the operations that put resources on a plan
//! state, in the same words, with nothing written.
//!
//! So the state the crate refuses to create and refuses to associate into — a subscription
//! on a tier that does not cover one of its resources — is also one no tier change can
//! leave behind, neither the immediate move of an upgrade nor the scheduled one of a
//! downgrade.
//!
//! The rows differ along what the rule generalises over: the tier the subscription starts
//! on, the tier it asks for, how many resources it holds and of which kinds, where the
//! resources the asked-for tier does not cover sit in the set, the plan family (the tier
//! places resources only within the family whose resource kinds the model documents), and
//! the direction of the change.

use std::sync::Arc;

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pricingplanmanager_awspricingplanmanager::state::now as state_now;

// The HTTP harness, the ARN builders, the body builder, the read-back, the pending-change
// reader and the pending-change instant writer are the sibling suites' — the ONE harness of
// this crate's integration tests — so this suite adds no second copy of any of them.
use super::plan_tier_incompatibility_refusal::{incompatible_with_tier, read_back};
use super::scheduled_change_confirmation::pending_change;
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, key_value_store, move_change_instants, web_acl,
};
use super::subscription_wire_form::{call, create, router_on, summary_for, Answer};

/// The plan family whose resources the model places by tier: "For subscriptions in the
/// CloudFront plan family, the resources must include exactly one Amazon CloudFront
/// distribution and exactly one WAF web ACL. You can also include other supported
/// resources, such as Amazon Route 53 hosted zones, and CloudFront KeyValueStores"
/// (`smithy_query(query="doc",shape="CreateSubscriptionInput",member="resourceArns")`).
const CLOUDFRONT: &str = "CloudFront";

/// A plan family the model documents no resource kinds for, so no resource of it is placed
/// by the tier: "The pricing plan family to subscribe to, such as `CloudFront`"
/// (`smithy_query(query="doc",shape="CreateSubscriptionInput",member="planFamily")`).
const ROUTE_53: &str = "Route53";

/// The tier that does not cover a KeyValueStore: the lowest of the published tiers "`FREE`,
/// `PRO`, `BUSINESS`, or `PREMIUM`"
/// (`smithy_query(query="doc",shape="Subscription",member="planTier")`).
const FREE_TIER: &str = "FREE";

/// A router over an engine the test keeps a handle to, so a scheduled change can be placed
/// on the clock rather than waited for.
fn router_with_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    (router_on(Arc::clone(&engine)), engine)
}

/// `UpdateSubscription(arn, planTier)` under `if_match`.
async fn update(router: &MultiServiceRouter, arn: &str, plan_tier: &str, if_match: &str) -> Answer {
    call(
        router,
        "UpdateSubscription",
        json!({"arn": arn, "planTier": plan_tier}),
        Some(if_match),
    )
    .await
}

/// One tier change the resources the subscription holds refuse.
struct Refused {
    label: &'static str,
    family: &'static str,
    /// The tier the subscription is created on.
    from: &'static str,
    /// The resources it holds, at least one of which the asked-for tier does not cover.
    held: Vec<String>,
    /// The tier the refused request asks for.
    to: &'static str,
    /// A tier that DOES cover the held resources, asked for after the refusal under the tag
    /// the refusal left in place.
    then_admitted: &'static str,
}

/// A tier change to a tier that does not cover a resource the subscription holds is refused
/// with the plan-tier sentence, writes nothing — no immediate move and no scheduled
/// downgrade — and leaves the subscription as changeable as it was.
#[tokio::test]
async fn a_tier_that_does_not_cover_the_held_resources_is_refused_and_writes_nothing() {
    let cases = vec![
        Refused {
            label: "one KeyValueStore behind the required pair, PRO -> FREE",
            family: CLOUDFRONT,
            from: "PRO",
            held: vec![
                distribution("E1UPDTIER"),
                web_acl("acl-upd-tier"),
                key_value_store("kvs-upd-one"),
            ],
            to: FREE_TIER,
            then_admitted: "BUSINESS",
        },
        Refused {
            label: "a KeyValueStore first in the set, PREMIUM -> FREE",
            family: CLOUDFRONT,
            from: "PREMIUM",
            held: vec![
                key_value_store("kvs-upd-first"),
                distribution("E2UPDTIER"),
                web_acl("acl-upd-tier-2"),
            ],
            to: FREE_TIER,
            then_admitted: "PRO",
        },
        Refused {
            label: "two KeyValueStores among resources the tier covers, BUSINESS -> FREE",
            family: CLOUDFRONT,
            from: "BUSINESS",
            held: vec![
                distribution("E3UPDTIER"),
                web_acl("acl-upd-tier-3"),
                key_value_store("kvs-upd-two"),
                hosted_zone("Z1UPDTIER"),
                key_value_store("kvs-upd-three"),
            ],
            to: FREE_TIER,
            then_admitted: "PRO",
        },
    ];

    for case in &cases {
        // A router of its own per row: a resource is covered by at most one subscription,
        // so rows naming resources of their own are independent accounts rather than one.
        let (router, _engine) = router_with_engine();
        let label = case.label;
        let created = create(
            &router,
            create_body_naming(case.family, case.from, &case.held, Some("IMMEDIATE")),
        )
        .await;
        let arn = created.string("arn");
        let etag_before = created.require_etag(label);

        let refused = update(&router, &arn, case.to, &etag_before).await;
        assert_eq!(
            refused.status, 400,
            "case {label:?}: a tier that does not cover the held resources must be refused \
             400, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code.as_deref(),
            Some("ValidationException"),
            "case {label:?}: unexpected error class for {:?}",
            refused.body
        );
        let expected = incompatible_with_tier(case.to);
        let message = refused.message(label);
        assert_eq!(
            message, expected,
            "case {label:?}: expected the message {expected:?}, got {message:?}"
        );
        for held in &case.held {
            assert!(
                !message.contains(held),
                "case {label:?}: the tier refusal names no resource, got {message:?}"
            );
        }
        assert_eq!(
            refused.opt_string("resourceId"),
            None,
            "case {label:?}: the tier refusal identifies no single resource, got {:?}",
            refused.body
        );

        // INERT: no tier moved, no change was scheduled, the resources and the tag stand.
        let (read, etag_after) = read_back(&router, &arn, label).await;
        assert_eq!(
            read["planTier"].as_str(),
            Some(case.from),
            "case {label:?}: a refused update must leave the tier alone, got {read:?}"
        );
        assert!(
            pending_change(&read).is_none(),
            "case {label:?}: a refused update must schedule no change, got {read:?}"
        );
        assert_eq!(
            read["resourceArns"],
            json!(case.held),
            "case {label:?}: a refused update must keep the resources it covered, got {read:?}"
        );
        assert_eq!(
            etag_after, etag_before,
            "case {label:?}: a refused update must not move the ETag"
        );
        let summary = summary_for(&router, &arn).await;
        assert_eq!(
            summary["planTier"].as_str(),
            Some(case.from),
            "case {label:?}: the listing must report the tier the record kept, got {summary:?}"
        );

        // ...so the tag the refusal left in place still admits a tier the resources fit.
        let admitted = update(&router, &arn, case.then_admitted, &etag_before).await;
        assert_eq!(
            admitted.status, 200,
            "case {label:?}: the unmoved tag must still admit a covering tier, got {} {:?}",
            admitted.status, admitted.body
        );
    }
}

/// One tier change the resources the subscription holds admit.
struct Admitted {
    label: &'static str,
    family: &'static str,
    from: &'static str,
    held: Vec<String>,
    to: &'static str,
}

/// A tier change to a tier that covers everything the subscription holds is admitted, and
/// what it stores is what a read reports: the new tier with the same resources, immediately
/// for an upgrade and once the scheduled downgrade has been applied for a downgrade.
#[tokio::test]
async fn a_tier_that_covers_the_held_resources_is_admitted_and_read_back() {
    let cases = vec![
        Admitted {
            label: "down to the free tier holding nothing it does not cover",
            family: CLOUDFRONT,
            from: "PREMIUM",
            held: vec![
                distribution("E1UPDOK"),
                web_acl("acl-upd-ok"),
                hosted_zone("Z1UPDOK"),
            ],
            to: FREE_TIER,
        },
        Admitted {
            label: "down one step holding a KeyValueStore every paid tier covers",
            family: CLOUDFRONT,
            from: "PREMIUM",
            held: vec![
                distribution("E2UPDOK"),
                web_acl("acl-upd-ok-2"),
                key_value_store("kvs-upd-ok"),
            ],
            to: "PRO",
        },
        Admitted {
            label: "up a tier from the free one",
            family: CLOUDFRONT,
            from: FREE_TIER,
            held: vec![distribution("E3UPDOK"), web_acl("acl-upd-ok-3")],
            to: "BUSINESS",
        },
        Admitted {
            label: "down to the free tier in a family the tier places no resource in",
            family: ROUTE_53,
            from: "BUSINESS",
            held: vec![hosted_zone("Z2UPDOK"), key_value_store("kvs-upd-route53")],
            to: FREE_TIER,
        },
    ];

    for case in &cases {
        let (router, engine) = router_with_engine();
        let label = case.label;
        let created = create(
            &router,
            create_body_naming(case.family, case.from, &case.held, Some("IMMEDIATE")),
        )
        .await;
        let arn = created.string("arn");
        let etag = created.require_etag(label);

        let answered = update(&router, &arn, case.to, &etag).await;
        assert_eq!(
            answered.status, 200,
            "case {label:?}: a tier that covers the held resources must be admitted, got {} {:?}",
            answered.status, answered.body
        );

        // A downgrade is scheduled and the current tier stays put until the change has been
        // applied; an upgrade takes effect at once. Either way the resources are untouched.
        if let Some(change) = pending_change(&answered.body) {
            assert_eq!(
                change["changeType"],
                json!("DOWNGRADE"),
                "case {label:?}: unexpected changeType in {change:?}"
            );
            assert_eq!(
                change["planTier"].as_str(),
                Some(case.to),
                "case {label:?}: the pending change must name the tier asked for, got {change:?}"
            );
            // The change is APPLIED at the instant it reports, the end of the billing cycle;
            // a row places that instant on the clock rather than waiting for it, so what
            // applies the change is still the service's own clock-driven path.
            let already_passed = aws_smithy_types::DateTime::from_secs(state_now().secs() - 1);
            move_change_instants(&engine, &arn, already_passed, label);
        } else {
            assert_eq!(
                answered.body["planTier"].as_str(),
                Some(case.to),
                "case {label:?}: an immediate change reports the tier asked for, got {:?}",
                answered.body
            );
        }

        let (read, _) = read_back(&router, &arn, label).await;
        assert_eq!(
            read["planTier"].as_str(),
            Some(case.to),
            "case {label:?}: the applied change must report the tier asked for, got {read:?}"
        );
        assert!(
            pending_change(&read).is_none(),
            "case {label:?}: an applied change leaves nothing pending, got {read:?}"
        );
        assert_eq!(
            read["resourceArns"],
            json!(case.held),
            "case {label:?}: a tier change keeps the resources the subscription covered, got \
             {read:?}"
        );
        let summary = summary_for(&router, &arn).await;
        assert_eq!(
            summary["planTier"].as_str(),
            Some(case.to),
            "case {label:?}: the listing must report the tier the record moved to, got \
             {summary:?}"
        );
    }
}

/// The two writers of a tier and of a resource set answer the same question, so neither can
/// reach the state the other refuses: a set a tier does not cover is refused at create time
/// in the same words a tier change is refused with, over the same resources.
#[tokio::test]
async fn the_tier_change_and_the_create_refuse_the_same_pairing() {
    let held = vec![
        distribution("E1UPDSAME"),
        web_acl("acl-upd-same"),
        key_value_store("kvs-upd-same"),
    ];

    // The create the issue contrasts the update with: the same resources, the same tier.
    let (create_router, _create_engine) = router_with_engine();
    let refused_create = call(
        &create_router,
        "CreateSubscription",
        create_body_naming(CLOUDFRONT, FREE_TIER, &held, Some("IMMEDIATE")),
        None,
    )
    .await;
    assert_eq!(
        refused_create.status, 400,
        "case \"create\": the pairing must be refused, got {} {:?}",
        refused_create.status, refused_create.body
    );

    // The same pairing reached through a tier change instead.
    let (router, _engine) = router_with_engine();
    let created = create(
        &router,
        create_body_naming(CLOUDFRONT, "PRO", &held, Some("IMMEDIATE")),
    )
    .await;
    let arn = created.string("arn");
    let etag = created.require_etag("update");
    let refused_update = update(&router, &arn, FREE_TIER, &etag).await;
    assert_eq!(
        refused_update.status, refused_create.status,
        "case \"update\": the same pairing must be refused with the status the create \
         states, got {} {:?}",
        refused_update.status, refused_update.body
    );
    assert_eq!(
        refused_update.error_code, refused_create.error_code,
        "case \"update\": the same pairing must be refused in the class the create states, \
         got {:?}",
        refused_update.body
    );
    let expected = refused_create.message("create");
    let message = refused_update.message("update");
    assert_eq!(
        message, expected,
        "case \"update\": expected the message {expected:?}, got {message:?}"
    );
    assert_eq!(
        expected,
        incompatible_with_tier(FREE_TIER),
        "case \"create\": expected AWS's plan-tier sentence, got {expected:?}"
    );
}
