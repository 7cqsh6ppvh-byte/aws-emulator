// SPDX-License-Identifier: CC0-1.0

//! What `DescribeTargetHealth` reports for an `ip` registration as the WIRING of its target
//! group changes under it.
//!
//! The rule asserted here: **the health a target group reports for a registration is DERIVED,
//! at every read, from that group's CURRENT wiring and from what the group's own health checks
//! have found — never latched at the last probe. A group no listener and no listener rule of a
//! load balancer forwards to is checked by nothing, so every registration of it reads
//! `unused`/`Target.NotInUse`, whatever was reported before; while something forwards to it,
//! each registration reads the finding of its own checks, so an `ip` target naming an address
//! inside the group's VPC that no network interface of the account holds answers no check and
//! settles `unhealthy` once the group's `UnhealthyThresholdCount` consecutive checks have
//! failed, never passing through `healthy`; and the moment the last action forwarding there is
//! gone, those same registrations read `unused`/`Target.NotInUse` again.**
//!
//! `TargetHealthStateEnum` is `initial|healthy|unhealthy|unhealthy.draining|unused|draining|
//! unavailable` and `TargetHealth$Reason` words the `unused` of a registered target as
//! "`Target.NotInUse` - The target group is not configured to receive traffic from the load
//! balancer" beside the two wordings of a check that was not answered — "`Target.Timeout` -
//! The health check requests timed out" and "`Target.FailedHealthChecks`"
//! (`smithy_query(query="shape",shape="TargetHealthStateEnum,TargetHealthReasonEnum")`,
//! `smithy_query(query="doc",shape="TargetHealth",member="Reason")`). Which of those two an
//! unanswered check is reported under is not fixed across groups — recordings read one in one
//! group and the other in another — so this suite holds the STATE to the rule and the reason to
//! that pair.
//!
//! The rows differ along what the rule generalises over: how a load balancer comes to forward
//! to the group (a listener's own default action, a `path-pattern` rule of a listener that
//! defaults elsewhere, and nothing at all), how the wiring is taken away again (`DeleteRule`
//! for the one a rule routes, `DeleteListener` for the one a default action routes), how many
//! addresses the group holds (two, and three), whether the registration names its port or
//! takes the group's, and the health-check schedule the group was created with (the recorded
//! HTTPS/443 check at a thirty-second cadence and three failing checks to a verdict, and an
//! HTTP check at the shortest cadence the member admits with two).
//!
//! Three groups hold the same addresses, so the state is read as a fact of each GROUP's wiring
//! rather than of the address: the twin nothing forwards to is asserted `unused` at every leg,
//! including while the two routed groups are reporting the verdicts their checks reached.
//!
//! Everything is driven over the two services' own APIs on one engine
//! ([`crate::target_security_group_health_check::emulator_with_ec2_engine`]): the VPC and its
//! subnets are EC2's records, and the addresses registered are held by no interface of the
//! account. Nothing here is timed by the wall clock — every wait looks for its CONDITION, and
//! each look first places the instant the next check of every registration is owed at
//! ([`make_checks_due`]), so a verdict waits for the checks the clock makes rather than for a
//! cadence to run out on this host.

use std::sync::Arc;
use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use crate::alb_lambda_target_health_check::make_checks_due;
use crate::provisioning_loop::{action, call, first_text, health_block, members, p};
use crate::target_security_group_health_check::{ec2_ok, emulator_with_ec2_engine, reported};

/// How long a wait gives the condition it looks for, and how long between two looks. Generous
/// on purpose: everything waited for happens in this process, the deadline is only here so a
/// failure is a failure rather than a hang, and nothing below asserts on elapsed time.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(50);

/// The network every group of this suite names: one VPC and two subnets of it in different
/// zones, which is what an Application Load Balancer is placed across. The zones belong to the
/// Region every request of this crate's suites is signed for.
const VPC_CIDR: &str = "10.77.0.0/16";
const SUBNETS: [(&str, &str); 2] = [
    ("10.77.1.0/24", "us-west-2a"),
    ("10.77.2.0/24", "us-west-2b"),
];

