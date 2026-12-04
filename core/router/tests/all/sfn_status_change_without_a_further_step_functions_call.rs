// SPDX-License-Identifier: CC0-1.0

//! An execution's terminal status change reaches the SQS target of the rule that selects it
//! when the client makes NO further Step Functions call after starting it — driven on the
//! emulator a client starts.
//!
//! The RULE the rows assert, one level above the recorded case:
//!
//! > The terminal status an execution of a STANDARD state machine moves into is published onto
//! > the account's default EventBridge bus by the SERVICE, not by a later call to it: a client
//! > whose only Step Functions calls are the create and the start, and that then watches only
//! > the queue an EventBridge rule targets, receives the envelope of that status, and a rule
//! > selecting the status the execution did NOT reach receives nothing.
//!
//! The rows span that axis — WHICH terminal status the execution reaches, and WHICH Region the
//! client does all of this in — with the twin rule of the other status watching the same run, so
//! each row is its own negative control: the status reached arrives and its sibling stays empty,
//! whichever of the two the workflow ran into, and in whichever Region the client works. The
//! Region is a dimension of its own because an execution is published onto the bus of ITS OWN
//! Region and delivered to a queue of that Region, so a leg of the chain that fell back to one
//! fixed Region would serve only a client working there.
//!
//! Nothing here calls Step Functions after the start, which is what makes the publication the
//! service's own: no describe, no list and no history read settles the store for it.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::element;

/// The `source` and `detail-type` Step Functions publishes an execution's status changes
/// under, spelled out here rather than imported so a wrong constant in the implementation
/// cannot make this suite pass.
const SFN_SOURCE: &str = "aws.states";
const EXECUTION_STATUS_CHANGE: &str = "Step Functions Execution Status Change";

/// The bus an AWS service's own events go to.
const DEFAULT_BUS: &str = "default";

/// The principal EventBridge delivers to an SQS target as, and the one a state machine's
/// execution role is trusted by.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const STATES_PRINCIPAL: &str = "states.amazonaws.com";

/// The API version IAM's form wire carries.
const IAM_API_VERSION: &str = "2010-05-08";

/// How long a row watches the queue it expects the envelope on, how long it watches the one
/// that must stay empty, and the long poll each look uses.
///
/// Generous: the wait is for the CONDITION — the envelope arriving — so a loaded host spends
/// the span instead of failing on it. The silence window is long enough that the twin's own
/// envelope has been delivered by the time it ends, so an empty queue is a rule that did not
/// match rather than one still waiting.
const DEADLINE: Duration = Duration::from_secs(60);
const SILENCE_WINDOW: Duration = Duration::from_secs(5);
const LONG_POLL_SECONDS: u32 = 1;

/// A definition whose only state succeeds with a static result, and one whose only state
/// fails.
const SUCCEEDS: &str = r#"{"StartAt":"Passthrough","States":{"Passthrough":{"Type":"Pass","Result":{"ok":true,"n":7},"End":true}}}"#;
const FAILS: &str =
    r#"{"StartAt":"Bang","States":{"Bang":{"Type":"Fail","Error":"Boom","Cause":"on purpose"}}}"#;

/// One RPC call over the started emulator's TLS endpoint, answered as its parsed body.
fn rpc(
    emulator: &Started,
    region: &str,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let (status, answered) = emulator.rpc_in_region(
        region,
        signing_name,
        &format!("{target_prefix}.{operation}"),
        &format!("application/x-amz-json-{json_version}"),
        body,
    );
    let parsed = serde_json::from_str::<Value>(&answered).unwrap_or(Value::String(answered));
    (status, parsed)
}

fn sfn(emulator: &Started, region: &str, operation: &str, body: &Value) -> (u16, Value) {
    rpc(
        emulator,
        region,
        "states",
        "AWSStepFunctions",
        "1.0",
        operation,
        body,
    )
}

