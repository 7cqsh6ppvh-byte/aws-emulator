// SPDX-License-Identifier: CC0-1.0

//! Which statuses `CancelSubscription` acts on, and what it answers a record in any other.
//!
//! RULE: a request that changes a stored subscription is weighed against the record's own
//! STATUS before anything is written, and the statuses it is admitted in are the ones the
//! model documents a branch for — for a cancellation, "For active subscriptions, the
//! cancellation is scheduled to take effect at the end of the current billing period" and
//! "For subscriptions in `PENDING_APPROVAL` status, the subscription is deleted immediately
//! without scheduling" (`smithy_query(query="doc", shape="CancelSubscription")`). A
//! subscription in any other status is one the model tells the caller to wait out —
//! "`SYNC_IN_PROGRESS` — A change is being applied to the subscription. Wait for the
//! operation to complete before making additional changes."
//! (`smithy_query(query="doc", shape="Status")`) — so the request is the modelled
//! business-rule refusal (`ValidationException`, HTTP 400) naming that status, it writes
//! nothing, and the identical call is admitted once the record admits a change again.
//!
//! The rows differ along what the rule generalises over: which status the record stands in
//! (the two the model names branches for, and the one it does not), how the record got
//! there (a change applied in either direction), which plan family and tier it is on, and
//! how many resources it covers. Two further tests carry the rule onto what the issue this
//! suite pins was about: the OTHER mutators of the same record answer that same status the
//! same way at the same instant, and a refused cancellation leaves no pending change behind
//! on a record whose status admits none.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The HTTP harness, the body builder, the ARN builders and the settle poll are the sibling
// suites' — the ONE harness of this crate's integration tests — so this suite adds no second
// copy of any of them.
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, key_value_store, poll_until_active, web_acl,
};
use super::approve_status_admission::expected_approval_refusal;
use super::subscription_wire_form::{call, create, router, Answer};

/// The status a cancellation schedules a change from, the one in which "the subscription is
/// active and resources are covered by flat-rate pricing"
/// (`smithy_query(query="doc", shape="Status")`).
const ACTIVE: &str = "ACTIVE";

/// The status a cancellation deletes a subscription outright from.
const PENDING_APPROVAL: &str = "PENDING_APPROVAL";

/// The status the model tells a caller to wait out: "A change is being applied to the
/// subscription. Wait for the operation to complete before making additional changes."
const SYNC_IN_PROGRESS: &str = "SYNC_IN_PROGRESS";