/// The two addresses the recorded shape registers: inside a subnet of the group's VPC — which
/// is where an `ip` target's address has to fall ("if the target type is `ip` and the IP address
/// is in a subnet of the VPC for the target group, the Availability Zone is automatically
/// detected") — and held by no network interface of the account, so nothing answers a check of
/// them.
const STALE: [&str; 2] = ["10.77.1.31", "10.77.2.31"];

/// Those two and a third of the same kind, for the group that holds three.
const STALE_AND_ONE_MORE: [&str; 3] = ["10.77.1.31", "10.77.2.31", "10.77.1.32"];

/// The port the groups receive traffic on, which is also the port their checks connect to: no
/// row names a `HealthCheckPort` of its own.
const TARGET_PORT: &str = "443";

/// The port the one listener of this suite accepts on.
const LISTENER_PORT: &str = "80";

/// The path the rule-routed group is forwarded to under, and the path its own HTTP check
/// requests.
const RULE_PATH: &str = "/stale/*";
const HEALTH_CHECK_PATH: &str = "/health";

/// The `LoadBalancerState$Code` a load balancer reaches from `provisioning`.
const ACTIVE: &str = "active";

/// The `TargetHealth$State` values this suite reads.
const INITIAL: &str = "initial";
const UNHEALTHY: &str = "unhealthy";
const UNUSED: &str = "unused";

/// The `TargetHealth$Reason` a REGISTERED target of a group nothing forwards to is reported
/// under: "the target group is not configured to receive traffic from the load balancer".
const NOT_IN_USE: &str = "Target.NotInUse";

/// The `TargetHealthReasonEnum` values a check nothing answered is reported under. Both are
/// observed in recordings of this very shape — one group read one, another read the other — so
/// a verdict is held to the pair rather than to one of them.
const UNANSWERED_REASONS: [&str; 2] = ["Target.Timeout", "Target.FailedHealthChecks"];

/// How a load balancer comes to forward to one group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wiring {
    /// The listener's own default action.
    DefaultAction,
    /// A `path-pattern` rule of a listener that defaults elsewhere.
    Rule,
}

/// One target group of this suite: how it is wired, which addresses it holds, and the
/// health-check schedule it is created with.
struct Row {
    case: &'static str,
    name: &'static str,
    /// How something comes to forward to it, and `None` for the twin nothing ever does.
    wiring: Option<Wiring>,
    addresses: &'static [&'static str],
    /// Whether each registration NAMES its port, or takes the target group's own.
    names_port: bool,
    /// `HealthCheckProtocol`, and the path a check of it requests where that protocol speaks
    /// HTTP semantics.
    health_check_protocol: &'static str,
    health_check_path: Option<&'static str>,
    /// `HealthCheckIntervalSeconds`, `HealthCheckTimeoutSeconds`, `HealthyThresholdCount` and
    /// `UnhealthyThresholdCount` as the create asks for them.
    interval: &'static str,
    timeout: &'static str,
    healthy_threshold: &'static str,
    unhealthy_threshold: &'static str,
    /// `Matcher$HttpCode`, where the row names one.
    matcher: Option<&'static str>,
}

/// The three groups: the recorded configuration behind a listener's default action, the same
/// addresses plus one behind a rule of that listener, and the twin nothing forwards to.
const ROWS: [Row; 3] = [
    Row {
        case: "the recorded configuration, behind a listener's default action",
        name: "ipwire-default",
        wiring: Some(Wiring::DefaultAction),
        addresses: &STALE,
        names_port: true,
        health_check_protocol: "HTTPS",
        health_check_path: None,
        interval: "30",
        timeout: "10",
        healthy_threshold: "2",
        unhealthy_threshold: "3",
        matcher: Some("200,301,302"),
    },
    Row {
        case: "three addresses behind a path-pattern rule, checked over HTTP at the shortest \
               cadence the member admits",
        name: "ipwire-rule",
        wiring: Some(Wiring::Rule),
        addresses: &STALE_AND_ONE_MORE,
        names_port: false,
        health_check_protocol: "HTTP",
        health_check_path: Some(HEALTH_CHECK_PATH),
        interval: "5",
        timeout: "2",
        healthy_threshold: "5",
        unhealthy_threshold: "2",
        matcher: None,
    },
    Row {
        case: "the unrouted twin, holding the same two addresses",
        name: "ipwire-twin",
        wiring: None,
        addresses: &STALE,
        names_port: true,
        health_check_protocol: "HTTPS",
        health_check_path: None,
        interval: "30",
        timeout: "10",
        healthy_threshold: "2",
        unhealthy_threshold: "3",
        matcher: Some("200,301,302"),
    },
];

