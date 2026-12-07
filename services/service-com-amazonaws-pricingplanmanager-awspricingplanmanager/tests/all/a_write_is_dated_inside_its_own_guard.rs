// SPDX-License-Identifier: CC0-1.0

//! A write is dated by a clock read taken INSIDE the guard that performs it.
//!
//! RULE: the instants a subscription publishes name when the record was written, so a
//! handler that gives up the store guard in the middle of a call — this service's
//! resource-eligibility gate asks another service, and no lock of the store may be held
//! across that call — reads the clock again in the guard it writes under, and dates the
//! record it stores by that instant rather than by one read before it suspended. The store
//! is brought up to the same instant, so one call never advances the store to one instant
//! and stamps the record it inserts with another.
//!
//! Observable without a wall-clock assertion: a writer cannot store anything until it holds
//! the store guard, so a caller that HOLDS that guard while the call runs — and lets the
//! clock move on before releasing it — fixes an instant that precedes every instant the
//! write may carry. A record dated before that instant was dated by a clock read the call
//! had already left behind.
//!
//! The rows differ along what the rule generalises over: which of the two gate-suspending
//! writers runs, the plan family (the one whose gate asks another service and the one whose
//! asks nobody), the plan tier, the approval mode — so whether the mint is followed by the
//! activation write or held for approval — and the number and kinds of resources named.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_pricingplanmanager_awspricingplanmanager::state::{
    now as state_now, ComAmazonawsPricingplanmanagerAwspricingplanmanagerState as ServiceState,
};

// The resource-ARN forms the owning services mint and the `CreateSubscription` body that
// names them exactly are `subscription_lifecycle`'s; the HTTP harness and the reader that
// asserts a published instant's wire form are `subscription_wire_form`'s — the ONE harness
// of this crate's integration tests — so this suite adds no second copy of either.
use super::subscription_lifecycle::{
    create_body_naming, distribution, hosted_zone, key_value_store, web_acl,
};
use super::subscription_wire_form::{call, create, date_time_millis, router_on, Answer};

/// How far the clock is let run, while the store guard is held, past the instant the
/// blocked call started at.
///
/// This service's `date-time` instants carry whole milliseconds, so the gap is a few of
/// them: enough that an instant read before the guard was taken and one read inside it are
/// different values. Nothing waits for it — the loop below looks again until the clock has
/// moved that far.
const CLOCK_GAP_MILLIS: i64 = 50;

/// The value [`write_while_the_store_is_held`] parks in its start flag until the call it
/// fired is under way; no instant this service can read equals it.
const NOT_STARTED_YET: i64 = i64::MIN;

/// How long a poll below may look before the run is declared broken. Far past any host's
/// scheduling delay: what is waited for is a CONDITION, and the deadline only keeps a
/// wedged run from hanging.
const POLL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(120);

/// `value` as whole milliseconds since the epoch — the resolution this service's
/// `date-time` instants carry — so an instant this suite observes can be ordered against
/// one a published record names ([`date_time_millis`] reads those in the same unit).
fn epoch_millis(value: DateTime) -> i64 {
    value
        .to_millis()
        .expect("the clock names a representable instant")
}

/// Look again until `condition` holds, and report what it answered.
///
/// The store guard is held across this loop, so it may not await: it yields the thread,
/// which leaves the runtime's workers free to drive the blocked call.
fn poll_until<T>(case: &str, what: &str, mut condition: impl FnMut() -> Option<T>) -> T {
    let deadline = std::time::Instant::now() + POLL_DEADLINE;
    loop {
        if let Some(value) = condition() {
            return value;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: {what} never happened"
        );
        std::thread::yield_now();
    }
}

