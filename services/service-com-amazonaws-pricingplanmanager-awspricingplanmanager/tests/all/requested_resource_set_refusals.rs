// SPDX-License-Identifier: CC0-1.0

//! What a request's `resourceArns` member has to be before anything is created or changed.
//!
//! RULE: `resourceArns` names "the ARNs of the resources to include in the subscription"
//! (`smithy_query(query="doc",shape="CreateSubscriptionInput",member="resourceArns")`), so
//! it names a SET of resources, each of them a resource that could exist. Three statements
//! follow, every one of them the modelled business-rule error (`ValidationException`, HTTP
//! 400) and every one of them INERT — the refused call creates nothing and changes nothing:
//!
//! 1. a list naming one resource more than once does not say which set was meant, and is
//!    refused with the fixed at-most-once sentence, naming no value;
//! 2. an entry that is not written as the ARN of a resource of a kind the plan covers names
//!    no resource at all, and is refused with "Invalid resource ARN: " and the offending
//!    entry copied from the request — the FIRST such entry, in the order the request named
//!    them;
//! 3. a list naming NO resource asks for a subscription covering nothing, which no tier
//!    sells, and is refused with the plan-tier sentence quoting the tier the request asks
//!    for rather than with a clause about the member's bound.
//!
//! What an entry has to be WRITTEN as is the form the service that owns the named resource
//! type mints its ids in — uppercase alphanumerics for a CloudFront distribution id
//! (`E1A2B3C4D5E6F7`) and a Route 53 hosted zone id (`Z1D633PJN98FT9`), the caller's own
//! name for a KeyValueStore, and `<global|regional>/webacl/<name>/<id>` for a WAF web ACL —
//! and a resource kind whose form this service fixes nothing about is admitted and left to
//! the plan rules.
//!
//! The rows below differ along what the rules generalise over: the vendor and resource type
//! of each entry, the alphabet and the separators its id is written in, the partition, how
//! many entries the list carries and where in it the offending one sits, which rule a list
//! breaks, the plan family and the plan tier — and the operations, because the same member
//! on `AssociateResourcesToSubscription` is held to the same rules.
//!
//! The ORDER in which the three are stated is part of the rule too, and is asserted on
//! requests that break more than one at once.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The HTTP harness, the body builder and the ARN builders are the sibling suites' — the ONE
// harness of this crate's integration tests — and the plan-tier sentence is the one the
// suite that owns that wording writes, so this suite adds no second copy of any of them.
use super::plan_tier_incompatibility_refusal::incompatible_with_tier;
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, key_value_store, web_acl,
};
use super::subscription_wire_form::{call, create, pages, router, Answer};

/// The modelled business-rule error every statement here travels in.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The plan family whose resource composition the model documents.
const CLOUDFRONT: &str = "CloudFront";

/// Every published plan tier, "`FREE`, `PRO`, `BUSINESS`, or `PREMIUM`"
/// (`smithy_query(query="doc",shape="Subscription",member="planTier")`).
const PUBLISHED_TIERS: [&str; 4] = ["FREE", "PRO", "BUSINESS", "PREMIUM"];

/// The fixed sentence a list naming one resource twice is refused with: the whole of it is
/// fixed text, carrying nothing from the request.
///
/// Written out here rather than taken from the handler's own constant, so the assertion can
/// fail.
const NAMED_MORE_THAN_ONCE: &str = "Cannot use the same resource more than once for the \
                                    subscription.";

/// The sentence an entry that is not written as a resource ARN is refused with: the fixed
/// opening and the offending entry as the request carried it.
fn invalid_resource_arn(entry: &str) -> String {
    format!("Invalid resource ARN: {entry}")
}

/// `CreateSubscription` over `resources`, activated immediately.
async fn create_over(router: &MultiServiceRouter, tier: &str, resources: &[String]) -> Answer {
    call(
        router,
        "CreateSubscription",
        create_body_naming(CLOUDFRONT, tier, resources, Some("IMMEDIATE")),
        None,
    )
    .await
}

/// Every subscription the store reports, across every page.
async fn stored(router: &MultiServiceRouter) -> Vec<Value> {
    pages(router).await.concat()
}

/// Check one refused answer: the status, the modelled class, the sentence, that it
/// identifies no resource, and that the store is still empty.
async fn check_refused(router: &MultiServiceRouter, case: &str, answer: &Answer, expected: &str) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code.as_deref(),
        Some(VALIDATION_EXCEPTION),
        "case {case:?}: unexpected error class for {:?}",
        answer.body
    );
    let message = answer.message(case);
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );
    assert_eq!(
        answer.opt_string("resourceId"),
        None,
        "case {case:?}: a refused request identifies no resource, got {:?}",
        answer.body
    );
    let listed = stored(router).await;
    assert!(
        listed.is_empty(),
        "case {case:?}: a refused create must leave nothing behind, got {listed:?}"
    );
}

