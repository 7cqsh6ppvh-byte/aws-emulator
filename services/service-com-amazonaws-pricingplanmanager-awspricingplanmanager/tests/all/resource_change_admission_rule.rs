// SPDX-License-Identifier: CC0-1.0

//! The one rule that decides whether a stored subscription admits a change to its resource
//! set at all, driven through BOTH operations that ask it.
//!
//! RULE: whether a change to the resource set is admitted at all is a question about the
//! STORED subscription rather than about the change asked for — "The subscription must be in
//! an active state that is not pending other changes"
//! (`smithy_query(query="doc", shape="AssociateResourcesToSubscription")`), and
//! "`SYNC_IN_PROGRESS` — A change is being applied to the subscription. Wait for the
//! operation to complete before making additional changes."
//! (`smithy_query(query="doc", shape="Status")`) — so `AssociateResourcesToSubscription` and
//! `DisassociateResourcesFromSubscription` answer it the same way for the same record: a
//! status that is not the one resources may be changed in is the modelled business-rule
//! failure (`ValidationException`, HTTP 400) naming that status, a change already scheduled
//! on the record is the modelled conflict (`ConflictException`, HTTP 409), either refusal is
//! inert, and the identical call is admitted once the record admits a change again.
//!
//! The rows differ along what the rule generalises over: WHICH state refuses the change —
//! two statuses that admit none, and two kinds of change already scheduled — and which
//! direction the request asks the set to move in. Every answer goes over the wire, so what
//! is pinned is the HTTP behaviour the two operations share.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pricingplanmanager_awspricingplanmanager::state::parse_date_time;

// The HTTP harness, the body builder, the ARN builders, the settle poll and the writer that
// places a pending change's instants are the sibling suites' — the ONE harness of this
// crate's integration tests — so this suite adds no second copy of any of them.
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, move_change_instants, poll_until_active,
    web_acl,
};
use super::subscription_wire_form::{call, create, router_on, Answer};

/// The plan family whose composition the model documents, and the tier that covers every
/// kind of resource a subscription may hold: the rows are about the record's STATE, so
/// nothing in them may be refused by a plan rule.
const FAMILY: &str = "CloudFront";

/// The highest published tier, "`FREE`, `PRO`, `BUSINESS`, or `PREMIUM`"
/// (`smithy_query(query="doc", shape="Subscription", member="planTier")`) — and so the one a
/// move to `FREE` is a downgrade from.
const TIER: &str = "PREMIUM";

/// The lowest published tier, from the same member doc.
const LOWER_TIER: &str = "FREE";

/// The status a subscription's resources may be changed in, the one in which "resources are
/// covered by flat-rate pricing" (`smithy_query(query="doc", shape="Status")`).
const CHANGEABLE_STATUS: &str = "ACTIVE";

/// A state a stored subscription admits no change to its resource set in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Blocked {
    /// A paid subscription under `MANUAL` approval, which waits for one.
    AwaitingApproval,
    /// A resource change of the record's own that is still being applied.
    ChangeBeingApplied,
    /// A cancellation scheduled on the record.
    CancellationScheduled,
    /// A downgrade scheduled on the record.
    DowngradeScheduled,
}

impl Blocked {
    /// The status the record reports while in this state when the status is what refuses a
    /// change, or `None` for a record that is changeable-status but carries a scheduled
    /// change.
    fn refusing_status(self) -> Option<&'static str> {
        match self {
            Self::AwaitingApproval => Some("PENDING_APPROVAL"),
            Self::ChangeBeingApplied => Some("SYNC_IN_PROGRESS"),
            Self::CancellationScheduled | Self::DowngradeScheduled => None,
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

/// Which way a request asks a stored resource set to move: one operation each, and the
/// admission rule used to be written once in each of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    /// `AssociateResourcesToSubscription`.
    Add,
    /// `DisassociateResourcesFromSubscription`.
    Remove,
}

impl Direction {
    /// The operation that asks for this direction of change.
    fn operation(self) -> &'static str {
        match self {
            Self::Add => "AssociateResourcesToSubscription",
            Self::Remove => "DisassociateResourcesFromSubscription",
        }
    }
}

