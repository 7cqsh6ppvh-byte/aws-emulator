// SPDX-License-Identifier: CC0-1.0

//! The documented composition of a plan family read as a COUNT: how many resources of each
//! required kind a created subscription may cover.
//!
//! RULE: a plan family whose documented composition names a kind of resource requires exactly
//! one resource of that kind — "For subscriptions in the CloudFront plan family, the resources
//! must include exactly one Amazon CloudFront distribution and exactly one WAF web ACL. You
//! can also include other supported resources, such as Amazon Route 53 hosted zones and
//! CloudFront KeyValueStores"
//! (`smithy_query(query="doc",shape="CreateSubscriptionInput",member="resourceArns")`) — so
//! the set a `CreateSubscription` request names is admitted at exactly one of each required
//! kind and refused at every other count, in either direction, with the resources of no
//! required kind making no difference to the answer.
//!
//! Where the sibling suites name particular sets (`subscription_plan_composition` for the
//! create, `associate_keeps_the_family_composition` and `disassociate_no_op_removal` for the
//! two changes), this one SWEEPS the dimension the rule is a count over: every pair of counts
//! from none through one past the required one, for both required kinds at once, so the answer
//! is pinned as a comparison against one rather than as a list of the counts that were
//! reported. A refusal is the modelled business-rule failure (`ValidationException`, HTTP 400)
//! whose sentence quotes the plan tier and names no resource, with nothing stored.

use serde_json::json;

// The HTTP harness, the body builder and the ARN builders are the sibling suites' — the ONE
// harness of this crate's integration tests — and the expected plan-tier sentence is the one
// the suite that owns that wording writes.
use super::plan_tier_incompatibility_refusal::incompatible_with_tier;
use super::subscription_lifecycle::{create_body_naming, distribution, hosted_zone, web_acl};
use super::subscription_wire_form::{call, router};

/// The plan family whose composition the model documents.
const FAMILY: &str = "CloudFront";

/// The tier the sets below are asked for; one of the published tiers "`FREE`, `PRO`,
/// `BUSINESS`, or `PREMIUM`" (`smithy_query(query="doc",shape="Subscription",
/// member="planTier")`). The refusal quotes the tier the request asked for, so one tier is
/// enough for a sweep over the counts; the tier dimension is the sibling suites'.
const TIER: &str = "PRO";

/// One count past the one the composition requires, so the sweep walks the published number
/// from below it to above it.
const COUNTS: [usize; 4] = [0, 1, 2, 3];

/// A set naming `distributions` CloudFront distributions, `web_acls` WAF web ACLs and one
/// resource of no required kind, in that order, each ARN its own.
fn set(distributions: usize, web_acls: usize) -> Vec<String> {
    let mut named: Vec<String> = (0..distributions)
        .map(|index| distribution(&format!("E{distributions}X{web_acls}X{index}SWEEP")))
        .collect();
    named.extend(
        (0..web_acls)
            .map(|index| web_acl(&format!("acl-sweep-{distributions}-{web_acls}-{index}"))),
    );
    // An optional resource in every row, so the row naming none of either required kind is
    // still a `resourceArns` the modelled `@length(min: 1)` admits and what refuses it is the
    // composition.
    named.push(hosted_zone(&format!("Z{distributions}X{web_acls}SWEEP")));
    named
}

/// A create is admitted at exactly one resource of each required kind and refused at every
/// other count of either.
#[tokio::test]
async fn a_create_is_admitted_at_exactly_one_resource_of_each_required_kind() {
    for distributions in COUNTS {
        for web_acls in COUNTS {
            // A router of its own per row: a resource is covered by at most one subscription,
            // so rows naming resources of their own are independent accounts rather than one.
            let router = router();
            let case = format!("{distributions} distribution(s), {web_acls} web ACL(s)");
            let named = set(distributions, web_acls);
            let admitted = distributions == 1 && web_acls == 1;

            let answer = call(
                &router,
                "CreateSubscription",
                create_body_naming(FAMILY, TIER, &named, Some("IMMEDIATE")),
                None,
            )
            .await;

            if admitted {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: the composition admits this set, got {} {:?}",
                    answer.status, answer.body
                );
                // The ROUND TRIP: what the create stored is what a read reports.
                let arn = answer.string("arn");
                let read = call(&router, "GetSubscription", json!({"arn": arn}), None).await;
                assert_eq!(
                    read.status, 200,
                    "case {case:?}: GetSubscription must answer the stored subscription, got \
                     {} {:?}",
                    read.status, read.body
                );
                assert_eq!(
                    read.body["resourceArns"],
                    json!(named),
                    "case {case:?}: expected the stored subscription to cover {named:?}, got \
                     {:?}",
                    read.body["resourceArns"]
                );
                continue;
            }

            assert_eq!(
                answer.status, 400,
                "case {case:?}: the composition does not admit this set, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code.as_deref(),
                Some("ValidationException"),
                "case {case:?}: expected the business-rule error, got {:?}",
                answer.error_code
            );
            let expected = incompatible_with_tier(TIER);
            let message = answer.message(&case);
            assert_eq!(
                message, expected,
                "case {case:?}: expected the message {expected:?}, got {message:?}"
            );
            assert_eq!(
                answer.opt_string("resourceId"),
                None,
                "case {case:?}: a refusal about the set identifies no resource, got {:?}",
                answer.body
            );

            // A refused create stores nothing, so the account holds no subscription at all.
            let listed = call(&router, "ListSubscriptions", json!({}), None).await;
            assert_eq!(
                listed.status, 200,
                "case {case:?}: ListSubscriptions must answer, got {} {:?}",
                listed.status, listed.body
            );
            let stored = listed.body["subscriptionSummaries"]
                .as_array()
                .map(Vec::len)
                .unwrap_or_default();
            assert_eq!(
                stored, 0,
                "case {case:?}: a refused create must store no subscription, got {stored}"
            );
        }
    }
}