/// One registration as `DescribeTargetHealth` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    id: String,
    port: Option<String>,
    state: String,
    reason: Option<String>,
    health_check_port: Option<String>,
}

/// Create the VPC and the two subnets every group of this suite names, and answer their ids.
async fn seed_network(router: &MultiServiceRouter) -> (String, Vec<String>) {
    let created = ec2_ok(router, "setup", "CreateVpc", &[p("CidrBlock", VPC_CIDR)]).await;
    let vpc = reported("setup", &created, "vpcId");
    let mut subnets: Vec<String> = Vec::new();
    for (cidr, zone) in SUBNETS {
        let created = ec2_ok(
            router,
            "setup",
            "CreateSubnet",
            &[
                p("VpcId", &vpc),
                p("CidrBlock", cidr),
                p("AvailabilityZone", zone),
            ],
        )
        .await;
        subnets.push(reported("setup", &created, "subnetId"));
    }
    (vpc, subnets)
}

/// Create one row's `ip` target group in `vpc` and answer its ARN.
async fn target_group(router: &MultiServiceRouter, row: &Row, vpc: &str) -> String {
    let mut form = action("CreateTargetGroup");
    form.push(p("Name", row.name));
    form.push(p("Protocol", "HTTPS"));
    form.push(p("Port", TARGET_PORT));
    form.push(p("TargetType", "ip"));
    form.push(p("VpcId", vpc));
    form.push(p("HealthCheckEnabled", "true"));
    form.push(p("HealthCheckProtocol", row.health_check_protocol));
    form.push(p("HealthCheckPort", TARGET_PORT));
    if let Some(path) = row.health_check_path {
        form.push(p("HealthCheckPath", path));
    }
    form.push(p("HealthCheckIntervalSeconds", row.interval));
    form.push(p("HealthCheckTimeoutSeconds", row.timeout));
    form.push(p("HealthyThresholdCount", row.healthy_threshold));
    form.push(p("UnhealthyThresholdCount", row.unhealthy_threshold));
    if let Some(matcher) = row.matcher {
        form.push(p("Matcher.HttpCode", matcher));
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

/// Register this row's addresses with the target group `arn`.
async fn register(router: &MultiServiceRouter, row: &Row, arn: &str) {
    let mut form = action("RegisterTargets");
    form.push(p("TargetGroupArn", arn));
    for (index, address) in row.addresses.iter().enumerate() {
        let at = index + 1;
        form.push(p(&format!("Targets.member.{at}.Id"), address));
        if row.names_port {
            form.push(p(&format!("Targets.member.{at}.Port"), TARGET_PORT));
        }
    }
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {:?}: expected 200 from RegisterTargets, got {} body {}",
        row.case, reply.status, reply.body
    );
}

/// Create the one INTERNAL Application Load Balancer of this suite, across both subnets, and
/// answer its ARN.
async fn load_balancer(router: &MultiServiceRouter, name: &str, subnets: &[String]) -> String {
    let mut form = action("CreateLoadBalancer");
    form.push(p("Name", name));
    form.push(p("Scheme", "internal"));
    for (index, subnet) in subnets.iter().enumerate() {
        form.push(p(&format!("Subnets.member.{}", index + 1), subnet));
    }
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case setup: expected 200 from CreateLoadBalancer, got {} body {}",
        reply.status, reply.body
    );
    reply
        .text("LoadBalancerArn")
        .unwrap_or_else(|| panic!("case setup: no LoadBalancerArn in {}", reply.body))
}

