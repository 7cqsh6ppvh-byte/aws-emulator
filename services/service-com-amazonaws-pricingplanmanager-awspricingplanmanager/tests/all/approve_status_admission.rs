// SPDX-License-Identifier: CC0-1.0

//! Which status `ApprovePaidSubscription` acts on, and what it answers a record in any
//! other.
//!
//! RULE: a request that changes a stored subscription is weighed against the record's own
//! STATUS before anything is written; the statuses it is admitted in are the ones the model
//! documents a branch for — for the approval, the single branch "Approves a subscription
//! that is in PENDING_APPROVAL status, activating it and starting billing"
//! (`smithy_query(query="doc", shape="ApprovePaidSubscription")`) — and a record in any
//! other status is one this operation requires a state change of first, which is the
//! modelled business-rule refusal (`ValidationException`, HTTP 400 — "The request failed a
//! business rule validation … or the subscription might not be in the required state for
//! this operation") and never the HTTP 409 conflict, which the model documents for the
//! request weighed against the record's current version ("This typically occurs when the
//! `ETag` value in the `If-Match` header does not match the current version of the
//! subscription. Retrieve the latest version and retry.",
//! `smithy_query(query="shape", shape="ConflictException")`) and which this service answers
//! for that case elsewhere. The refusal writes nothing, and it names the status the record
//! stands in and the status the approval is admitted in, in the one sentence every mutator
//! of a subscription refuses a wrong state with.
//!
//! The rows differ along what the rule generalises over: which status the record stands in
//! (the one the model names a branch for, and the two others a caller can reach), how the
//! record got there (held by the create, activated by the create, applying a change in
//! either direction), which plan family and tier it is on, and how many resources it
//! covers.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The HTTP harness, the body builder and the ARN builders are the sibling suites' — the ONE
// harness of this crate's integration tests — so this suite adds no second copy of them.
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, key_value_store, web_acl,
};
use super::subscription_wire_form::{call, create, router, Answer};

/// The status the model names the approval's one branch for.
const PENDING_APPROVAL: &str = "PENDING_APPROVAL";

/// The status an approved — or immediately activated — subscription reports.
const ACTIVE: &str = "ACTIVE";

/// The status the model tells a caller to wait out: "A change is being applied to the
/// subscription. Wait for the operation to complete before making additional changes."
const SYNC_IN_PROGRESS: &str = "SYNC_IN_PROGRESS";

