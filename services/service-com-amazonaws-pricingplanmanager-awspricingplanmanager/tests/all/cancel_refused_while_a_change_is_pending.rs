// SPDX-License-Identifier: CC0-1.0

//! A `CancelSubscription` asked of a subscription that already carries a scheduled change
//! is refused, and the change it carries is left exactly as it stood.
//!
//! RULE: a change is never STACKED on one a subscription already has pending — "You cannot
//! update a subscription while a scheduled change is pending. To make a new change, first
//! cancel the pending change using `CancelSubscriptionChange`"
//! (`smithy_query(query="doc", shape="UpdateSubscription")`), and "The subscription must be
//! in an active state that is not pending other changes"
//! (`smithy_query(query="doc", shape="AssociateResourcesToSubscription")`) — so every
//! operation that changes a subscription answers a record that carries one with the modelled
//! `ConflictException` (HTTP 409) and writes nothing. `CancelSubscription` schedules a
//! change of its own ("For active subscriptions, the cancellation is scheduled to take
//! effect at the end of the current billing period",
//! `smithy_query(query="doc", shape="CancelSubscription")`), so it is one of them: the
//! pending change is the caller's to drop with `CancelSubscriptionChange` first, which is
//! what makes that operation's promise — "The subscription returns to its state before the
//! change was scheduled"
//! (`smithy_query(query="doc", shape="CancelSubscriptionChange")`) — keepable at all.
//!
//! The rows differ along what the rule generalises over: WHICH change is pending (a
//! cancellation and downgrades, with and without a target usage level), whether the billing
//! system has confirmed it yet (so both the undated and the dated form of a pending change
//! are covered), the plan family, the tier and how many resources the subscription covers.
//! The record's own status is `ACTIVE` in every row — the status a cancellation IS admitted
//! in — so nothing but the pending change can account for the refusal.
//!
//! Each row asserts three things over the wire: the refusal (status, class, message and the
//! subscription it names), that it is INERT down to the stored change's own instants (so
//! neither a downgrade's target tier nor the instant a cancellation was due at can be lost
//! or pushed out by repeated calls), and that the identical cancel is admitted once the
//! pending change has been dropped. A fourth assertion compares the answers of all four
//! mutators of one record, so no two of them can come to disagree about whether it admits
//! another change.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pricingplanmanager_awspricingplanmanager::state::{
    parse_date_time, ComAmazonawsPricingplanmanagerAwspricingplanmanagerState as ServiceState,
};

// The HTTP harness and the `CreateSubscription` body builder are `subscription_wire_form`'s
// — the ONE harness of this crate's integration tests — the resource ARN forms and the
// writer that places a pending change's instants are the lifecycle suite's, and making a
// change's confirmation due belongs to the suite that owns that rule. This suite adds no
// second copy of any of them.
use super::scheduled_change_confirmation::{hold_confirmation_off, make_confirmation_due};
use super::subscription_lifecycle::{hosted_zone, move_change_instants};
use super::subscription_wire_form::{call, create, create_body, router_on, Answer};

/// The conflict every mutator of this service answers a change already scheduled with.
const PENDING_CHANGE_MESSAGE: &str = "the subscription has a scheduled change pending; \
                                      cancel it with CancelSubscriptionChange before making \
                                      another change";

/// An instant well past the end of any test run, so a change placed on it is outside the
/// window in which it can no longer be cancelled however long the host takes between two
/// calls. WRITTEN rather than waited for, so no row costs wall-clock time.
const WELL_PAST_THE_TEST: &str = "2099-01-01T00:00:00Z";

/// The change a row has pending on its subscription, and the request that attaches it.
#[derive(Debug, Clone, Copy)]
enum Pending {
    /// `CancelSubscription` on an active subscription: a pending `CANCELLATION`.
    Cancellation,
    /// `UpdateSubscription` to a lower tier: a pending `DOWNGRADE` whose target tier and
    /// usage level live ONLY on the change, so losing the change loses them. `None` is the
    /// documented reset of the usage level to the default.
    Downgrade {
        tier: &'static str,
        usage_level: Option<&'static str>,
    },
}

