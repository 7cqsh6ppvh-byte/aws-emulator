// SPDX-License-Identifier: CC0-1.0

//! What ONE task role may do is read again at every launch: a Fargate task launched by
//! `RunTask` whose container publishes to an Amazon SNS topic is served or refused according
//! to the documents in force on its task role AT THE INSTANT its `aws sns publish` is made —
//! and either way its program runs to its end, so `DescribeTasks` reports the task `STOPPED`
//! with the essential container's `exitCode` and `GetLogEvents` on
//! `<awslogs-stream-prefix>/<container>/<task-id>` returns what it printed.
//!
//! RULE under test: `TaskDefinition$taskRoleArn` is "the IAM role that grants containers in
//! the task permission to call Amazon Web Services APIs on your behalf", so a container's own
//! call is decided by the identity-based documents that role carries when the call is made —
//! whichever FORM they are in force in (a statement written on the role itself, or a managed
//! policy of the account attached to it), whichever DIRECTION the account's last change went
//! (a grant added, a grant taken away), and only where the statement is about the resource the
//! call names. Nothing about the task definition decides it: one registered revision, launched
//! again after each change, is served exactly when the role carries a readable `Allow` of
//! `SNS:Publish` on that topic, and refused with `AuthorizationErrorException` (HTTP 403, wire
//! code `AuthorizationError`) when it does not.
//!
//! What this suite adds beside [`crate::ecs_task_role_denial_is_repaired_by_its_grant`], which
//! walks the diagnose-then-repair loop a client performs (no statement, then the statement, on
//! revisions it rolls), is the OTHER directions of that same rule, over ONE role and ONE
//! revision for every row:
//!
//! * a grant that is in force as an ATTACHED managed policy of the account
//!   (`iam:CreatePolicy` + `iam:AttachRolePolicy`) rather than as a statement on the role, and
//!   the same grant taken away again by detaching it;
//! * a statement REMOVED from the role (`iam:DeleteRolePolicy`), so the role that was served
//!   is refused again at its next launch;
//! * a statement that allows the action on ANOTHER topic of the account, which is a document
//!   the role carries and not a grant for this call.
//!
//! Member and doc source: `smithy_query(query="operation", operation="RunTask")` for
//! `launchType`/`networkConfiguration`/`count`, `smithy_query(query="operation",
//! operation="DescribeTasks")` for `tasks`/`failures`, `smithy_query(query="shape",
//! shape="Container")` for `exitCode` ("the exit code returned from the container"),
//! `smithy_query(query="shape", shape="TaskDefinition")` for `taskRoleArn` and
//! `executionRoleArn`, and `smithy_query(query="operation", operation="Publish",
//! model_path="services/service-com-amazonaws-sns-amazonsimplenotificationservice/smithy-model/com-amazonaws-sns-amazonsimplenotificationservice.json")`
//! for the error an unauthorized publish earns (`AuthorizationErrorException`, wire code
//! `AuthorizationError`, HTTP 403).
//!
//! Every wait below looks again for the CONDITION it waits on until a generous deadline
//! passes, so a loaded machine polls more often instead of failing, and nothing here asserts
//! on how long anything took.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The cluster every task below runs in.
const CLUSTER: &str = "taskroleinforce";

/// The one container of the one revision below.
const CONTAINER: &str = "Publisher";

/// The image the container starts from. Nothing is fetched from it: what runs is the
/// `entryPoint`/`command` the revision states.
const IMAGE: &str = "public.ecr.aws/aws-cli/aws-cli:latest";

/// The log group the container delivers its output to, created through CloudWatch Logs' own
/// API before any task is launched.
const LOG_GROUP: &str = "/emulator/ecs/task-role-in-force";

/// The `awslogs-stream-prefix` the revision configures, and so the first segment of every
/// stream its tasks deliver to. Spelled out here rather than imported, so a wrong stream
/// naming in the implementation cannot make this suite pass.
const STREAM_PREFIX: &str = "inforce";

/// The policy AWS publishes for a task execution role — "AmazonECSTaskExecutionRolePolicy",
/// the managed policy the Amazon ECS Developer Guide has a client attach to one — read out of
/// IAM's own catalogue of AWS managed policies rather than restated as statements.
const EXECUTION_ROLE_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy";

