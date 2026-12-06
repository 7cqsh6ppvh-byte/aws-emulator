// SPDX-License-Identifier: CC0-1.0

//! The resource COMPOSITION a plan family requires, weighed when the subscription is
//! created.
//!
//! RULE: a subscription is created only over a resource set that provides EXACTLY ONE
//! resource of every kind its plan family's documented composition requires — "For
//! subscriptions in the CloudFront plan family, the resources must include exactly one Amazon
//! CloudFront distribution and exactly one WAF web ACL. You can also include other supported
//! resources, such as Amazon Route 53 hosted zones and CloudFront KeyValueStores"
//! (`smithy_query(query="doc",shape="CreateSubscriptionInput",member="resourceArns")`) — so a
//! set missing one of those kinds and a set naming a second resource of one are alike refused
//! as a set the plan does not admit: the modelled
//! business-rule failure (`ValidationException`, HTTP 400) whose sentence quotes the plan
//! tier and names no resource, with nothing stored. A plan family the model documents no
//! composition for is held to no such rule, only to covering a resource at all.
//!
//! The rule is about the SET, so it is the same rule the resource set is held to for the rest
//! of the subscription's life: a record a create admits is one whose resources can still be
//! changed, which the admitted half asserts by taking the removal that names nothing the
//! subscription covers — the call the crate pins as a 200 no-op — against every record it
//! created.
//!
//! The rows differ along what the rule generalises over: which required kind the set names the
//! wrong number of and whether that number is none, two or three, which other kinds it
//! provides instead, how many resources it names and in what
//! order, the plan family (both the catalogue's, and the documented one in another case) and
//! the plan tier. The kinds themselves come from the `resourceArns` doc quoted above; the
//! rows include resource kinds and families beyond the ones that were reported.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The HTTP harness, the body builder and the ARN builders are the sibling suites' — the ONE
// harness of this crate's integration tests — and the expected plan-tier sentence is the one
// the suite that owns that wording writes.
use super::plan_tier_incompatibility_refusal::incompatible_with_tier;
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, key_value_store, web_acl,
};
use super::subscription_wire_form::{call, router, Answer};

/// One resource set a request names, under the plan it asks for.
struct Case {
    label: &'static str,
    family: &'static str,
    tier: &'static str,
    named: Vec<String>,
}

/// `CreateSubscription` over `case`'s plan and resource set.
async fn create_over(router: &MultiServiceRouter, case: &Case) -> Answer {
    call(
        router,
        "CreateSubscription",
        create_body_naming(case.family, case.tier, &case.named, Some("IMMEDIATE")),
        None,
    )
    .await
}

