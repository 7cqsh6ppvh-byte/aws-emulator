// SPDX-License-Identifier: CC0-1.0

//! What a CLIENT of an Application Load Balancer in front of an Amazon ECS TASK SET is
//! answered with, before and after a CodeDeploy blue/green cutover.
//!
//! RULE: a listener whose `forward` action names a target group that holds the running task of
//! an ECS task set answers a client's request with the response THAT TASK's own container
//! serves — `LoadBalancer$targetGroupArn` is the group "associated with a service or task set"
//! and `LoadBalancer`'s own documentation says what the binding is for ("the load balancer …
//! distributes traffic across the tasks that are associated with the service"), so the body a
//! client reads through the listener is the one the task behind the group serves and nothing
//! generated in its place. A CodeDeploy blue/green deployment then "installs an updated version
//! of the application as a new replacement task set and reroutes production traffic from the
//! original application task set to the replacement task set" (`CreateService`), so the SAME
//! listener goes on answering — with the replacement task set's own response, while that task
//! set is the one Amazon ECS reports as `PRIMARY` on the service's new revision.
//!
//! And the address a client reads that answer at is the one the control plane published:
//! `LoadBalancer$DNSName` is "the public DNS name of the load balancer", so what a client does
//! with it is open a connection and send its request — which means the published value has to
//! be an address the client that was handed it can address at all.
//!
//! Four crates have to agree for any of it to hold, which is why this suite lives here: Amazon
//! EC2 owns the network the tasks are placed in and the addresses their interfaces hold, Amazon
//! ECS owns the service, its task sets, their tasks and the server each task's container runs,
//! Elastic Load Balancing v2 holds the listener, the target group and the forward between them,
//! and CodeDeploy drives the cutover. Everything is driven through the real operations over ONE
//! shared engine, so what is asserted is what each service persisted and what the data plane
//! really answered.
//!
//! The rows differ along what the rule generalises over: the PORT the container listens on and
//! the listener carries, how many tasks the task set runs (so no row passes on one task being
//! the only one there is), the SERVER the container runs and the document its own program
//! writes, whether the task set serving the traffic is the one Amazon ECS created for a
//! `CODE_DEPLOY` service or one a `CreateTaskSet` call installed (and the pair of them), whether
//! the target group's health check names a path the container serves — the case AWS's
//! target-group health-check documentation has the load balancer FAIL OPEN for — whether the
//! load balancer and the tasks sit in one security group or in the pair a deployment arranges,
//! and whether the launch's image pull is made as a task execution role.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

// The ONE percent-encoder and element readers this test crate keeps for awsQuery suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{block_of, element, elements, form_encode, opt_element};

/// The region every request below is signed for.
const REGION: &str = "us-east-1";

/// The API versions an ec2Query and an awsQuery request carry.
const EC2_API_VERSION: &str = "2016-11-15";
const ELB_VERSION: &str = "2015-12-01";
const IAM_VERSION: &str = "2010-05-08";

/// The cluster, the task-definition family and the container every row runs.
const CLUSTER: &str = "taskset-body";
const FAMILY: &str = "tasksetbodyfamily";
const CONTAINER: &str = "app";

/// What SERVER the row's container runs: the image that ships it, the document root its
/// shipped configuration serves, and how the command invokes it.
///
/// Both are servers a container of this emulator runs
/// (`service_common::static_web_servers::IMAGE_WEB_SERVERS`): the small image's multi-call
/// binary, whose own invocation names the port and the directory it serves, and the web
/// server image whose command is the foreground invocation its own image declares, serving
/// the directory that image ships.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Server {
    /// `httpd -f -p <port> -h <root>` out of the small image's multi-call binary.
    SmallServer,
    /// `nginx -g 'daemon off;'`, the foreground command the `nginx` image declares, serving
    /// the directory that image ships on the port its shipped configuration listens on.
    ImageServer,
}

impl Server {
    /// The image that ships this server.
    fn image(self) -> &'static str {
        match self {
            Self::SmallServer => "public.ecr.aws/docker/library/busybox:1.36",
            Self::ImageServer => "public.ecr.aws/nginx/nginx:latest",
        }
    }

    /// The directory the server serves, which is where the command writes the row's document.
    fn document_root(self) -> &'static str {
        match self {
            Self::SmallServer => "/www",
            Self::ImageServer => "/usr/share/nginx/html",
        }
    }
}

/// The network every row runs in.
const VPC_CIDR: &str = "10.90.0.0/16";
const SUBNET_CIDRS: [(&str, &str); 2] = [
    ("10.90.1.0/24", "us-east-1a"),
    ("10.90.2.0/24", "us-east-1b"),
];

/// How long a wait below keeps looking, and how often it looks again.
///
/// Generous on purpose: every wait looks for its own CONDITION — a task running, a
/// registration turning healthy, a body arriving through the listener — rather than for a span
/// to pass, so the deadline is only here to make a failure a failure rather than a hang.
const DEADLINE: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(50);