/// An entry that is not written as the ARN of a resource is refused, naming that entry, and
/// nothing is created; an entry that IS written as one is admitted.
#[tokio::test]
async fn an_entry_that_is_not_a_resource_arn_is_refused_naming_it() {
    /// What a row expects: the entry the refusal names, or an admitted request.
    struct Case {
        label: &'static str,
        /// The resources the request names, in order.
        resources: Vec<String>,
        /// The entry the refusal must name, or `None` for an admitted request.
        refused: Option<String>,
    }

    // The companions every row names beside the entry under test: the two resources the
    // CloudFront family's composition requires, both well formed.
    let dist = distribution("E1A2B3C4D5E6F7");
    let acl = web_acl("probe-acl");

    let malformed = |label: &'static str, entry: &str| Case {
        label,
        resources: vec![dist.clone(), acl.clone(), entry.to_string()],
        refused: Some(entry.to_string()),
    };
    let admitted = |label: &'static str, entry: &str| Case {
        label,
        resources: vec![dist.clone(), acl.clone(), entry.to_string()],
        refused: None,
    };

    let cases = vec![
        admitted(
            "a KeyValueStore the caller named",
            &key_value_store("probe-kvs"),
        ),
        admitted(
            "a hosted zone, as Route 53 writes one",
            &hosted_zone("Z1D633PJN98FT9"),
        ),
        // A web ACL is one whichever namespace its ARN carries, so this row names the
        // REGIONAL form as the one web ACL the family's composition requires rather than
        // beside the global one: a set naming two would be refused for the composition
        // instead, which is another suite's rule.
        Case {
            label: "a regional web ACL",
            resources: vec![
                dist.clone(),
                "arn:aws:wafv2:us-west-2:000000000000:regional/webacl/probe/\
                 11111111-2222-3333-4444-555555555555"
                    .to_string(),
            ],
            refused: None,
        },
        admitted(
            "a resource of a service whose id form this one fixes nothing about",
            "arn:aws:s3:::probe-bucket",
        ),
        malformed(
            "a distribution id carrying lower case and hyphens",
            &distribution("sim-probe-distribution-1"),
        ),
        malformed(
            "a distribution id that is a UUID",
            &distribution("11111111-2222-3333-4444-555555555555"),
        ),
        malformed("a distribution ARN naming no id", &distribution("")),
        malformed(
            "a hosted zone id carrying lower case",
            &hosted_zone("zone-for-example-com"),
        ),
        malformed("a KeyValueStore ARN naming no store", &key_value_store("")),
        malformed(
            "a web ACL carrying no id after its name",
            "arn:aws:wafv2:us-west-2:000000000000:global/webacl/probe",
        ),
        malformed(
            "a web ACL in a namespace WAF does not write",
            "arn:aws:wafv2:us-west-2:000000000000:worldwide/webacl/probe/\
             11111111-2222-3333-4444-555555555555",
        ),
        malformed("a value that is not an ARN at all", "probe-distribution"),
        malformed(
            "an ARN missing a field",
            "arn:aws:cloudfront:000000000000:distribution/E1A2B3C4D5E6F7",
        ),
        malformed("the empty string", ""),
        // The entry under test sits FIRST here, and ahead of a second malformed one, so the
        // refusal names the first in the order the request wrote them.
        Case {
            label: "the first of two malformed entries is the one named",
            resources: vec![
                distribution("not-a-distribution-id"),
                acl.clone(),
                hosted_zone("not-a-zone-id"),
            ],
            refused: Some(distribution("not-a-distribution-id")),
        },
        Case {
            label: "another partition's distribution is written the same way",
            resources: vec![
                "arn:aws-cn:cloudfront::000000000000:distribution/E2A2B3C4D5E6F7".to_string(),
                acl.clone(),
            ],
            refused: None,
        },
    ];

    for case in &cases {
        // A router of its own per row: a resource is covered by at most one subscription,
        // so rows naming the same resources are independent accounts rather than one.
        let router = router();
        let label = case.label;
        let answer = create_over(&router, "PRO", &case.resources).await;
        match &case.refused {
            None => {
                assert_eq!(
                    answer.status, 200,
                    "case {label:?}: the request names resource ARNs, so it must be \
                     admitted, got {} {:?}",
                    answer.status, answer.body
                );
                assert_eq!(
                    answer.body["resourceArns"],
                    json!(case.resources),
                    "case {label:?}: the subscription must cover what was named, got {:?}",
                    answer.body
                );
            }
            Some(entry) => {
                check_refused(&router, label, &answer, &invalid_resource_arn(entry)).await;
            }
        }
    }
}

