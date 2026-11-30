// SPDX-License-Identifier: CC0-1.0

//! Where a mutation's TARGET is weighed against the rules about its other members.
//!
//! RULE: an operation whose input carries the ARN of a subscription to act on resolves that
//! subscription before it states any business rule about the request's other members, so a
//! call aimed at a well-formed ARN the account does not hold is answered as the missing
//! subscription it is — HTTP 404 `ResourceNotFoundException` (`smithy_query(query="operation",
//! operation="AssociateResourcesToSubscription")`), `Subscription not found: <arn>. Verify the
//! ARN is correct and the subscription exists in your account.`, with `resourceId` naming that
//! same ARN — whatever its other members carry, and nothing is written. Only once the target
//! has resolved are those members weighed, and a request that breaks one of their rules is
//! then the modelled business-rule failure (`ValidationException`, HTTP 400) it was before.
//!
//! What the MODEL constrains is not one of those rules: `resourceArns` is
//! `@length(min: 1, max: 10)` (`smithy_query(query="operation",
//! operation="AssociateResourcesToSubscription")`), and a member outside a modelled
//! constraint is refused by the boundary validator before any handler runs, so the rows
//! below stay inside every modelled bound and differ only in what the service itself decides.
//!
//! The rows below differ along what the rule generalises over: the operation, which other
//! member carries the offending value, which rule that value breaks, how many entries the
//! list carries and where the offending one sits, the vendor and resource type of each
//! entry, the alphabet its id is written in, and the id of the absent subscription itself.
//!
//! The HTTP harness, the body builders and the ARN builders are the sibling suites' — the ONE
//! harness of this crate's integration tests — so this suite adds no second copy of any of
//! them.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::subscription_lifecycle::{create_body_naming, distribution, hosted_zone, web_acl};
use super::subscription_wire_form::{call, create, pages, router, Answer};

/// The canonical account id every emulated ARN carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The plan family whose resource composition the model documents.
const CLOUDFRONT: &str = "CloudFront";

/// The modelled class an absent subscription is refused with.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The modelled class a business-rule failure about another member travels in.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The sentence a list naming one resource more than once earns, written out here rather
/// than taken from the handler's own constant so the assertion can fail.
const NAMED_MORE_THAN_ONCE: &str = "Cannot use the same resource more than once for the \
                                    subscription.";

/// A well-formed subscription ARN of the published form that names nothing, made distinct
/// per row so no row can pass on another's state.
fn absent_subscription(id: &str) -> String {
    format!("arn:aws:pricingplanmanager::{ACCOUNT}:subscription:sub_{id}")
}

/// The sentence a `resourceArns` entry that is not written as a resource ARN earns.
fn invalid_resource_arn(entry: &str) -> String {
    format!("Invalid resource ARN: {entry}")
}

/// The sentence every operation states for a subscription ARN that names nothing.
fn subscription_not_found(arn: &str) -> String {
    format!(
        "Subscription not found: {arn}. Verify the ARN is correct and the subscription \
         exists in your account."
    )
}

/// Check one answer is the modelled missing-subscription refusal for `arn`.
fn check_not_found(case: &str, arn: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 404,
        "case {case:?}: an absent subscription must be refused 404, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code.as_deref(),
        Some(RESOURCE_NOT_FOUND),
        "case {case:?}: expected {RESOURCE_NOT_FOUND}, got {:?}",
        answer.body
    );
    let message = answer.message(case);
    assert_eq!(
        message,
        subscription_not_found(arn),
        "case {case:?}: expected {:?}, got {message:?}",
        subscription_not_found(arn)
    );
    assert_eq!(
        answer.body.get("resourceId").and_then(Value::as_str),
        Some(arn),
        "case {case:?}: resourceId must name the subscription the request asked for, \
         got {:?}",
        answer.body
    );
}

/// Check one answer is the modelled business-rule refusal stating `expected`.
fn check_business_rule(case: &str, expected: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: a business-rule failure must be refused 400, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code.as_deref(),
        Some(VALIDATION_EXCEPTION),
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {:?}",
        answer.body
    );
    let message = answer.message(case);
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
}

/// Every subscription the store reports, across every page.
async fn stored(router: &MultiServiceRouter) -> Vec<Value> {
    pages(router).await.concat()
}

