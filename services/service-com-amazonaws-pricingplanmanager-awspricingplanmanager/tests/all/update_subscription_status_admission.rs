// SPDX-License-Identifier: CC0-1.0

//! Which statuses `UpdateSubscription` acts on, and what it answers a record in any other.
//!
//! RULE: a request that changes a stored subscription is weighed against the record's own
//! STATUS before anything is written, and the statuses it is admitted in are the ones the
//! model documents a branch for — for a tier change, the single branch about a subscription
//! already in service and already billed, "Upgrades take effect immediately. Downgrades are
//! scheduled and the current tier remains unchanged until the end of the billing cycle
//! (calendar month)" (`smithy_query(query="doc", shape="UpdateSubscription")`). A
//! subscription still waiting for an `ApprovePaidSubscription` call has no billing cycle to
//! move a tier at, and one applying a change is one the model tells the caller to wait out —
//! "`SYNC_IN_PROGRESS` — A change is being applied to the subscription. Wait for the
//! operation to complete before making additional changes."
//! (`smithy_query(query="doc", shape="Status")`) — so the request is the modelled
//! business-rule refusal (`ValidationException`, HTTP 400) naming that status, it writes
//! nothing, and the identical call is admitted once the record admits a change.
//!
//! The rows differ along what the rule generalises over: which status the record stands in
//! (the one the model names a branch for, and the two others a caller can reach), how the
//! record got there (held by the create, activated by the create, applying a change in
//! either direction), which plan family, tier and set size it is on, and which way the tier
//! the request names would move it on the published ladder — an upgrade, a re-application
//! of the tier it already has, and a downgrade are all one question about the record's
//! state.
//!
//! A second test carries the rule onto what the issue this suite pins was about: at one
//! instant, against one record, the tier change and the resource changes answer a state that
//! admits no change the same way, rather than one of them accepting what the others refuse.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The HTTP harness, the body builder, the ARN builders and the settle poll are the sibling
// suites' — the ONE harness of this crate's integration tests — so this suite adds no second
// copy of any of them.
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, key_value_store, poll_until_active, web_acl,
};
use super::subscription_wire_form::{call, create, router, Answer};

/// The status a tier change is admitted in, the one in which "the subscription is active and
/// resources are covered by flat-rate pricing"
/// (`smithy_query(query="doc", shape="Status")`).
const ACTIVE: &str = "ACTIVE";

/// The status a paid tier held for `ApprovePaidSubscription` reports.
const PENDING_APPROVAL: &str = "PENDING_APPROVAL";

/// The status the model tells a caller to wait out: "A change is being applied to the
/// subscription. Wait for the operation to complete before making additional changes."
const SYNC_IN_PROGRESS: &str = "SYNC_IN_PROGRESS";

/// The refusal a subscription in `status` answers a tier change with: the status the model
/// names its branch for is what the tier can be changed in, and it is named in the sentence
/// so a caller reads the rule it broke.
fn expected_refusal(arn: &str, status: &str) -> String {
    format!(
        "Cannot change the plan tier of subscription {arn}: the subscription is {status}; its \
         plan tier can be changed only while it is {ACTIVE}."
    )
}

/// The refusal a subscription in `status` answers a change to its resource set with — the
/// sibling rule, asserted beside the tier change so the two cannot drift apart.
fn expected_resource_refusal(arn: &str, status: &str) -> String {
    format!(
        "Cannot change the resources of subscription {arn}: the subscription is {status}; its \
         resources can be changed only while it is {ACTIVE}."
    )
}

/// Which way the change that puts a record into `SYNC_IN_PROGRESS` moved its resource set:
/// the status is reached by either, so the rule may not depend on which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Applied {
    /// `AssociateResourcesToSubscription` added `joining`.
    Addition,
    /// `DisassociateResourcesFromSubscription` removed the last held resource.
    Removal,
}

/// The state a row's subject stands in when the tier change is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// `ACTIVE`: the tier change is admitted.
    Active,
    /// `PENDING_APPROVAL`: the create held the paid tier for an approval.
    AwaitingApproval,
    /// `SYNC_IN_PROGRESS`, reached by a change in one direction or the other.
    ChangeBeingApplied(Applied),
}

impl Standing {
    /// The status the subject reports while standing here.
    fn status(self) -> &'static str {
        match self {
            Self::Active => ACTIVE,
            Self::AwaitingApproval => PENDING_APPROVAL,
            Self::ChangeBeingApplied(_) => SYNC_IN_PROGRESS,
        }
    }

    /// The `approvalMode` the subject is created with, so the state applies.
    fn approval_mode(self) -> &'static str {
        match self {
            Self::AwaitingApproval => "MANUAL",
            _ => "IMMEDIATE",
        }
    }
}

