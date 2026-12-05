// SPDX-License-Identifier: CC0-1.0

//! The task a Fargate SERVICE places delivers the startup output of the server its IMAGE
//! declares the command for, to the group its `awslogs` configuration names.
//!
//! RULE: a container runs the program its definition names and, where it names none, "the
//! default command from the Docker image" (`ContainerOverride$command`) — so a revision carrying
//! neither `command` nor `entryPoint` runs the server its image ships. A server that starts
//! writes its OWN startup output, and the `awslogs` driver "sends container logs to Amazon
//! CloudWatch Logs", so those lines are events of the stream that driver created, readable with
//! `FilterLogEvents` under the prefix the configuration states — whichever server of the catalog
//! the image ships, and whether its command came from the image or from the definition. What is
//! written is each server's own: the nginx master logs the notice it writes once its workers are
//! up, and the Apache HTTP Server, which has no `ServerName` in the configuration its image
//! ships, logs the notice naming the address it fell back to instead — the address of the
//! interface the task was allocated.
//!
//! Why a SERVICE rather than a standalone task: a scheduler-placed task is the shape a client
//! deploys and then polls — `ListTasks(cluster, serviceName)` for the placement, `DescribeTasks`
//! for its launch state, and the log group for what its container wrote — and the only evidence
//! that such a container is really serving rather than merely reported `RUNNING` is what that
//! stream holds. A stream holding nothing leaves such a client polling for a condition that
//! never comes.
//!
//! Sources: `smithy_query(query="shape",shape="ContainerDefinition")` for `command`,
//! `entryPoint` and `logConfiguration`; `smithy_query(query="operation",operation="ListTasks")`
//! for `cluster`/`serviceName` and `taskArns`; `smithy_query(query="shape",shape="Task")` for
//! `lastStatus` and the attachment details an `awsvpc` placement reports.
//!
//! Four crates have to agree for that to hold, which is why this suite lives here: Amazon ECS
//! owns the service, the task, the interface its placement is allocated and the container's
//! program, CloudWatch Logs owns the group, the stream and the events, IAM holds the execution
//! role the driver is initialised as, and Amazon EC2 owns the network the placement resolves
//! against. Everything is driven through the real operations on ONE engine, so every assertion
//! is about what each service persisted.
//!
//! The rows differ along what the rule generalises over: which server the image ships (the two
//! of the catalog), WHO publishes that image (the official repository's `library/` path, and the
//! publisher's own repository in the public gallery), and where the command came from (the
//! image's own, and the same invocation written out in the definition).
//!
//! Every clock-owed move — the placement the scheduler makes, the interface the task is
//! allocated, its start and the delivery into its stream — is POLLED for until it holds, never
//! slept for, and the deadline is only here so a failure is a failure rather than a hang:
//! nothing asserts how long anything took.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element readers this test crate keeps for awsQuery suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{element, elements, form_encode};

/// The region every request below is signed for.
const REGION: &str = "us-east-1";

/// The `X-Amz-Target` prefixes the two awsJson services name an operation under.
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// The API versions the two Query services' bodies carry.
const EC2_VERSION: &str = "2016-11-15";
const IAM_VERSION: &str = "2010-05-08";

/// The cluster every service below runs in, and the one group every driver delivers to: each
/// row names its own stream prefix, so one group holds one row's stream without collision.
const CLUSTER: &str = "image-declared-server";
const LOG_GROUP: &str = "/ecs/image-declared-server";

/// The one container of every revision below.
const CONTAINER: &str = "app";

/// The task execution role the Fargate placements below run under, and the trust policy that
/// lets Amazon ECS assume it — the principal the `awslogs` driver's own stream creation and
/// delivery are made as.
const EXECUTION_ROLE_NAME: &str = "ecsTaskExecutionRole";
const EXECUTION_ROLE_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ecs-tasks.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The managed policy AWS publishes for exactly that role, which is how its own templates grant
/// it the `logs:CreateLogStream` / `logs:PutLogEvents` the driver needs.
const EXECUTION_ROLE_POLICY_ARN: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy";