/// `TaskSet$status`: "PRIMARY: The task set is serving production traffic".
const PRIMARY: &str = "PRIMARY";

/// The `DeploymentStatus` a deployment that did what it described reaches.
const SUCCEEDED: &str = "Succeeded";

/// One row: the names its own resources take, the deployment controller its service carries,
/// the port its container listens on and its listener carries, how many tasks its task set
/// runs, the health check its target groups run, and the two bodies its two revisions serve.
struct Row {
    case: &'static str,
    service_name: &'static str,
    application: &'static str,
    group: &'static str,
    blue_group: &'static str,
    green_group: &'static str,
    load_balancer: &'static str,
    /// `DeploymentController$type`. A `CODE_DEPLOY` service names its revision itself and
    /// Amazon ECS runs the original task set for it; an `EXTERNAL` one takes its tasks from the
    /// task set a CALLER creates ("this is used when a service uses the EXTERNAL deployment
    /// controller type", `CreateTaskSet`).
    controller: &'static str,
    /// Whether the row ALSO installs a task set of its own through `CreateTaskSet`, beside the
    /// one the service's create made — which `CreateTaskSet` admits for either controller.
    extra_task_set: bool,
    /// `CreateTargetGroupInput$HealthCheckPath`. A path the row's container serves makes its
    /// targets healthy; one it serves nothing at leaves every target of the group unhealthy,
    /// which is the case AWS's target-group health-check documentation states the load balancer
    /// FAILS OPEN for ("if a target group contains only unhealthy targets, the load balancer
    /// routes requests to all its targets").
    health_check_path: &'static str,
    /// The server the row's container runs, which decides its image, its document root and the
    /// invocation its command names.
    server: Server,
    /// `CreateLoadBalancerInput$Scheme`, where the row names one rather than taking the
    /// documented default (`internet-facing`).
    scheme: Option<&'static str>,
    /// Whether the row's revisions name a task execution role — the role `RegisterTaskDefinition`
    /// documents a task's image pull and log writes are made as.
    execution_role: bool,
    /// Whether the row puts the load balancer and the tasks in SEPARATE security groups — the
    /// arrangement a deployment makes when it admits clients to the load balancer and the load
    /// balancer to the tasks — rather than in one group that names itself as a source.
    separate_groups: bool,
    /// Whether the row's VPC carries a route OFF it — an internet gateway and a default route
    /// to it — which is what a task's image fetch from a public registry travels over.
    routed: bool,
    /// Whether the cutover suite deploys this row (CodeDeploy deploys a `CODE_DEPLOY` service).
    cutover: bool,
    port: i64,
    desired: i64,
    origin_body: &'static str,
    replacement_body: &'static str,
}

/// Whether the row's service takes its tasks from a task set a CALLER installs ALONE: an
/// `EXTERNAL` service's create runs none of its own.
impl Row {
    fn creates_its_task_set(&self) -> bool {
        self.controller == "EXTERNAL"
    }
}