/// The refusal a subscription in `status` answers an approval with: the one status the model
/// names a branch for is what it can be approved in, and it is named in the sentence so a
/// caller reads the rule it broke.
///
/// Visible to the sibling suites, so the crate states this sentence once.
pub(crate) fn expected_approval_refusal(arn: &str, status: &str) -> String {
    format!(
        "Cannot approve subscription {arn}: the subscription is {status}; it can be approved \
         only while it is {PENDING_APPROVAL}."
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

/// The state a row's subject stands in when the approval is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// `PENDING_APPROVAL`: the create held the paid tier for this very call.
    AwaitingApproval,
    /// `ACTIVE`: the create activated it, so there is nothing left to approve.
    Active,
    /// `SYNC_IN_PROGRESS`, reached by a change in one direction or the other.
    ChangeBeingApplied(Applied),
}

impl Standing {
    /// The status the subject reports while standing here.
    fn status(self) -> &'static str {
        match self {
            Self::AwaitingApproval => PENDING_APPROVAL,
            Self::Active => ACTIVE,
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

/// Approve `subject` under the token it published.
async fn approve(subject: &Subject) -> Answer {
    call(
        &subject.router,
        "ApprovePaidSubscription",
        json!({"arn": subject.arn.clone()}),
        Some(&subject.etag),
    )
    .await
}

/// The rows: the status the model names the approval's branch for, and the two others a
/// caller can reach, across plan families, tiers, set sizes and both directions of the
/// change that reaches the applying status.
fn cases() -> Vec<Case> {
    let dist = distribution("E1APPROVE");
    let acl = web_acl("acl-approve");
    let zone = hosted_zone("Z1APPROVE");
    let joining_zone = hosted_zone("Z2APPROVE");
    let kvs = key_value_store("kvs-approve");

    vec![
        Case {
            label: "a paid CloudFront subscription waiting for approval",
            standing: Standing::AwaitingApproval,
            family: "CloudFront",
            tier: "PRO",
            held: vec![dist.clone(), acl.clone()],
            joining: None,
        },
        Case {
            label: "a premium CloudFront subscription over three resources",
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
            label: "an active CloudFront subscription",
            standing: Standing::Active,
            family: "CloudFront",
            tier: "BUSINESS",
            held: vec![dist.clone(), acl.clone()],
            joining: None,
        },
        Case {
            label: "an active free-tier Route53 subscription",
            standing: Standing::Active,
            family: "Route53",
            tier: "FREE",
            held: vec![zone.clone(), kvs.clone()],
            joining: None,
        },
        Case {
            label: "a CloudFront subscription applying an addition",
            standing: Standing::ChangeBeingApplied(Applied::Addition),
            family: "CloudFront",
            tier: "PREMIUM",
            held: vec![dist.clone(), acl.clone()],
            joining: Some(joining_zone.clone()),
        },
        Case {
            label: "a CloudFront subscription applying a removal",
            standing: Standing::ChangeBeingApplied(Applied::Removal),
            family: "CloudFront",
            tier: "PRO",
            held: vec![dist, acl, zone.clone()],
            joining: None,
        },
        Case {
            label: "a Route53 subscription applying an addition",
            standing: Standing::ChangeBeingApplied(Applied::Addition),
            family: "Route53",
            tier: "PRO",
            held: vec![zone.clone()],
            joining: Some(joining_zone),
        },
        Case {
            label: "a Route53 subscription applying a removal",
            standing: Standing::ChangeBeingApplied(Applied::Removal),
            family: "Route53",
            tier: "FREE",
            held: vec![zone, kvs],
            joining: None,
        },
    ]
}

/// `ApprovePaidSubscription` acts on the one status the model names a branch for and refuses
/// every other with the modelled business-rule failure naming that status — inertly, and in
/// the sentence this service refuses a wrong record state with, never as the HTTP 409
/// conflict the model documents for the `If-Match` case.
#[tokio::test]
async fn approval_is_admitted_only_in_the_status_the_model_acts_on() {
    for case in cases() {
        let label = case.label;
        let subject = stand_up(&case).await;
        let answered = approve(&subject).await;

        if case.standing == Standing::AwaitingApproval {
            assert_eq!(
                answered.status, 200,
                "case {label:?}: a subscription held for approval must be approvable, got {} \
                 {:?}",
                answered.status, answered.body
            );
            assert_eq!(
                answered.body["status"],
                json!(ACTIVE),
                "case {label:?}: the approval activates the subscription, got {:?}",
                answered.body
            );
            // ROUND TRIP: the activation is what the service's own reader reports.
            let read = call(
                &subject.router,
                "GetSubscription",
                json!({"arn": subject.arn.clone()}),
                None,
            )
            .await;
            assert_eq!(
                read.body["status"],
                json!(ACTIVE),
                "case {label:?}: the activation must be stored, got {:?}",
                read.body
            );
            assert_eq!(
                read.require_etag(label),
                answered.require_etag(label),
                "case {label:?}: the token a read reports is the one the approval minted"
            );
            continue;
        }

        let expected = expected_approval_refusal(&subject.arn, case.standing.status());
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
            "case {label:?}: a refused approval publishes no token, got {:?}",
            answered.etag
        );

        // INERT: the refusal wrote nothing — not the status, and not even a new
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
            "case {label:?}: a refused approval must leave the record alone, got {:?}",
            read.body
        );
        assert_eq!(
            read.require_etag(label),
            subject.etag,
            "case {label:?}: a refused approval must not mint a new token"
        );
    }
}

/// A record's STATE and the TOKEN a request was sent under are two different reasons to
/// refuse an approval: the same record, at the same instant, states each in its own
/// sentence, and neither is ever the HTTP 409 conflict — so a client reading the refusal is
/// never told to re-read the record and retry a call no fresh token can make succeed.
///
/// The rows differ along the status the record stands in, so the rule holds wherever the
/// approval is refused on state rather than on the token it was sent under.
#[tokio::test]
async fn a_wrong_state_and_a_wrong_token_are_different_refusals() {
    for case in cases()
        .into_iter()
        .filter(|case| case.standing != Standing::AwaitingApproval)
    {
        let label = case.label;
        let subject = stand_up(&case).await;

        // A token this service never issued for this record: the model's conflict case is
        // about exactly this, and this service answers it as the input the caller must
        // correct, under its own sentence.
        let stale = call(
            &subject.router,
            "ApprovePaidSubscription",
            json!({"arn": subject.arn.clone()}),
            Some("0"),
        )
        .await;
        let state = approve(&subject).await;

        assert_ne!(
            stale.message(label),
            state.message(label),
            "case {label:?}: a stale token and an unapprovable status are different \
             refusals, got {:?} for both",
            state.message(label)
        );
        assert_eq!(
            state.message(label),
            expected_approval_refusal(&subject.arn, case.standing.status()),
            "case {label:?}: the state refusal states the statuses the approval is admitted \
             in, got {:?}",
            state.message(label)
        );
        for (which, answered) in [("a stale token", &stale), ("an unapprovable status", &state)] {
            assert_eq!(
                (answered.status, answered.error_code.as_deref()),
                (400, Some("ValidationException")),
                "case {label:?}/{which}: expected 400 ValidationException, got {} {:?}",
                answered.status,
                answered.body
            );
        }
    }
}
