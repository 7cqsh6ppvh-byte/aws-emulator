// SPDX-License-Identifier: CC0-1.0

//! A standalone Amazon ECS task's whole lifecycle reaches the Amazon SQS target of the
//! EventBridge rule that matches it, on the emulator a client STARTS: the built binary, on its
//! own port, with request authentication on, reached over TLS with SigV4-signed calls.
//!
//! The RULE under test: **every status a placed task moves into is published once onto the
//! account's default event bus as `source` `aws.ecs` / `detail-type` `ECS Task State Change`,
//! carrying in `detail` the task Amazon ECS holds at that instant — its `taskArn`, the
//! `clusterArn` of the cluster it runs in, the `lastStatus` it moved into and the
//! `desiredStatus` it is heading for — so a rule whose `EventPattern` names that source, that
//! detail type and that cluster delivers a short-lived task its whole run (a `RUNNING` envelope
//! and a later `STOPPED` one) with no further Amazon ECS call, a rule whose pattern pins
//! `detail.lastStatus` to a status Amazon ECS never publishes receives nothing, and the SAME
//! rule re-put with a status the next task does move into receives that task's envelope;
//! `DescribeTasks` afterwards reports the task the last envelope reported.**
//!
//! Sources: `smithy_query(query="operation", operation="RunTask,DescribeTasks")` for the task
//! projection an event's `detail` is read off (`taskArn`, `clusterArn`, `lastStatus`,
//! `desiredStatus`) and for `RunTask$networkConfiguration`/`RunTask$overrides`;
//! `smithy_query(query="shape", shape="ReceiveMessageRequest")` for `WaitTimeSeconds` ("an
//! integer from 0 to 20").
//!
//! [`crate::ecs_task_run_to_stop_events_reach_their_sqs_target`] pins the same rule over a
//! router assembled inside the test process, with authentication off, on a network written
//! straight into the Amazon EC2 store. The emulator a client runs is a different configuration
//! of the same code: the `PutEvents` Amazon ECS makes through the emulator's own callback is
//! signed with the credentials THAT process vends, every transition the clock owes is
//! materialised by a task that outlives the request which armed it, the network is the one a
//! client that creates nothing has (a subnet of the account's own default VPC), and the queue's
//! own resource policy — scoped to the invoking rule's ARN, the form a client writes — decides
//! EventBridge's send. This suite is the one that pins the chain THERE, so a task lifecycle that
//! is delivered in process and not on the started emulator is a failure a test reports rather
//! than one only a client sees.
//!
//! The rows differ along what the rule generalises over: WHERE the program the container runs is
//! stated (the revision's own `command`, and a `RunTask` container override), and WHAT the rule
//! watching the task asks for (the cluster alone, a `lastStatus` no task reports, and that same
//! rule corrected to the status the next task reaches). Every read of the queue is a long poll,
//! the way a consumer waits for a delivery, and every wait is on a CONDITION under a generous
//! deadline.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::{element, elements, items_of};

/// The Region the started emulator's calls are signed for. It must stay the one [`Started`]
/// signs with.
const REGION: &str = "us-east-1";

/// The account every emulator ARN carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// What the envelope says about itself, spelled out here rather than imported from the service
/// crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.ecs";
const TASK_STATE_CHANGE: &str = "ECS Task State Change";

/// The two statuses of a whole run this suite asserts on.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// A status no Amazon ECS task reports itself by, which is what the rule that cannot match pins
/// `detail.lastStatus` to. Source: `smithy_query(query="doc", shape="Task", member="lastStatus")`
/// for the lifecycle a task is reported by — `PROVISIONING`, `PENDING`, `ACTIVATING`, `RUNNING`,
/// `DEACTIVATING`, `STOPPING`, `DEPROVISIONING`, `STOPPED`, `DELETED` is a status of no task.
const NEVER_PUBLISHED_STATUS: &str = "DELETED";

/// The service principal EventBridge delivers to a queue target as, which is what the queue's own
/// resource policy has to allow.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// Amazon EC2's form-wire API version, and Amazon ECS's `awsJson1_1` target prefix.
const EC2_API_VERSION: &str = "2016-11-15";
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";