const ROWS: [Row; 7] = [
    Row {
        case: "one task on the server's own port, through the service's own task set",
        service_name: "ownset",
        application: "taskset-body-own-app",
        group: "taskset-body-own-dg",
        blue_group: "tsb-own-blue",
        green_group: "tsb-own-green",
        load_balancer: "tsb-own-alb",
        controller: "CODE_DEPLOY",
        extra_task_set: false,
        health_check_path: "/",
        server: Server::SmallServer,
        scheme: None,
        routed: true,
        separate_groups: false,
        execution_role: false,
        cutover: true,
        port: 80,
        desired: 1,
        origin_body: "origin-revision",
        replacement_body: "replacement-revision",
    },
    Row {
        case: "two tasks on another port, through a task set a caller created",
        service_name: "madeset",
        application: "taskset-body-made-app",
        group: "taskset-body-made-dg",
        blue_group: "tsb-made-blue",
        green_group: "tsb-made-green",
        load_balancer: "tsb-made-alb",
        controller: "EXTERNAL",
        extra_task_set: true,
        health_check_path: "/",
        server: Server::SmallServer,
        scheme: None,
        routed: true,
        separate_groups: false,
        execution_role: false,
        cutover: false,
        port: 8080,
        desired: 2,
        origin_body: "blue-fleet-document",
        replacement_body: "green-fleet-document",
    },
    Row {
        case: "a caller's task set beside the one a CODE_DEPLOY service's create made",
        service_name: "bothsets",
        application: "taskset-body-both-app",
        group: "taskset-body-both-dg",
        blue_group: "tsb-both-blue",
        green_group: "tsb-both-green",
        load_balancer: "tsb-both-alb",
        controller: "CODE_DEPLOY",
        extra_task_set: true,
        health_check_path: "/",
        server: Server::SmallServer,
        scheme: None,
        routed: true,
        separate_groups: false,
        execution_role: false,
        cutover: false,
        port: 80,
        desired: 1,
        origin_body: "paired-origin-document",
        replacement_body: "paired-replacement-document",
    },
    Row {
        case: "a health check the container serves nothing at, so every target is unhealthy",
        service_name: "failopen",
        application: "taskset-body-failopen-app",
        group: "taskset-body-failopen-dg",
        blue_group: "tsb-failopen-blue",
        green_group: "tsb-failopen-green",
        load_balancer: "tsb-failopen-alb",
        controller: "CODE_DEPLOY",
        extra_task_set: false,
        health_check_path: "/sim2real-no-such-path",
        server: Server::SmallServer,
        scheme: None,
        routed: true,
        separate_groups: false,
        execution_role: false,
        cutover: false,
        port: 80,
        desired: 1,
        origin_body: "fail-open-document",
        replacement_body: "fail-open-replacement",
    },
    Row {
        case: "the web server image's own foreground command, serving the root it ships",
        service_name: "imageserver",
        application: "taskset-body-image-app",
        group: "taskset-body-image-dg",
        blue_group: "tsb-image-blue",
        green_group: "tsb-image-green",
        load_balancer: "tsb-image-alb",
        controller: "CODE_DEPLOY",
        extra_task_set: false,
        health_check_path: "/",
        server: Server::ImageServer,
        scheme: None,
        routed: true,
        separate_groups: false,
        execution_role: false,
        cutover: true,
        // The port that image's shipped configuration listens on, which its command names
        // nothing of.
        port: 80,
        desired: 2,
        origin_body: "image-origin-document",
        replacement_body: "image-replacement-document",
    },
    Row {
        case: "the load balancer and the tasks in separate groups, each admitting the other",
        service_name: "twogroups",
        application: "taskset-body-twogroups-app",
        group: "taskset-body-twogroups-dg",
        blue_group: "tsb-two-blue",
        green_group: "tsb-two-green",
        load_balancer: "tsb-two-alb",
        controller: "CODE_DEPLOY",
        extra_task_set: true,
        health_check_path: "/",
        server: Server::SmallServer,
        scheme: None,
        routed: true,
        separate_groups: true,
        execution_role: false,
        cutover: false,
        port: 80,
        desired: 1,
        origin_body: "two-group-document",
        replacement_body: "two-group-replacement",
    },
    Row {
        case: "revisions whose image pull is made as a task execution role",
        service_name: "execrole",
        application: "taskset-body-exec-app",
        group: "taskset-body-exec-dg",
        blue_group: "tsb-exec-blue",
        green_group: "tsb-exec-green",
        load_balancer: "tsb-exec-alb",
        controller: "CODE_DEPLOY",
        extra_task_set: true,
        health_check_path: "/",
        server: Server::SmallServer,
        scheme: None,
        routed: true,
        separate_groups: true,
        execution_role: true,
        cutover: false,
        port: 80,
        desired: 1,
        origin_body: "execution-role-document",
        replacement_body: "execution-role-replacement",
    },
];

/// The emulator as it is ASSEMBLED, on one engine (`aws_emulator_router::build_router`): every
/// service the binary serves, mounted the way the binary mounts them — because what this suite
/// drives is a request no ONE service answers alone, and a request addressed to a load
/// balancer's own address must still have exactly one claimant among all of them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// One form body: the action, the version and the parameters.
fn form(action: &str, version: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    body
}

/// Send one form-encoded request to the service `signing_name` addresses.
async fn send(router: &MultiServiceRouter, signing_name: &str, body: String) -> (u16, String) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing_name}.{REGION}.amazonaws.com/"))
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// Drive one ec2Query action that must succeed, and answer its body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = send(router, "ec2", form(action, EC2_API_VERSION, params)).await;
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with body {body}"
    );
    body
}

/// Drive one awsQuery action against the ELBv2 model that must succeed, and answer its body.
async fn elbv2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = send(
        router,
        "elasticloadbalancingv2",
        form(action, ELB_VERSION, params),
    )
    .await;
    assert_eq!(
        status, 200,
        "ELBv2 {action} must succeed, got {status} with body {body}"
    );
    body
}

/// Drive one awsQuery action against the IAM model that must succeed, and answer its body.
async fn iam(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = send(router, "iam", form(action, IAM_VERSION, params)).await;
    assert_eq!(
        status, 200,
        "IAM {action} must succeed, got {status} with body {body}"
    );
    body
}

/// One awsJson1_1 call, answered with its status and parsed body.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTASKSETBODY/20260101/{REGION}\
                 /{signing_name}/aws4_request, SignedHeaders=host;x-amz-target, Signature=00"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// One Amazon ECS call that must succeed.
async fn ecs_ok(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let (status, parsed) = json_call(
        router,
        "ecs",
        "AmazonEC2ContainerServiceV20141113",
        operation,
        &body,
    )
    .await;
    assert_eq!(status, 200, "ECS {operation} answered {status} with {parsed}");
    parsed
}