/// Run one write while the store guard is HELD, and report its answer together with the
/// last instant observed before the guard was released.
///
/// The call cannot reach the store until the guard is let go, so that instant precedes
/// every instant the call's write can legitimately carry.
async fn write_while_the_store_is_held(
    engine: &Arc<engine::InMemoryEngine>,
    router: &Arc<MultiServiceRouter>,
    operation: &'static str,
    body: Value,
    if_match: Option<String>,
    case: &str,
) -> (Answer, i64) {
    let state = engine.state::<ServiceState>();
    let started = Arc::new(AtomicI64::new(NOT_STARTED_YET));

    // Taken BEFORE the call is fired, so the call blocks on it rather than racing it.
    let guard = state.lock();
    let answering = {
        let router = Arc::clone(router);
        let started = Arc::clone(&started);
        tokio::spawn(async move {
            started.store(epoch_millis(state_now()), Ordering::SeqCst);
            call(&router, operation, body, if_match.as_deref()).await
        })
    };

    // The call is under way...
    let started_at = poll_until(case, "the write was fired", || {
        let started = started.load(Ordering::SeqCst);
        (started != NOT_STARTED_YET).then_some(started)
    });
    // ...and the clock has moved on since, all while the store is still this caller's.
    let released_at = poll_until(case, "the clock moved on", || {
        let instant = epoch_millis(state_now());
        (instant >= started_at.saturating_add(CLOCK_GAP_MILLIS)).then_some(instant)
    });
    drop(guard);

    let answer = answering.await.expect("the write completed");
    (answer, released_at)
}

/// Which of the writers that suspend on the eligibility gate a row drives.
enum Writer {
    /// `CreateSubscription`: the write IS the mint, so both of the record's instants are
    /// the ones under test.
    Create,
    /// `AssociateResourcesToSubscription`, on a subscription created beforehand: the write
    /// is the change it starts, so `updatedAt` is the instant under test and `createdAt`
    /// must be left where the mint put it.
    Associate { added: Vec<String> },
}

/// One row: the writer, the plan the subscription is on, and the resources it names.
struct Row {
    case: &'static str,
    writer: Writer,
    family: &'static str,
    tier: &'static str,
    approval: Option<&'static str>,
    resources: Vec<String>,
}

/// The plan family whose resources carry a prerequisite another service holds, so a call
/// about them suspends inside the eligibility gate, and the family whose resources need
/// nobody's answer.
const CLOUDFRONT: &str = "CloudFront";
const ROUTE_53: &str = "Route53";

/// The rows: both gate-suspending writers, over both plan families, across tiers, approval
/// modes and resource sets.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the mint of a free-tier CloudFront subscription",
            writer: Writer::Create,
            family: CLOUDFRONT,
            tier: "FREE",
            approval: Some("IMMEDIATE"),
            resources: vec![distribution("E1DATEDGUARD"), web_acl("acl-dated-guard-1")],
        },
        Row {
            // Held for approval, so the mint is the only write the call makes.
            case: "the mint of a paid subscription held for approval",
            writer: Writer::Create,
            family: CLOUDFRONT,
            tier: "PRO",
            approval: Some("MANUAL"),
            resources: vec![
                distribution("E2DATEDGUARD"),
                web_acl("acl-dated-guard-2"),
                key_value_store("kvs-dated-guard"),
            ],
        },
        Row {
            case: "the mint of a subscription activated at once over four resources",
            writer: Writer::Create,
            family: CLOUDFRONT,
            tier: "PREMIUM",
            approval: Some("IMMEDIATE"),
            resources: vec![
                distribution("E3DATEDGUARD"),
                web_acl("acl-dated-guard-3"),
                hosted_zone("Z3DATEDGUARD"),
                key_value_store("kvs-dated-guard-3"),
            ],
        },
        Row {
            // No `approvalMode` at all, and a family whose gate asks no other service.
            case: "the mint of a subscription of the family that asks nobody",
            writer: Writer::Create,
            family: ROUTE_53,
            tier: "FREE",
            approval: None,
            resources: vec![hosted_zone("Z4DATEDGUARD")],
        },
        Row {
            case: "a change to a CloudFront subscription's resources",
            writer: Writer::Associate {
                added: vec![hosted_zone("Z5ADDEDGUARD")],
            },
            family: CLOUDFRONT,
            tier: "PRO",
            approval: Some("IMMEDIATE"),
            resources: vec![distribution("E5DATEDGUARD"), web_acl("acl-dated-guard-5")],
        },
        Row {
            case: "a change to a subscription of the family that asks nobody",
            writer: Writer::Associate {
                added: vec![hosted_zone("Z6ADDEDGUARD"), hosted_zone("Z7ADDEDGUARD")],
            },
            family: ROUTE_53,
            tier: "FREE",
            approval: None,
            resources: vec![hosted_zone("Z6HELDGUARD")],
        },
    ]
}