/// Look at the load balancer until it reports `State.Code` `active`, which is the move its
/// create owes it: a client waits for it before reading the health of what it routes to, and
/// so does this suite.
async fn active(router: &MultiServiceRouter, arn: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let mut form = action("DescribeLoadBalancers");
        form.push(p("LoadBalancerArns.member.1", arn));
        let reply = call(router, &form).await;
        assert_eq!(
            reply.status, 200,
            "case setup: expected 200 from DescribeLoadBalancers, got {} body {}",
            reply.status, reply.body
        );
        // The code of the load balancer's own `State` block, not the first element of that
        // name in the answer.
        let state = first_text(&reply.body, "State").unwrap_or_default();
        let code = first_text(&state, "Code").unwrap_or_default();
        if code == ACTIVE {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case setup: expected the load balancer to report {ACTIVE}, got {code:?} in {}",
            reply.body
        );
        ::tokio::time::sleep(POLL).await;
    }
}

/// Create the listener that forwards to `default_group` by its default action, and answer its
/// ARN.
async fn listener(router: &MultiServiceRouter, balancer: &str, default_group: &str) -> String {
    let mut form = action("CreateListener");
    form.push(p("LoadBalancerArn", balancer));
    form.push(p("Protocol", "HTTP"));
    form.push(p("Port", LISTENER_PORT));
    form.push(p("DefaultActions.member.1.Type", "forward"));
    form.push(p("DefaultActions.member.1.TargetGroupArn", default_group));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case setup: expected 200 from CreateListener, got {} body {}",
        reply.status, reply.body
    );
    reply
        .text("ListenerArn")
        .unwrap_or_else(|| panic!("case setup: no ListenerArn in {}", reply.body))
}

/// Add a `path-pattern` rule of `listener_arn`, at `priority`, that forwards to `group`, and
/// answer its ARN.
async fn rule(
    router: &MultiServiceRouter,
    listener_arn: &str,
    group: &str,
    priority: usize,
) -> String {
    let mut form = action("CreateRule");
    form.push(p("ListenerArn", listener_arn));
    form.push(p("Priority", &priority.to_string()));
    form.push(p("Conditions.member.1.Field", "path-pattern"));
    form.push(p("Conditions.member.1.Values.member.1", RULE_PATH));
    form.push(p("Actions.member.1.Type", "forward"));
    form.push(p("Actions.member.1.TargetGroupArn", group));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case setup: expected 200 from CreateRule, got {} body {}",
        reply.status, reply.body
    );
    let rules = members(&reply.body, "Rules");
    let created = rules
        .first()
        .unwrap_or_else(|| panic!("case setup: a create answers with its rule, got {}", reply.body));
    first_text(created, "RuleArn")
        .unwrap_or_else(|| panic!("case setup: no RuleArn in {}", reply.body))
}

/// Delete the rule or the listener `arn` names through the operation `name`.
async fn delete(router: &MultiServiceRouter, case: &str, name: &str, key: &str, arn: &str) {
    let mut form = action(name);
    form.push(p(key, arn));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from {name}, got {} body {}",
        reply.status, reply.body
    );
}

/// Every registration the target group `arn` holds, as a client reads it.
async fn health(router: &MultiServiceRouter, case: &str, arn: &str) -> Vec<Reported> {
    let mut form = action("DescribeTargetHealth");
    form.push(p("TargetGroupArn", arn));
    let reply = call(router, &form).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from DescribeTargetHealth, got {} body {}",
        reply.status, reply.body
    );
    let mut found: Vec<Reported> = members(&reply.body, "TargetHealthDescriptions")
        .iter()
        .map(|description| {
            // The health's own element, because the administrative override beside it carries
            // members of the same names.
            let block = health_block(description);
            Reported {
                id: first_text(description, "Id").unwrap_or_default(),
                port: first_text(description, "Port"),
                state: first_text(&block, "State").unwrap_or_default(),
                reason: first_text(&block, "Reason"),
                health_check_port: first_text(description, "HealthCheckPort"),
            }
        })
        .collect();
    found.sort_by(|left, right| left.id.cmp(&right.id));
    found
}

