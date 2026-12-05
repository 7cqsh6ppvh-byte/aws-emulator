// SPDX-License-Identifier: CC0-1.0

//! The three answers an Application Load Balancer gives for ONE standalone Amazon ECS task, on
//! the emulator a client STARTS: the built binary, on its own port, with request authentication
//! on, every control call signed — and the load balancer's own published address dialled in the
//! clear by a stock HTTP client over ONE connection it keeps.
//!
//! RULE: **a `forward` sends the request to a target the group HOLDS — to one the load balancer
//! may send requests to where it holds such a target, and across its unhealthy ones where it
//! holds none, so a group whose only target is failing its checks still serves that target's own
//! response (the load balancer fails open) and only a group with NO target to send the request to
//! earns the load balancer's own `503`. Which of the two a listener answers with follows the
//! target group its action names at the moment of the request, and the health those checks decide
//! follows the ANSWER the target gives the group's `HealthCheckPath`: a status the group's
//! `Matcher` does not count as a success fails the check and takes the registration to
//! `unhealthy` with `Target.ResponseCodeMismatch` described by the codes the checks were answered
//! with, while a path the container serves returns it to `healthy`.**
//!
//! `HealthCheckPath` is "[HTTP/HTTPS health checks] The destination for health checks on the
//! targets" and `Matcher` "[HTTP/HTTPS health checks] The HTTP or gRPC codes to use when checking
//! for a successful response from a target"
//! (`smithy_query(query="doc",shape="CreateTargetGroupInput",member="Matcher")`);
//! `TargetHealth$Reason` gives the verdict's reason, "`Target.ResponseCodeMismatch` - The health
//! checks did not return an expected HTTP code"; `ModifyListener$DefaultActions` is "the actions
//! for the default rule", which is what decides WHICH target group a request is forwarded to.
//!
//! Why it is pinned HERE as well as in process. The in-process rule is already spanned by
//! [`crate::alb_fails_open_to_its_unhealthy_ecs_target`] (a service's task, on a router a test
//! assembles) and by [`crate::ecs_run_task_serves_as_its_own_alb_target`] (a standalone task,
//! same router). What is new here is everything a router a test dispatches to cannot show: the
//! whole chain driven through SIGNED calls against the started binary, the `awslogs` delivery
//! performed under an execution role IAM really holds, and the per-resource socket a load
//! balancer publishes — a socket only a running process accepts connections on — read by a stock
//! client that holds that address and nothing else, over one connection it keeps, until it has
//! given [`AGREEING_ANSWERS`] answers in a row. A run is what makes an answer the load balancer's
//! configuration rather than one lucky read: a plane that only failed open between two checks
//! would serve something else in between.
//!
//! Five services have to agree for the rule to hold, which is why this suite lives beside the
//! router: Amazon ECS places the task, runs its container and records the server at the task's own
//! address, EC2 owns the network and the security-group rule that lets a check arrive, IAM holds
//! the execution role the `awslogs` delivery is performed as, CloudWatch Logs holds the stream
//! that delivery creates, and Elastic Load Balancing v2 checks the registration, reports its
//! health and answers the client. Every fact is created through the owning service's own API and
//! every value asserted is read back through one; every wait polls the CONDITION rather than
//! waiting a fixed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

// The ONE harness that starts the built binary, signs a call with the credentials that start
// published and dials what it published.
use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
// The ONE exchange-and-client pair every suite that dials an address a load balancer PUBLISHED
// uses — a maintained HTTP client, pooled, so a run of reads shares the connection it opened, and
// which holds that address to being one of this emulator's own before it dials it.
use crate::elbv2_stack_rule_priority_move_is_served_as_settled::{dialling_client, exchange};
// The ONE percent-encoder and element readers this test crate keeps for awsQuery suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{element, elements, members_of, opt_element, target_health_of};

/// The API versions each form-wire call carries.
const EC2_VERSION: &str = "2016-11-15";
const ELB_VERSION: &str = "2015-12-01";
const IAM_VERSION: &str = "2010-05-08";

