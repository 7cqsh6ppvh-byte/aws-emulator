// SPDX-License-Identifier: CC0-1.0

//! An Amazon ECS service that reaches its steady state invokes the LAMBDA target of the
//! EventBridge rule matching the action, and what the invoked function printed is readable in
//! that function's own Amazon CloudWatch Logs group.
//!
//! The RULE pinned here: **every action the Amazon ECS service scheduler takes is published once
//! onto the account's DEFAULT EventBridge bus as `source` `aws.ecs` / `detail-type` `ECS Service
//! Action`, the envelope's `resources` naming ONLY the service the action is about and its
//! `detail` carrying the action's own `eventName`, how serious it is in `eventType` and the
//! `clusterArn` of the cluster the scheduler acted in — and the action a rollout's settling is
//! (`SERVICE_STEADY_STATE`, severity `INFO`) falls due once the tasks the service asks for are
//! running ("the number of tasks in the cluster that are in the `RUNNING` state",
//! `Service$runningCount`, having reached `Service$desiredCount`), with no further Amazon ECS
//! call. EventBridge routes the envelope by its CONTENT, so a rule whose `EventPattern` matches
//! hands it UNCHANGED to every one of that rule's targets, and a Lambda function target is
//! invoked with it as the invocation's payload exactly where that FUNCTION's own resource-based
//! policy admits `lambda:InvokeFunction` to the `events.amazonaws.com` principal ("for Lambda
//! functions, Amazon SNS topics and Amazon SQS queues, EventBridge relies on resource-based
//! policies", `PutTargets`), whose run's output then lands in the function's default log group
//! "`/aws/lambda/<function name>`" (`LoggingConfig$LogGroup`) where `FilterLogEvents` reports
//! it.**
//!
//! Sources: the Amazon ECS Developer Guide's service action events for the `eventName` /
//! `eventType` pairs and the `detail` members such an event carries;
//! `smithy_query(query="doc", shape="Service", member="runningCount")` ("The number of tasks in
//! the cluster that are in the `RUNNING` state") and `Deployment$rolloutState` ("When the service
//! reaches a steady state, the deployment transitions to a `COMPLETED` state") for the condition
//! the action falls due on; and `PutTargets` for the grant a function target's invocation is
//! decided by. The ECS and EventBridge models declare no event-publication rule, so the envelope
//! itself is the Developer Guide's.
//!
//! Seven crates have to agree for that to hold — Amazon EC2 holds the network the task is placed
//! in, Amazon ECR's public gallery serves the image the launch fetches, Amazon ECS converges the
//! service and publishes the scheduler's action, CloudFormation archives the inline handler into
//! a deployment package this emulator can run, EventBridge matches the envelope and hands each
//! target over, Lambda decides the invocation against the function's own policy and then RUNS the
//! handler, Amazon CloudWatch Logs holds what that run printed, and IAM answers for the
//! function's execution role — so the suite lives here rather than in any one crate, and it runs
//! over the WHOLE `build_router` service set the binary serves. Every observation is the one a
//! client makes: what each API answered and what the function's log group holds, never an
//! emulator internal.
//!
//! The rows differ along exactly what the rule generalises over rather than restating one
//! template: how many tasks the service asks for (so the count the running tasks must reach is
//! not one fixed number), and WHICH dimension of the envelope the rule's pattern filters on (the
//! `source` and `detail-type` alone; the `detail`'s `clusterArn` and `eventName`, which is the
//! pattern a client scoping one cluster's steady states writes; and the `resources` clause naming
//! the service itself). The second test varies the other thing the delivery depends on — whether
//! anything may be delivered at all: a pattern naming an action name a service whose tasks launch
//! never takes, and a function whose resource policy admits EventBridge nothing. Those two rows
//! carry a POSITIVE CONTROL rather than a fixed quiet window: a second rule on the same bus,
//! matching the source and detail type alone, with its own granted function, so the control's line
//! is what says the envelope really was published and dispatched — followed by a BARRIER service
//! whose own steady state travels the bus behind it, so the row's function holding nothing by the
//! time the barrier's envelope has been through the whole chain is the refusal rather than a look
//! taken too early.
//!
//! What is NOT asserted here, because it is asserted elsewhere:
//! [`crate::ecs_service_events_reach_their_per_service_queues`] pins the envelope's `detail` and
//! its per-service scoping over SQS targets,
//! [`crate::ecs_service_events_on_a_started_emulator`] the same chain on the emulator a client
//! starts, and [`crate::events_lambda_target_resource_policy`] the shapes of document that admit
//! or withhold a function target's invocation. What only this suite reaches is the whole path a
//! client that drives automation off a rollout's completion depends on: a REAL service's steady
//! state running a function and leaving the envelope where that client polls for it.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The shared stack reader of this test crate, and the awsQuery callers and XML readers it writes
// ONCE rather than per suite. They sign for the Region below, which is why this suite signs for
// it too.
use crate::cloudformation_firehose_stream_stabilisation::wait_for_stack_status;
use crate::query_wire::{element, form_encode, outputs_of};
use crate::sns_lambda_subscription_permission_boundary::{cloudformation, iam, CREATE_COMPLETE};