/// One direction of resource change over `resources`, under `if_match`.
async fn change(
    router: &MultiServiceRouter,
    direction: Direction,
    arn: &str,
    resources: &[String],
    if_match: &str,
) -> Answer {
    call(
        router,
        direction.operation(),
        json!({"arn": arn, "resourceArns": resources}),
        Some(if_match),
    )
    .await
}

/// The modelled refusal a record in `blocked` answers a resource change with: the status
/// sentence naming the status that refused it, or the conflict every mutator of this service
/// answers a change already scheduled with.
fn expected_refusal(blocked: Blocked, arn: &str) -> (u16, &'static str, String) {
    match blocked.refusing_status() {
        Some(status) => (
            400,
            "ValidationException",
            format!(
                "Cannot change the resources of subscription {arn}: the subscription is \
                 {status}; its resources can be changed only while it is {CHANGEABLE_STATUS}."
            ),
        ),
        None => (
            409,
            "ConflictException",
            "the subscription has a scheduled change pending; cancel it with \
             CancelSubscriptionChange before making another change"
                .to_string(),
        ),
    }
}

/// One refusal reduced to what the two operations must answer identically: the HTTP status,
/// the error class, and the error body with the subscription's own ARN taken out of it.
type Refusal = (u16, Option<String>, Value);

/// One refusal with the subscription's own ARN taken out of it, so the two directions'
/// answers to the SAME record state can be compared as a whole.
fn without_the_arn(answer: &Answer, arn: &str) -> Refusal {
    let rendered = serde_json::to_string(&answer.body)
        .expect("an error body serializes")
        .replace(arn, "<subscription>");
    (
        answer.status,
        answer.error_code.clone(),
        serde_json::from_str(&rendered).expect("the rewritten error body parses"),
    )
}

/// What one run of the rule produced: a subscription driven into `blocked`, asked for
/// `direction`'s change while it is there, and asked for the identical change once the state
/// is released.
struct Driven {
    /// The subscription the run is about.
    arn: String,
    /// The record as it stood while blocked, and the tag it published then.
    blocked_body: Value,
    blocked_etag: String,
    /// The refusal the blocked record answered the change with.
    refused: Answer,
    /// What a read reported after that refusal, and the tag that read published.
    read_body: Value,
    read_etag: String,
    /// The answer the identical call got once the record admitted a change again.
    admitted: Answer,
    /// The set that admitted change must leave the subscription covering, in order.
    expected_set: Vec<String>,
}