/// A list naming one resource more than once is refused for the SET, with the fixed
/// sentence and nothing created — whatever the repeated resource is and wherever it sits.
#[tokio::test]
async fn a_resource_named_more_than_once_is_refused_for_the_set() {
    let dist = distribution("E1A2B3C4D5E6F7");
    let acl = web_acl("probe-acl");
    let zone = hosted_zone("Z1D633PJN98FT9");
    let store = key_value_store("probe-kvs");

    // (case, the resources the request names)
    let cases: Vec<(&str, Vec<String>)> = vec![
        (
            "the required distribution named twice in a row",
            vec![dist.clone(), dist.clone(), acl.clone()],
        ),
        (
            "the web ACL named twice around another resource",
            vec![acl.clone(), dist.clone(), acl.clone()],
        ),
        (
            "the last entry repeating the first",
            vec![zone.clone(), dist.clone(), acl.clone(), zone.clone()],
        ),
        (
            "a KeyValueStore named twice",
            vec![dist.clone(), acl.clone(), store.clone(), store.clone()],
        ),
        (
            "one resource, named twice and nothing else",
            vec![zone.clone(), zone.clone()],
        ),
        // Both rules broken at once: the set is weighed first, which is the recorded order.
        (
            "a malformed entry named twice is still the set's refusal",
            vec![
                distribution("not-a-distribution-id"),
                distribution("not-a-distribution-id"),
            ],
        ),
    ];

    for (case, resources) in &cases {
        let router = router();
        let answer = create_over(&router, "BUSINESS", resources).await;
        check_refused(&router, case, &answer, NAMED_MORE_THAN_ONCE).await;
    }
}

/// A request naming NO resource is refused as a statement about the plan it asks for,
/// quoting the tier — on every published tier, with nothing created.
#[tokio::test]
async fn a_request_naming_no_resource_states_the_plan_tier() {
    for tier in PUBLISHED_TIERS {
        let router = router();
        let case = format!("{tier} over no resources");
        let answer = create_over(&router, tier, &[]).await;
        check_refused(&router, &case, &answer, &incompatible_with_tier(tier)).await;
        let message = answer.message(&case);
        assert!(
            !message.contains("resourceArns"),
            "case {case:?}: the statement is about the plan, not about the member, \
             got {message:?}"
        );
    }
}

/// The three are stated in the recorded order: the SET before the plan the request asks
/// for, and the plan before each entry's own form.
#[tokio::test]
async fn the_statements_are_made_in_the_recorded_order() {
    let acl = web_acl("probe-acl");
    let bad_dist = distribution("not-a-distribution-id");
    let unknown_family = "NotARealPlanFamily";

    // (case, the plan family, the resources, the sentence the request earns)
    let cases: Vec<(&str, &str, Vec<String>, String)> = vec![
        (
            "a repeated resource and a plan family the service does not offer",
            unknown_family,
            vec![bad_dist.clone(), bad_dist.clone()],
            NAMED_MORE_THAN_ONCE.to_string(),
        ),
        (
            "a malformed entry and a plan family the service does not offer",
            unknown_family,
            vec![bad_dist.clone(), acl.clone()],
            format!("Invalid plan name: {unknown_family}"),
        ),
        (
            "a malformed entry under a plan the service offers",
            CLOUDFRONT,
            vec![bad_dist.clone(), acl.clone()],
            invalid_resource_arn(&bad_dist),
        ),
    ];

    for (case, family, resources, expected) in &cases {
        let router = router();
        let answer = call(
            &router,
            "CreateSubscription",
            create_body_naming(family, "PRO", resources, Some("IMMEDIATE")),
            None,
        )
        .await;
        check_refused(&router, case, &answer, expected).await;
    }
}

/// The same member on `AssociateResourcesToSubscription` is held to the same rules, and a
/// refused association is inert: the subscription keeps its resources, its status and the
/// entity tag its caller already holds.
#[tokio::test]
async fn the_resources_an_association_adds_are_held_to_the_same_rules() {
    let held = vec![distribution("E1A2B3C4D5E6F7"), web_acl("probe-acl")];
    let zone = hosted_zone("Z1D633PJN98FT9");

    // (case, the resources the association names, the sentence it earns)
    let cases: Vec<(&str, Vec<String>, String)> = vec![
        (
            "an entry that is not written as a resource ARN",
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

    for (case, named, expected) in &cases {
        let router = router();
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
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code.as_deref(),
            Some(VALIDATION_EXCEPTION),
            "case {case:?}: unexpected error class for {:?}",
            answer.body
        );
        let message = answer.message(case);
        assert_eq!(
            message, *expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );

        // INERT: the stored subscription is exactly as the create left it.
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