/// How many subscriptions the account holds, read through `ListSubscriptions`.
async fn stored_subscriptions(router: &MultiServiceRouter, label: &str) -> usize {
    let listed = call(router, "ListSubscriptions", json!({}), None).await;
    assert_eq!(
        listed.status, 200,
        "case {label:?}: ListSubscriptions must answer, got {} {:?}",
        listed.status, listed.body
    );
    listed.body["subscriptionSummaries"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default()
}

/// A set that does not provide exactly one resource of a kind the family requires — none of
/// it, or two — is refused with the plan-tier sentence, and nothing is stored.
#[tokio::test]
async fn a_create_is_refused_over_a_set_the_family_composition_does_not_admit() {
    // A row naming a CloudFront KeyValueStore asks for a tier that COVERS one (every tier
    // above the free one), so what refuses the row is the composition and not the tier.
    let cases = vec![
        Case {
            label: "a hosted zone alone",
            family: "CloudFront",
            tier: "FREE",
            named: vec![hosted_zone("Z1COMPOSE")],
        },
        Case {
            label: "a distribution with no web ACL",
            family: "CloudFront",
            tier: "PRO",
            named: vec![distribution("E1COMPOSE")],
        },
        Case {
            label: "a web ACL with no distribution",
            family: "CloudFront",
            tier: "BUSINESS",
            named: vec![web_acl("acl-compose-1")],
        },
        Case {
            label: "two distributions and no web ACL",
            family: "CloudFront",
            tier: "PREMIUM",
            named: vec![distribution("E2COMPOSE"), distribution("E3COMPOSE")],
        },
        Case {
            label: "a KeyValueStore and a hosted zone, neither a required kind",
            family: "CloudFront",
            tier: "PRO",
            named: vec![key_value_store("kvs-compose-1"), hosted_zone("Z2COMPOSE")],
        },
        Case {
            label: "the web ACL behind three resources, with no distribution",
            family: "CloudFront",
            tier: "BUSINESS",
            named: vec![
                hosted_zone("Z3COMPOSE"),
                key_value_store("kvs-compose-2"),
                hosted_zone("Z4COMPOSE"),
                web_acl("acl-compose-2"),
            ],
        },
        Case {
            label: "two distributions and one web ACL",
            family: "CloudFront",
            tier: "FREE",
            named: vec![
                distribution("E6COMPOSE"),
                distribution("E7COMPOSE"),
                web_acl("acl-compose-3"),
            ],
        },
        Case {
            label: "one distribution and two web ACLs",
            family: "CloudFront",
            tier: "PRO",
            named: vec![
                web_acl("acl-compose-4"),
                distribution("E8COMPOSE"),
                web_acl("acl-compose-5"),
            ],
        },
        Case {
            label: "two of each required kind, with an optional resource between them",
            family: "CloudFront",
            tier: "BUSINESS",
            named: vec![
                distribution("E9COMPOSE"),
                web_acl("acl-compose-6"),
                hosted_zone("Z10COMPOSE"),
                distribution("E10COMPOSE"),
                web_acl("acl-compose-7"),
            ],
        },
        Case {
            label: "the family named in lower case, over two distributions and a web ACL",
            family: "cloudfront",
            tier: "PREMIUM",
            named: vec![
                distribution("E11COMPOSE"),
                distribution("E12COMPOSE"),
                web_acl("acl-compose-8"),
            ],
        },
        Case {
            label: "a distribution ahead of five other resources, with no web ACL",
            family: "CloudFront",
            tier: "PREMIUM",
            named: vec![
                distribution("E4COMPOSE"),
                hosted_zone("Z5COMPOSE"),
                hosted_zone("Z6COMPOSE"),
                key_value_store("kvs-compose-3"),
                hosted_zone("Z7COMPOSE"),
                hosted_zone("Z8COMPOSE"),
            ],
        },
        Case {
            label: "the family named in lower case, over a distribution alone",
            family: "cloudfront",
            tier: "FREE",
            named: vec![distribution("E5COMPOSE")],
        },
        Case {
            label: "three distributions and one web ACL, the optional resources between them",
            family: "CloudFront",
            tier: "BUSINESS",
            named: vec![
                distribution("E11COMPOSE"),
                hosted_zone("Z10COMPOSE"),
                distribution("E12COMPOSE"),
                key_value_store("kvs-compose-4"),
                distribution("E13COMPOSE"),
                web_acl("acl-compose-8"),
            ],
        },
    ];

    for case in &cases {
        // A router of its own per row: a resource is covered by at most one subscription,
        // so rows naming the same resources are independent accounts rather than one.
        let router = router();
        let label = case.label;
        let refused = create_over(&router, case).await;
        assert_eq!(
            refused.status, 400,
            "case {label:?}: a set the family's composition does not admit must be refused \
             400, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_code.as_deref(),
            Some("ValidationException"),
            "case {label:?}: expected the business-rule error, got {:?}",
            refused.error_code
        );
        let expected = incompatible_with_tier(case.tier);
        let message = refused.message(label);
        assert_eq!(
            message, expected,
            "case {label:?}: expected the message {expected:?}, got {message:?}"
        );
        for named in &case.named {
            assert!(
                !message.contains(named),
                "case {label:?}: a refusal about the set names no resource, got {message:?}"
            );
        }
        assert_eq!(
            refused.opt_string("resourceId"),
            None,
            "case {label:?}: a refusal about the set identifies no resource, got {:?}",
            refused.body
        );
        assert_eq!(
            stored_subscriptions(&router, label).await,
            0,
            "case {label:?}: a refused create must store no subscription"
        );
    }
}

/// A set that provides exactly one resource of every kind its family requires — and every
/// set of a family with no documented composition — is created, reads back covering exactly
/// what the request named, and still admits the removal that names nothing it covers.
#[tokio::test]
async fn a_create_is_admitted_over_a_set_that_satisfies_the_family() {
    let cases = vec![
        Case {
            label: "the required pair",
            family: "CloudFront",
            tier: "FREE",
            named: vec![distribution("E1SATISFY"), web_acl("acl-satisfy-1")],
        },
        Case {
            label: "the required pair, the web ACL first",
            family: "CloudFront",
            tier: "PRO",
            named: vec![web_acl("acl-satisfy-2"), distribution("E2SATISFY")],
        },
        Case {
            label: "the pair with the optional resources around it",
            family: "CloudFront",
            tier: "BUSINESS",
            named: vec![
                hosted_zone("Z1SATISFY"),
                distribution("E3SATISFY"),
                key_value_store("kvs-satisfy-1"),
                web_acl("acl-satisfy-3"),
                hosted_zone("Z2SATISFY"),
            ],
        },
        Case {
            label: "the pair behind four optional resources",
            family: "CloudFront",
            tier: "PREMIUM",
            named: vec![
                hosted_zone("Z4SATISFY"),
                key_value_store("kvs-satisfy-2"),
                hosted_zone("Z5SATISFY"),
                key_value_store("kvs-satisfy-3"),
                distribution("E4SATISFY"),
                web_acl("acl-satisfy-4"),
            ],
        },
        Case {
            label: "a family with no documented composition, over two distributions",
            family: "Route53",
            tier: "PRO",
            named: vec![distribution("E5SATISFY"), distribution("E8SATISFY")],
        },
        Case {
            label: "the family named in lower case, over the pair",
            family: "cloudfront",
            tier: "FREE",
            named: vec![distribution("E6SATISFY"), web_acl("acl-satisfy-6")],
        },
        Case {
            label: "a family with no documented composition, over one hosted zone",
            family: "Route53",
            tier: "FREE",
            named: vec![hosted_zone("Z3SATISFY")],
        },
        Case {
            label: "a family with no documented composition, over a distribution alone",
            family: "Route53",
            tier: "PREMIUM",
            named: vec![distribution("E7SATISFY")],
        },
    ];

    for case in &cases {
        let router = router();
        let label = case.label;
        let created = create_over(&router, case).await;
        assert_eq!(
            created.status, 200,
            "case {label:?}: a set the family admits must be created, got {} {:?}",
            created.status, created.body
        );
        // `subscription` is this operation's `@httpPayload`, so the body IS the record.
        let arn = created.string("arn");
        let etag = created.require_etag(label);
        assert_eq!(
            created.body["resourceArns"],
            json!(case.named),
            "case {label:?}: expected the subscription to cover {:?}, got {:?}",
            case.named,
            created.body["resourceArns"]
        );

        // The ROUND TRIP: what the create stored is what a read reports.
        let read = call(&router, "GetSubscription", json!({"arn": arn.clone()}), None).await;
        assert_eq!(
            read.status, 200,
            "case {label:?}: GetSubscription must answer the stored subscription, got {} {:?}",
            read.status, read.body
        );
        assert_eq!(
            read.body["resourceArns"],
            json!(case.named),
            "case {label:?}: expected the stored subscription to cover {:?}, got {:?}",
            case.named,
            read.body["resourceArns"]
        );

        // ...and the record is one whose resource set is still CHANGEABLE: the removal that
        // names nothing it covers takes nothing off it and is answered with the stored set,
        // which a record the composition does not admit could never earn.
        let no_op = call(
            &router,
            "DisassociateResourcesFromSubscription",
            json!({"arn": arn, "resourceArns": [hosted_zone("Z9NEVERHELD")]}),
            Some(&etag),
        )
        .await;
        assert_eq!(
            no_op.status, 200,
            "case {label:?}: a removal naming nothing covered must be answered 200, got {} {:?}",
            no_op.status, no_op.body
        );
        assert_eq!(
            no_op.body["resourceArns"],
            json!(case.named),
            "case {label:?}: expected the unchanged set {:?}, got {:?}",
            case.named,
            no_op.body["resourceArns"]
        );
    }
}