/// The Region every request below is signed for — the one the shared stack reader and the shared
/// awsQuery callers sign for.
const REGION: &str = "us-east-1";

/// The zone the subnet this suite places its tasks in sits in.
const ZONE: &str = "us-east-1a";

/// The account every emulator ARN carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// What the envelope says about itself, spelled out here rather than imported from the service
/// crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.ecs";
const SERVICE_ACTION: &str = "ECS Service Action";

/// The `eventName` of the action a settled rollout is, the `eventName` of the action the
/// scheduler takes when it cannot launch a service's tasks at all, and the severity the first of
/// them carries — as the Developer Guide's service action event tables record them.
const SERVICE_STEADY_STATE: &str = "SERVICE_STEADY_STATE";
const TASK_CONFIGURATION_FAILURE: &str = "SERVICE_TASK_CONFIGURATION_FAILURE";
const INFO: &str = "INFO";

/// `Deployment$rolloutState` of a rollout that reached its steady state.
const COMPLETED: &str = "COMPLETED";

/// The service principal EventBridge invokes a resource-policy-governed target as, and the action
/// such an invocation of a function performs.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const INVOKE_ACTION: &str = "lambda:InvokeFunction";

/// Amazon EC2's form-wire API version, and Amazon ECS's `awsJson1_1` target prefix.
const EC2_API_VERSION: &str = "2016-11-15";
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";

/// A release the public gallery this emulator serves PUBLISHES, and a program that does not end
/// on its own — so the tasks the service places stay up and the count it asks for is reached.
const IMAGE: &str = "public.ecr.aws/amazonlinux/amazonlinux:2023";
const PROGRAM: [&str; 2] = ["sleep", "3600"];

/// The prefix the handler writes its payload behind, so one line of the function's log is
/// recognisably the envelope it was handed.
const MARKER: &str = "SERVICE_ACTION_EVENT::";

/// The handler every row deploys inline: it writes the WHOLE event it was handed behind
/// [`MARKER`], so the envelope read out of the log group is the one EventBridge delivered rather
/// than anything this suite put there. `index.handler` and `index.py` are what a template's
/// inline source is archived as for a Python runtime.
fn handler_source() -> String {
    format!(
        "\nimport json\n\n\ndef handler(event, context):\n\
         \x20   print(\"{MARKER}\" + json.dumps(event))\n\
         \x20   return {{\"handled\": True}}\n"
    )
}

/// How long a row waits for something another service owes, and how often it looks meanwhile.
///
/// Generous on purpose: every wait is on a CONDITION, looked for again until it holds, so a fast
/// machine never waits the whole span and a loaded one is given room to spend. Nothing here
/// asserts on elapsed time, and nothing waits for a span instead of for a condition.
const DELIVERY_BUDGET: Duration = Duration::from_secs(40);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// How many times a row asks a service whether something it owes has happened yet.
const POLLS: usize = 800;