/// The signing names those calls are made against.
const EC2: &str = "ec2";
const ELB: &str = "elasticloadbalancing";
const IAM: &str = "iam";

/// The `X-Amz-Target` prefixes the two RPC models name an operation under, and the media type
/// their wire carries.
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";
const RPC_MEDIA_TYPE: &str = "application/x-amz-json-1.1";

/// The status every control call of this suite must answer.
const OK: u16 = 200;

/// The cluster the task is placed in, the family its revision is registered under, the container
/// of that revision and the image it runs.
const CLUSTER: &str = "failopenstarted";
const FAMILY: &str = "failopenstartedfamily";
const CONTAINER: &str = "app";
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:latest";

/// The port the container's server listens on, which is the `containerPort` the revision declares
/// and the port the registration receives traffic on.
const CONTAINER_PORT: i64 = 80;

/// The directory the container's own program writes its document into and serves.
const SERVED_DIRECTORY: &str = "/www";

/// The group the container's `awslogs` driver delivers into, and the stream prefix it names.
const LOG_GROUP: &str = "/ecs/fail-open-started";
const STREAM_PREFIX: &str = "ecs";

/// The execution role the driver's own calls are made as: the principal Amazon ECS assumes it as,
/// and the two actions the driver performs under it.
const EXECUTION_ROLE: &str = "failOpenStartedExecutionRole";
const ECS_TASKS_PRINCIPAL: &str = "ecs-tasks.amazonaws.com";
const ASSUME_ROLE: &str = "sts:AssumeRole";
const CREATE_LOG_STREAM: &str = "logs:CreateLogStream";
const PUT_LOG_EVENTS: &str = "logs:PutLogEvents";

/// The network this suite runs in.
const VPC_CIDR: &str = "10.61.0.0/16";
const SUBNET_CIDRS: [(&str, &str); 2] = [
    ("10.61.1.0/24", "us-east-1a"),
    ("10.61.2.0/24", "us-east-1b"),
];

/// The marker the container's document carries, and the word its startup line carries after it —
/// so a body or a line anything else produced fails an assertion.
const MARKER: &str = "FAIL-OPEN-STARTED";
const STARTUP_WORD: &str = "httpd-start";

/// The names the two target groups and the load balancer take.
const SERVING_GROUP: &str = "failopen-started";
const EMPTY_GROUP: &str = "failopen-started-empty";
const LOAD_BALANCER: &str = "failopen-started-lb";

/// The path the container serves a document at, and a path it holds nothing at — which the
/// group's health check is pointed at first.
const SERVED_PATH: &str = "/";
const MISSING_PATH: &str = "/no-such-path";

/// The statuses the client is answered with: the target's own for the document it holds, and the
/// load balancer's own for a group it has no target to send the request to.
const SERVED_STATUS: u16 = 200;
const NO_TARGET_STATUS: u16 = 503;

/// The status a static server answers a path its document root holds nothing at, which is what
/// the health check's first destination earns.
const NOT_FOUND_STATUS: u16 = 404;

/// `Task$lastStatus` of a task whose containers have started.
const RUNNING: &str = "RUNNING";

/// The `TargetHealth$State` values this suite reads back, and the reason an answer the group's
/// matcher rejects carries — spelled out here rather than imported, so a wrong constant in the
/// implementation cannot make this test pass.
const HEALTHY: &str = "healthy";
const UNHEALTHY: &str = "unhealthy";
const RESPONSE_CODE_MISMATCH: &str = "Target.ResponseCodeMismatch";

/// How long a step waits for the condition it needs — the task's start, the line its driver
/// delivers, the load balancer's own provisioning, the verdict the group's checks reach — and how
/// often it looks again. Generous on purpose: the deadline is only the backstop that turns
/// something nothing will ever satisfy into a readable failure instead of a hang.
const DEADLINE: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(100);

/// How many answers in a row the published address must give before this suite takes one as the
/// answer: a single read could land between two health checks, a run cannot.
const AGREEING_ANSWERS: usize = 5;