/// The refusal a subscription in `status` answers a cancellation with: the statuses the
/// model names branches for are what it can be cancelled in, and they are named in the
/// sentence so a caller reads the rule it broke.
fn expected_refusal(arn: &str, status: &str) -> String {
    format!(
        "Cannot cancel subscription {arn}: the subscription is {status}; it can be cancelled \
         only while it is {ACTIVE} or {PENDING_APPROVAL}."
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

/// The state a row's subject stands in when the cancellation is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// `ACTIVE`: the cancellation is scheduled.
    Active,
    /// `PENDING_APPROVAL`: the subscription is deleted outright.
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

/// One row: a subscription on a named plan, covering a named set, driven into `standing`.
struct Case {
    label: &'static str,
    standing: Standing,
    family: &'static str,
    tier: &'static str,
    /// The resources the subscription is created over.
    held: Vec<String>,
    /// The resource the change that reaches `SYNC_IN_PROGRESS` adds, for a row that
    /// reaches it by an addition.
    joining: Option<String>,
}

/// A subject in the row's state: the router it lives on, its ARN, the status it reports and
/// the token it publishes.
struct Subject {
    router: MultiServiceRouter,
    arn: String,
    /// The record as a read reports it in this state, and the token that read published.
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

/// Cancel `subject` under the token it published.
async fn cancel(subject: &Subject) -> Answer {
    call(
        &subject.router,
        "CancelSubscription",
        json!({"arn": subject.arn.clone()}),
        Some(&subject.etag),
    )
    .await
}

/// The rows: every status the model names a branch for, and the one it does not, across
/// plan families, tiers, set sizes and both directions of the change that reaches it.
fn cases() -> Vec<Case> {
    let dist = distribution("E1CANCEL");
    let acl = web_acl("acl-cancel");
    let zone = hosted_zone("Z1CANCEL");
    let joining_zone = hosted_zone("Z2CANCEL");
    let kvs = key_value_store("kvs-cancel");

    vec![
        Case {
            label: "an active CloudFront subscription",
            standing: Standing::Active,
            family: "CloudFront",
            tier: "PRO",
            held: vec![dist.clone(), acl.clone()],
            joining: None,
        },
        Case {
            label: "an active Route53 subscription covering two resources",
            standing: Standing::Active,
            family: "Route53",
            tier: "FREE",
            held: vec![zone.clone(), kvs.clone()],
            joining: None,
        },
        Case {
            label: "a paid CloudFront subscription waiting for approval",
            standing: Standing::AwaitingApproval,
            family: "CloudFront",
            tier: "PREMIUM",
            held: vec![dist.clone(), acl.clone(), zone.clone()],
            joining: None,
        },
        Case {
            label: "a paid Route53 subscription waiting for approval",
            standing: Standing::AwaitingApproval,
            family: "Route53",
            tier: "BUSINESS",
            held: vec![zone.clone()],
            joining: None,
        },
        Case {
            label: "a CloudFront subscription applying an addition",
            standing: Standing::ChangeBeingApplied(Applied::Addition),
            family: "CloudFront",
            tier: "PRO",
            held: vec![dist.clone(), acl.clone()],
            joining: Some(joining_zone.clone()),
        },
        Case {
            label: "a CloudFront subscription applying a removal",
            standing: Standing::ChangeBeingApplied(Applied::Removal),
            family: "CloudFront",
            tier: "PREMIUM",
            held: vec![dist, acl, zone.clone()],
            joining: None,
        },
        Case {
            label: "a Route53 subscription applying an addition",
            standing: Standing::ChangeBeingApplied(Applied::Addition),
            family: "Route53",
            tier: "FREE",
            held: vec![zone.clone()],
            joining: Some(joining_zone),
        },
        Case {
            label: "a Route53 subscription applying a removal",
            standing: Standing::ChangeBeingApplied(Applied::Removal),
            family: "Route53",
            tier: "PRO",
            held: vec![zone, kvs],
            joining: None,
        },
    ]
}

/// `CancelSubscription` acts on the statuses the model names branches for and refuses every
/// other: an active subscription gains a pending `CANCELLATION`, one waiting for approval is
/// deleted outright, and one still applying a change is refused 400 — inertly, and only
/// until the change it was applying has taken effect.
#[tokio::test]
async fn cancellation_is_admitted_only_in_the_statuses_the_model_acts_on() {
    for case in cases() {
        let label = case.label;
        let subject = stand_up(&case).await;
        let answered = cancel(&subject).await;

        match case.standing {
            Standing::Active => {
                assert_eq!(
                    answered.status, 200,
                    "case {label:?}: an active subscription may be cancelled, got {} {:?}",
                    answered.status, answered.body
                );
                assert_eq!(
                    answered.body["scheduledChange"]["changeType"],
                    json!("CANCELLATION"),
                    "case {label:?}: the cancellation must be scheduled, got {:?}",
                    answered.body
                );
                assert_eq!(
                    answered.body["status"],
                    json!(ACTIVE),
                    "case {label:?}: the subscription remains active until the change takes \
                     effect, got {:?}",
                    answered.body
                );
            }
            Standing::AwaitingApproval => {
                assert_eq!(
                    answered.status, 200,
                    "case {label:?}: a subscription waiting for approval may be cancelled, got \
                     {} {:?}",
                    answered.status, answered.body
                );
                let read = call(
                    &subject.router,
                    "GetSubscription",
                    json!({"arn": subject.arn.clone()}),
                    None,
                )
                .await;
                assert_eq!(
                    read.status, 404,
                    "case {label:?}: it is deleted immediately without scheduling, got {} {:?}",
                    read.status, read.body
                );
            }
            Standing::ChangeBeingApplied(_) => {
                let expected = expected_refusal(&subject.arn, SYNC_IN_PROGRESS);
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
                    "case {label:?}: a refused cancellation publishes no token, got {:?}",
                    answered.etag
                );

                // INERT: the refusal wrote nothing — no pending change, and not even a new
                // concurrency token.
                let read = call(
                    &subject.router,
                    "GetSubscription",
                    json!({"arn": subject.arn.clone()}),
                    None,
                )
                .await;
                assert_eq!(
                    read.body, subject.body,
                    "case {label:?}: a refused cancellation must leave the record alone, got {:?}",
                    read.body
                );
                assert_eq!(
                    read.require_etag(label),
                    subject.etag,
                    "case {label:?}: a refused cancellation must not mint a new token"
                );

                // The positive control: the identical call, once the change being applied has
                // taken effect and the record admits one again.
                let released = poll_until_active(&subject.router, &subject.arn, label).await;
                let admitted = call(
                    &subject.router,
                    "CancelSubscription",
                    json!({"arn": subject.arn.clone()}),
                    Some(&released.require_etag(label)),
                )
                .await;
                assert_eq!(
                    admitted.status, 200,
                    "case {label:?}: the identical cancellation must be admitted once the \
                     record admits a change, got {} {:?}",
                    admitted.status,
                    admitted.body
                );
                assert_eq!(
                    admitted.body["scheduledChange"]["changeType"],
                    json!("CANCELLATION"),
                    "case {label:?}: the admitted call must schedule the cancellation, got {:?}",
                    admitted.body
                );
            }
        }
    }
}

/// At one instant, against one record, every mutator of a subscription reads its status the
/// same way: a record still applying a change refuses the cancellation, refuses the
/// approval and refuses either direction of resource change, each with the modelled
/// business-rule failure naming that same status — no two mutators disagree about whether
/// the record admits a change.
#[tokio::test]
async fn every_mutator_reads_one_record_state_the_same_way() {
    let dist = distribution("E1AGREE");
    let acl = web_acl("acl-agree");
    let held_zone = hosted_zone("Z1AGREE");
    let joining_zone = hosted_zone("Z2AGREE");
    let added_zone = hosted_zone("Z3AGREE");

    let case = Case {
        label: "a CloudFront subscription applying an addition",
        standing: Standing::ChangeBeingApplied(Applied::Addition),
        family: "CloudFront",
        tier: "BUSINESS",
        held: vec![dist, acl, held_zone.clone()],
        joining: Some(joining_zone),
    };
    let label = case.label;
    let subject = stand_up(&case).await;

    // Each request is a different mutator of the SAME record, under the SAME token, while it
    // stands in the one state the rows are about.
    let requests = [
        (
            "CancelSubscription",
            json!({"arn": subject.arn.clone()}),
            expected_refusal(&subject.arn, SYNC_IN_PROGRESS),
        ),
        (
            "ApprovePaidSubscription",
            json!({"arn": subject.arn.clone()}),
            expected_approval_refusal(&subject.arn, SYNC_IN_PROGRESS),
        ),
        (
            "AssociateResourcesToSubscription",
            json!({"arn": subject.arn.clone(), "resourceArns": [added_zone]}),
            format!(
                "Cannot change the resources of subscription {}: the subscription is \
                 {SYNC_IN_PROGRESS}; its resources can be changed only while it is {ACTIVE}.",
                subject.arn
            ),
        ),
        (
            "DisassociateResourcesFromSubscription",
            json!({"arn": subject.arn.clone(), "resourceArns": [held_zone]}),
            format!(
                "Cannot change the resources of subscription {}: the subscription is \
                 {SYNC_IN_PROGRESS}; its resources can be changed only while it is {ACTIVE}.",
                subject.arn
            ),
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

    // ...and the record a reader reports is still the one it was: the status the mutators
    // read, and no change pending on it.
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
    assert!(
        read.body.get("scheduledChange").is_none(),
        "case {label:?}: a record applying a change carries no pending change, got {:?}",
        read.body
    );
}
