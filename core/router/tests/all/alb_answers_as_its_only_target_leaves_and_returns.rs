// SPDX-License-Identifier: CC0-1.0

//! What an Application Load Balancer answers as the ONE registration of the target group its
//! listener forwards to moves through the conditions a client can put it in — registered,
//! failing its checks, deregistered, registered again and passing them — in the account's
//! AMBIENT network, with a standalone Amazon ECS task the client registered by address itself.
//!
//! RULE: **a `forward` answers from the registrations the target group HOLDS at the moment of the
//! request: it sends the request to one the load balancer may send requests to where the group
//! holds such a target, across the ones whose checks have not found them serviceable where it
//! holds none — so the client is answered by the target's own server whether the checks have
//! reached no verdict about it yet or have found it `unhealthy` (the load balancer fails open) —
//! and only a group with NO target to send the request to at all earns the load balancer's own
//! `503`, which a group whose only registration is leaving it has as surely as one nothing was
//! ever registered with.**
//!
//! The grounds. `TargetHealth$State` names the states a registration is reported in and
//! `TargetHealth$Reason` the reason each carries, "`Target.ResponseCodeMismatch` - The health
//! checks did not return an expected HTTP code"
//! (`smithy_query(query="shape",shape="TargetHealthReasonEnum")`); `HealthCheckPath` is "[HTTP/HTTPS
//! health checks] The destination for health checks on the targets" and `Matcher` "the HTTP or
//! gRPC codes to use when checking for a successful response from a target"; `DeregisterTargets`
//! "deregisters the specified targets from the specified target group … the load balancer stops
//! sending requests to targets that are deregistering"; and the target-group health-check
//! documentation states both the fail-open and the `503` a load balancer with no target to route
//! to answers.
//!
//! Why it is pinned here, beside the two suites that already measure the fail-open rule
//! ([`crate::alb_fails_open_to_its_unhealthy_ecs_target`], a service's task on a router a test
//! assembles, and [`crate::alb_fail_open_for_a_standalone_logged_task`], a standalone task on the
//! started binary): neither takes the group through the REGISTRATION lifecycle. Both reach the
//! load balancer's own `503` by pointing the listener at a second group that never held a
//! registration, and both return the target to `healthy` without it ever having left the group.
//! The rows below put the SAME group in each condition in turn — emptied by deregistering its only
//! registration, and filled again by registering that address back — so the answer is read against
//! what the group holds rather than against which group the listener names. And the network is the
//! AMBIENT one the account has had since it existed (its default VPC, that VPC's own subnets and
//! the path off it), rather than one the suite creates, because that is the network a client that
//! configures nothing runs in.
//!
//! Three crates have to agree for the rule to hold, which is why this suite lives beside the
//! router: Amazon ECS places the task, runs its container and records the server it started at the
//! task's own address, Amazon EC2 owns the ambient network and the security-group rule that lets a
//! check arrive, and Elastic Load Balancing v2 checks the registration, reports its health and
//! answers the client. Every fact is created through the owning service's own API and read back
//! through one, and every wait polls the CONDITION rather than a fixed time.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The fixtures for "an Application Load Balancer in front of an `awsvpc` Amazon ECS task": the
// emulator carrying the three services over one engine, the two wire senders, the health reader
// and the two clients that ask the address the load balancer published.
use crate::ecs_alb_serves_its_awsvpc_tasks_container::{
    dialled, ecs_ok, elbv2, emulator, get, reported_health,
};
// The ONE percent-encoder and element readers this test crate keeps for query-wire suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{element, elements, form_encode, items_of};

/// The region every request below is signed for, and the API version an ec2Query request carries.
const REGION: &str = "us-east-1";
const EC2_API_VERSION: &str = "2016-11-15";

/// The status every control-plane call of the setup must answer.
const OK: u16 = 200;

/// The cluster the task is placed in, the family its revision is registered under and the
/// container of that revision.
const CLUSTER: &str = "leaveandreturn";
const FAMILY: &str = "leaveandreturnfamily";
const CONTAINER: &str = "app";

/// The image the container runs, and the directory its program serves.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:latest";
const SERVED_DIRECTORY: &str = "/www";

