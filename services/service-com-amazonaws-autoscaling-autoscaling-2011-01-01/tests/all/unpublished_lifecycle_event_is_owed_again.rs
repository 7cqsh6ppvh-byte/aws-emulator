// SPDX-License-Identifier: CC0-1.0

//! A lifecycle event this emulator could not publish is still OWED, and is published by the
//! next attempt instead of being lost.
//!
//! RULE: an instance lifecycle step of an Auto Scaling group is announced on the account's
//! default event bus — that is the only report of the step a client watching the group through
//! EventBridge ever gets, so it is owed until it has been made. A publication REQUEST that did
//! not reach the bus has announced nothing: the step still owes its event, so the event stays
//! queued and the clock owes the next attempt at it. Dropping it there is the one outcome a
//! client cannot recover from — the group reports the step, no envelope ever reaches the rules
//! watching the group, and an automation waiting on that envelope waits for ever.
//!
//! The rows differ along whether the account's bus is REACHABLE from this emulator: with
//! EventBridge mounted beside Auto Scaling the publication is made and the group owes nothing
//! further, and with no bus mounted at all the same step's event is still owed, at an instant
//! in the future, which is the next attempt at it.
//!
//! [`crate::instance_lifecycle_events`] pins what the publication CARRIES and which rules it
//! reaches; this suite pins that a publication that failed is not the end of the event.

use std::sync::Arc;
use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_autoscaling_autoscaling_2011_01_01 as autoscaling;
use service_com_amazonaws_ec2_amazonec2 as ec2_service;

use crate::support::{borrowed, ec2_query, p, query, seed_subnets};

/// The launch template the group below launches from.
const TEMPLATE: &str = "owed-publication-template";

/// How long a row waits for the condition it waits on, and how often it looks. Generous on
/// purpose: every wait is on the CONDITION, so a loaded machine spends longer rather than
/// failing, and a row that reaches its condition at once costs nothing.
const DEADLINE: Duration = Duration::from_secs(60);
const LOOK_INTERVAL: Duration = Duration::from_millis(25);

/// One emulator over one shared engine: Auto Scaling and Amazon EC2 always — the group and the
/// instances it launches — and the account's event bus only when `with_event_bus`.
///
/// A bus that is not mounted is how this suite makes a publication FAIL: the in-process call
/// Auto Scaling makes to announce a step has nowhere to arrive, exactly as it has on an
/// emulator a client assembled without EventBridge.
fn emulator(with_event_bus: bool) -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(autoscaling::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(ec2_service::EmulatedService::new(Arc::clone(&engine)));
    if with_event_bus {
        router.register_service(
            service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
        );
    }
    (router, engine)
}

/// Create the launch template and the subnet the group launches into, and answer the subnet id.
async fn given_launch_source(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
) -> String {
    let subnet = seed_subnets(engine, 1)
        .first()
        .expect("one seeded subnet")
        .id
        .clone();
    let (status, body) = ec2_query(
        router,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", TEMPLATE),
            p("LaunchTemplateData.ImageId", "ami-0abcdef1234567890"),
            p("LaunchTemplateData.InstanceType", "t3.micro"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplate expected 200, got {status}: {body}"
    );
    subnet
}

/// Create a group holding one instance, which is one launch — and so one event owed.
async fn given_group_at_one(router: &MultiServiceRouter, case: &str, name: &str, subnet: &str) {
    let params = vec![
        p("AutoScalingGroupName", name),
        p("MinSize", "0"),
        p("MaxSize", "2"),
        p("DesiredCapacity", "1"),
        p("LaunchTemplate.LaunchTemplateName", TEMPLATE),
        p("VPCZoneIdentifier", subnet),
    ];
    let (status, body) = query(router, "CreateAutoScalingGroup", &borrowed(&params)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateAutoScalingGroup expected 200, got {status}: {body}"
    );
}

/// What this store owes for its publications right now: how many events are still queued, and
/// how many publication ATTEMPTS those queued events have already cost.
///
/// The second half is what tells an event that was ATTEMPTED and could not be published from
/// one nothing has tried to publish yet: an attempt is only ever counted against an event
/// whose publication was made and did not reach the bus.
fn owed(engine: &Arc<engine::InMemoryEngine>) -> (usize, u32) {
    let state = autoscaling::state::service_state(&**engine)
        .expect("the Auto Scaling store is mounted on this engine");
    let guard = state.lock();
    (
        guard.pending_lifecycle_event_count(),
        guard.pending_lifecycle_publication_attempts(),
    )
}

/// RULE: with no event bus to publish to, the step's event is still owed — queued, having
/// cost the attempt that could not be made — rather than dropped by that attempt.
#[tokio::test]
async fn a_publication_that_could_not_be_made_is_owed_again() {
    let case = "no event bus mounted beside Auto Scaling";
    let (router, engine) = emulator(false);
    let subnet = given_launch_source(&router, &engine, case).await;
    given_group_at_one(&router, case, "owed-publication-group", &subnet).await;

    let deadline = Instant::now() + DEADLINE;
    loop {
        let (queued, attempts) = owed(&engine);
        if queued > 0 && attempts > 0 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the launch event must still be queued after a publication that \
             could not be made; got {queued} queued after {attempts} attempt(s)"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// RULE, the other half: with the bus mounted the publication IS made, so the step owes
/// nothing further — which is what makes the row above a failed publication rather than a
/// publication that never happens at all.
#[tokio::test]
async fn a_published_step_owes_nothing_further() {
    let case = "the account's event bus mounted beside Auto Scaling";
    let (router, engine) = emulator(true);
    let subnet = given_launch_source(&router, &engine, case).await;
    given_group_at_one(&router, case, "published-step-group", &subnet).await;

    let deadline = Instant::now() + DEADLINE;
    loop {
        let (queued, _) = owed(&engine);
        if queued == 0 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the launch event must reach the bus and leave nothing queued, got \
             {queued} still queued"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}
