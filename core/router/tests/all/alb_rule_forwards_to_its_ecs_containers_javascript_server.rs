// SPDX-License-Identifier: CC0-1.0

//! A listener rule's `forward` to the `ip` target an Amazon ECS task occupies is answered by the
//! JavaScript server that task's CONTAINER runs.
//!
//! RULE: **a container whose `command` runs a JavaScript program RUNS it, and the server that
//! program registers is what the task's address answers with — so once the target group reports
//! that registration `healthy`, a request a rule's `forward` action sends there is answered with
//! the status, the media type and the bytes the program's OWN handler produced, including a 5xx
//! the program itself answers a route with. A status the LOAD BALANCER generates — its
//! `fixed-response`, or the `502` it answers for a target it could not establish a connection to
//! — is never the answer for such a target.**
//!
//! The grounds. `ContainerDefinition$command` is "the command that's passed to the container", and
//! a command naming a JavaScript runtime over a program (the source its `--eval` option carries,
//! or the module it names) runs that program; `LoadBalancer$targetGroupArn` binds a service's
//! tasks into a target group and "tasks that use the `awsvpc` network mode are associated with an
//! elastic network interface", so the registration is the task's own address;
//! `TargetDescription$Port` is "the port on which the target is listening", where what is
//! listening is what that program bound; `TargetGroup$HealthCheckPath` is "the destination for
//! health checks on the targets" and `Matcher` the codes that count as success, so a program
//! answering that path inside the matcher is what makes the registration `healthy`; and a
//! `forward` action names the target group a matching request is sent to, while the listener's
//! own `fixed-response` default answers a request no rule matched.
//!
//! Three crates have to agree for that to hold, which is why this suite lives here: Amazon ECS
//! runs the container's program and records the server it listens with at its task's own address,
//! Amazon EC2 owns the network and the security-group rule that lets the load balancer reach it,
//! and Elastic Load Balancing v2 holds the rule, the registration and the answer the client
//! gets. Everything is driven through the real operations on ONE shared engine, through the
//! helpers the suite that owns this topology already keeps
//! ([`crate::ecs_alb_serves_its_awsvpc_tasks_container`]), so this suite holds no second copy of
//! them.
//!
//! The rows of the first test differ along what the rule generalises over: the METHOD the
//! program's handler branches on, the PATH it routes (one answered with a document and a media
//! type, one answered a status and a JSON document of its own, one it has no route for — the
//! TARGET's own 5xx), and a request carrying no header for the rule to match, which the LISTENER
//! answers itself. The second test varies the health-check PATH: a group checking a path the same
//! program answers outside the matcher settles its registration `unhealthy` with the model's own
//! reason, so the checks and the data path read one program one way.
//!
//! Every clock-owed move — the task's start, the registration it owes, the health its checks
//! determine — is POLLED for until it holds, never slept for, and each deadline is generous: a
//! row asserts that the move HAPPENS, not how fast this host runs.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The ONE element readers this test crate keeps for awsQuery suites (`all/query_wire.rs`).
use crate::query_wire::element;
// The topology this suite measures is that suite's: its own header invites a suite standing it up
// for another rule to call these rather than keeping a second copy of them.
use crate::ecs_alb_serves_its_awsvpc_tasks_container::{
    create_service, ecs_ok, elbv2, emulator, healthy_target, register_revision, reported_health,
    seed_network, Network, CLUSTER, HEALTHY,
};

/// The names this suite's resources take: each test drives an engine of its own, and distinct
/// names keep a failure's message unambiguous.
const FAMILY: &str = "jsservedfamily";
const GROUP_NAME: &str = "jsserved-group";
const LOAD_BALANCER_NAME: &str = "jsserved-lb";
const SERVICE_NAME: &str = "jsservedsvc";
const CHECKED_FAMILY: &str = "jscheckedfamily";
const CHECKED_GROUP_NAME: &str = "jschecked-group";
const CHECKED_LOAD_BALANCER_NAME: &str = "jschecked-lb";
const CHECKED_SERVICE_NAME: &str = "jscheckedsvc";