/// One form-wire call that must succeed, answered with its body.
fn form(
    emulator: &Started,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, body) = emulator.form_call(signing_name, version, action, params);
    assert_eq!(
        status, OK,
        "setup: expected {OK} from {signing_name} {action}, got {status} with {body}"
    );
    body
}

/// One EC2, Elastic Load Balancing v2 or IAM call that must succeed.
fn ec2(emulator: &Started, action: &str, params: &[(&str, &str)]) -> String {
    form(emulator, EC2, EC2_VERSION, action, params)
}

fn elbv2(emulator: &Started, action: &str, params: &[(&str, &str)]) -> String {
    form(emulator, ELB, ELB_VERSION, action, params)
}

fn iam(emulator: &Started, action: &str, params: &[(&str, &str)]) -> String {
    form(emulator, IAM, IAM_VERSION, action, params)
}

/// One RPC call, answered with its status and parsed body.
fn rpc(
    emulator: &Started,
    signing_name: &str,
    prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let (status, answered) = emulator.rpc(
        signing_name,
        &format!("{prefix}.{operation}"),
        RPC_MEDIA_TYPE,
        body,
    );
    let parsed = serde_json::from_str(&answered)
        .unwrap_or_else(|_| json!({ "unparsed": answered.clone() }));
    (status, parsed)
}

/// One Amazon ECS call that must succeed, answered with its parsed body.
fn ecs(emulator: &Started, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(emulator, "ecs", ECS_TARGET_PREFIX, operation, body);
    assert_eq!(
        status, OK,
        "setup: expected {OK} from ecs {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One CloudWatch Logs call that must succeed, answered with its parsed body.
fn logs(emulator: &Started, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(emulator, "logs", LOGS_TARGET_PREFIX, operation, body);
    assert_eq!(
        status, OK,
        "setup: expected {OK} from logs {operation}, got {status} with {parsed}"
    );
    parsed
}

/// The network the task and the load balancer run in: a VPC with two subnets, an internet gateway
/// and a route off the VPC (which a task needs to fetch the image its container runs), the load
/// balancer's own security group, and the group the task is placed in — whose one inbound rule
/// admits the load balancer's checks and traffic on the container's port.
struct Network {
    vpc: String,
    subnets: Vec<String>,
    load_balancer_group: String,
    task_group: String,
}

/// Create that network through EC2 itself, so every id asserted against is one EC2 minted.
fn seed_network(emulator: &Started) -> Network {
    let vpc = element(&ec2(emulator, "CreateVpc", &[("CidrBlock", VPC_CIDR)]), "vpcId");
    let gateway = element(
        &ec2(emulator, "CreateInternetGateway", &[]),
        "internetGatewayId",
    );
    ec2(
        emulator,
        "AttachInternetGateway",
        &[
            ("InternetGatewayId", gateway.as_str()),
            ("VpcId", vpc.as_str()),
        ],
    );
    let mut subnets = Vec::new();
    for (cidr, zone) in SUBNET_CIDRS {
        subnets.push(element(
            &ec2(
                emulator,
                "CreateSubnet",
                &[
                    ("VpcId", vpc.as_str()),
                    ("CidrBlock", cidr),
                    ("AvailabilityZone", zone),
                ],
            ),
            "subnetId",
        ));
    }
    let route_table = element(
        &ec2(emulator, "CreateRouteTable", &[("VpcId", vpc.as_str())]),
        "routeTableId",
    );
    ec2(
        emulator,
        "CreateRoute",
        &[
            ("RouteTableId", route_table.as_str()),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", gateway.as_str()),
        ],
    );
    for subnet in &subnets {
        ec2(
            emulator,
            "AssociateRouteTable",
            &[
                ("RouteTableId", route_table.as_str()),
                ("SubnetId", subnet.as_str()),
            ],
        );
    }
    let group = |name: &str, description: &str| {
        element(
            &ec2(
                emulator,
                "CreateSecurityGroup",
                &[
                    ("GroupName", name),
                    ("GroupDescription", description),
                    ("VpcId", vpc.as_str()),
                ],
            ),
            "groupId",
        )
    };
    let load_balancer_group = group("failopen-started-alb", "the load balancers own group");
    let task_group = group("failopen-started-tasks", "the group the task is placed in");
    ec2(
        emulator,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", task_group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", &CONTAINER_PORT.to_string()),
            ("IpPermissions.1.ToPort", &CONTAINER_PORT.to_string()),
            (
                "IpPermissions.1.Groups.1.GroupId",
                load_balancer_group.as_str(),
            ),
        ],
    );
    Network {
        vpc,
        subnets,
        load_balancer_group,
        task_group,
    }
}