/// A mutation aimed at a well-formed ARN the account does not hold is the missing
/// subscription, whatever its other members carry — including members that would themselves
/// be refused once a subscription resolved.
#[tokio::test]
async fn an_absent_subscription_dominates_every_other_member() {
    // Ten entries, the modelled maximum for `resourceArns` (@length 1..10), every one of
    // them outside the form its owner writes that resource type's ids in.
    let ten_malformed: Vec<String> = (0..10)
        .map(|index| distribution(&format!("not-a-distribution-{index}")))
        .collect();
    let zone = hosted_zone("Z1D633PJN98FT9");

    // (case, the operation, the members beyond `arn`, the id of the absent subscription)
    let rows: Vec<(&str, &str, Value, &str)> = vec![
        (
            "an association naming a hosted zone whose id carries lower case",
            "AssociateResourcesToSubscription",
            json!({"resourceArns": [hosted_zone("PROBEZONEf51bd022")]}),
            "absent0000000001",
        ),
        (
            "an association naming a value that is no ARN at all",
            "AssociateResourcesToSubscription",
            json!({"resourceArns": ["probe-distribution"]}),
            "absent2",
        ),
        (
            "an association naming the maximum number of malformed entries",
            "AssociateResourcesToSubscription",
            json!({"resourceArns": ten_malformed}),
            "absent-3_e",
        ),
        (
            "an association naming one resource twice",
            "AssociateResourcesToSubscription",
            json!({"resourceArns": [zone.clone(), zone.clone()]}),
            "absent4",
        ),
        (
            "an association naming a well-formed entry behind a malformed one",
            "AssociateResourcesToSubscription",
            json!({"resourceArns": [distribution("11111111-2222-3333"), zone.clone()]}),
            "absent6",
        ),
        (
            "an association naming a resource of a vendor whose id form is not fixed here",
            "AssociateResourcesToSubscription",
            json!({"resourceArns": ["arn:aws:s3:::probe-bucket"]}),
            "absent7",
        ),
        (
            "a disassociation naming a malformed entry",
            "DisassociateResourcesFromSubscription",
            json!({"resourceArns": [hosted_zone("zone-for-example-com")]}),
            "absent8",
        ),
        (
            "a disassociation naming a resource no subscription covers",
            "DisassociateResourcesFromSubscription",
            json!({"resourceArns": [zone.clone()]}),
            "absent9",
        ),
        (
            "an update to a tier no plan of the family sells",
            "UpdateSubscription",
            json!({"planTier": "PLATINUM"}),
            "absent10",
        ),
        (
            "an update to a tier the family does sell",
            "UpdateSubscription",
            json!({"planTier": "PRO", "usageLevel": "HIGH"}),
            "absent11",
        ),
        (
            "an approval of a subscription that is not held for one",
            "ApprovePaidSubscription",
            json!({}),
            "absent12",
        ),
        (
            "a cancellation of a change there is none of",
            "CancelSubscriptionChange",
            json!({}),
            "absent13",
        ),
        (
            "a cancellation",
            "CancelSubscription",
            json!({}),
            "absent14",
        ),
    ];

    // One router for every row together: no row stores anything and every row names a
    // subscription of its own, so none can pass on another's state.
    let router = router();
    for (case, operation, extra, id) in &rows {
        let arn = absent_subscription(id);
        let mut body = extra.clone();
        body["arn"] = json!(arn);
        // An `If-Match` the service has issued for no record, which is the only tag a
        // caller of an absent subscription could hold.
        let answer = call(&router, operation, body, Some("1")).await;
        check_not_found(case, &arn, &answer);
    }

    let listed = stored(&router).await;
    assert!(
        listed.is_empty(),
        "a refused mutation must leave nothing behind, got {listed:?}"
    );
}

/// The ORDER itself: one and the same request is the missing subscription when its target
/// is absent, and the business-rule failure about its resources once that target resolves.
#[tokio::test]
async fn the_target_is_resolved_before_the_resources_are_weighed() {
    // The resources the subject subscription covers: the two the CloudFront family's
    // composition requires, both well formed.
    let held = vec![distribution("E1A2B3C4D5E6F7"), web_acl("probe-acl")];
    let zone = hosted_zone("Z1D633PJN98FT9");

    // (case, the resources the association names, the sentence it earns once the
    // subscription resolves)
    let rows: Vec<(&str, Vec<String>, String)> = vec![
        (
            "an entry that is not an ARN at all",
            vec!["probe-distribution".to_string()],
            invalid_resource_arn("probe-distribution"),
        ),
        (
            "a hosted zone id carrying lower case and hyphens",
            vec![hosted_zone("zone-for-example-com")],
            invalid_resource_arn(&hosted_zone("zone-for-example-com")),
        ),
        (
            "a malformed entry behind a well-formed one",
            vec![zone.clone(), distribution("not-a-distribution-id")],
            invalid_resource_arn(&distribution("not-a-distribution-id")),
        ),
        (
            "one resource named twice",
            vec![zone.clone(), zone.clone()],
            NAMED_MORE_THAN_ONCE.to_string(),
        ),
    ];

    for (case, named, expected) in &rows {
        // A router of its own per row: a resource is covered by at most one subscription,
        // so rows naming the same resources are independent accounts rather than one.
        let router = router();

        // The absent target first, with the very same members.
        let absent = absent_subscription("absentbeforemembers");
        let refused = call(
            &router,
            "AssociateResourcesToSubscription",
            json!({"arn": absent.clone(), "resourceArns": named}),
            Some("1"),
        )
        .await;
        check_not_found(
            &format!("{case} against an absent subscription"),
            &absent,
            &refused,
        );

        // Then the same members against a subscription that does resolve, under the entity
        // tag that create handed out.
        let created = create(
            &router,
            create_body_naming(CLOUDFRONT, "PRO", &held, Some("IMMEDIATE")),
        )
        .await;
        let arn = created.string("arn");
        let etag = created.require_etag(case);
        let answer = call(
            &router,
            "AssociateResourcesToSubscription",
            json!({"arn": arn.clone(), "resourceArns": named}),
            Some(&etag),
        )
        .await;
        check_business_rule(
            &format!("{case} against a stored subscription"),
            expected,
            &answer,
        );

        // Both refusals are inert: the subscription keeps its resources and its tag.
        let fetched = call(&router, "GetSubscription", json!({"arn": arn}), None).await;
        assert_eq!(
            fetched.status, 200,
            "case {case:?}: the subscription must still be readable, got {} {:?}",
            fetched.status, fetched.body
        );
        assert_eq!(
            fetched.body["resourceArns"],
            json!(held),
            "case {case:?}: a refused association must change no resource, got {:?}",
            fetched.body
        );
        assert_eq!(
            fetched.require_etag(case),
            etag,
            "case {case:?}: a refused association must not mint a new token"
        );
    }
}
