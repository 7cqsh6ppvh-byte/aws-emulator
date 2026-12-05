// SPDX-License-Identifier: CC0-1.0

//! The task a stack-deployed Fargate SERVICE places delivers the startup output of the server
//! its IMAGE ships, into the log group the same stack declared.
//!
//! RULE: a container runs the program its definition names and, where it names none, "the
//! default command from the Docker image" (`ContainerOverride$command`) — so an
//! `AWS::ECS::TaskDefinition` whose container declares neither `Command` nor `EntryPoint` runs
//! the server its image ships, and that server's own startup output is delivered to the group
//! its `awslogs` configuration names, as one event per line, readable with `FilterLogEvents`
//! under the stream prefix that configuration states. Each server writes its OWN output: the
//! nginx master logs the notice it writes once its workers are up, and the Apache HTTP Server,
//! which has no `ServerName` in the configuration its image ships, logs the notice naming the
//! address it fell back to instead.
//!
//! What this adds to the suites beside it: the whole walk a client makes after `CreateStack` —
//! the service's placement through `ListTasks(cluster, serviceName)`, that task's launch state
//! through `DescribeTasks`, and the container's output through `FilterLogEvents` — over a stack
//! that names NONE of its resources, so every identifier the walk uses is one CloudFormation
//! generated, and over a revision that names no command, so what runs is the image's own
//! program. A stream that stays empty leaves such a client polling for a condition that never
//! comes.
//!
//! Sources: `smithy_query(query="shape",shape="ContainerDefinition")` for `command`,
//! `entryPoint` and `logConfiguration`; `smithy_query(query="operation",operation="ListTasks")`
//! for `cluster`/`serviceName` and `taskArns`; `smithy_query(query="shape",shape="Task")` for
//! `lastStatus` and the attachment details an `awsvpc` placement reports.
//!
//! The rows differ along which server the deployed image ships — the two of the catalog — which
//! is what decides the notice its stream then holds.
//!
//! Every clock-owed move — the stack's resources coming up, the placement the scheduler makes,
//! the task's start and the delivery into its stream — is POLLED for until it holds, never slept
//! for, and each deadline is only here so a failure is a failure rather than a hang: nothing
//! asserts how long anything took.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_and_ecs_service_resources::{ecs, json_call};
use crate::dynamodb_table_resources::failure_reasons;
use crate::stack_lifecycle::{
    acknowledging_iam, create_stack, ec2, output_value, router, settled_stack, xml_text,
};

/// How long a row waits for the clock-owed moves it depends on, and how often it looks again.
const DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(50);

/// `Task$lastStatus` of a task whose containers have started.
const RUNNING: &str = "RUNNING";

/// The status a create finishes in.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `awslogs-stream-prefix` every row's log configuration states, which is the first segment
/// of the stream its container delivers to.
const STREAM_PREFIX: &str = "app";

/// What the nginx master's startup notice carries after the instant it was logged at — the form
/// every line of that error log takes. Spelled out here rather than imported, so a wrong notice
/// in the implementation cannot make this suite pass.
const NGINX_NOTICE_TAIL: &str = "[notice] 1#1: start worker processes";

/// How long the instant at the head of such a line is: `2026/11/08 19:18:14`, the calendar date
/// and the time of day that log spells, separated by one space.
const NGINX_INSTANT_CHARS: usize = 19;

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

/// One row: the image the deployed revision names, and the notice the placed task's stream must
/// then hold.
struct Row {
    case: &'static str,
    image: &'static str,
    notice: Notice,
    stack: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a deployed service of the Apache HTTP Server image",
        image: "public.ecr.aws/docker/library/httpd:latest",
        notice: Notice::Apache,
        stack: "declared-server-httpd",
    },
    Row {
        case: "a deployed service of the other server of the catalog",
        image: "public.ecr.aws/docker/library/nginx:1.27",
        notice: Notice::Nginx,
        stack: "declared-server-nginx",
    },
];