/// Create the execution role the `awslogs` driver's calls are made as — a trust policy that lets
/// Amazon ECS assume it and the two delivery actions it performs — and answer the ARN IAM minted
/// for it, read out of IAM's own answer rather than built here.
fn execution_role(emulator: &Started) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": [ECS_TASKS_PRINCIPAL] },
            "Action": [ASSUME_ROLE],
        }],
    })
    .to_string();
    let created = iam(
        emulator,
        "CreateRole",
        &[
            ("RoleName", EXECUTION_ROLE),
            ("AssumeRolePolicyDocument", trust.as_str()),
        ],
    );
    let arn = element(&created, "Arn");
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": [CREATE_LOG_STREAM, PUT_LOG_EVENTS],
            "Resource": "*",
        }],
    })
    .to_string();
    iam(
        emulator,
        "PutRolePolicy",
        &[
            ("RoleName", EXECUTION_ROLE),
            ("PolicyName", "delivery"),
            ("PolicyDocument", document.as_str()),
        ],
    );
    arn
}

/// The program the container runs: it writes the document the load balancer will serve, reports on
/// its standard output that it is starting the server, and then runs that server in the
/// FOREGROUND — so the container goes on running, and serving, until something stops it.
fn program() -> String {
    format!(
        "mkdir -p {SERVED_DIRECTORY} && echo {MARKER} > {SERVED_DIRECTORY}/index.html && \
         echo \"{MARKER} {STARTUP_WORD}\" && \
         exec httpd -f -v -p {CONTAINER_PORT} -h {SERVED_DIRECTORY}"
    )
}

/// Register the `awsvpc`, Fargate-compatible revision that program runs under, delivering its
/// output through the `awslogs` driver as `role`, and answer its ARN.
fn register_revision(emulator: &Started, role: &str) -> String {
    let registered = ecs(
        emulator,
        "RegisterTaskDefinition",
        &json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": role,
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "memory": 128,
                "portMappings": [{ "containerPort": CONTAINER_PORT, "protocol": "tcp" }],
                "command": ["/bin/sh", "-c", program()],
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-region": "us-east-1",
                        "awslogs-stream-prefix": STREAM_PREFIX,
                    },
                },
            }],
        }),
    );
    registered["taskDefinition"]["taskDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("the registration must answer an ARN, got {registered}"))
        .to_string()
}