/// The wire code Amazon SNS refuses a call no policy allows with — the `awsQueryError` code of
/// `AuthorizationErrorException`. Written out rather than read off the service's constants: it
/// is fixed by the API, so a literal here is what catches a wrong wire code.
const AUTHORIZATION_ERROR: &str = "AuthorizationError";

/// The IAM action a publish performs, as the IAM Service Authorization Reference publishes it
/// for Amazon Simple Notification Service — the action a refusal names and a grant allows.
const PUBLISH_ACTION: &str = "SNS:Publish";

/// The service principal Amazon SNS delivers to a subscribed queue as, which the queue's own
/// `Policy` has to admit.
const SNS_PRINCIPAL: &str = "sns.amazonaws.com";

/// The name of the ONE task role every launch below runs under: it is the role's documents
/// that change between rows, never the role and never the revision.
const TASK_ROLE: &str = "inforcetaskrole";

/// The name the inline statement is written on the role under — the same name each time, so a
/// row that writes it again replaces the document the row before left.
const INLINE_POLICY: &str = "publish-grant";

/// The body the container's program publishes, carried into it as one word of the launch's
/// environment.
const BODY: &str = "in-force-body";

/// How long a poll keeps looking before it calls a clock-owed move stalled, and how long it
/// leaves between looks. Generous on purpose: the wait ends on the CONDITION, and the deadline
/// is only there so a move that never happens fails the test instead of hanging it.
const DEADLINE: Duration = Duration::from_secs(180);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// The services this decision spans, over ONE shared engine, as `core/router/src/lib.rs`
/// mounts them. The network is the account's own default VPC, which Amazon EC2 holds from the
/// moment the account exists.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(engine),
    );
    router
}

/// One `X-Amz-Target` RPC call, answered with its HTTP status and parsed body.
async fn json_call(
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
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", target)
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// One Amazon ECS call that has to succeed.
async fn ecs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let target = format!("AmazonEC2ContainerServiceV20141113.{operation}");
    let (status, parsed) = json_call(router, "ecs", &target, "1.1", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ECS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One Amazon SQS call that has to succeed.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let target = format!("AmazonSQS.{operation}");
    let (status, parsed) = json_call(router, "sqs", &target, "1.0", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One CloudWatch Logs call, answered with its HTTP status and parsed body.
async fn logs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let target = format!("Logs_20140328.{operation}");
    json_call(router, "logs", &target, "1.1", body).await
}

/// One awsQuery call that has to succeed, answered with its XML body.
async fn query_call(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    host: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in members {
        body.push('&');
        body.push_str(&crate::query_wire::form_encode(name));
        body.push('=');
        body.push_str(&crate::query_wire::form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from {signing_name} {action}, got {status} with {text}"
    );
    text
}

/// One IAM action that has to succeed.
async fn iam(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    query_call(
        router,
        case,
        "iam",
        "iam.amazonaws.com",
        "2010-05-08",
        action,
        members,
    )
    .await
}

/// One Amazon SNS action that has to succeed.
async fn sns(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    query_call(
        router,
        case,
        "sns",
        &format!("sns.{REGION}.amazonaws.com"),
        "2010-03-31",
        action,
        members,
    )
    .await
}

/// One Amazon EC2 action that has to succeed.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    query_call(
        router,
        case,
        "ec2",
        &format!("ec2.{REGION}.amazonaws.com"),
        "2016-11-15",
        action,
        members,
    )
    .await
}

/// The network a placement names, read out of the account's own Amazon EC2 records: one
/// default subnet and the `default` security group of the VPC it belongs to.
struct Network {
    /// The subnet the task's elastic network interface is created in.
    subnet: String,
    /// The security group the interface carries.
    security_group: String,
}

/// Read that network, the way a client that was given no network of its own reads it.
async fn given_the_default_network(router: &MultiServiceRouter, case: &str) -> Network {
    let described = ec2(
        router,
        case,
        "DescribeSubnets",
        &[
            ("Filter.1.Name", "default-for-az"),
            ("Filter.1.Value.1", "true"),
        ],
    )
    .await;
    let subnet = crate::query_wire::elements(&described, "subnetId")
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the account must hold a default subnet"));
    let vpc = crate::query_wire::element(&described, "vpcId");
    let groups = ec2(
        router,
        case,
        "DescribeSecurityGroups",
        &[
            ("Filter.1.Name", "vpc-id"),
            ("Filter.1.Value.1", &vpc),
            ("Filter.2.Name", "group-name"),
            ("Filter.2.Value.1", "default"),
        ],
    )
    .await;
    let security_group = crate::query_wire::elements(&groups, "groupId")
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the VPC must hold its default group"));
    Network {
        subnet,
        security_group,
    }
}

/// The trust policy a role Amazon ECS assumes for a task carries.
fn ecs_tasks_trust() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "ecs-tasks.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// Create the role `name`, trusted by this service's principal, through IAM's own API; answer
/// its ARN.
async fn role(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = iam(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", name),
            ("AssumeRolePolicyDocument", &ecs_tasks_trust()),
        ],
    )
    .await;
    crate::query_wire::opt_element(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: no <Arn> in {created}"))
}

/// The document that allows `PUBLISH_ACTION` on `resource` and nothing else — the one
/// statement a client writes to grant a task role its publish.
fn publish_document(resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": PUBLISH_ACTION,
            "Resource": resource,
        }],
    })
    .to_string()
}

