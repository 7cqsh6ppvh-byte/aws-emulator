// SPDX-License-Identifier: CC0-1.0

//! WHEN the health checks of a registration start, which is what decides how soon the verdict
//! those checks reach can be reported at all.
//!
//! The rule asserted here: **the first health check of a registration comes one check interval
//! after health checking on it BEGAN — when it was registered with a target group a load
//! balancer forwards to, or when its target group first became one — and every later check
//! comes one interval after the last, so the run of consecutive checks a verdict takes
//! (`UnhealthyThresholdCount` failures, or the passes `HealthyThresholdCount` takes) is in no
//! earlier than that many intervals after checking began. The instant a target was registered
//! is no finding about it, so until a check has been made a read reports the registration in
//! one of the two `initial` states the model words for it and never a verdict.**
//!
//! `HealthCheckIntervalSeconds` is "the approximate amount of time, in seconds, between health
//! checks of an individual target" (the range is 5-300), `UnhealthyThresholdCount` "the number
//! of consecutive health check failures required before considering a target unhealthy" and
//! `HealthyThresholdCount` "the number of consecutive health check successes required before
//! considering an unhealthy target healthy" (`HealthCheckThresholdCount`, the range is 2-10),
//! and `TargetHealth$Reason` words the two reasons a registration whose health is not
//! determined yet carries: "`Elb.RegistrationInProgress` - The target is in the process of
//! being registered with the load balancer" and "`Elb.InitialHealthChecking` - The load
//! balancer is still sending the target the minimum number of health checks required to
//! determine its health status"
//! (`smithy_query(query="operation",operation="CreateTargetGroup")`,
//! `smithy_query(query="doc",shape="TargetHealth",member="Reason")`).
//!
//! The rows differ along what the rule generalises over: the cadence the create asks for (the
//! shortest the member admits, the ten seconds a recording happens to carry, a cadence inside
//! the range, and the longest the member admits) crossed with the consecutive checks its
//! thresholds ask for (the fewest either admits, the most, and neither member named at all).
//!
//! The SPACING each row's checks come at is the crate's own reading of that cadence
//! (`state::health_check_interval`, which holds a configured cadence inside the member's range
//! and inside the span this emulator keeps a verdict observable in) and the instant the first
//! check is owed at is `state::first_check_due_at`, so no row restates arithmetic the handler
//! owns. What each row measures is the SCHEDULE the handlers stored for the registration they
//! made, read back out of the one store the handlers write, beside what a client reads over the
//! wire; nothing here asserts on elapsed time, and every wait polls its CONDITION. How a run of
//! checks at that spacing then reaches `unhealthy`/`Target.ResponseCodeMismatch` is tabled in
//! this crate's own `state::target_health` tests, where the arithmetic lives.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::state as elb;
use smithy_server_runtime::MultiServiceRouter;

use crate::listener_rules::{create_listener, create_load_balancer};
use crate::provisioning_loop::{action, call, emulator, first_text, health_block, members, p};

/// How long a leg waits for the finding a registration's own checks make, and how often it
/// looks. Many times the longest spacing a row below can be checked at, because the deadline is
/// only here so a failure is a failure rather than a hang: every wait looks for its CONDITION.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(50);

/// The `TargetHealthStateEnum` values this suite reads back.
const INITIAL: &str = "initial";
const HEALTHY: &str = "healthy";

/// The two `TargetHealthReasonEnum` values a registration whose health the load balancer has
/// not determined yet is reported under.
const REGISTRATION_IN_PROGRESS: &str = "Elb.RegistrationInProgress";
const INITIAL_HEALTH_CHECKING: &str = "Elb.InitialHealthChecking";

/// The network the target groups below are created in, and the instance every row registers.
/// The account's EC2 inventory holds nothing for either — only this service is mounted — so a
/// check of such a registration observes nothing contradicting it and passes, which is what
/// makes a row's `healthy` the finding of a check that was really made.
const VPC: &str = "vpc-0c0un70000000004";
const TARGET: &str = "i-0aaaaaaaaaaaaaab1";

/// One row: the health-check members its target group is created with.
struct Row {
    case: &'static str,
    /// What this row's resources are named after.
    slug: &'static str,
    /// `HealthCheckIntervalSeconds` as the create asks for it.
    interval: &'static str,
    /// `(HealthyThresholdCount, UnhealthyThresholdCount)` where the row names them, and `None`
    /// for a create that leaves both at their documented defaults.
    thresholds: Option<(&'static str, &'static str)>,
    /// `HealthCheckTimeoutSeconds` where the row names one: a check may not be left waiting for
    /// an answer past the next check's own instant, so a cadence shorter than the group's
    /// documented default timeout names its own.
    timeout: Option<&'static str>,
}