/// `RunTask` one standalone Fargate task of `revision` into the network's first subnet, and answer
/// the ARN of the task it placed.
fn run_task(emulator: &Started, network: &Network, revision: &str) -> String {
    let placed = ecs(
        emulator,
        "RunTask",
        &json!({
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
    );
    placed["tasks"][0]["taskArn"]
        .as_str()
        .unwrap_or_else(|| panic!("expected RunTask to place one task, got {placed}"))
        .to_string()
}

/// Look at `task` until it reports `RUNNING` carrying the private address of the interface it was
/// allocated, and answer that address — the address an `awsvpc` task is reached at ("tasks that
/// use the `awsvpc` network mode are associated with an elastic network interface"), and so the
/// one its registration names.
fn address_of_running(emulator: &Started, case: &str, task: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = ecs(
            emulator,
            "DescribeTasks",
            &json!({ "cluster": CLUSTER, "tasks": [task] }),
        );
        let reported = &described["tasks"][0];
        let address = reported["attachments"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|attachment| attachment["details"].as_array().into_iter().flatten())
            .find(|detail| detail["name"].as_str() == Some("privateIPv4Address"))
            .and_then(|detail| detail["value"].as_str())
            .map(str::to_string);
        if reported["lastStatus"].as_str() == Some(RUNNING) {
            if let Some(address) = address {
                return address;
            }
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task {RUNNING} with the address of its own interface, \
             last read was {described}"
        );
        std::thread::sleep(LOOK);
    }
}

/// Wait until the stream the `awslogs` driver names for `task` — the prefix, the container's name
/// and the task's id — carries the container's startup line, and answer the messages it holds.
fn startup_line_delivered(emulator: &Started, case: &str, task: &str) -> Vec<String> {
    let stream = format!(
        "{STREAM_PREFIX}/{CONTAINER}/{}",
        task.rsplit('/').next().unwrap_or(task)
    );
    let wanted = format!("{MARKER} {STARTUP_WORD}");
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = logs(
            emulator,
            "DescribeLogStreams",
            &json!({ "logGroupName": LOG_GROUP }),
        );
        let exists = held["logStreams"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| entry["logStreamName"].as_str() == Some(stream.as_str()));
        if exists {
            let read = logs(
                emulator,
                "GetLogEvents",
                &json!({
                    "logGroupName": LOG_GROUP,
                    "logStreamName": stream,
                    "startFromHead": true,
                }),
            );
            let messages: Vec<String> = read["events"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|event| event["message"].as_str())
                .map(str::to_string)
                .collect();
            if messages.iter().any(|message| message.contains(&wanted)) {
                return messages;
            }
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the stream {stream:?} of {LOG_GROUP:?} to carry a line \
             holding {wanted:?}, the group reports {held}"
        );
        std::thread::sleep(LOOK);
    }
}

/// One registration as `DescribeTargetHealth` reports it: the address it names, the state its
/// checks reached, and the reason and description the model gives that state — each read as empty
/// where the answer carries none.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reported {
    id: String,
    state: String,
    reason: String,
    description: String,
}

/// Every registration the target group `group` holds, as it is reported.
fn health(emulator: &Started, group: &str) -> Vec<Reported> {
    let body = elbv2(emulator, "DescribeTargetHealth", &[("TargetGroupArn", group)]);
    members_of(&body)
        .into_iter()
        .map(|description| {
            // The health's own block, because the override beside it carries members of the same
            // names ([`target_health_of`]).
            let reported = target_health_of(description);
            let text = |body: &str, tag: &str| {
                elements(body, tag).into_iter().next().unwrap_or_default()
            };
            Reported {
                id: text(description, "Id"),
                state: text(reported, "State"),
                reason: text(reported, "Reason"),
                description: text(reported, "Description"),
            }
        })
        .collect()
}

/// Look at `group` until its ONE registration reports `state` (and, where `reason` is given, that
/// reason), and answer that registration.
fn reaching(
    emulator: &Started,
    case: &str,
    group: &str,
    state: &str,
    reason: Option<&str>,
) -> Reported {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = health(emulator, group);
        let settled = reported.len() == 1
            && reported[0].state == state
            && reason.is_none_or(|reason| reported[0].reason == reason);
        if settled {
            return reported[0].clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected one registration reported {state} {reason:?}, got {reported:?}"
        );
        std::thread::sleep(LOOK);
    }
}

/// Create the `ip` target group `name` whose health check requests `path`, and which carries NO
/// `HealthCheckIntervalSeconds` of its own — so the cadence is the one `CreateTargetGroup` settled
/// from the member's documented default, which is the shape a client that configures nothing has.
fn target_group(emulator: &Started, network: &Network, name: &str, path: &str) -> String {
    let created = elbv2(
        emulator,
        "CreateTargetGroup",
        &[
            ("Name", name),
            ("Protocol", "HTTP"),
            ("Port", &CONTAINER_PORT.to_string()),
            ("TargetType", "ip"),
            ("VpcId", network.vpc.as_str()),
            ("HealthCheckProtocol", "HTTP"),
            ("HealthCheckPath", path),
        ],
    );
    opt_element(&created, "TargetGroupArn")
        .unwrap_or_else(|| panic!("the create must answer a TargetGroupArn, got {created}"))
}