/// The port the container's program binds, which is the `containerPort` the revision declares,
/// the port the binding names and the target group's own.
const PORT: i64 = 8080;

/// The header the rule conditions on, and the value one run of this suite sends in it — the shape
/// a client that wants only its own requests routed uses.
const RUN_HEADER: &str = "X-Suite-Run";
const RUN_TOKEN: &str = "jsserved-run";

/// The path the group's health check asks for in the first test, and the one it asks for in the
/// second — a path the same program answers OUTSIDE the matcher.
const HEALTH_PATH: &str = "/health";
const CHECKED_PATH: &str = "/jobs";

/// The `HealthCheckIntervalSeconds` every group below is created with: the shortest the member
/// admits ("the range is 5-300"), so a suite waiting for a verdict waits the least the
/// configuration allows.
const HEALTH_CHECK_INTERVAL_SECONDS: &str = "5";

/// The status the listener answers a request no rule matched with, as its `fixed-response`
/// default action is configured — the LOAD BALANCER's own answer.
const FIXED_RESPONSE_STATUS: u16 = 404;

/// The status the load balancer answers for a target it could not establish a connection to,
/// which no row of a program that IS listening may be answered with.
const TARGET_UNREACHABLE: u16 = 502;

/// The reason the model words a registration whose answer the group's `Matcher` does not accept
/// with: "`Target.ResponseCodeMismatch` - The health checks did not return an expected HTTP code".
const RESPONSE_CODE_MISMATCH: &str = "Target.ResponseCodeMismatch";

/// The state such a registration settles at.
const UNHEALTHY: &str = "unhealthy";

/// How long the second test waits for the checks to settle a verdict, and how often it looks
/// again. Generous on purpose: the deadline is here so a failure is a failure rather than a hang.
const DEADLINE: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(200);

/// The PROGRAM the container runs: a server answering one path with a document and a media type,
/// one POST route with a status and a JSON document of its own, and its own 5xx for every other
/// route.
///
/// Carried literally, because a container's `command` is text the revision holds.
const PROGRAM: &str = r#"
const http = require('http');
http.createServer((request, response) => {
    if (request.url === '/health') {
        response.writeHead(200, { 'Content-Type': 'text/plain' });
        response.end('ok');
    } else if (request.method === 'POST' && request.url === '/jobs') {
        response.writeHead(202, { 'Content-Type': 'application/json' });
        response.end(JSON.stringify({ queued: true }));
    } else {
        response.writeHead(500, { 'Content-Type': 'text/plain' });
        response.end('no route');
    }
}).listen(8080, () => console.log('listening on 8080'));
"#;

/// One request this suite sends to the address the load balancer published, and what the rule
/// says the client is answered with.
struct Row {
    case: &'static str,
    method: &'static str,
    path: &'static str,
    /// Whether the request carries the header the rule conditions on.
    routed: bool,
    status: u16,
    body: &'static str,
}

/// The requests, in the order they are made.
const ROWS: &[Row] = &[
    Row {
        case: "the path the program answers with a document and a media type",
        method: "GET",
        path: HEALTH_PATH,
        routed: true,
        status: 200,
        body: "ok",
    },
    Row {
        case: "the route it answers a status and a JSON document of its own",
        method: "POST",
        path: CHECKED_PATH,
        routed: true,
        status: 202,
        body: "{\"queued\":true}",
    },
    Row {
        case: "the same path with the method the program does not branch to: its own 5xx",
        method: "GET",
        path: CHECKED_PATH,
        routed: true,
        status: 500,
        body: "no route",
    },
    Row {
        case: "a path the program has no route for: its own 5xx again",
        method: "GET",
        path: "/elsewhere",
        routed: true,
        status: 500,
        body: "no route",
    },
    Row {
        case: "the same request without the header the rule matches: the listener's own answer",
        method: "GET",
        path: HEALTH_PATH,
        routed: false,
        status: FIXED_RESPONSE_STATUS,
        body: "",
    },
];