impl Pending {
    /// The modelled `ScheduledChangeType` this change carries.
    fn change_type(self) -> &'static str {
        match self {
            Self::Cancellation => "CANCELLATION",
            Self::Downgrade { .. } => "DOWNGRADE",
        }
    }

    /// The operation and body that attach this change to `arn`.
    fn request(self, arn: &str) -> (&'static str, Value) {
        match self {
            Self::Cancellation => ("CancelSubscription", json!({"arn": arn})),
            Self::Downgrade { tier, usage_level } => {
                let mut body = json!({"arn": arn, "planTier": tier});
                if let Some(level) = usage_level {
                    body["usageLevel"] = json!(level);
                }
                ("UpdateSubscription", body)
            }
        }
    }
}

/// One subscription that carries a pending change, and the change it carries.
struct Case {
    label: &'static str,
    family: &'static str,
    tier: &'static str,
    resources: usize,
    /// The usage level the subscription itself is created with.
    usage_level: Option<&'static str>,
    pending: Pending,
    /// Whether the pending change's confirmation is made due before the asserted call, so
    /// the rule is pinned on the dated form of a pending change as well as the undated one.
    confirmed: bool,
}

/// The rows. Every tier named is on the published ladder — "`FREE`, `PRO`, `BUSINESS`, or
/// `PREMIUM`" (`smithy_query(query="doc", shape="Subscription", member="planTier")`) — and
/// every downgrade target is below the tier its row starts at, which is what makes the move
/// one this service schedules instead of applying.
const CASES: &[Case] = &[
    Case {
        label: "an undated cancellation",
        family: "CloudFront",
        tier: "PREMIUM",
        resources: 2,
        usage_level: None,
        pending: Pending::Cancellation,
        confirmed: false,
    },
    Case {
        label: "a confirmed cancellation",
        family: "Route53",
        tier: "FREE",
        resources: 3,
        usage_level: Some("DEFAULT"),
        pending: Pending::Cancellation,
        confirmed: true,
    },
    Case {
        label: "an undated downgrade to the lowest tier",
        family: "CloudFront",
        tier: "PREMIUM",
        resources: 2,
        usage_level: None,
        pending: Pending::Downgrade {
            tier: "FREE",
            usage_level: None,
        },
        confirmed: false,
    },
    Case {
        label: "an undated downgrade carrying a target usage level",
        family: "CloudFront",
        tier: "BUSINESS",
        resources: 4,
        usage_level: Some("DEFAULT"),
        pending: Pending::Downgrade {
            tier: "PRO",
            usage_level: Some("LEVEL_2"),
        },
        confirmed: false,
    },
    Case {
        label: "a confirmed downgrade one step down the ladder",
        family: "Route53",
        tier: "PREMIUM",
        resources: 10,
        usage_level: Some("LEVEL_2"),
        pending: Pending::Downgrade {
            tier: "BUSINESS",
            usage_level: Some("DEFAULT"),
        },
        confirmed: true,
    },
];

/// The stored pending change of `arn`, reduced to the values a refused call must not touch:
/// its type, whether it has been confirmed, a downgrade's target tier and usage level, and
/// the three instants it carries, each as (seconds, nanoseconds).
type Snapshot = (
    &'static str,
    bool,
    Option<String>,
    Option<String>,
    (i64, u32),
    (i64, u32),
    (i64, u32),
);

/// Read that snapshot out of the store.
///
/// The two consequences of a missing guard — a target tier that lives only on the change
/// being overwritten, and the instants of an existing change being moved forward by each
/// repeated call — are about members the wire does not publish while a change is undated, so
/// they are checked where the service keeps them.
fn stored_change(engine: &Arc<engine::InMemoryEngine>, arn: &str, case: &str) -> Snapshot {
    let state = engine.state::<ServiceState>();
    let store = state.lock();
    let record = store
        .subscriptions
        .get(arn)
        .unwrap_or_else(|| panic!("case {case}: the subscription is stored"));
    let change = record
        .scheduled_change
        .as_ref()
        .unwrap_or_else(|| panic!("case {case}: the pending change is stored"));
    let instant = |value: aws_smithy_types::DateTime| (value.secs(), value.subsec_nanos());
    (
        change.change_type.wire(),
        change.confirmed,
        change.plan_tier.clone(),
        change.usage_level.clone(),
        instant(change.takes_effect_at),
        instant(change.confirm_at),
        instant(change.due_at),
    )
}

/// `GetSubscription` for `arn`, asserting only that it answered.
async fn read(router: &MultiServiceRouter, arn: &str, case: &str) -> Answer {
    let fetched = call(router, "GetSubscription", json!({"arn": arn}), None).await;
    assert_eq!(
        fetched.status, 200,
        "case {case}: the subscription must stay readable, got {} {:?}",
        fetched.status, fetched.body
    );
    fetched
}

