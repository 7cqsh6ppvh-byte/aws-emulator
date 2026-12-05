// SPDX-License-Identifier: CC0-1.0

//! What a `CreateSubscription` `clientToken` stands for: the REQUEST it was minted for.
//!
//! `clientToken` is "a unique, case-sensitive identifier that you provide to ensure that the
//! request is handled only once. If you send the same request with the same client token,
//! the API returns the original response without creating a duplicate subscription"
//! (`smithy_query(query="doc",shape="CreateSubscriptionInput",member="clientToken")`).
//!
//! So the token is weighed against the request that minted it, which is fixed at the mint —
//! never against the subscription as it stands now, whose `planTier`, `usageLevel` and
//! `resourceArns` all move while it lives (an update, an association or a disassociation, a
//! scheduled change that falls due). Two answers follow, and both are asserted here over a
//! table whose rows differ along WHICH identifying member the subscription moved and WHICH
//! operation moved it:
//!
//! 1. a retry of the minting request is still that request however far its subscription has
//!    moved on, so it is answered with that subscription and creates nothing;
//! 2. a request the caller never made under that token — the subscription's own current
//!    parameters, say — is a different request, so it is the modelled `ConflictException`
//!    (HTTP 409) and writes nothing.
//!
//! One token also means one subscription when the retry arrives while the call it retries
//! is still in flight, which is the canonical client retry: the second test drives two
//! calls carrying one token at once.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pricingplanmanager_awspricingplanmanager::state::now as state_now;

// The HTTP harness, the body builder and the paging walk are `subscription_wire_form`'s —
// the ONE harness of this crate's integration tests — and the resource-ARN forms, the
// body builder that names resources exactly, the settle poll and the writer that moves a
// pending change's instants are `subscription_lifecycle`'s, so this suite adds no second
// copy of any of them.
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, move_change_instants, poll_until_active,
    read_back, web_acl,
};
use super::subscription_refusal_surface::{CONFLICT_EXCEPTION, TOKEN_PARAMETERS_DIFFER};
use super::subscription_wire_form::{call, create, pages, router_on};

/// The plan family whose resource composition the model documents.
const FAMILY: &str = "CloudFront";