/// The port the server the container starts listens on: the `containerPort` the revision declares,
/// the port the registration receives traffic on and the target group's own.
const CONTAINER_PORT: i64 = 80;

/// The marker the container's document carries, so a body anything else produced fails an
/// assertion.
const MARKER: &str = "LEAVE-AND-RETURN-BODY";

/// The names the two target groups and the load balancer take.
const SERVING_GROUP: &str = "leaveandreturn-tg";
const UNUSED_GROUP: &str = "leaveandreturn-empty";
const LOAD_BALANCER: &str = "leaveandreturn-lb";

/// The path the container serves a document at, and the path the group's health check is pointed
/// at first — one the container holds nothing at.
const SERVED_PATH: &str = "/";
const MISSING_PATH: &str = "/sim2real-no-such-path";

/// The statuses a client is answered with: the target's own for the document it holds, and the
/// load balancer's own for a group it has no target to send the request to.
const SERVED_STATUS: u16 = 200;
const NO_TARGET_STATUS: u16 = 503;

/// The status a static server answers a path its document root holds nothing at, which is what the
/// health check's first destination earns.
const NOT_FOUND_STATUS: u16 = 404;

/// `Task$lastStatus` of a task whose containers have started.
const RUNNING: &str = "RUNNING";

/// The `TargetHealth$State` values this suite reads back and the reason an answer the group's
/// matcher rejects carries — spelled out here rather than imported, so a wrong constant in the
/// implementation cannot make this suite pass.
const HEALTHY: &str = "healthy";
const UNHEALTHY: &str = "unhealthy";
const DRAINING: &str = "draining";
const RESPONSE_CODE_MISMATCH: &str = "Target.ResponseCodeMismatch";

/// How long a clock-owed move — the task's start, the verdict the group's checks reach, the drain a
/// deregistration begins — is waited for, and how often it is looked for again. Generous on
/// purpose: the deadline is only the backstop that turns something nothing will ever satisfy into a
/// readable failure instead of a hang.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(50);

/// How many answers in a row the published address must give before a row takes one as THE answer:
/// a single read could land between two health checks, a run cannot.
const AGREEING_ANSWERS: usize = 3;

/// One row: the condition the forwarded target group is put in, and what a client asking the
/// address the load balancer published for the served path must then be answered with.
///
/// The rows are applied IN ORDER, because the rule is about what the group holds at the moment of
/// the request and each row moves the one registration on: the conditions are the registration's
/// own lifecycle.
struct Row {
    case: &'static str,
    condition: Condition,
    status: u16,
    /// Whether the answer must carry the container's own document.
    marker: bool,
}

/// The conditions the group the listener forwards to is put in.
enum Condition {
    /// The address is registered and no check of it has reached a verdict yet.
    JustRegistered,
    /// Its checks have found it `unhealthy`, the path they ask for being one the container holds
    /// nothing at.
    FailingItsChecks,
    /// That one registration is deregistered, so the group is losing the only target it had.
    OnlyTargetDeregistered,
    /// The address is registered back and the check is pointed at the path the container serves,
    /// so the checks find it `healthy`.
    RegisteredBackAndRepaired,
    /// The listener is pointed at a group nothing was ever registered with.
    GroupWithNoRegistration,
}

/// The rows, spanning what the rule generalises over: the two conditions a group holds a target the
/// load balancer has no verdict for (no check decided yet, and the checks' `unhealthy` verdict),
/// the two ways a group has no target to send the request to (its only registration leaving it, and
/// a group nothing registered anything with), and the registration restored to service.
const ROWS: [Row; 5] = [
    Row {
        case: "the only registration, before any check of it has reached a verdict",
        condition: Condition::JustRegistered,
        status: SERVED_STATUS,
        marker: true,
    },
    Row {
        case: "the only registration, found unhealthy by checks of a path it holds nothing at",
        condition: Condition::FailingItsChecks,
        status: SERVED_STATUS,
        marker: true,
    },
    Row {
        case: "the only registration deregistered, so the group is losing it",
        condition: Condition::OnlyTargetDeregistered,
        status: NO_TARGET_STATUS,
        marker: false,
    },
    Row {
        case: "the address registered back, with the check pointed at the path it serves",
        condition: Condition::RegisteredBackAndRepaired,
        status: SERVED_STATUS,
        marker: true,
    },
    Row {
        case: "a target group nothing was ever registered with",
        condition: Condition::GroupWithNoRegistration,
        status: NO_TARGET_STATUS,
        marker: false,
    },
];