/// One row: a subscription on a named plan, covering a named set, driven into `standing`,
/// asked to move to `target`.
struct Case {
    label: &'static str,
    standing: Standing,
    family: &'static str,
    tier: &'static str,
    /// The tier the asserted `UpdateSubscription` names — above, equal to or below `tier` on
    /// the published ladder (`Subscription$planTier`: "such as `FREE`, `PRO`, `BUSINESS`, or
    /// `PREMIUM`").
    target: &'static str,
    /// The resources the subscription is created over.
    held: Vec<String>,
    /// The resource the change that reaches `SYNC_IN_PROGRESS` adds, for a row that reaches
    /// it by an addition.
    joining: Option<String>,
}

/// A subject in the row's state: the router it lives on, its ARN, the record a read reports
/// and the token that read published.
struct Subject {
    router: MultiServiceRouter,
    arn: String,
    body: Value,
    etag: String,
}

/// Create the row's subscription and drive it into the state the row is about.
async fn stand_up(case: &Case) -> Subject {
    let label = case.label;
    // A router of its own per row: a resource is covered by at most one subscription, so
    // rows naming the same resources are independent accounts rather than one.
    let router = router();
    let created = create(
        &router,
        create_body_naming(
            case.family,
            case.tier,
            &case.held,
            Some(case.standing.approval_mode()),
        ),
    )
    .await;
    let arn = created.string("arn");

    if let Standing::ChangeBeingApplied(applied) = case.standing {
        let (operation, resources) = match applied {
            Applied::Addition => (
                "AssociateResourcesToSubscription",
                vec![case
                    .joining
                    .clone()
                    .unwrap_or_else(|| panic!("case {label:?}: an addition row names a resource"))],
            ),
            Applied::Removal => (
                "DisassociateResourcesFromSubscription",
                vec![case
                    .held
                    .last()
                    .unwrap_or_else(|| panic!("case {label:?}: a removal row holds a resource"))
                    .clone()],
            ),
        };
        let applying = call(
            &router,
            operation,
            json!({"arn": arn.clone(), "resourceArns": resources}),
            Some(&created.require_etag(label)),
        )
        .await;
        assert_eq!(
            (applying.status, applying.string("status")),
            (200, SYNC_IN_PROGRESS.to_string()),
            "case {label:?}: the change must be accepted and be applying, got {} {:?}",
            applying.status,
            applying.body
        );
    }

    // The record as the asserted call finds it, read through the service's own reader.
    let standing = call(&router, "GetSubscription", json!({"arn": arn.clone()}), None).await;
    assert_eq!(
        (standing.status, standing.string("status")),
        (200, case.standing.status().to_string()),
        "case {label:?}: the subject must stand in the state the row is about, got {} {:?}",
        standing.status,
        standing.body
    );
    let etag = standing.require_etag(label);

    Subject {
        router,
        arn,
        body: standing.body.clone(),
        etag,
    }
}

/// Ask `subject` for `target` under `if_match`.
async fn update(subject: &Subject, target: &str, if_match: &str) -> Answer {
    call(
        &subject.router,
        "UpdateSubscription",
        json!({"arn": subject.arn.clone(), "planTier": target}),
        Some(if_match),
    )
    .await
}