/// One refusal reduced to what every mutator of one record must answer identically.
type Refusal = (u16, Option<String>, Value);

/// Each of the four mutators of a subscription, asked for a change `arn` carries a pending
/// one, together with the refusal it answered.
///
/// Every request is one the operation admits apart from the record's pending change: the
/// tier named is on the plan's own ladder, the resource added is a resource ARN no
/// subscription covers, and the resource removed is one this subscription holds.
async fn every_mutator_refused(
    router: &MultiServiceRouter,
    arn: &str,
    tier: &str,
    held: &[String],
    joining: &str,
) -> Vec<(&'static str, Refusal)> {
    let leaving = held
        .last()
        .cloned()
        .unwrap_or_else(|| panic!("case {arn}: the subscription covers a resource"));
    let requests = [
        ("CancelSubscription", json!({"arn": arn})),
        (
            "UpdateSubscription",
            json!({"arn": arn, "planTier": tier}),
        ),
        (
            "AssociateResourcesToSubscription",
            json!({"arn": arn, "resourceArns": [joining]}),
        ),
        (
            "DisassociateResourcesFromSubscription",
            json!({"arn": arn, "resourceArns": [leaving]}),
        ),
    ];

    let mut refusals: Vec<(&'static str, Refusal)> = Vec::new();
    for (operation, body) in requests {
        // Each call is made under the tag the record currently publishes, so nothing here
        // is refused on its `If-Match` instead.
        let current = read(router, arn, operation).await.require_etag(operation);
        let answer = call(router, operation, body, Some(&current)).await;
        refusals.push((
            operation,
            (
                answer.status,
                answer.error_code.clone(),
                answer.body.clone(),
            ),
        ));
    }
    refusals
}

#[tokio::test]
async fn a_cancel_is_refused_while_a_change_is_pending_and_leaves_it_untouched() {
    for case in CASES {
        let label = format!("{} ({}/{})", case.label, case.family, case.tier);
        let case_label = label.as_str();
        // A router of its own per row: a resource is covered by at most one subscription,
        // so two rows over the same resources would be one account rather than two.
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let router = router_on(Arc::clone(&engine));

        let body = create_body(
            case.family,
            case.tier,
            case.resources,
            case.usage_level,
            Some("IMMEDIATE"),
        );
        let held: Vec<String> = body["resourceArns"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case_label}: the body names resources"))
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case_label}: {value:?} is a resource ARN"))
                    .to_string()
            })
            .collect();
        let created = create(&router, body).await;
        let arn = created.string("arn");
        assert_eq!(
            created.string("status"),
            "ACTIVE",
            "case {case_label}: the row's subject must be in the status a cancellation is \
             admitted in, got {:?}",
            created.body
        );

        // The pending change this row is about.
        let (scheduler, scheduling_body) = case.pending.request(&arn);
        let scheduled = call(
            &router,
            scheduler,
            scheduling_body,
            Some(&created.require_etag(case_label)),
        )
        .await;
        assert_eq!(
            scheduled.status, 200,
            "case {case_label}: {scheduler} must attach the pending change, got {} {:?}",
            scheduled.status, scheduled.body
        );
        // The change stays exactly as it was attached for the length of the row: its
        // confirmation and the instant the store applies it at are pushed well past the
        // test, so neither the clock confirming it nor a cancellation taking effect can
        // change what the asserted calls below find, however long the host takes between
        // two of them.
        hold_confirmation_off(&engine, &arn, case_label);
        if case.confirmed {
            // The dated form, reached by making the confirmation the service owes due
            // rather than by waiting for it. The instant the change is APPLIED at is left
            // where the line above put it, so the row covers the confirmed form without
            // the change ever falling due.
            make_confirmation_due(&engine, &arn, case_label);
        }

        let before = read(&router, &arn, case_label).await;
        let before_etag = before.require_etag(case_label);
        let before_change = stored_change(&engine, &arn, case_label);
        assert_eq!(
            before_change.0,
            case.pending.change_type(),
            "case {case_label}: expected a pending {}, got {before_change:?}",
            case.pending.change_type()
        );
        assert_eq!(
            before_change.1, case.confirmed,
            "case {case_label}: expected confirmed={}, got {before_change:?}",
            case.confirmed
        );

        // THE ASSERTED CALL, made twice: the second one is what a client retrying its
        // cancel sends, and it must not re-date the change the first one was refused by.
        for attempt in 1..=2 {
            let attempt_label = format!("{case_label}/attempt {attempt}");
            let refused = call(
                &router,
                "CancelSubscription",
                json!({"arn": arn.clone()}),
                Some(&before_etag),
            )
            .await;
            assert_eq!(
                (refused.status, refused.error_code.as_deref()),
                (409, Some("ConflictException")),
                "case {attempt_label}: expected 409 ConflictException, got {} {:?}",
                refused.status,
                refused.body
            );
            assert_eq!(
                refused.message(&attempt_label),
                PENDING_CHANGE_MESSAGE,
                "case {attempt_label}: expected {PENDING_CHANGE_MESSAGE:?}, got {:?}",
                refused.body
            );
            assert_eq!(
                refused.opt_string("resourceId").as_deref(),
                Some(arn.as_str()),
                "case {attempt_label}: the conflict names the subscription, got {:?}",
                refused.body
            );
            assert_eq!(
                refused.etag, None,
                "case {attempt_label}: a refused cancel publishes no tag, got {:?}",
                refused.etag
            );

            // INERT: nothing about the record or the change it carries moved — not the
            // target the change holds, and not the instants it is owed at.
            let after = read(&router, &arn, &attempt_label).await;
            assert_eq!(
                after.body, before.body,
                "case {attempt_label}: a refused cancel must leave the subscription alone, \
                 got {:?}",
                after.body
            );
            assert_eq!(
                after.require_etag(&attempt_label),
                before_etag,
                "case {attempt_label}: a refused cancel must not mint a new tag"
            );
            let still = stored_change(&engine, &arn, &attempt_label);
            assert_eq!(
                still, before_change,
                "case {attempt_label}: expected the pending change {before_change:?}, got \
                 {still:?}"
            );
        }

        // ...and the four mutators of this one record all answer it the same way, so none
        // of them can come to read its pending change differently.
        // A Route 53 hosted zone is required by no plan family's composition and is covered
        // by no subscription of this row's own router, so it is a resource an addition could
        // name were the record's pending change not what refuses it.
        let joining = hosted_zone("ZJOINING");
        let refusals = every_mutator_refused(&router, &arn, case.tier, &held, &joining).await;
        let (first_operation, expected) = refusals
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case_label}: the mutators were driven"));
        for (operation, answered) in &refusals {
            assert_eq!(
                *answered, expected,
                "case {case_label}: {operation} and {first_operation} must answer one record \
                 state identically, got {answered:?} and {expected:?}"
            );
        }

        // The positive control: the identical cancel, once the pending change has been
        // dropped the way the model names. The change's instants are placed well past the
        // test first, so the drop is never refused for being too close to its effective
        // date.
        move_change_instants(
            &engine,
            &arn,
            parse_date_time(WELL_PAST_THE_TEST).expect("the instant is a representable date-time"),
            case_label,
        );
        let current = read(&router, &arn, case_label).await.require_etag(case_label);
        let dropped = call(
            &router,
            "CancelSubscriptionChange",
            json!({"arn": arn.clone()}),
            Some(&current),
        )
        .await;
        assert_eq!(
            dropped.status, 200,
            "case {case_label}: the pending change must be droppable, got {} {:?}",
            dropped.status, dropped.body
        );
        assert!(
            dropped.body.get("scheduledChange").is_none(),
            "case {case_label}: dropping the change leaves none pending, got {:?}",
            dropped.body
        );
        // "The subscription returns to its state before the change was scheduled": the
        // tier the record itself reports is the one it held all along, because a scheduled
        // change never moved it.
        assert_eq!(
            dropped.string("planTier"),
            case.tier,
            "case {case_label}: expected the record's own tier {:?}, got {:?}",
            case.tier,
            dropped.body
        );

        let admitted = call(
            &router,
            "CancelSubscription",
            json!({"arn": arn.clone()}),
            Some(&dropped.require_etag(case_label)),
        )
        .await;
        assert_eq!(
            admitted.status, 200,
            "case {case_label}: the identical cancel must be admitted once no change is \
             pending, got {} {:?}",
            admitted.status,
            admitted.body
        );
        assert_eq!(
            admitted
                .body
                .get("scheduledChange")
                .and_then(|change| change.get("changeType"))
                .and_then(Value::as_str),
            Some("CANCELLATION"),
            "case {case_label}: the admitted cancel schedules a CANCELLATION, got {:?}",
            admitted.body
        );
    }
}