/// The cluster every task below runs in.
const CLUSTER: &str = "startedtaskevents";

/// An image the public gallery this emulator serves publishes a release of.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:latest";

/// The program the container of a short-lived task runs: a shell that ends at once, which is the
/// shape of the task a client runs to completion.
const EXIT_AT_ONCE: [&str; 3] = ["/bin/sh", "-c", "exit 0"];

/// How long a delivery or a status is waited for, and how often it is looked for meanwhile.
///
/// Generous on purpose: every wait is on a CONDITION, looked for again until it holds, so a fast
/// machine never waits the whole span and a loaded one is given room to spend.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// How long one waiting read asks Amazon SQS to hold the call open for, which is how a consumer
/// waits for a delivery rather than spinning on empty reads. Inside the documented
/// `ReceiveMessageRequest$WaitTimeSeconds` range ("an integer from 0 to 20").
const LONG_POLL_SECONDS: i64 = 1;

/// One `X-Amz-Target` RPC call over the started emulator's signed-call plumbing, which must
/// answer 200.
fn rpc_ok(
    emulator: &Started,
    case: &str,
    signing_name: &str,
    target: &str,
    content_type: &str,
    body: &Value,
) -> Value {
    let (status, text) = emulator.rpc(signing_name, target, content_type, body);
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {target}, got {status} with {parsed}; the \
         log:\n{}",
        emulator.log()
    );
    parsed
}

/// One Amazon ECS call that must answer 200.
fn ecs(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc_ok(
        emulator,
        case,
        "ecs",
        &format!("{ECS_TARGET_PREFIX}.{operation}"),
        "application/x-amz-json-1.1",
        body,
    )
}

/// One EventBridge call that must answer 200.
fn events(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc_ok(
        emulator,
        case,
        "events",
        &format!("AWSEvents.{operation}"),
        "application/x-amz-json-1.1",
        body,
    )
}

/// One Amazon SQS call that must answer 200.
fn sqs(emulator: &Started, case: &str, operation: &str, body: &Value) -> Value {
    rpc_ok(
        emulator,
        case,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "application/x-amz-json-1.0",
        body,
    )
}

/// One Amazon EC2 form-wire call that must answer 200, answered with its XML body.
fn ec2(emulator: &Started, case: &str, action: &str, params: &[(&str, &str)]) -> String {
    let (status, body) = emulator.form_call("ec2", EC2_API_VERSION, action, params);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from EC2 {action}, got {status} with {body}; the \
         log:\n{}",
        emulator.log()
    );
    body
}

/// A subnet of the account's own DEFAULT VPC, discovered the way a client that created no network
/// of its own discovers one.
fn default_vpc_subnet(emulator: &Started, case: &str) -> String {
    let vpcs = ec2(
        emulator,
        case,
        "DescribeVpcs",
        &[("Filter.1.Name", "isDefault"), ("Filter.1.Value.1", "true")],
    );
    let vpc = element(&vpcs, "vpcId");
    let subnets = ec2(
        emulator,
        case,
        "DescribeSubnets",
        &[("Filter.1.Name", "vpc-id"), ("Filter.1.Value.1", &vpc)],
    );
    let first = items_of(&subnets)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: the default VPC of {REGION} has a subnet: {subnets}"));
    elements(first, "subnetId")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: the default VPC's subnet has an id: {subnets}"))
}

/// The ARN of the cluster every task below runs in, which is what a rule's pattern narrows to.
fn cluster_arn() -> String {
    format!("arn:aws:ecs:{REGION}:{ACCOUNT}:cluster/{CLUSTER}")
}

/// The ARN EventBridge mints for the rule `name` on the default bus, which the queue's own grant
/// is scoped to.
fn rule_arn(name: &str) -> String {
    format!("arn:aws:events:{REGION}:{ACCOUNT}:rule/{name}")
}

/// The pattern a client watching ONE cluster's tasks writes: the source and detail type Amazon ECS
/// publishes a task's moves under, narrowed through the event's own `detail` — to the cluster
/// alone, or to the cluster and one `lastStatus`.
fn task_pattern(status: Option<&str>) -> Value {
    let mut detail = json!({ "clusterArn": [cluster_arn()] });
    if let Some(status) = status {
        detail["lastStatus"] = json!([status]);
    }
    json!({
        "source": [EVENT_SOURCE],
        "detail-type": [TASK_STATE_CHANGE],
        "detail": detail,
    })
}

