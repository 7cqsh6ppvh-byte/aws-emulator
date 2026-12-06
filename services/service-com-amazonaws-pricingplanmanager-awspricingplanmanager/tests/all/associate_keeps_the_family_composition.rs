// SPDX-License-Identifier: CC0-1.0

//! The resource COMPOSITION a plan family requires, weighed when a resource JOINS a stored
//! subscription.
//!
//! RULE: a subscription's resource set is admitted only while it covers EXACTLY ONE resource
//! of every kind its plan family's documented composition requires — "For subscriptions in
//! the CloudFront plan family, the associated resources must include exactly one Amazon
//! CloudFront distribution and one WAF web ACL"
//! (`smithy_query(query="doc",shape="AssociateResourcesToSubscription")`) — so an addition
//! that would leave the subscription covering a SECOND resource of such a kind is refused as
//! a set the plan does not admit, exactly as a removal that would leave it covering none of
//! one is: the modelled business-rule failure (`ValidationException`, HTTP 400) whose
//! sentence quotes the plan tier the subscription is on and names no resource, with the
//! stored set, its status and its entity tag all left as they were. A resource of a kind the
//! family requires nothing of joins freely, and so does any resource of a family the model
//! documents no composition for.
//!
//! The rows differ along what the rule generalises over: which required kind the addition
//! would double, how many resources the request names and where in its list the offending
//! one sits, the namespace the web ACL's ARN carries, the plan tier the subscription is on
//! (every published one) and the plan family. The kinds themselves come from the
//! `resourceArns` doc the module header of the create-time suite quotes; the rows include
//! resource kinds and families beyond the ones that were reported.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The HTTP harness, the body builder, the ARN builders and the read-back are the sibling
// suites' — the ONE harness of this crate's integration tests — and the expected plan-tier
// sentence is the one the suite that owns that wording writes.
use super::plan_tier_incompatibility_refusal::incompatible_with_tier;
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, key_value_store, read_back, web_acl,
};
use super::subscription_wire_form::{call, create, router, Answer};

/// Every published plan tier — "`FREE`, `PRO`, `BUSINESS`, or `PREMIUM`"
/// (`smithy_query(query="doc",shape="Subscription",member="planTier")`).
const PUBLISHED_TIERS: [&str; 4] = ["FREE", "PRO", "BUSINESS", "PREMIUM"];