/// The template one row deploys: a security group of the default VPC, a task execution role
/// whose only permissions are AWS's own managed policy for one, a log group, a cluster, a
/// FARGATE/`awsvpc` revision whose single container names NO command, and the service that
/// places its task. Nothing is named: every identifier the walk below uses is one
/// CloudFormation generated.
fn template(image: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Parameters": {
            "SubnetId": {"Type": "AWS::EC2::Subnet::Id"},
            "VpcId": {"Type": "AWS::EC2::VPC::Id"}
        },
        "Resources": {
            "TaskSecurityGroup": {
                "Type": "AWS::EC2::SecurityGroup",
                "Properties": {
                    "GroupDescription": "the placement the deployed service runs in",
                    "VpcId": {"Ref": "VpcId"}
                }
            },
            "ExecutionRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "ecs-tasks.amazonaws.com"},
                            "Action": "sts:AssumeRole"
                        }]
                    },
                    "ManagedPolicyArns": [
                        "arn:aws:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy"
                    ]
                }
            },
            "LogGroup": {
                "Type": "AWS::Logs::LogGroup",
                "Properties": {"RetentionInDays": 1}
            },
            "Cluster": {"Type": "AWS::ECS::Cluster"},
            "TaskDefinition": {
                "Type": "AWS::ECS::TaskDefinition",
                "Properties": {
                    "RequiresCompatibilities": ["FARGATE"],
                    "NetworkMode": "awsvpc",
                    "Cpu": "256",
                    "Memory": "512",
                    "ExecutionRoleArn": {"Fn::GetAtt": ["ExecutionRole", "Arn"]},
                    "ContainerDefinitions": [{
                        "Name": "app",
                        "Image": image,
                        "Essential": true,
                        "LogConfiguration": {
                            "LogDriver": "awslogs",
                            "Options": {
                                "awslogs-group": {"Ref": "LogGroup"},
                                "awslogs-region": {"Ref": "AWS::Region"},
                                "awslogs-stream-prefix": STREAM_PREFIX
                            }
                        }
                    }]
                }
            },
            "Service": {
                "Type": "AWS::ECS::Service",
                "Properties": {
                    "Cluster": {"Ref": "Cluster"},
                    "TaskDefinition": {"Ref": "TaskDefinition"},
                    "DesiredCount": 1,
                    "LaunchType": "FARGATE",
                    "NetworkConfiguration": {
                        "AwsvpcConfiguration": {
                            "AssignPublicIp": "ENABLED",
                            "Subnets": [{"Ref": "SubnetId"}],
                            "SecurityGroups": [{"Fn::GetAtt": ["TaskSecurityGroup", "GroupId"]}]
                        }
                    }
                }
            }
        },
        "Outputs": {
            "ClusterOut": {"Value": {"Fn::GetAtt": ["Cluster", "Arn"]}},
            "ServiceOut": {"Value": {"Fn::GetAtt": ["Service", "Name"]}},
            "LogGroupOut": {"Value": {"Ref": "LogGroup"}}
        }
    })
    .to_string()
}

/// One CloudWatch Logs call over the same router, answered with its status and parsed body.
async fn logs(router: &MultiServiceRouter, operation: &str, request: &Value) -> (u16, Value) {
    json_call(
        router,
        "logs",
        "application/x-amz-json-1.1",
        &format!("Logs_20140328.{operation}"),
        request,
    )
    .await
}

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

/// The default VPC of this account and one of its subnets, read out of Amazon EC2 itself the way
/// a client picks an existing placement before it deploys a stack.
async fn placement(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let described = ec2(
        router,
        "DescribeVpcs",
        &[("Filter.1.Name", "isDefault"), ("Filter.1.Value.1", "true")],
    )
    .await
    .1;
    let vpc = xml_text(&described, "vpcId").unwrap_or_else(|| {
        panic!("case {case:?}: expected the account to hold a default VPC, got {described}")
    });
    let subnets = ec2(
        router,
        "DescribeSubnets",
        &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", &vpc)],
    )
    .await
    .1;
    let subnet = xml_text(&subnets, "subnetId").unwrap_or_else(|| {
        panic!("case {case:?}: expected the default VPC to hold a subnet, got {subnets}")
    });
    (vpc, subnet)
}