/// The whole emulator over one engine, exactly as `core/router/src/lib.rs` assembles it for the
/// binary: the publication Amazon ECS makes and the log delivery the function's own run makes are
/// dispatched back into this same router, so the bus this suite's rules sit on and the group it
/// reads are the ones those calls reached.
fn router() -> MultiServiceRouter {
    let mut router = aws_emulator_router::build_router(aws_emulator_router::new_engine());
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request. The signature is never checked: the router above runs with request authentication
/// off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// The status and parsed body of one response (`Value::Null` for an empty or unparseable body).
fn answered(response: &http::Response<Bytes>) -> (u16, Value) {
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One `X-Amz-Target` RPC call against the service whose signing name is `signing_name`.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target: &str,
    json_version: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", target)
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    answered(&router.dispatch(request).await)
}

/// One Amazon ECS call (`awsJson1_1`), which must answer 200.
async fn ecs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(
        router,
        "ecs",
        &format!("{ECS_TARGET_PREFIX}.{operation}"),
        "1.1",
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ECS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`), which must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, parsed) = rpc(
        router,
        "events",
        &format!("AWSEvents.{operation}"),
        "1.1",
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One Amazon CloudWatch Logs call, with whatever status it answered: a group no delivery has
/// created yet is a refusal this suite reads THROUGH rather than asserts on — it is exactly what a
/// client polling for a line that never came sees.
async fn logs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    rpc(
        router,
        "logs",
        &format!("Logs_20140328.{operation}"),
        "1.1",
        body,
    )
    .await
}

/// One `restJson1` call against the service whose signing name is `signing_name`, as its status
/// and parsed body.
async fn rest(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |body| Bytes::from(body.to_string()));
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{signing_name}.{REGION}.amazonaws.com{uri}"))
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name));
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(payload)
        .expect("the test request is well formed");
    answered(&router.dispatch(request).await)
}

/// One Amazon EC2 form-wire call, which must answer 200, answered with its XML body.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("ec2"))
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EC2 {action}, got {status} with {text}"
    );
    text
}

/// The placement every service of a test is given: a VPC with one PUBLIC subnet, built through
/// Amazon EC2's own API — an internet gateway attached to it and a default route to that gateway,
/// which is the path a task given a public address fetches a public registry's image over — and a
/// security group of that VPC, as a client states one for an `awsvpc` service.
async fn placement(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let vpc = element(
        &ec2(router, case, "CreateVpc", &[("CidrBlock", "10.81.0.0/16")]).await,
        "vpcId",
    );
    let subnet = element(
        &ec2(
            router,
            case,
            "CreateSubnet",
            &[
                ("VpcId", &vpc),
                ("CidrBlock", "10.81.1.0/24"),
                ("AvailabilityZone", ZONE),
            ],
        )
        .await,
        "subnetId",
    );
    let gateway = element(
        &ec2(router, case, "CreateInternetGateway", &[]).await,
        "internetGatewayId",
    );
    ec2(
        router,
        case,
        "AttachInternetGateway",
        &[("InternetGatewayId", &gateway), ("VpcId", &vpc)],
    )
    .await;
    let table = element(
        &ec2(
            router,
            case,
            "DescribeRouteTables",
            &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", &vpc)],
        )
        .await,
        "routeTableId",
    );
    ec2(
        router,
        case,
        "CreateRoute",
        &[
            ("RouteTableId", &table),
            ("DestinationCidrBlock", "0.0.0.0/0"),
            ("GatewayId", &gateway),
        ],
    )
    .await;
    let group = element(
        &ec2(
            router,
            case,
            "CreateSecurityGroup",
            &[
                ("GroupName", "ecs-steady-state-events"),
                ("GroupDescription", "the tasks of the services under test"),
                ("VpcId", &vpc),
            ],
        )
        .await,
        "groupId",
    );
    (subnet, group)
}

/// A string member of a response, or a panic naming the case and what came back.
fn member(case: &str, body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected {pointer} in {body}"))
        .to_string()
}

/// The trust policy a role handed to `service` carries.
fn trusting(service: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": service },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// An identity policy allowing `actions` on every resource.
fn allowing(actions: &[&str]) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": actions,
            "Resource": "*",
        }],
    })
    .to_string()
}

/// Create the execution role every function of a test runs as, where IAM holds it, and answer the
/// ARN IAM ITSELF reports for it — so the value handed to CloudFormation is the owning service's
/// own answer rather than an ARN written out here.
///
/// Lambda writes a run's log ACTING AS that role, so the role grants the three CloudWatch Logs
/// calls that delivery makes — the grants AWS's own basic execution role carries.
async fn execution_role(router: &MultiServiceRouter, name: &str) -> String {
    let created = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name),
            ("AssumeRolePolicyDocument", &trusting("lambda.amazonaws.com")),
        ],
    )
    .await;
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "deliver-its-own-logs"),
            (
                "PolicyDocument",
                &allowing(&[
                    "logs:CreateLogGroup",
                    "logs:CreateLogStream",
                    "logs:PutLogEvents",
                ]),
            ),
        ],
    )
    .await;
    element(&created, "Arn")
}

/// Deploy a stack holding ONE function with the inline handler above, running as `role`, and
/// answer its `(name, arn)` once Lambda reports it invocable.
///
/// The function comes from a template because that is what archives inline source into a
/// deployment package this emulator can run: `Code.ZipFile` in a template is the function's SOURCE
/// TEXT, while the API's member of that name is the archive's bytes. Everything the rule is about
/// — the rule, its target and the grant — is then wired through each service's OWN API below, the
/// way a client wires it.
async fn deployed_function(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    role: &str,
) -> (String, String) {
    let name = format!("{stack}-handler");
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Handler": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": &name,
                    "Role": role,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Timeout": 10,
                    "Code": { "ZipFile": handler_source() },
                },
            },
        },
        "Outputs": {
            "FunctionArn": { "Value": { "Fn::GetAtt": ["Handler", "Arn"] } },
        },
    })
    .to_string();
    cloudformation(
        router,
        "CreateStack",
        &[("StackName", stack), ("TemplateBody", &template)],
    )
    .await;
    let (status, described) = wait_for_stack_status(router, stack, CREATE_COMPLETE).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: expected the handler stack to deploy, got {status} with {described}"
    );
    let arn = outputs_of(&described)
        .get("FunctionArn")
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the stack to publish a FunctionArn, got {described}")
        });

    // The function has to be invocable before anything is delivered to it: "During this time, you
    // can't invoke or modify the function" (`CreateFunction`), so a handover withheld there would
    // be the lifecycle's refusal rather than the rule under test.
    for _ in 0..POLLS {
        let (_, reported) = rest(
            router,
            "lambda",
            "GET",
            &format!("/2015-03-31/functions/{name}/configuration"),
            None,
        )
        .await;
        if reported.get("State").and_then(Value::as_str) == Some("Active") {
            return (name, arn);
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    panic!("case {case:?}: Lambda never reported {name} Active");
}

/// Grant `events.amazonaws.com` the invocation of `function` for the rule `rule_arn` — the
/// document a function target's handover is decided by.
async fn granted(router: &MultiServiceRouter, case: &str, function: &str, rule_arn: &str) {
    let (status, answer) = rest(
        router,
        "lambda",
        "POST",
        &format!("/2015-03-31/functions/{function}/policy"),
        Some(&json!({
            "StatementId": "events-invoke",
            "Action": INVOKE_ACTION,
            "Principal": EVENTS_PRINCIPAL,
            "SourceArn": rule_arn,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from AddPermission, got {status} with {answer}"
    );
}

/// Put the ENABLED rule `rule` with `pattern` on the default bus and point it at `function_arn`;
/// `admit` grants the function's own policy the invocation for that rule first. Answers the rule's
/// ARN.
async fn rule_targeting(
    router: &MultiServiceRouter,
    case: &str,
    rule: &str,
    pattern: &Value,
    function: &str,
    function_arn: &str,
    admit: bool,
) -> String {
    let put = events(
        router,
        case,
        "PutRule",
        &json!({
            "Name": rule,
            "EventPattern": pattern.to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
    let rule_arn = member(case, &put, "/RuleArn");
    if admit {
        granted(router, case, function, &rule_arn).await;
    }
    let wired = events(
        router,
        case,
        "PutTargets",
        &json!({
            "Rule": rule,
            "Targets": [{ "Id": "watcher", "Arn": function_arn }],
        }),
    )
    .await;
    assert_eq!(
        wired["FailedEntryCount"],
        json!(0),
        "case {case:?}: every target must be accepted, got {wired}"
    );
    rule_arn
}

/// Register one `FARGATE`-compatible revision of `family`, running the program above.
async fn register(router: &MultiServiceRouter, case: &str, family: &str) {
    ecs(
        router,
        case,
        "RegisterTaskDefinition",
        &json!({
            "family": family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            // A documented Fargate task size: 256 CPU units, 512 MiB.
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "command": PROGRAM,
                "essential": true,
            }],
        }),
    )
    .await;
}

/// The ARN Amazon ECS mints for the service `name` of `cluster`, which a rule's `resources` clause
/// is scoped to BEFORE the service exists — and which the create's own answer is then checked
/// against.
fn service_arn(cluster: &str, name: &str) -> String {
    format!("arn:aws:ecs:{REGION}:{ACCOUNT}:service/{cluster}/{name}")
}

/// Create one `FARGATE` service of `family` asking for `desired_count` tasks, placed in `subnet`
/// under `group` with the public address a public registry's image is fetched over, and answer the
/// ARN Amazon ECS reports for it.
#[allow(clippy::too_many_arguments)]
async fn create_service(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    name: &str,
    family: &str,
    subnet: &str,
    group: &str,
    desired_count: u64,
) -> String {
    let created = ecs(
        router,
        case,
        "CreateService",
        &json!({
            "cluster": cluster,
            "serviceName": name,
            "taskDefinition": family,
            "launchType": "FARGATE",
            "desiredCount": desired_count,
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": [subnet],
                    "securityGroups": [group],
                    "assignPublicIp": "ENABLED",
                },
            },
        }),
    )
    .await;
    let arn = member(case, &created, "/service/serviceArn");
    assert_eq!(
        arn,
        service_arn(cluster, name),
        "case {case:?}: expected the service ARN a rule is scoped to, got {created}"
    );
    arn
}

/// Poll `DescribeServices` until the service is running every task it asks for and its primary
/// deployment reports the rollout `COMPLETED`, then answer that read — the state the published
/// action is derived from, read through the API a client reads it through. Answers whatever was
/// last reported if the budget passes, which is what a client watching a service that never
/// converges sees.
async fn converged(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
    name: &str,
    desired_count: u64,
) -> Value {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    loop {
        let described = ecs(
            router,
            case,
            "DescribeServices",
            &json!({ "cluster": cluster, "services": [name] }),
        )
        .await;
        let service = described["services"][0].clone();
        let running = service["runningCount"].as_u64();
        let settled = service["deployments"]
            .as_array()
            .map(|deployments| {
                deployments.iter().any(|deployment| {
                    deployment["status"] == json!("PRIMARY")
                        && deployment["rolloutState"] == json!(COMPLETED)
                })
            })
            .unwrap_or_default();
        if running == Some(desired_count) && settled {
            return service;
        }
        if Instant::now() >= deadline {
            return service;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Every message the log group of `function` holds right now, as a client reads them.
async fn log_messages(router: &MultiServiceRouter, function: &str) -> Vec<String> {
    let group = format!("/aws/lambda/{function}");
    let (status, answer) = logs(router, "FilterLogEvents", &json!({ "logGroupName": group })).await;
    if status != 200 {
        return Vec::new();
    }
    answer["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|event| event["message"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Poll `function`'s log group until a line carries `needle`, and answer every message the group
/// then held. Answers whatever had arrived if [`DELIVERY_BUDGET`] passes with no such line at all,
/// which is what a client polling for a line that never came sees.
async fn awaited_log_messages(
    router: &MultiServiceRouter,
    function: &str,
    needle: &str,
) -> Vec<String> {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    loop {
        let seen = log_messages(router, function).await;
        if seen.iter().any(|line| line.contains(needle)) {
            return seen;
        }
        if Instant::now() >= deadline {
            return seen;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The envelopes the lines of a function's log carry: each line the handler wrote behind
/// [`MARKER`], parsed back as the event it was handed.
fn envelopes_of(case: &str, lines: &[String]) -> Vec<Value> {
    lines
        .iter()
        .filter_map(|line| line.split_once(MARKER).map(|(_, rest)| rest.trim()))
        .map(|payload| {
            serde_json::from_str(payload).unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: the handler's line must carry the envelope it was handed \
                     ({error}), got {payload:?}"
                )
            })
        })
        .collect()
}

/// WHICH dimension of the envelope a row's rule filters on, beyond the `source` and `detail-type`
/// every row names.
#[derive(Debug, Clone, Copy)]
enum Scope {
    /// The source and the detail type alone.
    SourceAndType,
    /// The cluster the scheduler acted in and the action's own name, inside `detail` — the pattern
    /// a client watching one cluster's steady states writes.
    ClusterAndEventName,
    /// The service the action is about, named in the envelope's `resources`.
    ServiceResource,
    /// An action name the scheduler publishes only when it CANNOT launch a service's tasks at all,
    /// which a service whose tasks come up never takes.
    UntakenEventName,
}

impl Scope {
    /// The `EventPattern` such a rule carries for the service `service_arn` of `cluster_arn`.
    fn pattern(self, cluster_arn: &str, service_arn: &str) -> Value {
        let mut pattern = json!({
            "source": [EVENT_SOURCE],
            "detail-type": [SERVICE_ACTION],
        });
        match self {
            Self::SourceAndType => {}
            Self::ClusterAndEventName => {
                pattern["detail"] = json!({
                    "clusterArn": [cluster_arn],
                    "eventName": [SERVICE_STEADY_STATE],
                });
            }
            Self::ServiceResource => {
                pattern["resources"] = json!([service_arn]);
            }
            Self::UntakenEventName => {
                pattern["detail"] = json!({
                    "clusterArn": [cluster_arn],
                    "eventName": [TASK_CONFIGURATION_FAILURE],
                });
            }
        }
        pattern
    }
}

/// One row: how many tasks the service asks for, what its rule filters on, and whether the
/// function's own policy admits EventBridge the invocation.
struct Row {
    case: &'static str,
    /// The name the row's service, rule and function stack are built from.
    name: &'static str,
    /// `Service$desiredCount`: the count the running tasks have to reach.
    desired_count: u64,
    scope: Scope,
    /// Whether the function's resource policy admits `lambda:InvokeFunction` to EventBridge.
    admitted: bool,
}

/// The rows whose steady state must REACH the function.
const DELIVERED: &[Row] = &[
    Row {
        case: "one task, on the cluster and event name a client scopes a rule to",
        name: "steadyone",
        desired_count: 1,
        scope: Scope::ClusterAndEventName,
        admitted: true,
    },
    Row {
        case: "two tasks, on the source and detail type alone",
        name: "steadytwo",
        desired_count: 2,
        scope: Scope::SourceAndType,
        admitted: true,
    },
    Row {
        case: "one task, on the service the action is about",
        name: "steadyres",
        desired_count: 1,
        scope: Scope::ServiceResource,
        admitted: true,
    },
];

/// The rows whose function must be left alone, each read against the positive control.
const WITHHELD: &[Row] = &[
    Row {
        case: "a pattern naming an action this service never takes",
        name: "quietname",
        desired_count: 1,
        scope: Scope::UntakenEventName,
        admitted: true,
    },
    Row {
        case: "a function whose resource policy admits EventBridge nothing",
        name: "quietgrant",
        desired_count: 1,
        scope: Scope::ClusterAndEventName,
        admitted: false,
    },
];

/// Create the cluster `name` and answer the ARN Amazon ECS reports for it.
async fn cluster(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = ecs(router, case, "CreateCluster", &json!({ "clusterName": name })).await;
    member(case, &created, "/cluster/clusterArn")
}

/// RULE: a service whose running tasks reach the count it asks for publishes one `ECS Service
/// Action` envelope naming that service, carrying the steady state the scheduler reached and the
/// cluster it reached it in; the matching rule hands that envelope to its Lambda target, whose run
/// leaves it in the function's own log group.
#[tokio::test]
async fn an_ecs_services_steady_state_invokes_the_rules_lambda_target() {
    // ONE emulator for the whole table: every row names its own service, rule and function, so no
    // row can see another's — and a rule an earlier row left on the bus only ever delivers to that
    // row's own function, which has already been read by the time the next row starts.
    let router = router();
    let case = "the shared placement";
    let (subnet, group) = placement(&router, case).await;
    let cluster_name = "steadystateactions";
    let cluster_arn = cluster(&router, case, cluster_name).await;
    let family = "steadystatefamily";
    register(&router, case, family).await;
    let role = execution_role(&router, "ecs-steady-state-exec").await;

    for row in DELIVERED {
        let case = row.case;
        let stack = format!("ecs-steady-state-{}", row.name);
        let (function, function_arn) = deployed_function(&router, case, &stack, &role).await;

        // The rule goes up BEFORE the service: the action is published as soon as the scheduler
        // settles the rollout, and an envelope published while no rule matched it is gone.
        let expected_arn = service_arn(cluster_name, row.name);
        rule_targeting(
            &router,
            case,
            &format!("ecs-steady-state-rule-{}", row.name),
            &row.scope.pattern(&cluster_arn, &expected_arn),
            &function,
            &function_arn,
            row.admitted,
        )
        .await;

        let arn = create_service(
            &router,
            case,
            cluster_name,
            row.name,
            family,
            &subnet,
            &group,
            row.desired_count,
        )
        .await;

        // What a client sees of the delivery: the function's own output in its default log group.
        // No further Amazon ECS call makes this happen — the action the clock owes is published by
        // the service itself.
        let seen = awaited_log_messages(&router, &function, &arn).await;
        let envelopes = envelopes_of(case, &seen);
        let steady: Vec<&Value> = envelopes
            .iter()
            .filter(|envelope| {
                envelope.pointer("/detail/eventName") == Some(&json!(SERVICE_STEADY_STATE))
                    && envelope["resources"] == json!([&arn])
            })
            .collect();
        assert_eq!(
            steady.len(),
            1,
            "case {case:?}: expected exactly one {SERVICE_STEADY_STATE} envelope naming {arn:?}, \
             got {seen:?}"
        );
        let envelope = steady[0].clone();
        for (pointer, expect) in [
            ("/source", json!(EVENT_SOURCE)),
            ("/detail-type", json!(SERVICE_ACTION)),
            ("/account", json!(ACCOUNT)),
            ("/region", json!(REGION)),
            ("/resources", json!([&arn])),
            ("/detail/eventName", json!(SERVICE_STEADY_STATE)),
            ("/detail/eventType", json!(INFO)),
            ("/detail/clusterArn", json!(&cluster_arn)),
        ] {
            let actual = envelope.pointer(pointer).cloned().unwrap_or(Value::Null);
            assert_eq!(
                actual, expect,
                "case {case:?}: expected {pointer} to be {expect}, got {actual} in {envelope}"
            );
        }
        assert!(
            envelope["id"].as_str().is_some_and(|id| !id.is_empty()),
            "case {case:?}: expected the envelope to carry an event id, got {envelope}"
        );
        assert!(
            envelope["time"].as_str().is_some_and(|at| at.ends_with('Z')),
            "case {case:?}: expected the envelope to state when the scheduler acted, got \
             {envelope}"
        );
        assert!(
            envelope
                .pointer("/detail/createdAt")
                .and_then(Value::as_str)
                .is_some_and(|at| at.ends_with('Z')),
            "case {case:?}: expected the detail to state when the action happened, got {envelope}"
        );
        // An action that reports progress explains nothing: the reason member belongs to the
        // actions the scheduler takes because it could not do what the service asks.
        assert_eq!(
            envelope.pointer("/detail/reason"),
            None,
            "case {case:?}: a steady state has no reason to report, got {envelope}"
        );

        // And the state that envelope was derived from, read through the API a client reads it
        // through: the service really is running every task it asked for, and its rollout really
        // did complete.
        let described = converged(&router, case, cluster_name, row.name, row.desired_count).await;
        assert_eq!(
            described["runningCount"],
            json!(row.desired_count),
            "case {case:?}: expected the service to run the {} task(s) it asked for, got \
             {described}",
            row.desired_count
        );
        assert_eq!(
            described["desiredCount"],
            json!(row.desired_count),
            "case {case:?}: expected the service to ask for {} task(s), got {described}",
            row.desired_count
        );
        let rollout = described["deployments"]
            .as_array()
            .and_then(|deployments| {
                deployments
                    .iter()
                    .find(|deployment| deployment["status"] == json!("PRIMARY"))
                    .cloned()
            })
            .unwrap_or(Value::Null);
        assert_eq!(
            rollout["rolloutState"],
            json!(COMPLETED),
            "case {case:?}: expected the primary deployment to report the rollout {COMPLETED}, \
             got {described}"
        );
    }
}

/// RULE, over the other thing the delivery depends on: a rule whose pattern the envelope does not
/// match, and a function whose own policy admits EventBridge nothing, are handed nothing at all —
/// while the same publication reaches a control rule's granted function, so the silence is the
/// refusal rather than a look taken too early.
#[tokio::test]
async fn nothing_reaches_a_rule_that_cannot_match_or_an_ungranted_function() {
    let router = router();
    let case = "the shared placement";
    let (subnet, group) = placement(&router, case).await;
    let cluster_name = "quietstateactions";
    let cluster_arn = cluster(&router, case, cluster_name).await;
    let family = "quietstatefamily";
    register(&router, case, family).await;
    let role = execution_role(&router, "ecs-quiet-state-exec").await;

    // The POSITIVE CONTROL: one rule on the same bus matching the source and detail type alone,
    // with its own granted function. The one publication reaches both, so the control's line is
    // what says the envelope was published and dispatched at all. ONE control serves every row:
    // its pattern matches every action, and each row looks for its OWN service's ARN in it.
    let (control, control_arn) =
        deployed_function(&router, case, "ecs-quiet-state-control", &role).await;
    rule_targeting(
        &router,
        case,
        "ecs-quiet-state-control-rule",
        &json!({ "source": [EVENT_SOURCE], "detail-type": [SERVICE_ACTION] }),
        &control,
        &control_arn,
        true,
    )
    .await;

    for row in WITHHELD {
        let case = row.case;
        let stack = format!("ecs-quiet-state-{}", row.name);
        let (function, function_arn) = deployed_function(&router, case, &stack, &role).await;
        let expected_arn = service_arn(cluster_name, row.name);
        rule_targeting(
            &router,
            case,
            &format!("ecs-quiet-state-rule-{}", row.name),
            &row.scope.pattern(&cluster_arn, &expected_arn),
            &function,
            &function_arn,
            row.admitted,
        )
        .await;

        let arn = create_service(
            &router,
            case,
            cluster_name,
            row.name,
            family,
            &subnet,
            &group,
            row.desired_count,
        )
        .await;

        // The control proves the publication and the dispatch happened. What then makes the
        // silence assertable without waiting out a span is a BARRIER: a second service, created
        // after this one, whose own steady state travels the same bus BEHIND anything this one's
        // publication could have delivered. Once the barrier's envelope has been through the whole
        // chain — published, matched, handed over, run and logged — a delivery of the earlier
        // envelope to this row's own function would have arrived too, so reading that function's
        // group then is a read taken late rather than early.
        let delivered = awaited_log_messages(&router, &control, &arn).await;
        let control_envelopes = envelopes_of(case, &delivered);
        assert!(
            control_envelopes.iter().any(|envelope| {
                envelope["resources"] == json!([&arn])
                    && envelope.pointer("/detail/eventName") == Some(&json!(SERVICE_STEADY_STATE))
            }),
            "case {case:?}: the control function must receive the steady state of {arn:?}, got \
             {delivered:?}"
        );
        let barrier_name = format!("{}bar", row.name);
        let barrier = create_service(
            &router,
            case,
            cluster_name,
            &barrier_name,
            family,
            &subnet,
            &group,
            row.desired_count,
        )
        .await;
        let behind = awaited_log_messages(&router, &control, &barrier).await;
        assert!(
            behind.iter().any(|line| line.contains(&barrier)),
            "case {case:?}: the control function must receive the barrier service's steady state, \
             got {behind:?} for {barrier:?}"
        );
        let seen = log_messages(&router, &function).await;
        assert!(
            !seen.iter().any(|line| line.contains(&arn)),
            "case {case:?}: nothing may invoke the function, yet its log group holds {seen:?} for \
             {arn:?}"
        );
    }
}