fn events(emulator: &Started, region: &str, operation: &str, body: &Value) -> (u16, Value) {
    rpc(emulator, region, "events", "AWSEvents", "1.1", operation, body)
}

fn sqs(emulator: &Started, region: &str, operation: &str, body: &Value) -> (u16, Value) {
    rpc(emulator, region, "sqs", "AmazonSQS", "1.0", operation, body)
}

/// A string member of a response, or the empty string when it carries none.
fn text(body: &Value, pointer: &str) -> String {
    body.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// An IAM role named `name` that `states.amazonaws.com` may assume, answered by its ARN.
fn role(emulator: &Started, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": STATES_PRINCIPAL},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (_, created) = emulator.form_call(
        "iam",
        IAM_API_VERSION,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    );
    element(&created, "Arn")
}

/// An SQS queue called `name`, answered by its url and the ARN a rule names it by.
fn queue(emulator: &Started, region: &str, name: &str) -> (String, String) {
    let (_, created) = sqs(emulator, region, "CreateQueue", &json!({"QueueName": name}));
    let url = text(&created, "/QueueUrl");
    let (_, attributes) = sqs(
        emulator,
        region,
        "GetQueueAttributes",
        &json!({"QueueUrl": &url, "AttributeNames": ["QueueArn"]}),
    );
    (url, text(&attributes, "/Attributes/QueueArn"))
}

/// Grant EventBridge `sqs:SendMessage` on the queue at `url` for deliveries of the rule
/// `rule_arn` names — the grant a client writes BEFORE the rule exists, scoped to the ARN that
/// rule will carry.
fn grant(emulator: &Started, region: &str, url: &str, queue_arn: &str, rule_arn: &str) -> Value {
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowEventBridge",
            "Effect": "Allow",
            "Principal": {"Service": EVENTS_PRINCIPAL},
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
            "Condition": {"ArnEquals": {"aws:SourceArn": rule_arn}},
        }],
    })
    .to_string();
    let (_, set) = sqs(
        emulator,
        region,
        "SetQueueAttributes",
        &json!({"QueueUrl": url, "Attributes": {"Policy": policy}}),
    );
    set
}

/// The pattern a rule watches one status of one state machine through.
fn pattern(machine_arn: &str, status: &str) -> Value {
    json!({
        "source": [SFN_SOURCE],
        "detail-type": [EXECUTION_STATUS_CHANGE],
        "detail": {"stateMachineArn": [machine_arn], "status": [status]},
    })
}

/// An ENABLED rule on the default bus carrying `pattern`, targeting `queue_arn`; answers its
/// ARN and whether every target was accepted.
///
/// `names_the_bus` is how the client addresses that bus: a request naming `default` and one
/// carrying no `EventBusName` at all both write a rule of the account's default bus, which is
/// "the default event bus" `PutRule$EventBusName` falls back to
/// (`smithy_query(query="shape",shape="PutRuleRequest",member="EventBusName")`), so the two
/// spellings must select the same bus and receive the same events.
fn rule(
    emulator: &Started,
    region: &str,
    name: &str,
    pattern: &Value,
    queue_arn: &str,
    names_the_bus: bool,
) -> (String, Value) {
    let mut put_rule = json!({
        "Name": name,
        "EventPattern": pattern.to_string(),
        "State": "ENABLED",
    });
    let mut put_targets = json!({
        "Rule": name,
        "Targets": [{"Id": "t1", "Arn": queue_arn}],
    });
    if names_the_bus {
        put_rule["EventBusName"] = json!(DEFAULT_BUS);
        put_targets["EventBusName"] = json!(DEFAULT_BUS);
    }
    let (_, created) = events(emulator, region, "PutRule", &put_rule);
    let (_, targeted) = events(emulator, region, "PutTargets", &put_targets);
    (text(&created, "/RuleArn"), targeted)
}