/// Point the listener's default action at `group` (`ModifyListener$DefaultActions`).
fn forwards_to(emulator: &Started, listener: &str, group: &str) {
    elbv2(
        emulator,
        "ModifyListener",
        &[
            ("ListenerArn", listener),
            ("DefaultActions.member.1.Type", "forward"),
            ("DefaultActions.member.1.TargetGroupArn", group),
        ],
    );
}

/// Look at the load balancer until it reports `State.Code` `active`, which is when its listener
/// serves traffic on the address it published.
fn active(emulator: &Started) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = elbv2(
            emulator,
            "DescribeLoadBalancers",
            &[("Names.member.1", LOAD_BALANCER)],
        );
        if elements(&body, "Code").iter().any(|code| code == "active") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: expected the load balancer to reach active, last answer {body}"
        );
        std::thread::sleep(LOOK);
    }
}

/// Assert the published address answers `path` with `status` — carrying `marker` where the answer
/// must be a document of the target's own, and no document at all where it must not — on
/// [`AGREEING_ANSWERS`] reads IN A ROW over ONE connection the client keeps, looked for again
/// until it does.
///
/// The client is the maintained one every suite that dials such an address uses
/// ([`dialling_client`], [`exchange`]), so the request is framed and the answer read by it rather
/// than by anything of this suite's own; and it is built once per run, so the reads share the
/// connection it opened, exactly as a stock client's do.
fn answers_in_a_row(case: &str, published: &str, status: u16, marker: Option<&str>) {
    let client = dialling_client(case, published);
    let deadline = Instant::now() + DEADLINE;
    let mut agreeing = 0usize;
    let mut last = (0u16, String::new());
    while agreeing < AGREEING_ANSWERS {
        last = exchange(&client, published, SERVED_PATH);
        let carries = match marker {
            Some(marker) => last.1.contains(marker),
            None => !last.1.contains(MARKER),
        };
        agreeing = match last.0 == status && carries {
            true => agreeing + 1,
            false => 0,
        };
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {AGREEING_ANSWERS} answers in a row of HTTP {status} \
             {marker:?} at http://{published}{SERVED_PATH}, got {agreeing} and then {last:?}"
        );
        if agreeing < AGREEING_ANSWERS {
            std::thread::sleep(LOOK);
        }
    }
    assert_eq!(
        last.0, status,
        "case {case:?}: the run must end on the answer it agreed on, got {last:?}"
    );
}