/// A queue called `queue` whose own policy admits this service's deliveries for the rule `rule`
/// — the scoped form a client writes — answered with its url.
fn given_queue(emulator: &Started, case: &str, queue: &str, rule: &str) -> String {
    let created = sqs(emulator, case, "CreateQueue", &json!({"QueueName": queue}));
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl in {created}"))
        .to_string();
    let attributes = sqs(
        emulator,
        case,
        "GetQueueAttributes",
        &json!({"QueueUrl": &url, "AttributeNames": ["QueueArn"]}),
    );
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowEventBridgeDelivery",
            "Effect": "Allow",
            "Principal": {"Service": EVENTS_PRINCIPAL},
            "Action": "sqs:SendMessage",
            "Resource": &queue_arn,
            "Condition": {"ArnEquals": {"aws:SourceArn": rule_arn(rule)}},
        }],
    })
    .to_string();
    sqs(
        emulator,
        case,
        "SetQueueAttributes",
        &json!({"QueueUrl": &url, "Attributes": {"Policy": policy}}),
    );
    url
}

/// Put the rule `rule` with `pattern` on the default bus, and point it at the queue `queue_arn`;
/// a re-put of the same name replaces the pattern the rule is judged by.
fn put_rule(emulator: &Started, case: &str, rule: &str, pattern: &Value, queue_arn: &str) {
    let put = events(
        emulator,
        case,
        "PutRule",
        &json!({"Name": rule, "EventPattern": pattern.to_string(), "State": "ENABLED"}),
    );
    assert_eq!(
        put["RuleArn"],
        json!(rule_arn(rule)),
        "case {case:?}: expected the rule ARN the queue's grant names, got {put}"
    );
    let targeted = events(
        emulator,
        case,
        "PutTargets",
        &json!({"Rule": rule, "Targets": [{"Id": "q", "Arn": queue_arn}]}),
    );
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: the queue target must be accepted, got {targeted}"
    );
}

/// The ARN Amazon SQS reports for the queue at `url`.
fn queue_arn_of(emulator: &Started, case: &str, url: &str) -> String {
    let attributes = sqs(
        emulator,
        case,
        "GetQueueAttributes",
        &json!({"QueueUrl": url, "AttributeNames": ["QueueArn"]}),
    );
    attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn in {attributes}"))
        .to_string()
}

/// Register one `FARGATE`-compatible `awsvpc` revision of `family` whose one essential container
/// runs `command`, and answer the family it is registered under.
fn register(emulator: &Started, case: &str, family: &str, command: &[&str]) {
    let mut container = json!({"name": "app", "image": IMAGE, "essential": true});
    if !command.is_empty() {
        container["command"] = json!(command);
    }
    ecs(
        emulator,
        case,
        "RegisterTaskDefinition",
        &json!({
            "family": family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            // A documented Fargate task size: 256 CPU units, 512 MiB.
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [container],
        }),
    );
}

/// Place ONE Fargate task of `family` in `subnet`, optionally overriding its container's command,
/// and answer the ARN Amazon ECS minted for it.
fn run_task(
    emulator: &Started,
    case: &str,
    family: &str,
    subnet: &str,
    override_command: Option<&[&str]>,
) -> String {
    let mut request = json!({
        "cluster": CLUSTER,
        "taskDefinition": family,
        "launchType": "FARGATE",
        "count": 1,
        "networkConfiguration": {
            "awsvpcConfiguration": {"subnets": [subnet], "assignPublicIp": "ENABLED"},
        },
    });
    if let Some(command) = override_command {
        request["overrides"] =
            json!({"containerOverrides": [{"name": "app", "command": command}]});
    }
    let placed = ecs(emulator, case, "RunTask", &request);
    assert_eq!(
        placed["failures"],
        json!([]),
        "case {case:?}: the placement must report no failure, got {placed}"
    );
    placed["tasks"][0]["taskArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a placed task in {placed}"))
        .to_string()
}