/// The rows: every cadence end the member admits, crossed with the runs the thresholds ask for.
const ROWS: [Row; 4] = [
    Row {
        case: "the shortest cadence the member admits, at the fewest consecutive checks either \
               threshold asks for",
        slug: "shortest",
        interval: "5",
        thresholds: Some(("2", "2")),
        timeout: Some("2"),
    },
    Row {
        case: "a ten-second cadence, taking the documented default thresholds",
        slug: "recorded",
        interval: "10",
        thresholds: None,
        timeout: None,
    },
    Row {
        case: "a cadence inside the range, at the most consecutive checks the thresholds admit",
        slug: "inside",
        interval: "30",
        thresholds: Some(("10", "10")),
        timeout: None,
    },
    Row {
        case: "the longest cadence the member admits",
        slug: "longest",
        interval: "300",
        thresholds: Some(("2", "2")),
        timeout: None,
    },
];

/// Create this row's HTTP target group and answer its ARN.
async fn target_group(router: &MultiServiceRouter, row: &Row, name: &str) -> String {
    let mut form = action("CreateTargetGroup");
    form.push(p("Name", name));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", "80"));
    form.push(p("TargetType", "instance"));
    form.push(p("VpcId", VPC));
    form.push(p("HealthCheckIntervalSeconds", row.interval));
    if let Some(timeout) = row.timeout {
        form.push(p("HealthCheckTimeoutSeconds", timeout));
    }
    if let Some((healthy, unhealthy)) = row.thresholds {
        form.push(p("HealthyThresholdCount", healthy));
        form.push(p("UnhealthyThresholdCount", unhealthy));
    }
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {:?}: expected 200 from CreateTargetGroup, got {} body {}",
        row.case, reply.status, reply.body
    );
    reply
        .text("TargetGroupArn")
        .unwrap_or_else(|| panic!("case {:?}: no TargetGroupArn in {}", row.case, reply.body))
}

/// Register [`TARGET`] with the target group `arn` names, on the group's own port.
async fn register(router: &MultiServiceRouter, case: &str, arn: &str) {
    let mut form = action("RegisterTargets");
    form.push(p("TargetGroupArn", arn));
    form.push(p("Targets.member.1.Id", TARGET));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from RegisterTargets, got {} body {}",
        reply.status, reply.body
    );
}

/// `(state, reason)` for every registration the target group `arn` holds, as a client reads it.
async fn health(router: &MultiServiceRouter, case: &str, arn: &str) -> Vec<(String, String)> {
    let mut form = action("DescribeTargetHealth");
    form.push(p("TargetGroupArn", arn));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from DescribeTargetHealth, got {} body {}",
        reply.status, reply.body
    );
    members(&reply.body, "TargetHealthDescriptions")
        .iter()
        .map(|description| {
            // The health's own element, because the override beside it carries members of the
            // same names ([`health_block`]).
            let health = health_block(description);
            (
                first_text(&health, "State").unwrap_or_default(),
                first_text(&health, "Reason").unwrap_or_default(),
            )
        })
        .collect()
}

/// Look at `arn` until its one registration reports `wanted`, and answer every state reported
/// on the way there — so a leg can assert what was never reported.
///
/// Polls the CONDITION: a check of a registration is owed at an instant the store holds, so
/// what a leg waits for is the finding that check makes and never a span of time.
async fn reaching(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
    wanted: &str,
) -> Vec<(String, String)> {
    let deadline = Instant::now() + DEADLINE;
    let mut seen: Vec<(String, String)> = Vec::new();
    loop {
        let found = health(router, case, arn).await;
        for report in &found {
            if seen.last() != Some(report) {
                seen.push(report.clone());
            }
        }
        let settled = found.iter().any(|(state, _)| state == wanted);
        if settled || Instant::now() >= deadline {
            assert!(
                settled,
                "case {case:?}: expected the registration to reach {wanted}, got {found:?} \
                 (reported on the way: {seen:?})"
            );
            return seen;
        }
        ::tokio::time::sleep(POLL).await;
    }
}

/// The schedule the store holds for the one registration of `arn`: when its next counted check
/// is due, the instant the rule says that first check is owed at, and the spacing this group's
/// checks come at.
///
/// Read out of the ONE store the handlers write, and against the crate's own reading of the
/// group's cadence, so what is asserted is the schedule the handler stored rather than
/// arithmetic restated here.
struct Scheduled {
    registered_at: SystemTime,
    checks_due_at: SystemTime,
    owed_at: SystemTime,
    spacing: Duration,
}

fn scheduled(engine: &Arc<engine::InMemoryEngine>, case: &str, arn: &str) -> Scheduled {
    let state = elb::service_state(&**engine).expect("the shared engine holds the ELBv2 store");
    let store = state.lock();
    let group = store
        .target_groups
        .get(arn)
        .unwrap_or_else(|| panic!("case {case:?}: the store holds the target group"));
    let target = group
        .targets
        .values()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: the group holds the registration"));
    Scheduled {
        registered_at: target.registered_at,
        checks_due_at: target.checks_due_at,
        owed_at: elb::first_check_due_at(group, target.registered_at),
        spacing: elb::health_check_interval(group),
    }
}