/// RULE: the load balancer fails open to the unhealthy target its group holds, answers its own 503
/// for a listener pointed at a group holding no target at all, and returns to the target's own 200
/// once the checks pass again — for a standalone task the client registered itself, on the
/// emulator a client starts.
#[test]
fn a_started_alb_fails_open_to_a_standalone_tasks_unhealthy_registration() {
    let emulator = Started::start();
    let network = seed_network(&emulator);
    let role = execution_role(&emulator);
    let case = "a standalone task registered by hand, whose checked path it holds nothing at";
    logs(
        &emulator,
        "CreateLogGroup",
        &json!({ "logGroupName": LOG_GROUP }),
    );
    ecs(
        &emulator,
        "CreateCluster",
        &json!({ "clusterName": CLUSTER }),
    );

    // The task: placed on its own, with no service scheduler behind it.
    let revision = register_revision(&emulator, &role);
    let task = run_task(&emulator, &network, &revision);
    let address = address_of_running(&emulator, case, &task);
    // The subnet the placement named, as its own CIDR writes it: an address out of that range is
    // one Amazon VPC allocated in the subnet the task was placed in, rather than anything derived
    // from the task.
    let placed_in = SUBNET_CIDRS[0]
        .0
        .split_once(".0/")
        .map(|(prefix, _)| format!("{prefix}."))
        .expect("the subnet's own CIDR names the range its addresses come out of");
    assert!(
        address.starts_with(&placed_in),
        "case {case:?}: the task must hold an address out of the subnet it was placed in \
         ({placed_in}x), got {address:?}"
    );

    // Its container's own startup line, read out of the stream its `awslogs` driver delivers to
    // WHILE it goes on serving: the program never ended.
    let delivered = startup_line_delivered(&emulator, case, &task);
    let wanted = format!("{MARKER} {STARTUP_WORD}");
    assert!(
        delivered.iter().any(|message| message.contains(&wanted)),
        "case {case:?}: expected a line holding {wanted:?}, got {delivered:?}"
    );

    // The front door, with the group's health check pointed at a path the container holds nothing
    // at, and the registration the client makes itself.
    let serving = target_group(&emulator, &network, SERVING_GROUP, MISSING_PATH);
    let balanced = elbv2(
        &emulator,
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
    );
    // The address a client is HANDED, which every run of reads below dials — and which
    // [`dialling_client`] holds to being one of this emulator's own before it builds a client for
    // it, through the one reading this crate keeps of that question.
    let published = element(&balanced, "DNSName");
    let created = elbv2(
        &emulator,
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
    );
    let listener = element(&created, "ListenerArn");
    active(&emulator);
    elbv2(
        &emulator,
        "RegisterTargets",
        &[
            ("TargetGroupArn", serving.as_str()),
            ("Targets.member.1.Id", address.as_str()),
            ("Targets.member.1.Port", &CONTAINER_PORT.to_string()),
        ],
    );

    // The checks were ANSWERED, and the answer is not one the group's matcher counts as a success:
    // the registration reaches `unhealthy` with the model's own reason for that, described by the
    // status the checks got back.
    let unhealthy = reaching(
        &emulator,
        case,
        &serving,
        UNHEALTHY,
        Some(RESPONSE_CODE_MISMATCH),
    );
    assert_eq!(
        (unhealthy.id.as_str(), unhealthy.description.as_str()),
        (
            address.as_str(),
            format!("Health checks failed with these codes: [{NOT_FOUND_STATUS}]").as_str()
        ),
        "case {case:?}: the registration must name the task's own address and be described by the \
         status the checks got back, got {unhealthy:?}"
    );

    // FAIL OPEN: the group holds no healthy target, so the request goes to the unhealthy one
    // anyway and the client is answered with the CONTAINER's own response, read after read over
    // the connection it keeps — while that same registration goes on reporting unhealthy.
    answers_in_a_row(case, &published, SERVED_STATUS, Some(MARKER));
    let still = health(&emulator, &serving);
    assert!(
        still.len() == 1 && still[0].state == UNHEALTHY,
        "case {case:?}: the fail-open answers must not change what the checks found, got {still:?}"
    );

    // NO TARGET TO SEND IT TO: the listener is pointed at a group that holds no registration at
    // all, so the load balancer answers its own status, carrying no document of any target.
    let empty = "the listener pointed at a target group holding no registration";
    let unused = target_group(&emulator, &network, EMPTY_GROUP, SERVED_PATH);
    forwards_to(&emulator, &listener, &unused);
    assert!(
        health(&emulator, &unused).is_empty(),
        "case {empty:?}: the group this listener now names holds no registration"
    );
    answers_in_a_row(empty, &published, NO_TARGET_STATUS, None);

    // RESTORED: the listener is pointed back at the group holding the task, and that group's check
    // at the path the container serves — so its checks pass, the registration returns to `healthy`
    // with no reason at all, and the answers are the container's own again.
    let restored = "the health check pointed back at the path the container serves";
    forwards_to(&emulator, &listener, &serving);
    elbv2(
        &emulator,
        "ModifyTargetGroup",
        &[
            ("TargetGroupArn", serving.as_str()),
            ("HealthCheckPath", SERVED_PATH),
        ],
    );
    let healthy = reaching(&emulator, restored, &serving, HEALTHY, None);
    assert_eq!(
        (healthy.reason.as_str(), healthy.description.as_str()),
        ("", ""),
        "case {restored:?}: a healthy registration carries no reason and no description, got \
         {healthy:?}"
    );
    answers_in_a_row(restored, &published, SERVED_STATUS, Some(MARKER));
}