/// The `Parameters.member.N.*` pairs one deploy carries, beside the capability a template
/// creating an IAM role has to acknowledge.
fn supplied(vpc: &str, subnet: &str) -> Vec<(String, String)> {
    let mut members = acknowledging_iam(&[]);
    for (position, (key, value)) in [("SubnetId", subnet), ("VpcId", vpc)]
        .into_iter()
        .enumerate()
    {
        let slot = position + 1;
        members.push((
            format!("Parameters.member.{slot}.ParameterKey"),
            key.to_string(),
        ));
        members.push((
            format!("Parameters.member.{slot}.ParameterValue"),
            value.to_string(),
        ));
    }
    members
}

/// The ARN `ListTasks` reports for the deployed service, looked at again until one appears or
/// the deadline passes: the scheduler places the task the clock owes, so what is waited for is
/// the CONDITION rather than a span of it.
async fn placed_task(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    service: &str,
) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (code, listed) = ecs(
            router,
            "ListTasks",
            &json!({"cluster": cluster, "serviceName": service}),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected HTTP 200 from ListTasks, got {code} with {listed}"
        );
        if let Some(arn) = listed["taskArns"][0].as_str() {
            return arn.to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the deployed service placed no task, last listing was {listed}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The placed task read again until it reports `RUNNING`, so what is asserted afterwards is what
/// a started container delivered rather than a reading taken before anything of it ran.
async fn running_task(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    task_arn: &str,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (code, described) = ecs(
            router,
            "DescribeTasks",
            &json!({"cluster": cluster, "tasks": [task_arn]}),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected HTTP 200 from DescribeTasks, got {code} with {described}"
        );
        let task = described["tasks"][0].clone();
        if task["lastStatus"].as_str() == Some(RUNNING) {
            return task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the placed task never reached {RUNNING}, last describe was \
             {described}"
        );
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// The messages `FilterLogEvents` reports for the deployed group under the configuration's own
/// stream prefix, looked at again until it holds at least one or the deadline passes — the read
/// a client watching such a container makes.
async fn delivered_messages(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (code, filtered) = logs(
            router,
            "FilterLogEvents",
            &json!({"logGroupName": group, "logStreamNamePrefix": STREAM_PREFIX}),
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected HTTP 200 from FilterLogEvents, got {code} with {filtered}"
        );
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
        ::tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

#[tokio::test]
async fn a_stack_deployed_services_task_delivers_its_servers_startup_output() {
    for row in ROWS {
        let case = row.case;
        let router = router();
        let (vpc, subnet) = placement(&router, case).await;

        let (status, body) = create_stack(
            &router,
            row.stack,
            &template(row.image),
            &supplied(&vpc, &subnet)[..],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {body}"
        );

        let described = settled_stack(&router, case, row.stack).await;
        let reported = xml_text(&described, "StackStatus");
        assert_eq!(
            reported.as_deref(),
            Some(CREATE_COMPLETE),
            "case {case:?}: expected the stack to create, got {reported:?} because {:?}",
            failure_reasons(&router, row.stack).await
        );

        let cluster = output_value(&described, "ClusterOut").unwrap_or_default();
        let service = output_value(&described, "ServiceOut").unwrap_or_default();
        let group = output_value(&described, "LogGroupOut").unwrap_or_default();
        assert!(
            !cluster.is_empty() && !service.is_empty() && !group.is_empty(),
            "case {case:?}: expected the stack to publish its cluster, service and group, got \
             {cluster:?}, {service:?} and {group:?}"
        );

        let task_arn = placed_task(&router, case, &cluster, &service).await;
        let task = running_task(&router, case, &cluster, &task_arn).await;
        let address = task_address(&task);
        assert!(
            !address.is_empty(),
            "case {case:?}: the placed task's interface must report an address, got {task}"
        );

        let messages = delivered_messages(&router, case, &group).await;
        assert!(
            messages
                .iter()
                .any(|message| is_notice(row.notice, message, &address)),
            "case {case:?}: expected the {:?} startup notice among the events of the \
             {STREAM_PREFIX:?} streams of {group:?}, got {messages:?} for a task at {address}",
            row.notice
        );
    }
}