/// Whichever gate-suspending writer runs, the record it leaves behind is dated at or after
/// the last instant observed while the store was still held — so by a clock read taken in
/// the guard the write landed in, not by one taken before the call suspended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_names_an_instant_from_the_guard_it_lands_in() {
    for row in rows() {
        let Row {
            case,
            writer,
            family,
            tier,
            approval,
            resources,
        } = &row;
        // An account of its own per row: a resource is covered by at most one subscription.
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let router = Arc::new(router_on(Arc::clone(&engine)));
        let body = create_body_naming(family, tier, resources, *approval);

        let (minted, mut expected_resources) = match writer {
            Writer::Create => (None, resources.clone()),
            Writer::Associate { added } => {
                // The subscription the change is addressed at, created the ordinary way:
                // what this row is about is the instant the CHANGE is dated by.
                let created = create(&router, body.clone()).await;
                let mut covering = resources.clone();
                covering.extend(added.iter().cloned());
                (Some(created), covering)
            }
        };

        let (operation, request, if_match) = match writer {
            Writer::Create => ("CreateSubscription", body, None),
            Writer::Associate { added } => {
                let created = minted.as_ref().expect("the subscription was created");
                (
                    "AssociateResourcesToSubscription",
                    json!({"arn": created.string("arn"), "resourceArns": added}),
                    Some(created.require_etag(case)),
                )
            }
        };

        let (answer, released_at) = write_while_the_store_is_held(
            &engine,
            &router,
            operation,
            request,
            if_match,
            case,
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: {operation} must succeed, got {} {:?}",
            answer.status, answer.body
        );

        let created_at = date_time_millis(case, "createdAt", &answer.body["createdAt"]);
        let updated_at = date_time_millis(case, "updatedAt", &answer.body["updatedAt"]);
        assert!(
            updated_at >= released_at,
            "case {case:?}: expected the write to be dated at or after {released_at} ms — the \
             last instant observed while the store was still held — got updatedAt {updated_at} ms"
        );
        assert_eq!(
            answer.body["resourceArns"],
            json!(expected_resources),
            "case {case:?}: expected the subscription to cover {expected_resources:?}, got {:?}",
            answer.body["resourceArns"]
        );

        match &minted {
            // A mint dates the whole record, so both instants are the one read in the
            // guard the record was inserted under.
            None => assert_eq!(
                created_at, updated_at,
                "case {case:?}: a mint names ONE instant, got createdAt {created_at} ms and \
                 updatedAt {updated_at} ms"
            ),
            // A later write moves `updatedAt` only: `createdAt` keeps naming the instant
            // the mint was dated by, which is before this write's own guard.
            Some(created) => {
                let minted_at = date_time_millis(case, "createdAt", &created.body["createdAt"]);
                assert_eq!(
                    created_at, minted_at,
                    "case {case:?}: createdAt must keep naming the mint's instant \
                     {minted_at} ms, got {created_at} ms"
                );
                assert!(
                    created_at < released_at,
                    "case {case:?}: the mint ran before the store was held, so its instant \
                     {created_at} ms must precede {released_at} ms"
                );
            }
        }

        // The ROUND TRIP: a read reports the instants the write stored. A change this
        // writer started is applied when the clock reaches its completion, and that
        // transition is a write of its own, so the read's `updatedAt` is at or after the
        // one the write published rather than equal to it.
        let arn = answer.string("arn");
        let read = call(&router, "GetSubscription", json!({"arn": arn}), None).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: GetSubscription must answer the stored subscription, got {} {:?}",
            read.status, read.body
        );
        assert_eq!(
            date_time_millis(case, "createdAt", &read.body["createdAt"]),
            created_at,
            "case {case:?}: the stored createdAt must be the one the write published"
        );
        let read_updated = date_time_millis(case, "updatedAt", &read.body["updatedAt"]);
        assert!(
            read_updated >= updated_at,
            "case {case:?}: the stored updatedAt must be at or after the one the write \
             published ({updated_at} ms), got {read_updated} ms"
        );
        expected_resources.sort();
        let mut covered: Vec<String> = read.body["resourceArns"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|value| value.as_str().unwrap_or_default().to_string())
            .collect();
        covered.sort();
        assert_eq!(
            covered, expected_resources,
            "case {case:?}: expected the stored subscription to cover {expected_resources:?}, \
             got {covered:?}"
        );
    }
}