/// The rows: the status the model names the tier change's branch for, and the two others a
/// caller can reach, across plan families, tiers, set sizes, both directions of the change
/// that reaches the applying status, and every direction the named tier could move the
/// subscription in.
fn cases() -> Vec<Case> {
    let dist = distribution("E1TIER");
    let acl = web_acl("acl-tier");
    let zone = hosted_zone("Z1TIER");
    let joining_zone = hosted_zone("Z2TIER");
    let kvs = key_value_store("kvs-tier");

    vec![
        Case {
            label: "an active CloudFront subscription asked to upgrade",
            standing: Standing::Active,
            family: "CloudFront",
            tier: "PRO",
            target: "PREMIUM",
            held: vec![dist.clone(), acl.clone()],
            joining: None,
        },
        Case {
            label: "an active CloudFront subscription asked for the tier it has",
            standing: Standing::Active,
            family: "CloudFront",
            tier: "BUSINESS",
            target: "BUSINESS",
            held: vec![dist.clone(), acl.clone(), zone.clone()],
            joining: None,
        },
        Case {
            label: "an active Route53 subscription asked to downgrade",
            standing: Standing::Active,
            family: "Route53",
            tier: "PREMIUM",
            target: "PRO",
            held: vec![zone.clone(), kvs.clone()],
            joining: None,
        },
        Case {
            label: "a paid CloudFront subscription waiting for approval, asked to upgrade",
            standing: Standing::AwaitingApproval,
            family: "CloudFront",
            tier: "PRO",
            target: "PREMIUM",
            held: vec![dist.clone(), acl.clone()],
            joining: None,
        },
        Case {
            label: "a paid Route53 subscription waiting for approval, asked to downgrade",
            standing: Standing::AwaitingApproval,
            family: "Route53",
            tier: "BUSINESS",
            target: "PRO",
            held: vec![zone.clone()],
            joining: None,
        },
        Case {
            label: "a CloudFront subscription waiting for approval, asked for the tier it has",
            standing: Standing::AwaitingApproval,
            family: "CloudFront",
            tier: "PREMIUM",
            target: "PREMIUM",
            held: vec![dist.clone(), acl.clone(), zone.clone()],
            joining: None,
        },
        Case {
            label: "a CloudFront subscription applying an addition, asked to upgrade",
            standing: Standing::ChangeBeingApplied(Applied::Addition),
            family: "CloudFront",
            tier: "PRO",
            target: "BUSINESS",
            held: vec![dist.clone(), acl.clone()],
            joining: Some(joining_zone.clone()),
        },
        Case {
            label: "a CloudFront subscription applying a removal, asked to downgrade",
            standing: Standing::ChangeBeingApplied(Applied::Removal),
            family: "CloudFront",
            tier: "PREMIUM",
            target: "BUSINESS",
            held: vec![dist, acl, zone.clone()],
            joining: None,
        },
        Case {
            label: "a Route53 subscription applying an addition, asked for the tier it has",
            standing: Standing::ChangeBeingApplied(Applied::Addition),
            family: "Route53",
            tier: "BUSINESS",
            target: "BUSINESS",
            held: vec![zone, kvs],
            joining: Some(joining_zone),
        },
    ]
}

/// `UpdateSubscription` acts on the status the model names its branch for and refuses every
/// other: an active subscription takes the tier change, and one waiting for approval or
/// still applying a change is refused 400 — inertly, and only until the record admits a
/// change again, when the identical call is accepted.
#[tokio::test]
async fn a_tier_change_is_admitted_only_in_the_status_the_model_acts_on() {
    for case in cases() {
        let label = case.label;
        let subject = stand_up(&case).await;
        let answered = update(&subject, case.target, &subject.etag).await;

        if case.standing == Standing::Active {
            assert_eq!(
                answered.status, 200,
                "case {label:?}: an active subscription's tier may be changed, got {} {:?}",
                answered.status, answered.body
            );
            // ROUND TRIP: what the change wrote is what the service's own reader reports.
            let read = call(
                &subject.router,
                "GetSubscription",
                json!({"arn": subject.arn.clone()}),
                None,
            )
            .await;
            assert_eq!(
                read.body, answered.body,
                "case {label:?}: the reader must agree with the change, got {:?}",
                read.body
            );
            assert_eq!(
                read.require_etag(label),
                answered.require_etag(label),
                "case {label:?}: the token a read reports is the one the change minted"
            );
            continue;
        }

        let expected = expected_refusal(&subject.arn, case.standing.status());
        assert_eq!(
            (answered.status, answered.error_code.as_deref()),
            (400, Some("ValidationException")),
            "case {label:?}: expected 400 ValidationException, got {} {:?}",
            answered.status,
            answered.body
        );
        let message = answered.message(label);
        assert_eq!(
            message, expected,
            "case {label:?}: expected {expected:?}, got {message:?}"
        );
        assert_eq!(
            answered.opt_string("resourceId").as_deref(),
            Some(subject.arn.as_str()),
            "case {label:?}: the refusal is about the subscription's own state, so it \
             identifies the subscription, got {:?}",
            answered.body
        );
        assert_eq!(
            answered.etag, None,
            "case {label:?}: a refused tier change publishes no token, got {:?}",
            answered.etag
        );

        // INERT: the refusal wrote nothing — not the tier, not a pending change, and not
        // even a new concurrency token.
        let read = call(
            &subject.router,
            "GetSubscription",
            json!({"arn": subject.arn.clone()}),
            None,
        )
        .await;
        assert_eq!(
            read.body, subject.body,
            "case {label:?}: a refused tier change must leave the record alone, got {:?}",
            read.body
        );
        assert_eq!(
            read.require_etag(label),
            subject.etag,
            "case {label:?}: a refused tier change must not mint a new token"
        );

        // The positive control: the identical call, once the record admits a change — the
        // approval for a subscription that was waiting for one, the clock for one that was
        // applying a change.
        let released = match case.standing {
            Standing::AwaitingApproval => {
                let approved = call(
                    &subject.router,
                    "ApprovePaidSubscription",
                    json!({"arn": subject.arn.clone()}),
                    Some(&subject.etag),
                )
                .await;
                assert_eq!(
                    approved.status, 200,
                    "case {label:?}: the subscription must be approvable, got {} {:?}",
                    approved.status, approved.body
                );
                approved
            }
            _ => poll_until_active(&subject.router, &subject.arn, label).await,
        };
        let admitted = update(&subject, case.target, &released.require_etag(label)).await;
        assert_eq!(
            admitted.status, 200,
            "case {label:?}: the identical tier change must be admitted once the record \
             admits a change, got {} {:?}",
            admitted.status,
            admitted.body
        );
    }
}