/// `Task$lastStatus` of a task whose containers have started.
const RUNNING: &str = "RUNNING";

/// How long a wait keeps looking for the clock-owed moves this suite depends on, and how often
/// it looks again. Many times the span those moves take: the deadline is only here so a failure
/// is a failure rather than a hang, and every wait looks for its CONDITION.
const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(100);

/// What the nginx master's startup notice carries after the instant it was logged at — the form
/// every line of that error log takes. Spelled out here rather than imported, so a wrong notice
/// in the implementation cannot make this suite pass.
const NGINX_NOTICE_TAIL: &str = "[notice] 1#1: start worker processes";

/// What the Apache HTTP Server's own startup notice carries either side of the ADDRESS it fell
/// back to, spelled out here for the same reason.
const APACHE_NOTICE_HEAD: &str =
    "AH00558: httpd: Could not reliably determine the server's fully qualified domain name, \
     using ";
const APACHE_NOTICE_TAIL: &str =
    ". Set the 'ServerName' directive globally to suppress this message";

/// Which server's startup notice one row's stream must hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notice {
    /// The nginx master's, whose head is this run's own instant and so is read by its SHAPE.
    Nginx,
    /// The Apache HTTP Server's, which names the address of the interface the task was
    /// allocated.
    Apache,
}

/// One row: the image a revision names, whether the revision writes the command out itself, and
/// the notice the placed task's stream must then hold.
struct Row {
    case: &'static str,
    image: &'static str,
    /// The `command` the revision carries, and `None` for a revision that names none — which is
    /// what makes the container run the command its IMAGE declares.
    command: Option<&'static [&'static str]>,
    notice: Notice,
    family: &'static str,
    service: &'static str,
    /// The `awslogs-stream-prefix` this row's configuration names, the first segment of the
    /// stream its container delivers to.
    prefix: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "the Apache HTTP Server image's own command, which the revision names none of",
        image: "public.ecr.aws/docker/library/httpd:latest",
        command: None,
        notice: Notice::Apache,
        family: "declared-httpd",
        service: "declared-httpd-svc",
        prefix: "app",
    },
    Row {
        case: "the same server, with the image's command written out in the revision",
        image: "public.ecr.aws/docker/library/httpd:2.4",
        command: Some(&["httpd-foreground"]),
        notice: Notice::Apache,
        family: "written-httpd",
        service: "written-httpd-svc",
        prefix: "written",
    },
    Row {
        case: "the other server of the catalog, from the official image's own repository",
        image: "public.ecr.aws/docker/library/nginx:1.27",
        command: None,
        notice: Notice::Nginx,
        family: "declared-nginx",
        service: "declared-nginx-svc",
        prefix: "nginx",
    },
    Row {
        case: "the same server from the publisher's own repository in the public gallery",
        image: "public.ecr.aws/nginx/nginx:stable",
        command: None,
        notice: Notice::Nginx,
        family: "gallery-nginx",
        service: "gallery-nginx-svc",
        prefix: "gallery",
    },
];

/// How long the instant at the head of an nginx error-log line is: `2026/11/08 19:18:14`, the
/// calendar date and the time of day that log spells, separated by one space.
const NGINX_INSTANT_CHARS: usize = 19;

/// Whether `message` is the notice the nginx master logs once its workers are up: an instant of
/// the form its error log spells, then [`NGINX_NOTICE_TAIL`].
///
/// The INSTANT is this run's own — the moment the server started — so it is read by its shape
/// rather than compared against a value.
fn is_nginx_notice(message: &str) -> bool {
    let Some((instant, tail)) = message.split_once(' ').and_then(|(date, rest)| {
        rest.split_once(' ')
            .map(|(time, tail)| (format!("{date} {time}"), tail))
    }) else {
        return false;
    };
    if instant.chars().count() != NGINX_INSTANT_CHARS {
        return false;
    }
    let shaped = instant
        .chars()
        .enumerate()
        .all(|(index, character)| match index {
            4 | 7 => character == '/',
            10 => character == ' ',
            13 | 16 => character == ':',
            _ => character.is_ascii_digit(),
        });
    shaped && tail == NGINX_NOTICE_TAIL
}