/// Receive everything waiting on the queue at `url` and delete it; answers the parsed envelopes.
///
/// The read WAITS for a delivery ([`LONG_POLL_SECONDS`]), the way a consumer of the queue reads
/// it, so a poll loop around this one is a loop of waits rather than of empty samples.
fn drain(emulator: &Started, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        emulator,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": LONG_POLL_SECONDS,
        }),
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut envelopes = Vec::new();
    for message in &messages {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                emulator,
                case,
                "DeleteMessage",
                &json!({"QueueUrl": url, "ReceiptHandle": handle}),
            );
        }
        envelopes.push(
            serde_json::from_str::<Value>(message["Body"].as_str().unwrap_or_default())
                .unwrap_or(Value::Null),
        );
    }
    envelopes
}

/// Read the queue at `url` again until every status of `wanted` has arrived for `task_arn`, or the
/// generous deadline passes; answers every envelope collected for that task either way, so the
/// assertion that follows names what did arrive.
fn collect_statuses(
    emulator: &Started,
    case: &str,
    url: &str,
    task_arn: &str,
    wanted: &[&str],
) -> Vec<Value> {
    let giving_up_at = Instant::now() + DELIVERY_DEADLINE;
    let mut collected: Vec<Value> = Vec::new();
    loop {
        collected.extend(
            drain(emulator, case, url)
                .into_iter()
                .filter(|event| event.pointer("/detail/taskArn") == Some(&json!(task_arn))),
        );
        let reached = wanted.iter().all(|status| {
            collected
                .iter()
                .any(|event| event.pointer("/detail/lastStatus") == Some(&json!(status)))
        });
        if reached || Instant::now() >= giving_up_at {
            return collected;
        }
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// The task `task_arn`, as `DescribeTasks` reports it.
fn describe(emulator: &Started, case: &str, task_arn: &str) -> Value {
    let described = ecs(
        emulator,
        case,
        "DescribeTasks",
        &json!({"cluster": CLUSTER, "tasks": [task_arn]}),
    );
    described["tasks"]
        .as_array()
        .and_then(|tasks| tasks.first())
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task back, got {described}"))
}

/// That same task once it reports `wanted` as its `lastStatus`, looked for until it does.
fn poll_task_status(emulator: &Started, case: &str, task_arn: &str, wanted: &str) -> Value {
    let giving_up_at = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let answered = describe(emulator, case, task_arn);
        if answered["lastStatus"] == json!(wanted) || Instant::now() >= giving_up_at {
            return answered;
        }
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// Assert `envelope` is a task state change of `task_arn` in this cluster, published by this
/// service.
fn assert_task_envelope(case: &str, envelope: &Value, task_arn: &str) {
    for (pointer, expected) in [
        ("/source", json!(EVENT_SOURCE)),
        ("/detail-type", json!(TASK_STATE_CHANGE)),
        ("/detail/clusterArn", json!(cluster_arn())),
        ("/detail/taskArn", json!(task_arn)),
    ] {
        let actual = envelope.pointer(pointer).cloned().unwrap_or(Value::Null);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {pointer} to be {expected}, got {actual} in {envelope}"
        );
    }
}

/// The `lastStatus` of every envelope, in the order they arrived.
fn statuses_of(envelopes: &[Value]) -> Vec<String> {
    envelopes
        .iter()
        .map(|envelope| {
            envelope
                .pointer("/detail/lastStatus")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// RULE: on the emulator a client starts, a short-lived Fargate task's own lifecycle is published
/// as `ECS Task State Change` envelopes that reach the queue of the rule matching the cluster —
/// `RUNNING` and then `STOPPED`, with no further Amazon ECS call — while a rule pinning a status
/// no task reports receives nothing until it is corrected, and `DescribeTasks` converges on the
/// status the last envelope carried.
#[test]
fn a_fargate_tasks_lifecycle_reaches_its_rules_queue_on_a_started_emulator() {
    let emulator = Started::start();
    let case = "a short-lived Fargate task watched through EventBridge";

    let subnet = default_vpc_subnet(&emulator, case);
    ecs(&emulator, case, "CreateCluster", &json!({"clusterName": CLUSTER}));
    register(&emulator, case, "shortlived", &EXIT_AT_ONCE);
    register(&emulator, case, "overridden", &[]);

    // ---- the rule a client watching this cluster's tasks writes, and the one that cannot match
    // the statuses Amazon ECS publishes ----
    let watching = "ecs-task-state-change";
    let watching_url = given_queue(&emulator, case, "ecs-task-events", watching);
    let watching_arn = queue_arn_of(&emulator, case, &watching_url);
    put_rule(
        &emulator,
        case,
        watching,
        &task_pattern(None),
        &watching_arn,
    );

    let narrowed = "ecs-task-state-change-narrowed";
    let narrowed_url = given_queue(&emulator, case, "ecs-task-events-narrowed", narrowed);
    let narrowed_arn = queue_arn_of(&emulator, case, &narrowed_url);
    put_rule(
        &emulator,
        case,
        narrowed,
        &task_pattern(Some(NEVER_PUBLISHED_STATUS)),
        &narrowed_arn,
    );

    // ---- the whole run of the first task, collected off the matching rule's queue ----
    let first = run_task(&emulator, case, "shortlived", &subnet, None);
    let delivered = collect_statuses(&emulator, case, &watching_url, &first, &[RUNNING, STOPPED]);
    let observed = statuses_of(&delivered);
    for status in [RUNNING, STOPPED] {
        assert!(
            observed.iter().any(|seen| seen == status),
            "case {case:?}: expected a {status} envelope for {first} inside \
             {DELIVERY_DEADLINE:?}, got {observed:?}; the emulator's log:\n{}",
            emulator.log()
        );
    }
    for envelope in &delivered {
        assert_task_envelope(case, envelope, &first);
    }
    let stopped_envelope = delivered
        .iter()
        .find(|envelope| envelope.pointer("/detail/lastStatus") == Some(&json!(STOPPED)))
        .unwrap_or_else(|| panic!("case {case:?}: expected a {STOPPED} envelope in {observed:?}"));
    assert_eq!(
        stopped_envelope.pointer("/detail/desiredStatus"),
        Some(&json!(STOPPED)),
        "case {case:?}: the terminal envelope must head for {STOPPED}, got {stopped_envelope}"
    );

    // The control plane agrees with the stream: the task the last envelope reported is the task
    // Amazon ECS serves.
    let task = poll_task_status(&emulator, case, &first, STOPPED);
    assert_eq!(
        task["lastStatus"],
        json!(STOPPED),
        "case {case:?}: expected DescribeTasks to report {STOPPED}, got {task}"
    );
    assert_eq!(
        stopped_envelope.pointer("/detail/lastStatus").cloned(),
        Some(task["lastStatus"].clone()),
        "case {case:?}: the envelope's lastStatus must be the task's, got {stopped_envelope} \
         and {task}"
    );

    // ---- the rule whose pattern pins a status no task reports received none of it ----
    let withheld = drain(&emulator, case, &narrowed_url);
    assert!(
        withheld.is_empty(),
        "case {case:?}: a rule pinning lastStatus {NEVER_PUBLISHED_STATUS} must receive \
         nothing, got {withheld:?}"
    );

    // ---- that same rule, re-put with a status the next task does move into, receives it ----
    let corrected = "the narrowed rule corrected to a status tasks reach";
    put_rule(
        &emulator,
        corrected,
        narrowed,
        &task_pattern(Some(STOPPED)),
        &narrowed_arn,
    );
    let second = run_task(
        &emulator,
        corrected,
        "overridden",
        &subnet,
        Some(&EXIT_AT_ONCE),
    );
    let on_corrected = collect_statuses(&emulator, corrected, &narrowed_url, &second, &[STOPPED]);
    let corrected_observed = statuses_of(&on_corrected);
    assert_eq!(
        corrected_observed,
        vec![STOPPED.to_string()],
        "case {corrected:?}: expected exactly the {STOPPED} envelope of {second} inside \
         {DELIVERY_DEADLINE:?}, got {corrected_observed:?}; the emulator's log:\n{}",
        emulator.log()
    );
    for envelope in &on_corrected {
        assert_task_envelope(corrected, envelope, &second);
    }
}