/// Drive one direction of resource change against a subscription in `blocked`.
async fn drive(blocked: Blocked, direction: Direction) -> Driven {
    let label = format!("{blocked:?} refusing {direction:?}");
    let case = label.as_str();
    // A router of its own per run: a resource is covered by at most one subscription, so two
    // runs over the same resources are independent accounts rather than one.
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(Arc::clone(&engine));

    let dist = distribution("E1ADMIT");
    let acl = web_acl("acl-admit");
    // The resource a removal names, the one the blocking change adds, and the one an
    // addition names: a Route 53 hosted zone is required by no plan family's composition, so
    // the set a run leaves behind is admissible whichever direction it moved in.
    let held_zone = hosted_zone("Z1ADMIT");
    let joined_zone = hosted_zone("Z2ADMIT");
    let added_zone = hosted_zone("Z3ADMIT");

    let held = vec![dist, acl, held_zone.clone()];
    let created = create(
        &router,
        create_body_naming(FAMILY, TIER, &held, Some(blocked.approval_mode())),
    )
    .await;
    let arn = created.string("arn");

    // Into the state that admits no change. The set the record covers by then is what the
    // admitted call below is weighed against, so the blocking change's own effect is kept.
    let mut covered = held.clone();
    match blocked {
        Blocked::AwaitingApproval => {
            assert_eq!(
                created.string("status"),
                "PENDING_APPROVAL",
                "case {case:?}: a paid tier under MANUAL approval must wait for one, got {:?}",
                created.body
            );
        }
        Blocked::ChangeBeingApplied => {
            let syncing = change(
                &router,
                Direction::Add,
                &arn,
                std::slice::from_ref(&joined_zone),
                &created.require_etag(case),
            )
            .await;
            assert_eq!(
                (syncing.status, syncing.string("status")),
                (200, "SYNC_IN_PROGRESS".to_string()),
                "case {case:?}: the blocking change must be accepted and be applying, got {} {:?}",
                syncing.status,
                syncing.body
            );
            covered.push(joined_zone);
        }
        Blocked::CancellationScheduled => {
            let scheduled = call(
                &router,
                "CancelSubscription",
                json!({"arn": arn.clone()}),
                Some(&created.require_etag(case)),
            )
            .await;
            assert_eq!(
                scheduled.status, 200,
                "case {case:?}: the cancellation must be scheduled, got {} {:?}",
                scheduled.status, scheduled.body
            );
        }
        Blocked::DowngradeScheduled => {
            let scheduled = call(
                &router,
                "UpdateSubscription",
                json!({"arn": arn.clone(), "planTier": LOWER_TIER}),
                Some(&created.require_etag(case)),
            )
            .await;
            assert_eq!(
                scheduled.status, 200,
                "case {case:?}: the downgrade must be scheduled, got {} {:?}",
                scheduled.status, scheduled.body
            );
        }
    }

    // The record as the asserted call finds it, read through the service's own reader.
    let standing = call(&router, "GetSubscription", json!({"arn": arn.clone()}), None).await;
    assert_eq!(
        standing.status, 200,
        "case {case:?}: the subject must be readable, got {} {:?}",
        standing.status, standing.body
    );
    match blocked.refusing_status() {
        Some(status) => assert_eq!(
            standing.string("status"),
            status,
            "case {case:?}: the subject must stand in the state the row is about, got {:?}",
            standing.body
        ),
        None => {
            assert_eq!(
                standing.string("status"),
                CHANGEABLE_STATUS,
                "case {case:?}: only the pending change may refuse this row, got {:?}",
                standing.body
            );
            assert!(
                standing.body.get("scheduledChange").is_some(),
                "case {case:?}: the subject must carry a pending change, got {:?}",
                standing.body
            );
        }
    }
    let blocked_body = standing.body.clone();
    let blocked_etag = standing.require_etag(case);

    // The asserted call: the one request this row is about, refused by the record's state.
    let named = match direction {
        Direction::Add => vec![added_zone.clone()],
        Direction::Remove => vec![held_zone.clone()],
    };
    let refused = change(&router, direction, &arn, &named, &blocked_etag).await;

    let after = call(&router, "GetSubscription", json!({"arn": arn.clone()}), None).await;
    let read_body = after.body.clone();
    let read_etag = after.require_etag(case);

    // Out of that state again, by the path that leaves it: an approval, the clock, or
    // dropping the pending change.
    match blocked {
        Blocked::AwaitingApproval => {
            let approved = call(
                &router,
                "ApprovePaidSubscription",
                json!({"arn": arn.clone()}),
                Some(&read_etag),
            )
            .await;
            assert_eq!(
                approved.status, 200,
                "case {case:?}: the approval must succeed, got {} {:?}",
                approved.status, approved.body
            );
        }
        Blocked::ChangeBeingApplied => {
            poll_until_active(&router, &arn, case).await;
        }
        Blocked::CancellationScheduled | Blocked::DowngradeScheduled => {
            // Well clear of the processing window, so the change is still the caller's to
            // drop; the instant is WRITTEN rather than waited for, so no row depends on
            // when the suite runs.
            move_change_instants(
                &engine,
                &arn,
                parse_date_time("2099-01-01T00:00:00Z")
                    .expect("the instant is a representable date-time"),
                case,
            );
            let dropped = call(
                &router,
                "CancelSubscriptionChange",
                json!({"arn": arn.clone()}),
                Some(&read_etag),
            )
            .await;
            assert_eq!(
                dropped.status, 200,
                "case {case:?}: the pending change must be droppable, got {} {:?}",
                dropped.status, dropped.body
            );
        }
    }

    let released = call(&router, "GetSubscription", json!({"arn": arn.clone()}), None).await;
    assert_eq!(
        released.string("status"),
        CHANGEABLE_STATUS,
        "case {case:?}: the subject must admit a change again, got {:?}",
        released.body
    );
    assert!(
        released.body.get("scheduledChange").is_none(),
        "case {case:?}: no change may be pending once the state is released, got {:?}",
        released.body
    );
    let admitted = change(
        &router,
        direction,
        &arn,
        &named,
        &released.require_etag(case),
    )
    .await;

    let expected_set = match direction {
        Direction::Add => {
            let mut covering = covered.clone();
            covering.push(added_zone);
            covering
        }
        Direction::Remove => covered
            .iter()
            .filter(|resource| *resource != &held_zone)
            .cloned()
            .collect(),
    };

    Driven {
        arn,
        blocked_body,
        blocked_etag,
        refused,
        read_body,
        read_etag,
        admitted,
        expected_set,
    }
}