/// Whether `message` is the notice `notice` describes, for a task allocated the interface at
/// `address`.
fn is_notice(notice: Notice, message: &str, address: &str) -> bool {
    match notice {
        Notice::Nginx => is_nginx_notice(message),
        Notice::Apache => message == format!("{APACHE_NOTICE_HEAD}{address}{APACHE_NOTICE_TAIL}"),
    }
}

/// The emulator with the services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: this router runs with request authentication
/// off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one operation on a service whose model declares a Query protocol, answered with its XML
/// body.
async fn query(
    router: &MultiServiceRouter,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one operation on a service whose model declares awsJson1_1.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(request.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let payload: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, payload)
}

/// Call one Amazon ECS operation that must succeed, and answer its payload.
async fn ecs_ok(router: &MultiServiceRouter, case: &str, operation: &str, request: &Value) -> Value {
    let (status, payload) = json_call(router, "ecs", ECS_TARGET_PREFIX, operation, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ECS {operation}, got {status} with {payload}"
    );
    payload
}

/// Call one CloudWatch Logs operation that must succeed, and answer its payload.
async fn logs_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: &Value,
) -> Value {
    let (status, payload) = json_call(router, "logs", LOGS_TARGET_PREFIX, operation, request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from logs {operation}, got {status} with {payload}"
    );
    payload
}