/// Drive one ec2Query action that must succeed, and answer its body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://ec2.{REGION}.amazonaws.com/"))
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, OK,
        "setup: EC2 {action} must succeed, got {status} with body {answered}"
    );
    answered
}

/// The AMBIENT network this suite runs in: the account's own default VPC, two of that VPC's
/// subnets, the load balancer's security group and the group the task is placed in.
struct Network {
    vpc: String,
    subnets: Vec<String>,
    load_balancer_group: String,
    task_group: String,
}

/// Read that network out of Amazon EC2 — the VPC the account has had since it existed and the
/// subnets of it — and authorize the two rules this suite needs: the load balancer open on the
/// container's port to any client, and the task's group open on it to the load balancer's group.
async fn ambient_network(router: &MultiServiceRouter) -> Network {
    let described = ec2(
        router,
        "DescribeVpcs",
        &[("Filter.1.Name", "isDefault"), ("Filter.1.Value.1", "true")],
    )
    .await;
    let vpc = element(&described, "vpcId");
    let held = ec2(
        router,
        "DescribeSubnets",
        &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", vpc.as_str())],
    )
    .await;
    let subnets: Vec<String> = items_of(&held)
        .into_iter()
        .filter_map(|item| crate::query_wire::opt_element(item, "subnetId"))
        .collect();
    assert!(
        subnets.len() >= 2,
        "setup: the account's default VPC {vpc:?} must come with a subnet in each zone, got \
         {subnets:?} out of {held}"
    );
    let group = |name: &'static str, description: &'static str| {
        let vpc = vpc.clone();
        async move {
            element(
                &ec2(
                    router,
                    "CreateSecurityGroup",
                    &[
                        ("GroupName", name),
                        ("GroupDescription", description),
                        ("VpcId", vpc.as_str()),
                    ],
                )
                .await,
                "groupId",
            )
        }
    };
    let load_balancer_group = group("leaveandreturn-alb", "the load balancers own group").await;
    let task_group = group("leaveandreturn-tasks", "the group the task is placed in").await;
    let port = CONTAINER_PORT.to_string();
    ec2(
        router,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", load_balancer_group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", port.as_str()),
            ("IpPermissions.1.ToPort", port.as_str()),
            ("IpPermissions.1.IpRanges.1.CidrIp", "0.0.0.0/0"),
        ],
    )
    .await;
    ec2(
        router,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", task_group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", port.as_str()),
            ("IpPermissions.1.ToPort", port.as_str()),
            (
                "IpPermissions.1.Groups.1.GroupId",
                load_balancer_group.as_str(),
            ),
        ],
    )
    .await;
    Network {
        vpc,
        subnets,
        load_balancer_group,
        task_group,
    }
}

/// The program the container runs: it writes the document the load balancer will serve and then
/// runs the image's own server in the FOREGROUND, so the container goes on serving until something
/// stops it.
fn program() -> String {
    format!(
        "mkdir -p {SERVED_DIRECTORY} && echo {MARKER} > {SERVED_DIRECTORY}/index.html && \
         exec httpd -f -v -p {CONTAINER_PORT} -h {SERVED_DIRECTORY}"
    )
}

/// Register the `awsvpc`, Fargate-compatible revision that program runs under, and answer its ARN.
async fn register_revision(router: &MultiServiceRouter) -> String {
    let registered = ecs_ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "memory": 128,
                "portMappings": [{ "containerPort": CONTAINER_PORT, "protocol": "tcp" }],
                "command": ["/bin/sh", "-c", program()],
            }],
        }),
    )
    .await;
    registered["taskDefinition"]["taskDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("the registration must answer an ARN, got {registered}"))
        .to_string()
}