/// One answered data-plane request: the status and the body, as the wire carries them.
struct Answered {
    status: u16,
    body: String,
}

/// Send one request to the address the load balancer published, carrying no AWS credential —
/// exactly as a client handed that name sends it — with the METHOD the row names and, where the
/// row says so, the header the rule conditions on.
///
/// The suite that owns this topology sends a GET; the method and the header are the two
/// dimensions THIS rule generalises over, so the request is built here.
async fn sent(router: &MultiServiceRouter, dns_name: &str, row: &Row) -> Answered {
    let mut request = http::Request::builder()
        .method(row.method)
        .uri(format!("http://{dns_name}{}", row.path))
        .header("host", dns_name);
    if row.routed {
        request = request.header(RUN_HEADER, RUN_TOKEN);
    }
    let response = router
        .dispatch(
            request
                .body(Bytes::new())
                .expect("a well-formed data-plane request"),
        )
        .await;
    Answered {
        status: response.status().as_u16(),
        body: String::from_utf8_lossy(response.body()).to_string(),
    }
}

/// Create the `ip` target group health-checking `health_path`, the internet-facing load balancer,
/// a listener whose DEFAULT action is a `fixed-response`, and the priority-10 rule that forwards
/// the requests carrying this suite's header to the group.
///
/// Answers the group's ARN with the address the load balancer published. The suite that owns this
/// topology builds a front door whose default action forwards; this one is the shape a client that
/// routes only its own requests builds, which is why it is built here.
async fn routed_front_door(
    router: &MultiServiceRouter,
    network: &Network,
    group_name: &str,
    load_balancer_name: &str,
    health_path: &str,
) -> (String, String) {
    let group = element(
        &elbv2(
            router,
            "CreateTargetGroup",
            &[
                ("Name", group_name),
                ("Protocol", "HTTP"),
                ("Port", &PORT.to_string()),
                ("TargetType", "ip"),
                ("VpcId", network.vpc.as_str()),
                ("HealthCheckProtocol", "HTTP"),
                ("HealthCheckPath", health_path),
                ("HealthCheckIntervalSeconds", HEALTH_CHECK_INTERVAL_SECONDS),
            ],
        )
        .await,
        "TargetGroupArn",
    );
    let balanced = elbv2(
        router,
        "CreateLoadBalancer",
        &[
            ("Name", load_balancer_name),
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
    let load_balancer = element(&balanced, "LoadBalancerArn");
    let dns_name = element(&balanced, "DNSName");
    let listener = element(
        &elbv2(
            router,
            "CreateListener",
            &[
                ("LoadBalancerArn", load_balancer.as_str()),
                ("Protocol", "HTTP"),
                ("Port", "80"),
                ("DefaultActions.member.1.Type", "fixed-response"),
                (
                    "DefaultActions.member.1.FixedResponseConfig.StatusCode",
                    &FIXED_RESPONSE_STATUS.to_string(),
                ),
            ],
        )
        .await,
        "ListenerArn",
    );
    elbv2(
        router,
        "CreateRule",
        &[
            ("ListenerArn", listener.as_str()),
            ("Priority", "10"),
            ("Conditions.member.1.Field", "http-header"),
            (
                "Conditions.member.1.HttpHeaderConfig.HttpHeaderName",
                RUN_HEADER,
            ),
            (
                "Conditions.member.1.HttpHeaderConfig.Values.member.1",
                RUN_TOKEN,
            ),
            ("Actions.member.1.Type", "forward"),
            ("Actions.member.1.TargetGroupArn", group.as_str()),
        ],
    )
    .await;
    (group, dns_name)
}

/// The command the revision declares: the runtime over the source carried in the command itself.
fn command() -> Vec<&'static str> {
    vec!["node", "-e", PROGRAM]
}

/// Create the cluster these services run in, through the service's own operation.
async fn create_cluster(router: &MultiServiceRouter) {
    ecs_ok(router, "CreateCluster", json!({ "clusterName": CLUSTER })).await;
}

/// RULE: once the group reports the task's registration `healthy`, a request the rule's `forward`
/// sends there is answered with what the container's own JavaScript program produced — and a
/// request no rule matched is answered by the listener itself, which is how a client tells the
/// load balancer's own answer from the target's.
#[tokio::test]
async fn an_alb_rule_forwards_to_the_javascript_server_its_ecs_container_runs() {
    let case = "an ip target group fronting a Fargate service whose container runs a JS server";
    let router = emulator();
    create_cluster(&router).await;
    let network = seed_network(&router).await;
    let revision = register_revision(&router, FAMILY, PORT, &command()).await;
    let (group, dns_name) = routed_front_door(
        &router,
        &network,
        GROUP_NAME,
        LOAD_BALANCER_NAME,
        HEALTH_PATH,
    )
    .await;
    create_service(&router, &network, SERVICE_NAME, &revision, &group, PORT).await;
    // The checks ask the program for the health path and judge it by the group's matcher, so a
    // registration reported healthy is one whose own program answered.
    let address = healthy_target(&router, case, &group, SERVICE_NAME).await;

    for row in ROWS {
        let answered = sent(&router, &dns_name, row).await;
        assert_eq!(
            answered.status, row.status,
            "case {case:?} / {:?}: expected HTTP {} from {address}, got {} with body {:?}",
            row.case, row.status, answered.status, answered.body
        );
        assert_eq!(
            answered.body, row.body,
            "case {case:?} / {:?}: expected the body {:?}, got {:?}",
            row.case, row.body, answered.body
        );
        assert_ne!(
            answered.status, TARGET_UNREACHABLE,
            "case {case:?} / {:?}: a target whose program is listening is never answered with \
             the load balancer's own {TARGET_UNREACHABLE}",
            row.case
        );
    }
}

/// RULE: the health checks judge the SAME program by the status it answers, so a group checking a
/// path that program answers outside its `Matcher` settles the registration `unhealthy` with the
/// model's own reason — the checks and the data path read one program one way.
#[tokio::test]
async fn the_checks_judge_that_server_by_the_status_its_program_answers() {
    let case = "a group whose health check asks for a path the program answers 500 for";
    let router = emulator();
    create_cluster(&router).await;
    let network = seed_network(&router).await;
    let revision = register_revision(&router, CHECKED_FAMILY, PORT, &command()).await;
    let (group, _dns_name) = routed_front_door(
        &router,
        &network,
        CHECKED_GROUP_NAME,
        CHECKED_LOAD_BALANCER_NAME,
        CHECKED_PATH,
    )
    .await;
    create_service(
        &router,
        &network,
        CHECKED_SERVICE_NAME,
        &revision,
        &group,
        PORT,
    )
    .await;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = reported_health(&router, &group).await;
        let settled = reported
            .iter()
            .find(|entry| entry.state == UNHEALTHY)
            .cloned();
        if let Some(entry) = settled {
            assert_eq!(
                entry.reason, RESPONSE_CODE_MISMATCH,
                "case {case:?}: expected the reason {RESPONSE_CODE_MISMATCH}, got {entry:?}"
            );
            break;
        }
        assert!(
            reported.iter().all(|entry| entry.state != HEALTHY),
            "case {case:?}: a program answering the checked path 500 is never reported \
             {HEALTHY}, got {reported:?}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the checks to settle the registration {UNHEALTHY}, got \
             {reported:?}"
        );
        ::tokio::time::sleep(POLL).await;
    }
}