/// At one instant, against one record, the tier change and the resource changes read its
/// status the same way: a record that admits no change refuses all three with the modelled
/// business-rule failure naming that same status, each in its own sentence — no mutator
/// accepts what the others refuse.
///
/// The rows differ along the state that admits no change, and along how the record got
/// there.
#[tokio::test]
async fn the_tier_change_and_the_resource_changes_agree_about_one_record_state() {
    let rows = [
        Case {
            label: "a CloudFront subscription applying an addition",
            standing: Standing::ChangeBeingApplied(Applied::Addition),
            family: "CloudFront",
            tier: "BUSINESS",
            target: "PREMIUM",
            held: vec![
                distribution("E1AGREETIER"),
                web_acl("acl-agree-tier"),
                hosted_zone("Z1AGREETIER"),
            ],
            joining: Some(hosted_zone("Z2AGREETIER")),
        },
        Case {
            label: "a paid Route53 subscription waiting for approval",
            standing: Standing::AwaitingApproval,
            family: "Route53",
            tier: "PRO",
            target: "FREE",
            held: vec![hosted_zone("Z3AGREETIER"), key_value_store("kvs-agree-tier")],
            joining: None,
        },
    ];

    for case in rows {
        let label = case.label;
        let status = case.standing.status();
        let subject = stand_up(&case).await;
        let held = case
            .held
            .first()
            .expect("every row holds a resource")
            .clone();
        let joining = hosted_zone("Z9AGREETIER");

        // Each request is a different mutator of the SAME record, under the SAME token,
        // while it stands in the one state the row is about.
        let requests = [
            (
                "UpdateSubscription",
                json!({"arn": subject.arn.clone(), "planTier": case.target}),
                expected_refusal(&subject.arn, status),
            ),
            (
                "AssociateResourcesToSubscription",
                json!({"arn": subject.arn.clone(), "resourceArns": [joining]}),
                expected_resource_refusal(&subject.arn, status),
            ),
            (
                "DisassociateResourcesFromSubscription",
                json!({"arn": subject.arn.clone(), "resourceArns": [held]}),
                expected_resource_refusal(&subject.arn, status),
            ),
        ];

        for (operation, body, expected) in requests {
            let refused = call(&subject.router, operation, body, Some(&subject.etag)).await;
            assert_eq!(
                (refused.status, refused.error_code.as_deref()),
                (400, Some("ValidationException")),
                "case {label:?}/{operation}: expected 400 ValidationException, got {} {:?}",
                refused.status,
                refused.body
            );
            let message = refused.message(label);
            assert_eq!(
                message, expected,
                "case {label:?}/{operation}: expected {expected:?}, got {message:?}"
            );
            assert_eq!(
                refused.opt_string("resourceId").as_deref(),
                Some(subject.arn.as_str()),
                "case {label:?}/{operation}: the refusal identifies the subscription, got {:?}",
                refused.body
            );
        }

        // ...and the record a reader reports is still the one every mutator read.
        let read = call(
            &subject.router,
            "GetSubscription",
            json!({"arn": subject.arn.clone()}),
            None,
        )
        .await;
        assert_eq!(
            read.body, subject.body,
            "case {label:?}: no refused mutation may change the record, got {:?}",
            read.body
        );
    }
}