/// Assert that `arn` holds exactly `addresses` and that every one of them reads `state` right
/// now — and `reason` too, where the caller names one.
async fn reads_now(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
    addresses: &[&str],
    wanted: (&str, Option<&str>),
) {
    let (state, reason) = wanted;
    let found = health(router, case, arn).await;
    let ids: Vec<String> = found.iter().map(|report| report.id.clone()).collect();
    let mut expected: Vec<String> = addresses.iter().map(|id| (*id).to_string()).collect();
    expected.sort();
    assert_eq!(
        ids, expected,
        "case {case:?}: expected the group to hold {expected:?}, got {found:?}"
    );
    for report in &found {
        assert_eq!(
            report.state, state,
            "case {case:?}: expected {} to read {state}, got {report:?}",
            report.id
        );
        if let Some(reason) = reason {
            assert_eq!(
                report.reason.as_deref(),
                Some(reason),
                "case {case:?}: expected {} to read the reason {reason}, got {report:?}",
                report.id
            );
        }
    }
}

/// Look at `arn` until EVERY registration it holds reads `wanted`, and answer those
/// registrations beside every state reported on the way there — so a leg can assert what was
/// never reported.
///
/// Each look first places the instant the next check of every registration is owed at
/// ([`make_checks_due`]): a verdict is a RUN of the group's own checks, and those checks are
/// the clock's own pass to make, so what this waits for is the checks rather than a cadence
/// passing on this host.
async fn all_reaching(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    arn: &str,
    wanted: &str,
) -> (Vec<Reported>, Vec<String>) {
    let deadline = Instant::now() + DEADLINE;
    let mut seen: Vec<String> = Vec::new();
    loop {
        make_checks_due(engine);
        let found = health(router, case, arn).await;
        for report in &found {
            if !seen.contains(&report.state) {
                seen.push(report.state.clone());
            }
        }
        let settled =
            !found.is_empty() && found.iter().all(|report| report.state == wanted);
        if settled || Instant::now() >= deadline {
            assert!(
                settled,
                "case {case:?}: expected every registration to read {wanted}, got {found:?} \
                 (states seen: {seen:?})"
            );
            return (found, seen);
        }
        ::tokio::time::sleep(POLL).await;
    }
}