/// Both operations weigh a change against the record's state in the same words: for each
/// state that admits no change, each direction is refused with the modelled error for that
/// state, the refusal writes nothing, the two directions' refusals are the SAME answer about
/// the same record, and each direction's identical call goes through once the record admits a
/// change again.
#[tokio::test]
async fn both_directions_of_a_resource_change_are_weighed_by_one_admission_rule() {
    let states = [
        Blocked::AwaitingApproval,
        Blocked::ChangeBeingApplied,
        Blocked::CancellationScheduled,
        Blocked::DowngradeScheduled,
    ];

    for blocked in states {
        let mut refusals: Vec<(String, Refusal)> = Vec::new();

        for direction in [Direction::Add, Direction::Remove] {
            let label = format!("{blocked:?} refusing {direction:?}");
            let case = label.as_str();
            let run = drive(blocked, direction).await;
            let (status, code, message) = expected_refusal(blocked, &run.arn);

            assert_eq!(
                (run.refused.status, run.refused.error_code.as_deref()),
                (status, Some(code)),
                "case {case:?}: expected {status} {code}, got {} {:?}",
                run.refused.status,
                run.refused.body
            );
            let answered = run.refused.message(case);
            assert_eq!(
                answered, message,
                "case {case:?}: expected {message:?}, got {answered:?}"
            );
            assert_eq!(
                run.refused.opt_string("resourceId").as_deref(),
                Some(run.arn.as_str()),
                "case {case:?}: the refusal is about the subscription's own state, so it \
                 identifies the subscription, got {:?}",
                run.refused.body
            );

            // INERT: a refused change writes nothing, not even the concurrency token.
            assert_eq!(
                run.read_body, run.blocked_body,
                "case {case:?}: a refused change must leave the record alone, got {:?}",
                run.read_body
            );
            assert_eq!(
                run.read_etag, run.blocked_etag,
                "case {case:?}: a refused change must not mint a new token"
            );
            assert_eq!(
                run.refused.etag, None,
                "case {case:?}: a refused change publishes no token, got {:?}",
                run.refused.etag
            );

            // The positive control: the very same call, admitted once the state is released.
            assert_eq!(
                run.admitted.status, 200,
                "case {case:?}: the identical change must be admitted once the record admits \
                 one, got {} {:?}",
                run.admitted.status,
                run.admitted.body
            );
            assert_eq!(
                run.admitted.body["resourceArns"],
                json!(run.expected_set),
                "case {case:?}: expected the set {:?}, got {:?}",
                run.expected_set,
                run.admitted.body["resourceArns"]
            );

            refusals.push((label, without_the_arn(&run.refused, &run.arn)));
        }

        // ...and the two directions did not merely each answer correctly: they answered the
        // same record state with the same error, to the member.
        let [(first, adding), (second, removing)] = refusals
            .try_into()
            .unwrap_or_else(|rows: Vec<_>| panic!("{blocked:?}: {} directions driven", rows.len()));
        assert_eq!(
            adding, removing,
            "case {first:?} vs {second:?}: both directions must answer one record state \
             identically, got {adding:?} and {removing:?}"
        );
    }
}