/// One CodeDeploy call that must succeed.
async fn codedeploy_ok(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let (status, parsed) =
        json_call(router, "codedeploy", "CodeDeploy_20141006", operation, &body).await;
    assert_eq!(
        status, 200,
        "CodeDeploy {operation} answered {status} with {parsed}"
    );
    parsed
}

/// The network every row runs in: a VPC with an internet gateway, a route table that sends
/// `0.0.0.0/0` to it associated with both subnets, and one self-referencing security group the
/// tasks and the load balancer sit in — which is what lets the load balancer's own traffic to a
/// target in that group arrive.
/// The network one row runs in: a VPC with the subnets its tasks and its load balancer are
/// placed in, and the security groups they sit in — one group that names ITSELF as a source,
/// and the pair a deployment arranges when it admits clients to the load balancer and the load
/// balancer to the tasks.
struct Network {
    vpc: String,
    subnets: Vec<String>,
    /// The group both the load balancer and the tasks sit in, which names itself as a source.
    group: String,
    /// The group a row with separate groups puts the LOAD BALANCER in, which admits clients.
    alb_group: String,
    /// The group such a row puts the TASKS in, which admits the load balancer's own group.
    task_group: String,
}

impl Network {
    /// The group `row` puts its LOAD BALANCER in.
    fn load_balancer_group(&self, row: &Row) -> &str {
        match row.separate_groups {
            true => &self.alb_group,
            false => &self.group,
        }
    }

    /// The group `row` places its TASKS in.
    fn task_group(&self, row: &Row) -> &str {
        match row.separate_groups {
            true => &self.task_group,
            false => &self.group,
        }
    }
}

/// Create that network through Amazon EC2 itself, so every id used below is one EC2 minted.
///
/// `routed` gives it an internet gateway and a default route to it, which is the route a task's
/// image fetch from a public registry travels over; without one the VPC carries no route off
/// itself at all.
async fn seed_network(router: &MultiServiceRouter, routed: bool) -> Network {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", VPC_CIDR)]).await,
        "vpcId",
    );
    let mut subnets = Vec::new();
    for (cidr, zone) in SUBNET_CIDRS {
        subnets.push(element(
            &ec2(
                router,
                "CreateSubnet",
                &[
                    ("VpcId", vpc.as_str()),
                    ("CidrBlock", cidr),
                    ("AvailabilityZone", zone),
                ],
            )
            .await,
            "subnetId",
        ));
    }
    if routed {
        route_off_the_vpc(router, &vpc, &subnets).await;
    }
    let group = security_group(
        router,
        &vpc,
        "taskset-body-group",
        "the tasks and the load balancer",
    )
    .await;
    ec2(
        router,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", "0"),
            ("IpPermissions.1.ToPort", "65535"),
            ("IpPermissions.1.Groups.1.GroupId", group.as_str()),
        ],
    )
    .await;
    // The pair of groups a deployment arranges: clients reach the load balancer, and the load
    // balancer reaches the tasks. The rules are written the way a deployment writes them — the
    // task group names the load balancer's GROUP as its source, not an address — which is what
    // decides whether the forward and the health check of such a target arrive.
    let alb_group = security_group(router, &vpc, "taskset-body-alb-group", "the clients").await;
    ec2(
        router,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", alb_group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", "0"),
            ("IpPermissions.1.ToPort", "65535"),
            ("IpPermissions.1.IpRanges.1.CidrIp", "0.0.0.0/0"),
        ],
    )
    .await;
    let task_group = security_group(router, &vpc, "taskset-body-task-group", "the tasks").await;
    ec2(
        router,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", task_group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", "0"),
            ("IpPermissions.1.ToPort", "65535"),
            ("IpPermissions.1.Groups.1.GroupId", alb_group.as_str()),
        ],
    )
    .await;
    Network {
        vpc,
        subnets,
        group,
        alb_group,
        task_group,
    }
}

/// Create one security group of `vpc` and answer its `GroupId`.
async fn security_group(
    router: &MultiServiceRouter,
    vpc: &str,
    name: &str,
    description: &str,
) -> String {
    element(
        &ec2(
            router,
            "CreateSecurityGroup",
            &[
                ("GroupName", name),
                ("GroupDescription", description),
                ("VpcId", vpc),
            ],
        )
        .await,
        "groupId",
    )
}