/// How the subscription moves on after its `clientToken` was minted — one way per
/// operation that writes an identifying member of the stored record.
enum Moved {
    /// `UpdateSubscription` onto a higher tier, which is applied at once.
    Tier(&'static str),
    /// `UpdateSubscription` that replaces the usage level within the same tier.
    UsageLevel(&'static str),
    /// `AssociateResourcesToSubscription` over one more resource.
    Associate(String),
    /// `DisassociateResourcesFromSubscription` over one the stored set holds.
    Disassociate(String),
    /// `UpdateSubscription` onto a lower tier, whose pending `DOWNGRADE` then falls due and
    /// is applied by the clock rather than by a caller.
    DueDowngrade(&'static str),
}

/// One row of the table: a subscription to mint, and the change it then takes.
struct Case {
    label: &'static str,
    tier: &'static str,
    usage_level: &'static str,
    /// The resources the subscription is created over, composed as the family requires.
    resources: Vec<String>,
    moved: Moved,
}

/// A retry of the request a `clientToken` was minted for is answered with the subscription
/// that token minted — as the store holds it now — however far that subscription has moved
/// on since; and the same token carrying the parameters the subscription was MOVED to is a
/// request that was never made under it, so it earns the modelled conflict and writes
/// nothing.
#[tokio::test]
async fn a_replay_is_weighed_against_the_request_the_token_was_minted_for() {
    let dist = distribution("E1TOKEN");
    let acl = web_acl("acl-token");
    let zone = hosted_zone("Z1TOKEN");
    let joining = hosted_zone("Z2TOKEN");

    let cases = [
        Case {
            label: "an upgrade applied at once",
            tier: "PRO",
            usage_level: "DEFAULT",
            resources: vec![dist.clone(), acl.clone()],
            moved: Moved::Tier("PREMIUM"),
        },
        Case {
            label: "the usage level replaced within the tier",
            tier: "BUSINESS",
            usage_level: "DEFAULT",
            resources: vec![dist.clone(), acl.clone(), zone.clone()],
            moved: Moved::UsageLevel("LEVEL_2"),
        },
        Case {
            label: "a resource associated",
            tier: "PRO",
            usage_level: "DEFAULT",
            resources: vec![dist.clone(), acl.clone()],
            moved: Moved::Associate(joining.clone()),
        },
        Case {
            label: "a resource disassociated",
            tier: "PREMIUM",
            usage_level: "LEVEL_3",
            resources: vec![dist.clone(), acl.clone(), zone.clone()],
            moved: Moved::Disassociate(zone.clone()),
        },
        Case {
            label: "a scheduled downgrade the clock applied",
            tier: "PRO",
            usage_level: "DEFAULT",
            resources: vec![dist.clone(), acl.clone(), zone.clone()],
            moved: Moved::DueDowngrade("FREE"),
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        // An engine of its own per row: a resource is covered by at most one subscription,
        // and the downgrade row writes the store's own instants.
        let engine = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(Arc::clone(&engine));
        let label = case.label;
        let token = format!("token-identity-{index}");

        let mut minting = create_body_naming(FAMILY, case.tier, &case.resources, Some("IMMEDIATE"));
        minting["usageLevel"] = json!(case.usage_level);
        minting["clientToken"] = json!(token);
        let created = create(&router, minting.clone()).await;
        let arn = created.string("arn");
        let created_etag = created.require_etag(label);

        move_subscription_on(&router, &engine, &arn, &created_etag, case).await;
        poll_until_active(&router, &arn, label).await;
        let (current, current_etag) = read_back(&router, &arn, label).await;
        assert_ne!(
            identifying_members(&current),
            identifying_members(&created.body),
            "case {label:?}: the row must move an identifying member, got {current:?}"
        );

        // 1. The minting request, replayed verbatim.
        let replay = call(&router, "CreateSubscription", minting.clone(), None).await;
        assert_eq!(
            replay.status, 200,
            "case {label:?}: a retry of the minting request must be served, got {} {:?}",
            replay.status, replay.body
        );
        assert_eq!(
            replay.body, current,
            "case {label:?}: a retry must answer the subscription the token minted, got {:?}",
            replay.body
        );
        assert_eq!(
            replay.require_etag(label),
            current_etag,
            "case {label:?}: a retry creates nothing, so the concurrency token does not move"
        );

        // 2. The same token carrying the parameters the subscription was moved to: a
        //    request this caller never made.
        let never_made = request_for(&current, &token);
        let refused = call(&router, "CreateSubscription", never_made.clone(), None).await;
        assert_eq!(
            refused.status, 409,
            "case {label:?}: a token carrying parameters the caller never asked for must be \
             refused 409, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code.as_deref(),
            Some(CONFLICT_EXCEPTION),
            "case {label:?}: unexpected error code for {:?}",
            refused.body
        );
        assert_eq!(
            refused.message(label),
            TOKEN_PARAMETERS_DIFFER,
            "case {label:?}: unexpected message for {:?}",
            refused.body
        );
        assert_eq!(
            refused.body.get("resourceId").and_then(Value::as_str),
            Some(arn.as_str()),
            "case {label:?}: the conflict must name the subscription the token stands for, \
             got {:?}",
            refused.body
        );

        // Neither answer wrote anything, and one token still means one subscription.
        let (after, after_etag) = read_back(&router, &arn, label).await;
        assert_eq!(
            after, current,
            "case {label:?}: a replayed token must leave the subscription as it was"
        );
        assert_eq!(
            after_etag, current_etag,
            "case {label:?}: a replayed token must not move the concurrency token"
        );
        let stored = stored_arns(&router).await;
        assert_eq!(
            stored,
            vec![arn.clone()],
            "case {label:?}: one clientToken mints exactly one subscription, got {stored:?}"
        );
    }
}

/// Two `CreateSubscription` calls carrying one `clientToken` at the same time — the
/// canonical client retry, where the retry arrives before the first call has answered —
/// still mint exactly ONE subscription, and no answer names a subscription other than it.
///
/// The rows differ along what the two calls ask for: the same request twice (a retry), and
/// two different requests under one token (a caller mistake), which the service may refuse
/// but must never answer by minting a second subscription under that token. Each row is run
/// several times over a store of its own, because how two calls interleave is the runtime's
/// to decide: the invariant has to hold on every interleaving, so the row is driven more
/// than once rather than trusting one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_calls_carrying_one_client_token_mint_one_subscription() {
    /// How many times each row is driven. Attempts, not time: no row waits for anything.
    const ATTEMPTS: usize = 4;

    let dist = distribution("E1RACE");
    let acl = web_acl("acl-race");
    let zone = hosted_zone("Z1RACE");

    // (case, the resources the second call names)
    let rows: &[(&str, Vec<String>)] = &[
        ("the same request twice", vec![dist.clone(), acl.clone()]),
        (
            "a different resource set under one token",
            vec![dist.clone(), acl.clone(), zone.clone()],
        ),
    ];

    for (row, second_resources) in rows {
        for attempt in 0..ATTEMPTS {
            let case = format!("{row}, attempt {attempt}");
            let router = Arc::new(router_on(Arc::new(engine::InMemoryEngine::new())));
            let token = format!("token-race-{attempt}");

            let mut first =
                create_body_naming(FAMILY, "PRO", &[dist.clone(), acl.clone()], Some("IMMEDIATE"));
            first["clientToken"] = json!(token);
            let mut second =
                create_body_naming(FAMILY, "PRO", second_resources, Some("IMMEDIATE"));
            second["clientToken"] = json!(token);

            let left = tokio::spawn({
                let router = Arc::clone(&router);
                async move { call(&router, "CreateSubscription", first, None).await }
            });
            let right = tokio::spawn({
                let router = Arc::clone(&router);
                async move { call(&router, "CreateSubscription", second, None).await }
            });
            let left = left.await.expect("the first call runs to an answer");
            let right = right.await.expect("the second call runs to an answer");

            let stored = stored_arns(&router).await;
            assert_eq!(
                stored.len(),
                1,
                "case {case:?}: one clientToken mints exactly one subscription, got {stored:?} \
                 from {} and {}",
                left.status,
                right.status
            );
            for (which, answer) in [("first", &left), ("second", &right)] {
                assert!(
                    answer.status == 200 || answer.status == 409,
                    "case {case:?}: the {which} call must be served or refused the modelled \
                     conflict, got {} {:?}",
                    answer.status,
                    answer.body
                );
                let named = answer
                    .body
                    .get("arn")
                    .or_else(|| answer.body.get("resourceId"))
                    .and_then(Value::as_str);
                assert_eq!(
                    named,
                    Some(stored[0].as_str()),
                    "case {case:?}: the {which} call must answer for the one subscription the \
                     token minted, got {:?}",
                    answer.body
                );
            }
            if left.status == 200 && right.status == 200 {
                assert_eq!(
                    left.body, right.body,
                    "case {case:?}: two served calls under one token must answer the same \
                     subscription"
                );
            }
        }
    }
}

/// Take `case`'s change on the subscription `arn` names, asserting the operation that makes
/// it was served.
async fn move_subscription_on(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    arn: &str,
    if_match: &str,
    case: &Case,
) {
    let label = case.label;
    let (operation, body) = match &case.moved {
        Moved::Tier(tier) => (
            "UpdateSubscription",
            json!({"arn": arn, "planTier": tier, "usageLevel": case.usage_level}),
        ),
        Moved::UsageLevel(level) => (
            "UpdateSubscription",
            json!({"arn": arn, "planTier": case.tier, "usageLevel": level}),
        ),
        Moved::Associate(resource) => (
            "AssociateResourcesToSubscription",
            json!({"arn": arn, "resourceArns": [resource]}),
        ),
        Moved::Disassociate(resource) => (
            "DisassociateResourcesFromSubscription",
            json!({"arn": arn, "resourceArns": [resource]}),
        ),
        Moved::DueDowngrade(tier) => (
            "UpdateSubscription",
            json!({"arn": arn, "planTier": tier, "usageLevel": case.usage_level}),
        ),
    };
    let answer = call(router, operation, body.clone(), Some(if_match)).await;
    assert_eq!(
        answer.status, 200,
        "case {label:?}: {operation} {body:?} must be served, got {} {:?}",
        answer.status, answer.body
    );

    if let Moved::DueDowngrade(_) = case.moved {
        // A downgrade is applied at the end of the billing period. The instants are WRITTEN
        // into the past rather than waited for, so the row costs no wall-clock time: what
        // it asserts is that the clock's own write of `planTier` does not change which
        // request the token stands for.
        let past = aws_smithy_types::DateTime::from_secs(state_now().secs() - 60);
        move_change_instants(engine, arn, past, label);
    }
}

/// The members of a reported subscription that say WHICH request asked for it, so a row can
/// assert its change really moved one of them.
fn identifying_members(subscription: &Value) -> Value {
    json!({
        "planFamily": subscription.get("planFamily"),
        "planTier": subscription.get("planTier"),
        "usageLevel": subscription.get("usageLevel"),
        "resourceArns": subscription.get("resourceArns"),
    })
}

/// A `CreateSubscription` body under `token` asking for exactly the subscription
/// `subscription` currently IS — the request a caller would have to send to be handed it,
/// and one nobody sent under that token.
fn request_for(subscription: &Value, token: &str) -> Value {
    let mut body = json!({
        "planFamily": subscription["planFamily"],
        "planTier": subscription["planTier"],
        "resourceArns": subscription["resourceArns"],
        "approvalMode": "IMMEDIATE",
        "clientToken": token,
    });
    if let Some(level) = subscription.get("usageLevel").filter(|v| !v.is_null()) {
        body["usageLevel"] = level.clone();
    }
    body
}

/// Every subscription ARN the store holds, read through `ListSubscriptions`' own paging.
async fn stored_arns(router: &MultiServiceRouter) -> Vec<String> {
    pages(router)
        .await
        .into_iter()
        .flatten()
        .map(|summary| {
            summary["arn"]
                .as_str()
                .expect("every summary names its subscription")
                .to_string()
        })
        .collect()
}