/// The ARN a rule of the default bus carries, as a client writing a grant for it BEFORE the
/// rule exists computes it: `arn:aws:events:<region>:<account>:rule/<name>`.
fn rule_arn(region: &str, account: &str, name: &str) -> String {
    format!("arn:aws:events:{region}:{account}:rule/{name}")
}

/// Everything waiting on the queue at `url` right now, deleted as it is read, as the parsed
/// envelopes its message bodies carried.
fn drain(emulator: &Started, region: &str, url: &str) -> Vec<Value> {
    let (_, received) = sqs(
        emulator,
        region,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": LONG_POLL_SECONDS,
        }),
    );
    let mut envelopes = Vec::new();
    for message in received["Messages"].as_array().cloned().unwrap_or_default() {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                emulator,
                region,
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

/// Watch `url` until an envelope about `execution_arn` arrives or [`DEADLINE`] passes.
fn awaited(emulator: &Started, region: &str, url: &str, execution_arn: &str) -> Vec<Value> {
    let giving_up_at = Instant::now() + DEADLINE;
    let mut arrived: Vec<Value> = Vec::new();
    while Instant::now() < giving_up_at {
        arrived.extend(drain(emulator, region, url));
        if arrived
            .iter()
            .any(|envelope| envelope["detail"]["executionArn"] == json!(execution_arn))
        {
            break;
        }
    }
    arrived
}

/// Everything that reaches `url` over [`SILENCE_WINDOW`], for a queue that must stay empty.
fn silence(emulator: &Started, region: &str, url: &str) -> Vec<Value> {
    let until = Instant::now() + SILENCE_WINDOW;
    let mut arrived: Vec<Value> = Vec::new();
    while Instant::now() < until {
        arrived.extend(drain(emulator, region, url));
    }
    arrived
}

/// One row: the definition the execution runs, and the terminal status it reaches.
struct Row {
    case: &'static str,
    /// The Region the client creates everything in and watches its queue in.
    region: &'static str,
    /// Whether the client NAMES the default bus on its rule and its targets, or leaves both
    /// requests to fall back to it.
    names_the_bus: bool,
    definition: &'static str,
    reached: &'static str,
    missed: &'static str,
}

/// RULE: the terminal status change of an execution reaches the queue of the rule selecting
/// that status without the client calling Step Functions again, and the rule selecting the
/// status it did not reach receives nothing.
#[test]
fn a_terminal_status_change_reaches_its_rules_queue_without_a_further_call() {
    let emulator = Started::start();
    let execution_role = role(&emulator, "StatesStatusChangeNoPollRole");
    // The account every rule this suite writes belongs to, read off the role's own ARN
    // (`arn:<partition>:iam::<account>:role/<name>`).
    let account = execution_role
        .split(':')
        .nth(4)
        .unwrap_or_default()
        .to_string();

    let rows = [
        Row {
            case: "a run that succeeds, watched by rules naming the default bus",
            region: crate::cfn_deployed_pipeline_on_a_started_emulator::REGION,
            names_the_bus: true,
            definition: SUCCEEDS,
            reached: "SUCCEEDED",
            missed: "FAILED",
        },
        Row {
            case: "a run that fails, in another Region, watched by rules naming no bus",
            region: "us-west-2",
            names_the_bus: false,
            definition: FAILS,
            reached: "FAILED",
            missed: "SUCCEEDED",
        },
        Row {
            case: "a run that succeeds, in a third Region, watched by rules naming no bus",
            region: "eu-west-1",
            names_the_bus: false,
            definition: SUCCEEDS,
            reached: "SUCCEEDED",
            missed: "FAILED",
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let region = row.region;
        let (_, created) = sfn(
            &emulator,
            region,
            "CreateStateMachine",
            &json!({
                "name": format!("no-poll-{index}"),
                "definition": row.definition,
                "roleArn": &execution_role,
                "type": "STANDARD",
            }),
        );
        let machine_arn = text(&created, "/stateMachineArn");
        assert!(
            !machine_arn.is_empty(),
            "case {case:?}: the state machine must be created, got {created}\n\nthe emulator's \
             log:\n{}",
            emulator.log()
        );

        // Both consumers, each granted for its own rule's deliveries before that rule exists.
        let reached_rule = format!("no-poll-reached-{index}");
        let missed_rule = format!("no-poll-missed-{index}");
        let (reached_url, reached_queue) =
            queue(&emulator, region, &format!("{reached_rule}-queue"));
        let (missed_url, missed_queue) = queue(&emulator, region, &format!("{missed_rule}-queue"));
        grant(
            &emulator,
            region,
            &reached_url,
            &reached_queue,
            &rule_arn(region, &account, &reached_rule),
        );
        grant(
            &emulator,
            region,
            &missed_url,
            &missed_queue,
            &rule_arn(region, &account, &missed_rule),
        );
        for (name, queue_arn, status) in [
            (&reached_rule, &reached_queue, row.reached),
            (&missed_rule, &missed_queue, row.missed),
        ] {
            let (arn, targeted) = rule(
                &emulator,
                region,
                name,
                &pattern(&machine_arn, status),
                queue_arn,
                row.names_the_bus,
            );
            assert_eq!(
                arn,
                rule_arn(region, &account, name),
                "case {case:?}: a rule of the default bus carries the ARN its grant was written \
                 for, got {arn:?}"
            );
            assert_eq!(
                targeted["FailedEntryCount"],
                json!(0),
                "case {case:?}: every target must be accepted, got {targeted}"
            );
        }

        // The run — and the LAST Step Functions call this row makes.
        let (started_status, started) = sfn(
            &emulator,
            region,
            "StartExecution",
            &json!({
                "stateMachineArn": &machine_arn,
                "name": format!("run-{index}"),
                "input": json!({"attempt": 1}).to_string(),
            }),
        );
        let execution_arn = text(&started, "/executionArn");
        assert!(
            !execution_arn.is_empty(),
            "case {case:?}: the execution must start, got {started_status} {started}\n\nthe \
             emulator's log:\n{}",
            emulator.log()
        );

        let arrived = awaited(&emulator, region, &reached_url, &execution_arn);
        let about: Vec<&Value> = arrived
            .iter()
            .filter(|envelope| envelope["detail"]["executionArn"] == json!(&execution_arn))
            .collect();
        assert_eq!(
            about.len(),
            1,
            "case {case:?}: expected one {} envelope about {execution_arn} on the queue of the \
             rule selecting it, got {arrived:?}\n\nthe emulator's log:\n{}",
            row.reached,
            emulator.log()
        );
        let envelope = about[0];
        assert_eq!(
            envelope["source"],
            json!(SFN_SOURCE),
            "case {case:?}: expected the source {SFN_SOURCE}, got {envelope}"
        );
        assert_eq!(
            envelope["detail-type"],
            json!(EXECUTION_STATUS_CHANGE),
            "case {case:?}: expected the detail-type {EXECUTION_STATUS_CHANGE}, got {envelope}"
        );
        assert_eq!(
            envelope["resources"],
            json!([&execution_arn]),
            "case {case:?}: expected the execution's ARN in resources, got {envelope}"
        );
        assert_eq!(
            envelope["detail"]["status"],
            json!(row.reached),
            "case {case:?}: expected the status {}, got {envelope}",
            row.reached
        );
        assert_eq!(
            envelope["detail"]["stateMachineArn"],
            json!(&machine_arn),
            "case {case:?}: expected the state machine's ARN in the detail, got {envelope}"
        );

        // And the twin rule, on the status this run never entered, received nothing.
        let elsewhere = silence(&emulator, region, &missed_url);
        assert!(
            elsewhere.is_empty(),
            "case {case:?}: the rule selecting {} receives nothing from a run that reached {}, \
             got {elsewhere:?}",
            row.missed,
            row.reached
        );
    }
}