/// `RunTask` one standalone Fargate task of `revision` into the network's first subnet, and answer
/// the ARN of the task it placed.
async fn run_task(router: &MultiServiceRouter, network: &Network, revision: &str) -> String {
    let placed = ecs_ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": revision,
            "launchType": "FARGATE",
            "count": 1,
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": [network.subnets[0]],
                    "securityGroups": [network.task_group],
                    "assignPublicIp": "ENABLED",
                }
            },
        }),
    )
    .await;
    placed["tasks"][0]["taskArn"]
        .as_str()
        .unwrap_or_else(|| panic!("expected RunTask to place one task, got {placed}"))
        .to_string()
}

/// Look at `task` until it reports `RUNNING` carrying the private address of the interface it was
/// allocated, and answer that address — the address an `awsvpc` task is reached at, and so the one
/// its registration names.
async fn address_of_running(router: &MultiServiceRouter, task: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = ecs_ok(
            router,
            "DescribeTasks",
            json!({ "cluster": CLUSTER, "tasks": [task] }),
        )
        .await;
        let reported = &described["tasks"][0];
        let address = private_address(reported);
        if reported["lastStatus"].as_str() == Some(RUNNING) {
            if let Some(address) = address {
                return address;
            }
        }
        assert!(
            Instant::now() < deadline,
            "setup: expected the task {RUNNING} with the address of its own interface, last read \
             was {described}"
        );
        ::tokio::time::sleep(POLL).await;
    }
}

/// The private address the task's own network interface was allocated, as its attachment reports
/// it.
fn private_address(reported: &Value) -> Option<String> {
    reported["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|attachment| attachment["details"].as_array().into_iter().flatten())
        .find(|detail| detail["name"].as_str() == Some("privateIPv4Address"))
        .and_then(|detail| detail["value"].as_str())
        .map(str::to_string)
}

/// The request HEADERS a stock HTTP client sends with a plain `GET`, which a client handed the
/// published address sends and no suite of this crate sends yet: a product token, the encodings it
/// would accept, what it accepts, and the connection it means to keep for its next read.
///
/// A row reads the published address with them as well as without, because an answer is the load
/// balancer's configuration only if it does not turn on what the client wrote in its head: a plane
/// that leaves one of these unanswered leaves the client waiting rather than answering it.
const STOCK_CLIENT_HEADERS: [(&str, &str); 4] = [
    ("user-agent", "python-requests/2.32.3"),
    ("accept-encoding", "gzip, deflate"),
    ("accept", "*/*"),
    ("connection", "keep-alive"),
];

/// How long ONE read of the published address may take before it counts as unanswered. Generous
/// on purpose, and bounded only so that a plane that never answers fails the row with the case it
/// was in rather than hanging the suite.
const ANSWER_WITHIN: Duration = Duration::from_secs(30);

/// Ask the published address for the served path with `headers`, and answer the status and body —
/// or fail the row when nothing answers within [`ANSWER_WITHIN`].
async fn asked_with(
    router: &MultiServiceRouter,
    case: &str,
    published: &str,
    headers: &[(&str, &str)],
) -> (u16, String) {
    let mut request = http::Request::builder()
        .method("GET")
        .uri(format!("http://{published}{SERVED_PATH}"))
        .header("host", published);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(Bytes::new())
        .expect("a well-formed data-plane request");
    let answered = ::tokio::time::timeout(ANSWER_WITHIN, router.dispatch(request))
        .await
        .unwrap_or_else(|_| {
            panic!(
                "case {case:?}: nothing answered http://{published}{SERVED_PATH} with \
                 {headers:?} within {ANSWER_WITHIN:?}"
            )
        });
    (
        answered.status().as_u16(),
        String::from_utf8_lossy(answered.body()).to_string(),
    )
}

/// Create the `ip` target group `name` whose health check requests `path`, and which carries no
/// cadence and no thresholds of its own — the shape a client that configures nothing has.
async fn target_group(router: &MultiServiceRouter, vpc: &str, name: &str, path: &str) -> String {
    let created = elbv2(
        router,
        "CreateTargetGroup",
        &[
            ("Name", name),
            ("Protocol", "HTTP"),
            ("Port", &CONTAINER_PORT.to_string()),
            ("TargetType", "ip"),
            ("VpcId", vpc),
            ("HealthCheckProtocol", "HTTP"),
            ("HealthCheckPath", path),
        ],
    )
    .await;
    element(&created, "TargetGroupArn")
}

/// Register `address` on the container's port with `group`.
async fn register(router: &MultiServiceRouter, group: &str, address: &str) {
    elbv2(
        router,
        "RegisterTargets",
        &[
            ("TargetGroupArn", group),
            ("Targets.member.1.Id", address),
            ("Targets.member.1.Port", &CONTAINER_PORT.to_string()),
        ],
    )
    .await;
}

/// Look at `group` until its one registration reports `state` — and, where one is given, that
/// reason — and answer that registration's reason and description.
async fn reaching(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    state: &str,
    reason: Option<&str>,
) -> (String, String) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = reported_health(router, group).await;
        let settled = reported.len() == 1
            && reported[0].state == state
            && reason.is_none_or(|reason| reported[0].reason == reason);
        if settled {
            return (reported[0].reason.clone(), reported[0].description.clone());
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected one registration reported {state} {reason:?}, got {reported:?}"
        );
        ::tokio::time::sleep(POLL).await;
    }
}