/// RULE: a target registered with a group a load balancer already forwards to owes its first
/// check one check spacing later — so the run of consecutive checks a verdict takes takes that
/// many spacings — and a read taken before that check reports the registration as one whose
/// health the load balancer has not determined.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_check_of_a_registration_comes_one_spacing_into_its_checking() {
    let (router, engine) = emulator();

    // Every row stood up first, so the spacings their checks run at overlap instead of one row
    // waiting out the next row's.
    let mut groups: Vec<(&Row, String)> = Vec::new();
    for row in &ROWS {
        let group = target_group(&router, row, &format!("sched-{}-tg", row.slug)).await;
        let balancer = create_load_balancer(&router, &format!("sched-{}-alb", row.slug)).await;
        create_listener(&router, &balancer, &group, 80).await;
        register(&router, row.case, &group).await;

        // THE SCHEDULE: the first check of the registration this write made is owed one
        // spacing of this group's checks after the instant it was registered, and not at it.
        let found = scheduled(&engine, row.case, &group);
        let into = found
            .checks_due_at
            .duration_since(found.registered_at)
            .unwrap_or_default();
        assert_eq!(
            found.checks_due_at, found.owed_at,
            "case {:?}: expected the first check at the instant the rule owes it, got it \
             {into:?} into the checking with a spacing of {:?}",
            row.case, found.spacing
        );
        assert_eq!(
            into, found.spacing,
            "case {:?}: expected the first check one spacing of {:?} into the checking, got it \
             {into:?} in",
            row.case, found.spacing
        );

        // And what a client reads before any check has been made is one of the model's two
        // `initial` reasons — never a verdict no check could have reached.
        let reported = health(&router, row.case, &group).await;
        for (state, reason) in &reported {
            assert_eq!(
                state, INITIAL,
                "case {:?}: before its first check the registration is one whose health is not \
                 determined, got {state:?}/{reason:?}",
                row.case
            );
            assert!(
                reason == REGISTRATION_IN_PROGRESS || reason == INITIAL_HEALTH_CHECKING,
                "case {:?}: expected one of {REGISTRATION_IN_PROGRESS}/\
                 {INITIAL_HEALTH_CHECKING}, got {state:?}/{reason:?}",
                row.case
            );
        }
        groups.push((row, group));
    }

    // The checks DO run on that schedule: every row reaches the finding its own checks make,
    // having been reported `initial` on the way there and nothing else.
    for (row, group) in &groups {
        let seen = reaching(&router, row.case, group, HEALTHY).await;
        assert!(
            seen.iter()
                .all(|(state, _)| state == INITIAL || state == HEALTHY),
            "case {:?}: a registration whose checks pass is only ever reported {INITIAL} or \
             {HEALTHY}, got {seen:?}",
            row.case
        );
    }
}

/// RULE, at the other instant health checking can BEGIN: a registration of a target group
/// nothing forwarded to yet is checked from the moment a load balancer first forwards to the
/// group, and its first check is owed one spacing after THAT instant — not at it, and not one
/// spacing after a registration made long before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn checking_that_begins_at_the_attach_owes_its_first_check_one_spacing_after_it() {
    let (router, engine) = emulator();
    let row = &ROWS[1];
    let group = target_group(&router, row, "attach-sched-tg").await;

    // Registered while NOTHING forwards to the group, so nothing is checking its targets yet —
    // and the write still schedules the first check one spacing past the registration.
    register(&router, row.case, &group).await;
    let before_attach = scheduled(&engine, row.case, &group);
    let into = before_attach
        .checks_due_at
        .duration_since(before_attach.registered_at)
        .unwrap_or_default();
    assert_eq!(
        into, before_attach.spacing,
        "case {:?}: expected the stored first check one spacing of {:?} past the registration, \
         got it {into:?} past it",
        row.case, before_attach.spacing
    );

    // The attach is what starts the checks, and the instants either side of it bound the one
    // the handler read: the first check is owed one spacing past it, whichever instant inside
    // that call the handler took.
    let opened = SystemTime::now();
    let balancer = create_load_balancer(&router, "attach-sched-alb").await;
    create_listener(&router, &balancer, &group, 80).await;
    let closed = SystemTime::now();

    let found = scheduled(&engine, row.case, &group);
    assert!(
        found.checks_due_at >= opened + found.spacing
            && found.checks_due_at <= closed + found.spacing,
        "case {:?}: expected the first check one spacing of {:?} after the attach, got \
         {:?} against an attach between {opened:?} and {closed:?}",
        row.case,
        found.spacing,
        found.checks_due_at
    );

    // So what a client reads once the attach has returned is still a registration whose health
    // the load balancer has not determined: no check of it has been made.
    let reported = health(&router, row.case, &group).await;
    for (state, reason) in &reported {
        assert_eq!(
            state, INITIAL,
            "case {:?}: before its first check the registration is one whose health is not \
             determined, got {state:?}/{reason:?}",
            row.case
        );
    }

    // And the checks then run on that schedule, so the finding they make is reported.
    let seen = reaching(&router, row.case, &group, HEALTHY).await;
    assert!(
        seen.iter()
            .all(|(state, _)| state == INITIAL || state == HEALTHY),
        "case {:?}: a registration whose checks pass is only ever reported {INITIAL} or \
         {HEALTHY}, got {seen:?}",
        row.case
    );
}