/// The account the ARN `arn` belongs to — its fifth colon-separated segment, which is where
/// every AWS ARN carries the account id.
fn account_of(arn: &str) -> String {
    arn.split(':').nth(4).unwrap_or_default().to_string()
}

/// Register the ONE revision every row below launches: one essential container whose program
/// is `program`, running under `task_role_arn`, delivering its output through the `awslogs`
/// driver. Answer the revision's ARN.
async fn register(
    router: &MultiServiceRouter,
    case: &str,
    family: &str,
    execution_role_arn: &str,
    task_role_arn: &str,
    program: &str,
    environment: &[(&str, &str)],
) -> String {
    let environment: Vec<Value> = environment
        .iter()
        .map(|(name, value)| json!({ "name": name, "value": value }))
        .collect();
    let registered = ecs(
        router,
        case,
        "RegisterTaskDefinition",
        &json!({
            "family": family,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "executionRoleArn": execution_role_arn,
            "taskRoleArn": task_role_arn,
            "requiresCompatibilities": ["FARGATE"],
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "essential": true,
                "entryPoint": ["bash", "-c"],
                "command": [program],
                "environment": environment,
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-region": REGION,
                        "awslogs-stream-prefix": STREAM_PREFIX,
                    },
                },
            }],
        }),
    )
    .await;
    registered["taskDefinition"]["taskDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no revision ARN in {registered}"))
        .to_string()
}

/// `RunTask` one Fargate task of `task_definition` in `network`, and answer its ARN.
async fn run_task(
    router: &MultiServiceRouter,
    case: &str,
    task_definition: &str,
    network: &Network,
) -> String {
    let answer = ecs(
        router,
        case,
        "RunTask",
        &json!({
            "cluster": CLUSTER,
            "taskDefinition": task_definition,
            "count": 1,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": [network.subnet],
                    "securityGroups": [network.security_group],
                    "assignPublicIp": "ENABLED",
                }
            },
        }),
    )
    .await;
    assert_eq!(
        answer["failures"].as_array().map(Vec::len).unwrap_or(0),
        0,
        "case {case:?}: expected RunTask to place the task, got {answer}"
    );
    answer["tasks"][0]["taskArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected RunTask to place one task, got {answer}"))
        .to_string()
}