/// Look at the load balancer until it reports `State.Code` `active`, which is when its listener
/// serves traffic on the address it published.
async fn active(router: &MultiServiceRouter) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = elbv2(
            router,
            "DescribeLoadBalancers",
            &[("Names.member.1", LOAD_BALANCER)],
        )
        .await;
        if elements(&body, "Code").iter().any(|code| code == "active") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: expected the load balancer to reach active, last answer {body}"
        );
        ::tokio::time::sleep(POLL).await;
    }
}

/// Assert the address the load balancer published answers the served path with `status` — carrying
/// the container's own document where the row says it must, and no document of it where it must not
/// — on [`AGREEING_ANSWERS`] reads IN A ROW, looked for again until it does.
///
/// A run is what makes an answer the load balancer's configuration rather than one lucky read: a
/// plane that only failed open between two checks would answer something else in between.
async fn answers_in_a_row(router: &MultiServiceRouter, row: &Row, published: &str) {
    let case = row.case;
    let marked = match row.marker {
        true => "",
        false => "not ",
    };
    let deadline = Instant::now() + DEADLINE;
    let mut agreeing = 0usize;
    let mut last = (0u16, String::new());
    while agreeing < AGREEING_ANSWERS {
        let answered = get(router, published, SERVED_PATH).await;
        last = (answered.status, answered.body);
        let carries = last.1.contains(MARKER) == row.marker;
        agreeing = match last.0 == row.status && carries {
            true => agreeing + 1,
            false => 0,
        };
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {AGREEING_ANSWERS} answers in a row of HTTP {} \
             {marked}carrying {MARKER:?} at {published}{SERVED_PATH}, got {agreeing} and then \
             {last:?}",
            row.status
        );
        if agreeing < AGREEING_ANSWERS {
            ::tokio::time::sleep(POLL).await;
        }
    }
    assert_eq!(
        last.0, row.status,
        "case {case:?}: the run must end on the answer it agreed on, got {last:?}"
    );
    // And the same answer for a client that writes the head a stock HTTP client writes, which is
    // what the client handed this address sends.
    let (status, body) = asked_with(router, case, published, &STOCK_CLIENT_HEADERS).await;
    assert_eq!(
        (status, body.contains(MARKER)),
        (row.status, row.marker),
        "case {case:?}: expected HTTP {} {marked}carrying {MARKER:?} for a client writing \
         {STOCK_CLIENT_HEADERS:?}, got {status} with body {body:?}",
        row.status
    );
    // And over a REAL connection to that same address, which is what a client handed it dials.
    let off_the_socket = dialled(case, published, SERVED_PATH).await;
    assert_eq!(
        off_the_socket.status, row.status,
        "case {case:?}: expected HTTP {} on the published address {published}, got {} with body \
         {:?}",
        row.status, off_the_socket.status, off_the_socket.body
    );
    assert_eq!(
        off_the_socket.body.contains(MARKER),
        row.marker,
        "case {case:?}: expected the answer on the published address {marked}to carry \
         {MARKER:?}, got {:?}",
        off_the_socket.body
    );
}