/// The ARN of a REGIONAL-scope WAF web ACL:
/// `arn:aws:wafv2:<region>:<account>:regional/webacl/<name>/<id>`. The CloudFront-scope form
/// is the harness's `web_acl`; a web ACL is one whichever namespace its ARN carries, so the
/// rows below name one of each.
fn regional_web_acl(name: &str) -> String {
    format!(
        "arn:aws:wafv2:us-west-2:{}:regional/webacl/{name}/99999999-8888-7777-6666-555555555555",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// `AssociateResourcesToSubscription(arn, resources)` under `if_match`.
async fn associate(
    router: &MultiServiceRouter,
    arn: &str,
    resources: &[String],
    if_match: &str,
) -> Answer {
    call(
        router,
        "AssociateResourcesToSubscription",
        json!({"arn": arn, "resourceArns": resources}),
        Some(if_match),
    )
    .await
}

/// One addition against a subscription created over `held` under `family`/`tier`.
struct Case {
    label: &'static str,
    family: &'static str,
    tier: &'static str,
    held: Vec<String>,
    named: Vec<String>,
}

/// An addition that would leave a CloudFront-family subscription covering two resources of a
/// kind its composition requires exactly one of is refused with the plan-tier sentence, and
/// the subscription is left exactly as it was.
#[tokio::test]
async fn an_addition_that_would_double_a_required_kind_is_refused() {
    let mut cases = vec![
        Case {
            label: "a second distribution",
            family: "CloudFront",
            tier: "PRO",
            held: vec![distribution("E1DOUBLE"), web_acl("acl-double-1")],
            named: vec![distribution("E2DOUBLE")],
        },
        Case {
            label: "a second web ACL",
            family: "CloudFront",
            tier: "PRO",
            held: vec![distribution("E3DOUBLE"), web_acl("acl-double-2")],
            named: vec![web_acl("acl-double-3")],
        },
        Case {
            label: "a second web ACL of the regional namespace",
            family: "CloudFront",
            tier: "BUSINESS",
            held: vec![distribution("E4DOUBLE"), web_acl("acl-double-4")],
            named: vec![regional_web_acl("acl-double-5")],
        },
        Case {
            label: "a second distribution behind an optional resource",
            family: "CloudFront",
            tier: "BUSINESS",
            held: vec![distribution("E5DOUBLE"), web_acl("acl-double-6")],
            named: vec![hosted_zone("Z1DOUBLE"), distribution("E6DOUBLE")],
        },
        Case {
            label: "a second distribution ahead of two optional resources",
            family: "CloudFront",
            tier: "PREMIUM",
            held: vec![distribution("E7DOUBLE"), web_acl("acl-double-7")],
            named: vec![
                distribution("E8DOUBLE"),
                hosted_zone("Z2DOUBLE"),
                key_value_store("kvs-double-1"),
            ],
        },
        Case {
            label: "a second resource of each required kind at once",
            family: "CloudFront",
            tier: "PREMIUM",
            held: vec![distribution("E9DOUBLE"), web_acl("acl-double-8")],
            named: vec![distribution("E10DOUBLE"), web_acl("acl-double-9")],
        },
        Case {
            label: "a second distribution joining a set that also covers optional resources",
            family: "CloudFront",
            tier: "FREE",
            held: vec![
                hosted_zone("Z3DOUBLE"),
                distribution("E11DOUBLE"),
                hosted_zone("Z4DOUBLE"),
                web_acl("acl-double-10"),
            ],
            named: vec![distribution("E12DOUBLE")],
        },
    ];
    // The refusal states the tier the SUBSCRIPTION is on, so one row per published tier adds
    // the same addition over each of them.
    for (index, tier) in PUBLISHED_TIERS.iter().enumerate() {
        cases.push(Case {
            label: "a second distribution, over each published tier",
            family: "CloudFront",
            tier,
            held: vec![
                distribution(&format!("E{index}TIERDOUBLE")),
                web_acl(&format!("acl-tier-double-{index}")),
            ],
            named: vec![distribution(&format!("E{index}TIERDOUBLESECOND"))],
        });
    }

    for case in &cases {
        // A router of its own per row: a resource is covered by at most one subscription, so
        // rows naming the same resources are independent accounts rather than one.
        let router = router();
        let label = case.label;
        let created = create(
            &router,
            create_body_naming(case.family, case.tier, &case.held, Some("IMMEDIATE")),
        )
        .await;
        let arn = created.string("arn");
        let etag = created.require_etag(label);

        let refused = associate(&router, &arn, &case.named, &etag).await;
        assert_eq!(
            refused.status, 400,
            "case {label:?}: an addition the family's composition does not admit must be \
             refused 400, got {} {:?}",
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
        for named in case.named.iter().chain(case.held.iter()) {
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

        // The refusal is INERT: the stored set, the status and the entity tag are as they
        // were, so the same tag still admits the next call.
        let (read, read_etag) = read_back(&router, &arn, label).await;
        assert_eq!(
            read["resourceArns"],
            json!(case.held),
            "case {label:?}: a refused addition must leave the set {:?}, got {:?}",
            case.held,
            read["resourceArns"]
        );
        assert_eq!(
            read["status"],
            json!("ACTIVE"),
            "case {label:?}: a refused addition must not move the status, got {:?}",
            read["status"]
        );
        assert_eq!(
            read_etag, etag,
            "case {label:?}: a refused addition must not mint a new ETag"
        );
    }
}

/// An addition the composition does admit is applied: a resource of a kind the family
/// requires nothing of joins a CloudFront subscription, and a resource of a REQUIRED kind
/// joins a subscription of a family the model documents no composition for.
#[tokio::test]
async fn an_addition_the_composition_admits_still_joins_the_subscription() {
    let cases = vec![
        Case {
            label: "a hosted zone joins the CloudFront pair",
            family: "CloudFront",
            tier: "FREE",
            held: vec![distribution("E1ADMITS"), web_acl("acl-admits-1")],
            named: vec![hosted_zone("Z1ADMITS")],
        },
        Case {
            label: "a KeyValueStore and a hosted zone join the CloudFront pair",
            family: "CloudFront",
            tier: "PRO",
            held: vec![distribution("E2ADMITS"), web_acl("acl-admits-2")],
            named: vec![key_value_store("kvs-admits-1"), hosted_zone("Z2ADMITS")],
        },
        Case {
            label: "a distribution joins a family that requires none of it",
            family: "Route53",
            tier: "FREE",
            held: vec![hosted_zone("Z3ADMITS")],
            named: vec![distribution("E3ADMITS")],
        },
        Case {
            label: "a second distribution joins a family that requires none of it",
            family: "Route53",
            tier: "PREMIUM",
            held: vec![hosted_zone("Z4ADMITS"), distribution("E4ADMITS")],
            named: vec![distribution("E5ADMITS")],
        },
        Case {
            label: "a second web ACL joins a family that requires none of it",
            family: "Route53",
            tier: "BUSINESS",
            held: vec![hosted_zone("Z5ADMITS"), web_acl("acl-admits-3")],
            named: vec![regional_web_acl("acl-admits-4")],
        },
    ];

    for case in &cases {
        let router = router();
        let label = case.label;
        let created = create(
            &router,
            create_body_naming(case.family, case.tier, &case.held, Some("IMMEDIATE")),
        )
        .await;
        let arn = created.string("arn");
        let etag = created.require_etag(label);

        let answered = associate(&router, &arn, &case.named, &etag).await;
        assert_eq!(
            answered.status, 200,
            "case {label:?}: an addition the composition admits must succeed, got {} {:?}",
            answered.status, answered.body
        );
        let covering: Vec<String> = case
            .held
            .iter()
            .chain(case.named.iter())
            .cloned()
            .collect();
        assert_eq!(
            answered.body["resourceArns"],
            json!(covering),
            "case {label:?}: expected the subscription to cover {covering:?}, got {:?}",
            answered.body["resourceArns"]
        );

        // The ROUND TRIP: what the association stored is what a read reports.
        let (read, _read_etag) = read_back(&router, &arn, label).await;
        assert_eq!(
            read["resourceArns"],
            json!(covering),
            "case {label:?}: expected the stored subscription to cover {covering:?}, got {:?}",
            read["resourceArns"]
        );
    }
}