/// Give `vpc` a route OFF itself: an internet gateway attached to it, and a route table that
/// sends `0.0.0.0/0` to that gateway associated with every one of `subnets`.
async fn route_off_the_vpc(router: &MultiServiceRouter, vpc: &str, subnets: &[String]) {
    let gateway = element(
        &ec2(router, "CreateInternetGateway", &[]).await,
        "internetGatewayId",
    );
    ec2(
        router,
        "AttachInternetGateway",
        &[("InternetGatewayId", gateway.as_str()), ("VpcId", vpc)],
    )
    .await;
    let route_table = element(
        &ec2(router, "CreateRouteTable", &[("VpcId", vpc)]).await,
        "routeTableId",
    );
    ec2(
        router,
        "CreateRoute",
        &[
            ("RouteTableId", route_table.as_str()),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", gateway.as_str()),
        ],
    )
    .await;
    for subnet in subnets {
        ec2(
            router,
            "AssociateRouteTable",
            &[
                ("RouteTableId", route_table.as_str()),
                ("SubnetId", subnet.as_str()),
            ],
        )
        .await;
    }
}

/// The trust policy an Amazon ECS task execution role carries: the service principal Amazon
/// ECS assumes it as ("the Amazon ECS container agent ... makes calls to the Amazon ECS API on
/// your behalf", `RegisterTaskDefinition$executionRoleArn`).
const EXECUTION_ROLE_TRUST: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ecs-tasks.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The AWS managed policy a task execution role is given: the one the Amazon ECS developer
/// guide names for it, which grants the image pull and the log writes a task's launch needs.
const EXECUTION_ROLE_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy";

/// Create the task execution role one row's revisions name, and answer its ARN: a role Amazon
/// ECS may assume, carrying the managed policy the developer guide names for it and nothing
/// else — the way a deployment arranges it.
async fn execution_role(router: &MultiServiceRouter, name: &str) -> String {
    let created = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name),
            ("AssumeRolePolicyDocument", EXECUTION_ROLE_TRUST),
        ],
    )
    .await;
    let arn = element(&created, "Arn");
    iam(
        router,
        "AttachRolePolicy",
        &[("RoleName", name), ("PolicyArn", EXECUTION_ROLE_POLICY)],
    )
    .await;
    arn
}

/// The command the row's container runs: it writes `body` as the document its server answers
/// `/` with and then runs that server in the FOREGROUND, which is what keeps the task running
/// and what answers both the load balancer's forward and its health check.
///
/// The small server's own invocation names the port and the directory it serves; the web server
/// image's is the foreground command that image declares, which serves the directory the image
/// ships on the port its shipped configuration listens on.
fn serving_command(row: &Row, body: &str) -> Vec<String> {
    let root = row.server.document_root();
    let program = match row.server {
        Server::SmallServer => format!(
            "mkdir -p {root}\n\
             echo {body} > {root}/index.html\n\
             exec httpd -f -p {port} -h {root}\n",
            port = row.port
        ),
        Server::ImageServer => format!(
            "echo {body} > {root}/index.html\n\
             exec nginx -g 'daemon off;'\n"
        ),
    };
    vec!["/bin/sh".to_string(), "-c".to_string(), program]
}

/// Register one revision of the row's family whose container serves `body` on the row's port,
/// and answer its ARN. `execution_role_arn` is the role the launch's image pull is made as,
/// for a row that names one.
async fn register_revision(
    router: &MultiServiceRouter,
    row: &Row,
    body: &str,
    execution_role_arn: Option<&str>,
) -> String {
    let mut definition = json!({
        "family": FAMILY,
        "networkMode": "awsvpc",
        "requiresCompatibilities": ["FARGATE"],
        "cpu": "256",
        "memory": "512",
        "containerDefinitions": [{
            "name": CONTAINER,
            "image": row.server.image(),
            "command": serving_command(row, body),
            "portMappings": [{ "containerPort": row.port, "protocol": "tcp" }],
        }],
    });
    if let Some(role_arn) = execution_role_arn {
        definition["executionRoleArn"] = json!(role_arn);
    }
    let registered = ecs_ok(router, "RegisterTaskDefinition", definition).await;
    registered["taskDefinition"]["taskDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: no taskDefinitionArn in {registered}", row.case))
        .to_string()
}

/// Create one `ip` target group of the row's port in `network`'s VPC and answer its ARN.
async fn target_group(
    router: &MultiServiceRouter,
    network: &Network,
    row: &Row,
    name: &str,
) -> String {
    let created = elbv2(
        router,
        "CreateTargetGroup",
        &[
            ("Name", name),
            ("Protocol", "HTTP"),
            ("Port", &row.port.to_string()),
            ("TargetType", "ip"),
            ("VpcId", network.vpc.as_str()),
            ("HealthCheckProtocol", "HTTP"),
            ("HealthCheckPath", row.health_check_path),
        ],
    )
    .await;
    opt_element(&created, "TargetGroupArn")
        .unwrap_or_else(|| panic!("case {:?}: no TargetGroupArn for {name}", row.case))
}

/// The load balancer this row's clients address: its ARN, the address it PUBLISHED, and the
/// listener that carries its production traffic to `blue`.
struct Deployed {
    dns_name: String,
    listener: String,
}