/// RULE: the load balancer answers from what the forwarded target group holds — the target's own
/// response while the group's only registration is one no check has cleared, the load balancer's
/// own 503 once the group has no target to send the request to, and the target's own response again
/// once that registration is back and its checks pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_alb_answers_from_what_its_target_group_holds_as_its_only_target_leaves_and_returns() {
    let router = emulator();
    let network = ambient_network(&router).await;
    let vpc = network.vpc.clone();
    ecs_ok(&router, "CreateCluster", json!({ "clusterName": CLUSTER })).await;
    let revision = register_revision(&router).await;
    let task = run_task(&router, &network, &revision).await;
    let address = address_of_running(&router, &task).await;

    // The front door: the group's health check pointed at a path the container holds nothing at,
    // the load balancer on the ambient network's own subnets, and the listener that forwards to
    // that group.
    let serving = target_group(&router, &vpc, SERVING_GROUP, MISSING_PATH).await;
    let balanced = elbv2(
        &router,
        "CreateLoadBalancer",
        &[
            ("Name", LOAD_BALANCER),
            ("Type", "application"),
            ("Scheme", "internet-facing"),
            ("Subnets.member.1", network.subnets[0].as_str()),
            ("Subnets.member.2", network.subnets[1].as_str()),
            (
                "SecurityGroups.member.1",
                network.load_balancer_group.as_str(),
            ),
        ],
    )
    .await;
    let published = element(&balanced, "DNSName");
    let created = elbv2(
        &router,
        "CreateListener",
        &[
            (
                "LoadBalancerArn",
                element(&balanced, "LoadBalancerArn").as_str(),
            ),
            ("Protocol", "HTTP"),
            ("Port", "80"),
            ("DefaultActions.member.1.Type", "forward"),
            ("DefaultActions.member.1.TargetGroupArn", serving.as_str()),
        ],
    )
    .await;
    let listener = element(&created, "ListenerArn");
    active(&router).await;

    for row in &ROWS {
        match row.condition {
            Condition::JustRegistered => {
                register(&router, &serving, &address).await;
            }
            Condition::FailingItsChecks => {
                let (reason, description) =
                    reaching(&router, row.case, &serving, UNHEALTHY, Some(RESPONSE_CODE_MISMATCH))
                        .await;
                assert_eq!(
                    (reason.as_str(), description.as_str()),
                    (
                        RESPONSE_CODE_MISMATCH,
                        format!("Health checks failed with these codes: [{NOT_FOUND_STATUS}]")
                            .as_str()
                    ),
                    "case {:?}: the verdict must be described by the status the checks got back",
                    row.case
                );
            }
            Condition::OnlyTargetDeregistered => {
                elbv2(
                    &router,
                    "DeregisterTargets",
                    &[
                        ("TargetGroupArn", serving.as_str()),
                        ("Targets.member.1.Id", address.as_str()),
                        ("Targets.member.1.Port", &CONTAINER_PORT.to_string()),
                    ],
                )
                .await;
                reaching(&router, row.case, &serving, DRAINING, None).await;
            }
            Condition::RegisteredBackAndRepaired => {
                elbv2(
                    &router,
                    "ModifyTargetGroup",
                    &[
                        ("TargetGroupArn", serving.as_str()),
                        ("HealthCheckPath", SERVED_PATH),
                    ],
                )
                .await;
                register(&router, &serving, &address).await;
                let (reason, description) =
                    reaching(&router, row.case, &serving, HEALTHY, None).await;
                assert_eq!(
                    (reason.as_str(), description.as_str()),
                    ("", ""),
                    "case {:?}: a healthy registration carries no reason and no description",
                    row.case
                );
            }
            Condition::GroupWithNoRegistration => {
                let unused = target_group(&router, &vpc, UNUSED_GROUP, SERVED_PATH).await;
                elbv2(
                    &router,
                    "ModifyListener",
                    &[
                        ("ListenerArn", listener.as_str()),
                        ("DefaultActions.member.1.Type", "forward"),
                        ("DefaultActions.member.1.TargetGroupArn", unused.as_str()),
                    ],
                )
                .await;
                assert!(
                    reported_health(&router, &unused).await.is_empty(),
                    "case {:?}: the group this listener now names holds no registration",
                    row.case
                );
            }
        }
        answers_in_a_row(&router, row, &published).await;
    }
}