/// Look again until the task `task_arn` reports `STOPPED`, then answer the task as
/// `DescribeTasks` reports it and the lines its container delivered to its own `awslogs`
/// stream.
async fn stopped_task(
    router: &MultiServiceRouter,
    case: &str,
    task_arn: &str,
) -> (Value, Vec<String>) {
    let deadline = Instant::now() + DEADLINE;
    let task = loop {
        let body = ecs(
            router,
            case,
            "DescribeTasks",
            &json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        )
        .await;
        assert_eq!(
            body["failures"].as_array().map(Vec::len).unwrap_or(0),
            0,
            "case {case:?}: DescribeTasks must report the task it placed, got {body}"
        );
        let task = body["tasks"][0].clone();
        if task["lastStatus"].as_str() == Some("STOPPED") {
            break task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the task never stopped, last read {task}"
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    };
    let task_id = task_arn.rsplit('/').next().unwrap_or_default();
    let (status, read) = logs(
        router,
        "GetLogEvents",
        &json!({
            "logGroupName": LOG_GROUP,
            "logStreamName": format!("{STREAM_PREFIX}/{CONTAINER}/{task_id}"),
            "startFromHead": true,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetLogEvents must answer 200, got {status} with {read}"
    );
    let lines = read["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .collect();
    (task, lines)
}

/// The value a line `NAME=<value>` carries, and `None` when no line names it.
fn reported(lines: &[String], name: &str) -> Option<String> {
    lines
        .iter()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .map(str::to_string)
}

/// Every envelope waiting on the queue at `url`, deleted as it is read.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut envelopes = Vec::with_capacity(messages.len());
    for message in &messages {
        let handle = message["ReceiptHandle"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a ReceiptHandle, got {message}"));
        sqs(
            router,
            case,
            "DeleteMessage",
            &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
        )
        .await;
        let body = message["Body"].as_str().unwrap_or_default();
        envelopes.push(serde_json::from_str(body).unwrap_or(Value::Null));
    }
    envelopes
}

/// Look again until the subscriber queue at `url` holds something, and answer what it held —
/// `None` once the deadline passes with nothing on it.
async fn delivered(router: &MultiServiceRouter, case: &str, url: &str) -> Option<Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let mut envelopes = drain(router, case, url).await;
        if !envelopes.is_empty() {
            assert_eq!(
                envelopes.len(),
                1,
                "case {case:?}: expected one delivery, got {envelopes:?}"
            );
            return envelopes.pop();
        }
        if Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Everything the launches below need, each created through the API of the service that owns
/// it.
struct Account {
    /// The execution role the revision names, granted by the attached managed policy AWS
    /// publishes for one.
    execution: String,
    /// The topic the container publishes to.
    topic: String,
    /// Another topic of the same account, which a statement about IT is no grant for a call
    /// that names the first.
    other_topic: String,
    /// The queue subscribed to [`Account::topic`], as a client reads it.
    queue_url: String,
}

/// Stand that account up.
async fn given_the_account(router: &MultiServiceRouter, case: &str) -> Account {
    let (status, created) = logs(
        router,
        "CreateLogGroup",
        &json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLogGroup must answer 200, got {status} with {created}"
    );
    ecs(
        router,
        case,
        "CreateCluster",
        &json!({ "clusterName": CLUSTER }),
    )
    .await;
    // The EXECUTION role, granted the way the Developer Guide grants one: the published
    // managed policy ATTACHED, with no statement of the client's own.
    let execution_role_name = "inforceexecrole";
    let execution = role(router, case, execution_role_name).await;
    iam(
        router,
        case,
        "AttachRolePolicy",
        &[
            ("RoleName", execution_role_name),
            ("PolicyArn", EXECUTION_ROLE_POLICY),
        ],
    )
    .await;
    let queue = sqs(
        router,
        case,
        "CreateQueue",
        &json!({ "QueueName": "inforce-subscriber" }),
    )
    .await;
    let queue_url = queue["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl, got {queue}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": queue_url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn, got {attributes}"))
        .to_string();
    let created = sns(router, case, "CreateTopic", &[("Name", "inforce-topic")]).await;
    let topic = crate::query_wire::opt_element(&created, "TopicArn")
        .unwrap_or_else(|| panic!("case {case:?}: no <TopicArn> in {created}"));
    let created = sns(router, case, "CreateTopic", &[("Name", "inforce-other")]).await;
    let other_topic = crate::query_wire::opt_element(&created, "TopicArn")
        .unwrap_or_else(|| panic!("case {case:?}: no <TopicArn> in {created}"));
    // The queue takes the hand-over only where its own document admits the delivering
    // service's principal — here under the CONDITION that the delivery is for THIS topic.
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": SNS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
            "Condition": { "ArnEquals": { "aws:SourceArn": topic } },
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": queue_url, "Attributes": { "Policy": policy } }),
    )
    .await;
    sns(
        router,
        case,
        "Subscribe",
        &[
            ("TopicArn", &topic),
            ("Protocol", "sqs"),
            ("Endpoint", &queue_arn),
            ("ReturnSubscriptionArn", "true"),
        ],
    )
    .await;
    Account {
        execution,
        topic,
        other_topic,
        queue_url,
    }
}

/// The program the one revision runs: the publish's own output captured, the outcome reported
/// from its LAST line, and the program ending successfully whichever way the call went — the
/// shape a one-shot probe of a task role's grant is written in.
fn program() -> String {
    "set -u; \
     if out=$(aws sns publish --topic-arn \"$TOPIC_ARN\" --message \"$BODY\" 2>&1); then \
     echo \"OUTCOME=OK BODY=$BODY\"; \
     else echo \"OUTCOME=DENIED DETAIL=$(echo \"$out\" | tail -n 1)\"; fi; \
     exit 0"
        .to_string()
}

/// What the account does to the ONE task role's documents before a row's launch.
#[derive(Debug, Clone, Copy)]
enum Change {
    /// Nothing at all: the role is launched with whatever the row before left on it.
    Nothing,
    /// Write the inline statement on the role, allowing the publish on the topic the
    /// container names.
    WriteInlineForTheTopic,
    /// Write it allowing the publish on the account's OTHER topic instead.
    WriteInlineForAnotherTopic,
    /// Delete the inline statement from the role.
    DeleteInline,
    /// Attach the account's own managed policy, whose document allows the publish on the
    /// topic the container names.
    AttachManagedPolicy,
    /// Detach that policy again.
    DetachManagedPolicy,
}

/// What the row's launch has to be answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The call is made: the subscriber receives the body the program published.
    Published,
    /// The call is refused: Amazon SNS answers the publish `AuthorizationError` and nothing
    /// reaches the subscriber.
    Refused,
}

/// One row: the documents the account puts in force, and what the launch after it must do.
struct Row {
    /// What this row is called in every assertion it fails.
    case: &'static str,
    /// The change the account makes to the role before launching.
    change: Change,
    /// What the launch has to be answered with.
    expected: Expected,
}

/// RULE: the identity-based documents in force on the TASK ROLE at the instant the container's
/// call is made decide that call — in whichever form they are in force, in whichever direction
/// the last change went, and only for the resource they are about — while the container's
/// program runs to its end either way, so the task settles to `STOPPED` with the essential
/// container's `exitCode` and its lines are readable from its own log stream.
///
/// The rows differ along what the rule generalises over: whether the role carries a document
/// at all, the FORM the grant is in force in (a statement on the role, a managed policy of the
/// account attached to it), the DIRECTION of the account's last change (written, deleted,
/// attached, detached) and WHICH resource the statement is about — over one role and one
/// registered revision, so nothing but those documents can be what decides.
#[tokio::test]
async fn the_task_roles_documents_in_force_decide_each_launch() {
    let case = "the task role's documents at each launch";
    let router = emulator();
    let network = given_the_default_network(&router, case).await;
    let account = given_the_account(&router, case).await;
    let task_role = role(&router, case, TASK_ROLE).await;
    let region_account = account_of(&task_role);
    let revision = register(
        &router,
        case,
        "inforcepublisher",
        &account.execution,
        &task_role,
        &program(),
        &[("TOPIC_ARN", &account.topic), ("BODY", BODY)],
    )
    .await;
    // The account's own managed policy, created once and attached and detached by the rows
    // below: a grant in force as an ATTACHMENT rather than as a statement on the role.
    let created = iam(
        &router,
        case,
        "CreatePolicy",
        &[
            ("PolicyName", "inforce-publish"),
            ("PolicyDocument", &publish_document(&account.topic)),
        ],
    )
    .await;
    let managed_policy = crate::query_wire::opt_element(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: no <Arn> in {created}"));

    let rows = [
        Row {
            case: "no document on the role at all",
            change: Change::Nothing,
            expected: Expected::Refused,
        },
        Row {
            case: "a statement about another topic of the account",
            change: Change::WriteInlineForAnotherTopic,
            expected: Expected::Refused,
        },
        Row {
            case: "that statement replaced by one about this topic",
            change: Change::WriteInlineForTheTopic,
            expected: Expected::Published,
        },
        Row {
            case: "the statement deleted from the role again",
            change: Change::DeleteInline,
            expected: Expected::Refused,
        },
        Row {
            case: "the account's managed policy attached instead",
            change: Change::AttachManagedPolicy,
            expected: Expected::Published,
        },
        Row {
            case: "that managed policy detached again",
            change: Change::DetachManagedPolicy,
            expected: Expected::Refused,
        },
    ];

    for row in &rows {
        let case = row.case;
        // The subscriber must be empty before this row launches anything: a SECOND look at the
        // queue, later than the look the row before took, so a delivery that arrived after
        // that row's own assertions is still caught rather than missed by looking only once.
        assert!(
            drain(&router, case, &account.queue_url).await.is_empty(),
            "case {case:?}: the launch before this one must have left the subscriber empty"
        );
        match row.change {
            Change::Nothing => {}
            Change::WriteInlineForTheTopic => {
                iam(
                    &router,
                    case,
                    "PutRolePolicy",
                    &[
                        ("RoleName", TASK_ROLE),
                        ("PolicyName", INLINE_POLICY),
                        ("PolicyDocument", &publish_document(&account.topic)),
                    ],
                )
                .await;
            }
            Change::WriteInlineForAnotherTopic => {
                iam(
                    &router,
                    case,
                    "PutRolePolicy",
                    &[
                        ("RoleName", TASK_ROLE),
                        ("PolicyName", INLINE_POLICY),
                        ("PolicyDocument", &publish_document(&account.other_topic)),
                    ],
                )
                .await;
            }
            Change::DeleteInline => {
                iam(
                    &router,
                    case,
                    "DeleteRolePolicy",
                    &[("RoleName", TASK_ROLE), ("PolicyName", INLINE_POLICY)],
                )
                .await;
            }
            Change::AttachManagedPolicy => {
                iam(
                    &router,
                    case,
                    "AttachRolePolicy",
                    &[("RoleName", TASK_ROLE), ("PolicyArn", &managed_policy)],
                )
                .await;
            }
            Change::DetachManagedPolicy => {
                iam(
                    &router,
                    case,
                    "DetachRolePolicy",
                    &[("RoleName", TASK_ROLE), ("PolicyArn", &managed_policy)],
                )
                .await;
            }
        }

        // The SAME revision, launched again: nothing about the task definition changed between
        // rows, so what the launch is answered with is what the role carries now.
        let task_arn = run_task(&router, case, &revision, &network).await;
        let (task, lines) = stopped_task(&router, case, &task_arn).await;
        let task_id = task_arn.rsplit('/').next().unwrap_or_default().to_string();
        assert_eq!(
            task["containers"][0]["name"].as_str(),
            Some(CONTAINER),
            "case {case:?}: expected the revision's own container, got {task}"
        );
        assert_eq!(
            task["containers"][0]["exitCode"].as_i64(),
            Some(0),
            "case {case:?}: expected the status the program ended with, got {task}"
        );
        let outcome = reported(&lines, "OUTCOME").unwrap_or_default();
        match row.expected {
            Expected::Published => {
                assert_eq!(
                    outcome,
                    format!("OK BODY={BODY}"),
                    "case {case:?}: expected the program to report the publish, got {lines:?}"
                );
                let envelope = delivered(&router, case, &account.queue_url)
                    .await
                    .unwrap_or_else(|| panic!("case {case:?}: nothing reached the subscriber"));
                assert_eq!(
                    envelope["Message"].as_str(),
                    Some(BODY),
                    "case {case:?}: expected the published body in the envelope, got {envelope}"
                );
                assert_eq!(
                    envelope["TopicArn"].as_str(),
                    Some(account.topic.as_str()),
                    "case {case:?}: expected the envelope of the topic published to, got \
                     {envelope}"
                );
            }
            Expected::Refused => {
                // The whole refusal, as the CLI reports a service's own: the code Amazon SNS
                // answers an unauthorized publish with, and IAM's sentence over the session
                // this task's role was assumed in, the action it asked for and the topic the
                // request named.
                let expected = format!(
                    "DENIED DETAIL=An error occurred ({AUTHORIZATION_ERROR}) when calling the \
                     Publish operation: User: \
                     arn:aws:sts::{region_account}:assumed-role/{TASK_ROLE}/{task_id} is not \
                     authorized to perform: {PUBLISH_ACTION} on resource: {} because no \
                     identity-based policy allows the {PUBLISH_ACTION} action",
                    account.topic
                );
                assert_eq!(
                    outcome, expected,
                    "case {case:?}: expected the refusal the service answered, got {lines:?}"
                );
                assert!(
                    drain(&router, case, &account.queue_url).await.is_empty(),
                    "case {case:?}: a refused publish must reach no subscriber"
                );
            }
        }
    }
}