/// Create the load balancer and its one production listener, forwarding to `blue`.
async fn production_listener(
    router: &MultiServiceRouter,
    network: &Network,
    row: &Row,
    blue: &str,
) -> Deployed {
    let mut form = vec![
        ("Name", row.load_balancer.to_string()),
        ("Subnets.member.1", network.subnets[0].clone()),
        ("Subnets.member.2", network.subnets[1].clone()),
        ("SecurityGroups.member.1", network.load_balancer_group(row).to_string()),
    ];
    if let Some(scheme) = row.scheme {
        form.push(("Scheme", scheme.to_string()));
    }
    let parameters: Vec<(&str, &str)> = form
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    let created = elbv2(router, "CreateLoadBalancer", &parameters).await;
    let load_balancer = element(&created, "LoadBalancerArn");
    let dns_name = element(&created, "DNSName");
    let listener = elbv2(
        router,
        "CreateListener",
        &[
            ("LoadBalancerArn", load_balancer.as_str()),
            ("Protocol", "HTTP"),
            ("Port", &row.port.to_string()),
            ("DefaultActions.member.1.Type", "forward"),
            ("DefaultActions.member.1.TargetGroupArn", blue),
        ],
    )
    .await;
    Deployed {
        dns_name,
        listener: element(&listener, "ListenerArn"),
    }
}

/// One request a CLIENT of the load balancer sends: no credential of any kind, addressed to the
/// value the control plane published, answered with the status and the body the plane served.
async fn client_get(router: &MultiServiceRouter, dns_name: &str, path: &str) -> (u16, String) {
    let request = http::Request::builder()
        .method("GET")
        .uri(format!("http://{dns_name}{path}"))
        .header("host", dns_name)
        .body(Bytes::new())
        .expect("a well-formed data-plane request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One request a CLIENT of the load balancer sends OVER A CONNECTION it dialled itself, to the
/// very address the control plane published — which is what a customer of this emulator holding
/// `LoadBalancer$DNSName` does with it. Answers the status and the body off the connection.
///
/// Only the PORT is taken from the published address: the core binds its listeners on loopback,
/// so the dial is to this machine — and that the published HOST is one this machine answers at
/// is asserted beside the dial.
async fn dialled_get(case: &str, published: &str, path: &str) -> (u16, String) {
    // The host and the port the published value spells. Read here rather than through the
    // workspace's own reading of an address (`service_common::data_plane_addressing`) for the
    // reason `all/query_wire.rs` states: `core/router/Cargo.toml` is a pinned path in this
    // repository, so this test crate can take no further dependency — but the CORE's reading of
    // which hosts it answers at is on the crate it already has.
    let (host, port) = published.rsplit_once(':').unwrap_or_else(|| {
        panic!("case {case:?}: the published address {published:?} carries no port to dial")
    });
    assert!(
        emulator_server::is_loopback_host(host),
        "case {case:?}: the published address {published:?} must be one a client out of this \
         process can address"
    );
    let port = port.parse::<u16>().unwrap_or_else(|error| {
        panic!("case {case:?}: the published address {published:?} names no port: {error}")
    });
    let dial = Duration::from_secs(10);
    let mut stream = tokio::time::timeout(
        dial,
        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
    )
    .await
    .unwrap_or_else(|_| panic!("case {case:?}: {published} did not accept a connection"))
    .unwrap_or_else(|error| panic!("case {case:?}: {published} refused a connection: {error}"));
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: {published}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the request was not sent: {error}"));
    let mut answer = Vec::new();
    tokio::time::timeout(dial, stream.read_to_end(&mut answer))
        .await
        .unwrap_or_else(|_| panic!("case {case:?}: {published} did not answer in time"))
        .unwrap_or_else(|error| panic!("case {case:?}: the answer was not read: {error}"));
    let raw = String::from_utf8_lossy(&answer).to_string();
    let status = raw
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("case {case:?}: no status line in {raw:?}"));
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_head, body)| body.to_string())
        .unwrap_or_default();
    (status, body)
}

/// The target groups the listener `arn` forwards its production traffic to now.
async fn production_route(router: &MultiServiceRouter, arn: &str) -> Vec<String> {
    let described = elbv2(router, "DescribeListeners", &[("ListenerArns.member.1", arn)]).await;
    let Some(actions) = block_of(&described, "DefaultActions") else {
        return Vec::new();
    };
    elements(actions, "TargetGroupArn")
}

/// What one task set of the row's service reports: its status and the revision it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TaskSetView {
    status: String,
    revision: String,
    running: i64,
}

/// The task sets the row's service holds, keyed by id.
async fn task_sets(router: &MultiServiceRouter, row: &Row) -> BTreeMap<String, TaskSetView> {
    let described = ecs_ok(
        router,
        "DescribeTaskSets",
        json!({ "cluster": CLUSTER, "service": row.service_name }),
    )
    .await;
    described["taskSets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|task_set| {
            Some((
                task_set["id"].as_str()?.to_string(),
                TaskSetView {
                    status: task_set["status"].as_str().unwrap_or_default().to_string(),
                    revision: task_set["taskDefinition"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    running: task_set["runningCount"].as_i64().unwrap_or_default(),
                },
            ))
        })
        .collect()
}