/// Assert the verdict `found` carries is the one an unanswered check decides: the state, the
/// reason held to the pair AWS words that condition with, and the two ports a description of
/// such a registration carries.
fn is_an_unanswered_verdict(case: &str, found: &[Reported], seen: &[String]) {
    for report in found {
        assert_eq!(
            report.state, UNHEALTHY,
            "case {case:?}: expected {} to read {UNHEALTHY}, got {report:?}",
            report.id
        );
        let reason = report.reason.clone().unwrap_or_default();
        assert!(
            UNANSWERED_REASONS.contains(&reason.as_str()),
            "case {case:?}: expected {} to be reported under one of {UNANSWERED_REASONS:?}, \
             got {report:?}",
            report.id
        );
        assert_eq!(
            (
                report.port.as_deref(),
                report.health_check_port.as_deref()
            ),
            (Some(TARGET_PORT), Some(TARGET_PORT)),
            "case {case:?}: expected {} on port {TARGET_PORT} checked on {TARGET_PORT}, got \
             {report:?}",
            report.id
        );
    }
    // Nothing answers a check of an address no interface holds, from the first check on, so the
    // only state such a registration can pass through on the way to its verdict is `initial`.
    assert!(
        seen.iter().all(|state| state == INITIAL || state == UNHEALTHY),
        "case {case:?}: a registration whose checks nothing answers must never be reported \
         healthy, got the states {seen:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ip_target_health_tracks_the_groups_wiring_and_the_findings_of_its_own_checks() {
    let (router, engine) = emulator_with_ec2_engine();
    let (vpc, subnets) = seed_network(&router).await;

    let mut arns: Vec<String> = Vec::new();
    for row in &ROWS {
        let arn = target_group(&router, row, &vpc).await;
        register(&router, row, &arn).await;
        arns.push(arn);
    }
    // Which group each kind of wiring is about, read off the rows themselves — so what a leg
    // asserts follows from the wiring the row declares rather than from its position.
    let wired_by = |wiring: Option<Wiring>| -> Vec<(&Row, &String)> {
        ROWS.iter()
            .zip(&arns)
            .filter(|(row, _)| row.wiring == wiring)
            .collect()
    };
    let by_default_action = wired_by(Some(Wiring::DefaultAction));
    let by_rule = wired_by(Some(Wiring::Rule));
    let unrouted = wired_by(None);
    assert_eq!(
        (by_default_action.len(), by_rule.len(), unrouted.len()),
        (1, 1, 1),
        "case setup: one group per kind of wiring, got {:?}",
        ROWS.iter().map(|row| row.wiring).collect::<Vec<_>>()
    );

    // LEG 1: nothing forwards to any of the groups yet, so nothing is checking their
    // registrations at all.
    for (row, arn) in ROWS.iter().zip(&arns) {
        reads_now(
            &router,
            row.case,
            arn,
            row.addresses,
            (UNUSED, Some(NOT_IN_USE)),
        )
        .await;
    }

    // The wiring: one internal load balancer, a listener whose default action forwards to the
    // group that declares that wiring, and a rule of that listener per group declaring the
    // other. The twin is named by neither.
    let balancer = load_balancer(&router, "ipwire-alb", &subnets).await;
    active(&router, &balancer).await;
    let listener_arn = listener(&router, &balancer, by_default_action[0].1).await;
    let mut rules: Vec<(&Row, &String, String)> = Vec::new();
    for (index, (row, arn)) in by_rule.iter().enumerate() {
        let arn_of_rule = rule(&router, &listener_arn, arn, 10 + index).await;
        rules.push((*row, *arn, arn_of_rule));
    }

    // LEG 2: every routed group reaches the verdict its own checks decide — no interface of the
    // account holds these addresses, so every check of them is answered by nothing — while the
    // group nothing forwards to reads `unused` at the same instant.
    for (row, arn) in by_default_action.iter().chain(by_rule.iter()) {
        let (found, seen) = all_reaching(&router, &engine, row.case, arn, UNHEALTHY).await;
        is_an_unanswered_verdict(row.case, &found, &seen);
        for (twin_row, twin) in &unrouted {
            reads_now(
                &router,
                twin_row.case,
                twin,
                twin_row.addresses,
                (UNUSED, Some(NOT_IN_USE)),
            )
            .await;
        }
    }

    // LEG 3: each rule goes away, and with it the only action forwarding to the group it named —
    // whose registrations read `unused` again, verdict or no verdict, while the group the
    // listener's own default action still forwards to keeps the verdict ITS checks reached.
    for (row, arn, arn_of_rule) in &rules {
        delete(&router, row.case, "DeleteRule", "RuleArn", arn_of_rule).await;
        reads_now(
            &router,
            row.case,
            arn,
            row.addresses,
            (UNUSED, Some(NOT_IN_USE)),
        )
        .await;
    }
    for (row, arn) in &by_default_action {
        reads_now(&router, row.case, arn, row.addresses, (UNHEALTHY, None)).await;
    }

    // LEG 4: and a rule forwarding there again puts those same registrations back under the
    // checks, which find what they found before — so `unused` is no more latched than the
    // verdict was.
    let mut rebuilt: Vec<String> = Vec::new();
    for (index, (row, arn, _)) in rules.iter().enumerate() {
        rebuilt.push(rule(&router, &listener_arn, arn, 20 + index).await);
        let (found, seen) = all_reaching(&router, &engine, row.case, arn, UNHEALTHY).await;
        is_an_unanswered_verdict(row.case, &found, &seen);
    }

    // LEG 5: the listener goes away, taking its default action and its rules with it, so
    // nothing of the load balancer forwards anywhere — and every group reads `unused`.
    delete(
        &router,
        by_default_action[0].0.case,
        "DeleteListener",
        "ListenerArn",
        &listener_arn,
    )
    .await;
    for (row, arn) in ROWS.iter().zip(&arns) {
        reads_now(
            &router,
            row.case,
            arn,
            row.addresses,
            (UNUSED, Some(NOT_IN_USE)),
        )
        .await;
    }
    // The rules the listener took with it are gone too, which is why the leg above could read
    // the groups they routed as groups nothing forwards to.
    for arn_of_rule in &rebuilt {
        let mut form = action("DescribeRules");
        form.push(p("RuleArns.member.1", arn_of_rule));
        let described = call(&router, &form).await;
        assert_ne!(
            described.status, 200,
            "case setup: a rule that went with its listener cannot be read back with 200, got {}",
            described.body
        );
    }
}