/// The account's own default subnets, read out of Amazon EC2 rather than invented — the network
/// an `awsvpc` placement of this account resolves against.
async fn default_subnets(router: &MultiServiceRouter) -> Vec<String> {
    let (status, body) = query(
        router,
        "ec2",
        EC2_VERSION,
        "DescribeSubnets",
        &[
            ("Filter.1.Name", "default-for-az"),
            ("Filter.1.Value.1", "true"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected 200 from DescribeSubnets, got {status} with body {body}"
    );
    let subnets = elements(&body, "subnetId");
    assert!(
        !subnets.is_empty(),
        "setup: the account must hold default subnets, got {subnets:?}"
    );
    subnets
}

/// Create the task execution role the placements run under, with AWS's own managed policy for it
/// attached, and answer the ARN IAM itself minted for it.
async fn execution_role(router: &MultiServiceRouter) -> String {
    let (status, created) = query(
        router,
        "iam",
        IAM_VERSION,
        "CreateRole",
        &[
            ("RoleName", EXECUTION_ROLE_NAME),
            ("AssumeRolePolicyDocument", EXECUTION_ROLE_TRUST_POLICY),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected 200 from CreateRole, got {status} with body {created}"
    );
    let arn = element(&created, "Arn");
    let (status, attached) = query(
        router,
        "iam",
        IAM_VERSION,
        "AttachRolePolicy",
        &[
            ("RoleName", EXECUTION_ROLE_NAME),
            ("PolicyArn", EXECUTION_ROLE_POLICY_ARN),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected 200 from AttachRolePolicy, got {status} with body {attached}"
    );
    arn
}

/// Register one row's revision and create the service whose scheduler places its task.
async fn deploy(router: &MultiServiceRouter, row: &Row, role_arn: &str, subnets: &[String]) {
    let case = row.case;
    let mut container = json!({
        "name": CONTAINER,
        "image": row.image,
        "essential": true,
        "logConfiguration": {
            "logDriver": "awslogs",
            "options": {
                "awslogs-group": LOG_GROUP,
                "awslogs-region": REGION,
                "awslogs-stream-prefix": row.prefix,
            },
        },
    });
    if let Some(command) = row.command {
        container["command"] = json!(command);
    }
    ecs_ok(
        router,
        case,
        "RegisterTaskDefinition",
        &json!({
            "family": row.family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": role_arn,
            "containerDefinitions": [container],
        }),
    )
    .await;
    ecs_ok(
        router,
        case,
        "CreateService",
        &json!({
            "cluster": CLUSTER,
            "serviceName": row.service,
            "taskDefinition": row.family,
            "desiredCount": 1,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": subnets,
                    "assignPublicIp": "ENABLED",
                }
            },
        }),
    )
    .await;
}

/// The ARNs `ListTasks` reports for one row's service, looked at again until at least one
/// appears or the deadline passes: the scheduler places the task the clock owes, so what is
/// waited for is the CONDITION rather than a span of it.
async fn placed_task(router: &MultiServiceRouter, row: &Row) -> String {
    let case = row.case;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let listed = ecs_ok(
            router,
            case,
            "ListTasks",
            &json!({ "cluster": CLUSTER, "serviceName": row.service }),
        )
        .await;
        if let Some(arn) = listed["taskArns"][0].as_str() {
            return arn.to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the service placed no task, last listing was {listed}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// One task read again until it reports `RUNNING`, so what is asserted afterwards is what a
/// started container delivered rather than a reading taken before anything of it ran.
async fn running_task(router: &MultiServiceRouter, case: &str, task_arn: &str) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = ecs_ok(
            router,
            case,
            "DescribeTasks",
            &json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        )
        .await;
        let task = described["tasks"][0].clone();
        if task["lastStatus"].as_str() == Some(RUNNING) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the placed task never reached {RUNNING}, last describe was \
             {described}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The `privateIPv4Address` the attachments of `task` report: the address of the interface its
/// `awsvpc` placement was allocated, which is where its server is reached and the one a server
/// with no name of its own serves under.
fn task_address(task: &Value) -> String {
    task["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|attachment| attachment["details"].as_array().into_iter().flatten())
        .find(|detail| detail["name"].as_str() == Some("privateIPv4Address"))
        .and_then(|detail| detail["value"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// The messages `FilterLogEvents` reports for one row's stream prefix, looked at again until the
/// group holds at least one or the deadline passes — the read a client watching such a container
/// makes.
async fn delivered_messages(router: &MultiServiceRouter, row: &Row) -> Vec<String> {
    let case = row.case;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let filtered = logs_ok(
            router,
            case,
            "FilterLogEvents",
            &json!({
                "logGroupName": LOG_GROUP,
                "logStreamNamePrefix": row.prefix,
            }),
        )
        .await;
        let messages: Vec<String> = filtered["events"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|event| event["message"].as_str())
            .map(str::to_string)
            .collect();
        if !messages.is_empty() || Instant::now() >= deadline {
            return messages;
        }
        tokio::time::sleep(POLL).await;
    }
}

#[tokio::test]
async fn a_scheduler_placed_task_delivers_the_startup_output_of_the_server_its_image_ships() {
    let router = build_router();
    let subnets = default_subnets(&router).await;
    let role_arn = execution_role(&router).await;
    ecs_ok(
        &router,
        "the cluster every row's service runs in",
        "CreateCluster",
        &json!({ "clusterName": CLUSTER }),
    )
    .await;
    logs_ok(
        &router,
        "the group every row's driver delivers to",
        "CreateLogGroup",
        &json!({ "logGroupName": LOG_GROUP }),
    )
    .await;

    // Every row's service is created up front, so the clock-owed work of all of them falls due
    // at once rather than one row's wait after another's.
    for row in ROWS {
        deploy(&router, row, &role_arn, &subnets).await;
    }

    for row in ROWS {
        let case = row.case;
        let task_arn = placed_task(&router, row).await;
        let task = running_task(&router, case, &task_arn).await;
        let address = task_address(&task);
        assert!(
            !address.is_empty(),
            "case {case:?}: the placed task's interface must report an address, got {task}"
        );
        let messages = delivered_messages(&router, row).await;
        assert!(
            messages
                .iter()
                .any(|message| is_notice(row.notice, message, &address)),
            "case {case:?}: expected the {:?} startup notice among the events of the {:?} \
             streams of {LOG_GROUP}, got {messages:?} for a task at {address}",
            row.notice,
            row.prefix
        );
    }
}