/// Look again until `look` holds, answering what it held of.
async fn poll_until<T, F, Fut>(case: &str, what: &str, mut look: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    let deadline = Instant::now() + DEADLINE;
    loop {
        if let Some(settled) = look().await {
            return settled;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {what}"
        );
        tokio::time::sleep(POLL).await;
    }
}

#[tokio::test]
async fn the_listener_answers_with_the_task_sets_own_served_body() {
    for row in &ROWS {
        let router = emulator();
        let network = seed_network(&router, row.routed).await;
        let state = seed_row(&router, &network, row).await;
        // The cause this suite is here for: a client of the published address reads the body
        // the task behind the production target group serves.
        let answered = poll_until(row.case, "the listener to serve the origin body", || async {
            let (status, body) = client_get(&router, &state.deployed.dns_name, "/").await;
            (status == 200 && body.trim() == row.origin_body).then_some((status, body))
        })
        .await;
        assert_eq!(
            (answered.0, answered.1.trim()),
            (200, row.origin_body),
            "case {:?}: the listener answers with the task set's own document",
            row.case
        );
        // And the same answer comes back to a client that DIALS the published address itself,
        // which is what a customer of this emulator holding `DNSName` does with it.
        let dialled = dialled_get(row.case, &state.deployed.dns_name, "/").await;
        assert_eq!(
            (dialled.0, dialled.1.trim()),
            (200, row.origin_body),
            "case {:?}: the published address answers a dialled client with the task set's \
             own document",
            row.case
        );
    }
}

#[tokio::test]
async fn an_all_at_once_cutover_moves_the_listener_onto_the_replacement_task_sets_body() {
    // Only a service whose deployment controller is CodeDeploy's can be deployed by CodeDeploy
    // at all: an `EXTERNAL` service's task sets are the caller's own to install and replace.
    for row in ROWS.iter().filter(|row| row.cutover) {
        let router = emulator();
        let network = seed_network(&router, row.routed).await;
        let state = seed_row(&router, &network, row).await;
        let case = row.case;

        // The origin body first, so the cutover below is a CHANGE of what the listener serves
        // rather than the first thing it ever served.
        poll_until(case, "the listener to serve the origin body", || async {
            let (status, body) = client_get(&router, &state.deployed.dns_name, "/").await;
            (status == 200 && body.trim() == row.origin_body).then_some(())
        })
        .await;

        // The deployment group: the service it targets, the pair of target groups its traffic
        // moves between, and the listener that carries it.
        codedeploy_ok(
            &router,
            "CreateApplication",
            json!({ "applicationName": row.application, "computePlatform": "ECS" }),
        )
        .await;
        codedeploy_ok(
            &router,
            "CreateDeploymentGroup",
            json!({
                "applicationName": row.application,
                "deploymentGroupName": row.group,
                "serviceRoleArn": format!("arn:aws:iam::123456789012:role/{}", row.group),
                "deploymentStyle": {
                    "deploymentType": "BLUE_GREEN",
                    "deploymentOption": "WITH_TRAFFIC_CONTROL",
                },
                "blueGreenDeploymentConfiguration": {
                    "terminateBlueInstancesOnDeploymentSuccess": {
                        "action": "TERMINATE",
                        "terminationWaitTimeInMinutes": 0,
                    },
                },
                "ecsServices": [{ "clusterName": CLUSTER, "serviceName": row.service_name }],
                "loadBalancerInfo": {
                    "targetGroupPairInfoList": [{
                        "targetGroups": [
                            { "name": row.blue_group },
                            { "name": row.green_group },
                        ],
                        "prodTrafficRoute": { "listenerArns": [state.deployed.listener] },
                    }],
                },
            }),
        )
        .await;
        let app_spec = format!(
            "version: 0.0\n\
             Resources:\n\
             \x20 - TargetService:\n\
             \x20     Type: AWS::ECS::Service\n\
             \x20     Properties:\n\
             \x20       TaskDefinition: {revision}\n\
             \x20       LoadBalancerInfo:\n\
             \x20         ContainerName: {CONTAINER}\n\
             \x20         ContainerPort: {port}\n",
            revision = state.replacement_revision,
            port = row.port,
        );
        let deployment = codedeploy_ok(
            &router,
            "CreateDeployment",
            json!({
                "applicationName": row.application,
                "deploymentGroupName": row.group,
                "deploymentConfigName": "CodeDeployDefault.ECSAllAtOnce",
                "revision": {
                    "revisionType": "AppSpecContent",
                    "appSpecContent": { "content": app_spec },
                },
            }),
        )
        .await;
        let deployment_id = deployment["deploymentId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no deploymentId in {deployment}"))
            .to_string();

        // What the cutover is FOR: the same listener, the same published address, and the
        // replacement task set's own document coming back instead of the origin's.
        let served = poll_until(case, "the listener to serve the replacement body", || async {
            let (status, body) = client_get(&router, &state.deployed.dns_name, "/").await;
            (status == 200 && body.trim() == row.replacement_body).then_some((status, body))
        })
        .await;
        assert_eq!(
            (served.0, served.1.trim()),
            (200, row.replacement_body),
            "case {case:?}: the listener answers with the replacement task set's document"
        );

        // And the control plane agrees about which task set that was: the task set behind the
        // body is the PRIMARY one, running the revision the AppSpec named, and the production
        // route the listener carries names the replacement group
        // (`codedeploy_ecs_blue_green_moves_the_production_listener` holds the increments that
        // route moves in).
        let route = production_route(&router, &state.deployed.listener).await;
        assert!(
            route.contains(&state.green),
            "case {case:?}: the production route names the replacement group, got {route:?}"
        );
        let pinned = poll_until(case, "the replacement task set to be PRIMARY", || async {
            task_sets(&router, row)
                .await
                .into_values()
                .find(|held| {
                    held.status == PRIMARY && held.revision == state.replacement_revision
                })
        })
        .await;
        assert_eq!(
            pinned.running, row.desired,
            "case {case:?}: the primary task set holds the count the service wants, got {pinned:?}"
        );
        let finished = poll_until(case, "the deployment to reach a terminal status", || async {
            let read = codedeploy_ok(
                &router,
                "GetDeployment",
                json!({ "deploymentId": deployment_id }),
            )
            .await;
            (!read["deploymentInfo"]["completeTime"].is_null()).then_some(read)
        })
        .await;
        assert_eq!(
            finished["deploymentInfo"]["status"].as_str(),
            Some(SUCCEEDED),
            "case {case:?}: expected a deployment that succeeded, got {finished}"
        );
    }
}

/// What one row stands up before anything is asserted of it.
struct RowState {
    deployed: Deployed,
    green: String,
    replacement_revision: String,
}

/// Stand up one row: its cluster, its two revisions, its pair of target groups, its load
/// balancer and listener, and the service whose task set serves the origin body — then wait
/// until that task set really runs the tasks it wants.
async fn seed_row(router: &MultiServiceRouter, network: &Network, row: &Row) -> RowState {
    let case = row.case;
    ecs_ok(router, "CreateCluster", json!({ "clusterName": CLUSTER })).await;
    // The role a row's image pull is made as, where the row names one.
    let role_arn = match row.execution_role {
        true => Some(execution_role(router, &format!("{}-exec", row.service_name)).await),
        false => None,
    };
    let origin_revision =
        register_revision(router, row, row.origin_body, role_arn.as_deref()).await;
    let replacement_revision =
        register_revision(router, row, row.replacement_body, role_arn.as_deref()).await;
    let blue = target_group(router, network, row, row.blue_group).await;
    let green = target_group(router, network, row, row.green_group).await;
    let deployed = production_listener(router, network, row, &blue).await;

    let network_configuration = json!({
        "awsvpcConfiguration": {
            "subnets": network.subnets,
            "securityGroups": [network.task_group(row)],
            "assignPublicIp": "ENABLED",
        }
    });
    let load_balancers = json!([{
        "targetGroupArn": blue,
        "containerName": CONTAINER,
        "containerPort": row.port,
    }]);
    let mut create = json!({
        "cluster": CLUSTER,
        "serviceName": row.service_name,
        "desiredCount": row.desired,
        "launchType": "FARGATE",
        "deploymentController": { "type": row.controller },
        "networkConfiguration": network_configuration,
        "loadBalancers": load_balancers,
    });
    // A `CODE_DEPLOY` service names the revision its own original task set runs; an `EXTERNAL`
    // one names none, because the task set created below is what runs it.
    if !row.creates_its_task_set() {
        create["taskDefinition"] = json!(origin_revision);
    }
    ecs_ok(router, "CreateService", create).await;
    if row.creates_its_task_set() || row.extra_task_set {
        ecs_ok(
            router,
            "CreateTaskSet",
            json!({
                "cluster": CLUSTER,
                "service": row.service_name,
                "taskDefinition": origin_revision,
                "launchType": "FARGATE",
                "networkConfiguration": network_configuration,
                "loadBalancers": load_balancers,
                "scale": { "unit": "PERCENT", "value": 100 },
            }),
        )
        .await;
    }
    // The tasks the origin task set wants, running: a task that has not started serves
    // nothing, so nothing below is asserted before they do.
    poll_until(case, "the origin task set to run its tasks", || async {
        task_sets(router, row)
            .await
            .into_values()
            .find(|held| held.revision == origin_revision && held.running == row.desired)
    })
    .await;
    RowState {
        deployed,
        green,
        replacement_revision,
    }
}
