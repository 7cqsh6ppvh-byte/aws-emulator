// SPDX-License-Identifier: CC0-1.0

//! The EventBridge events Run Command publishes as a command and its invocations move, read
//! off the Amazon SQS queue a rule of the account's default bus delivers them to.
//!
//! RULE under test: EVERY STATUS A COMMAND AND EACH OF ITS INVOCATIONS REACHES IS PUBLISHED
//! ONCE onto the account's default event bus as `source` `aws.ssm`, the invocation's move
//! under `detail-type` `EC2 Command Invocation Status-change Notification` and the command's
//! own under `EC2 Command Status-change Notification`, each carrying the managed nodes the
//! command was sent to in `resources` and, in the `detail`, the `command-id`, the
//! `document-name`, the `requested-date-time` and the `status` it reached — the invocation's
//! naming the `instance-id` it ran on, and the command's the `expire-after` and the
//! `parameters` the send ran with. The status a send ANSWERED is not a change, so the first
//! event about a command is the first status it MOVED to, and a status nothing reached
//! publishes nothing.
//!
//! Source for the envelope: the Run Command EventBridge events, which carry `"source":
//! "aws.ssm"` with those two `detail-type`s. The Systems Manager Smithy model describes the
//! control plane rather than the bus (`smithy_query(query="operation",
//! operation="SendCommand")` models only the synchronous response), so every asserted
//! `detail` member is asserted against what the SAME command's own control-plane surface
//! reports for it — the `CommandId`, `DocumentName` and `Status` `ListCommands` reports, and
//! the node `GetCommandInvocation` reports the invocation for — never against a value this
//! suite put there alone.
//!
//! Every call goes through a front door: `AmazonSSM.SendCommand` and the two reads over
//! `awsJson1_1`, the rule and its target over EventBridge's `AWSEvents.*` wire, and the queue
//! and its policy over Amazon SQS's `AmazonSQS.*` wire.
//!
//! The cases span what the rule generalises over: a command WITH an invocation, which moves
//! both levels (and so publishes one event per level), and a command whose criteria selected
//! NO node, which moves the command alone — and, within the first, that the `Pending` the
//! send answered is published for neither level.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use crate::run_command_in_the_guest::{finished, send};

/// The account every generated emulator presents, which an envelope's `account` names.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The `source` and the two `detail-type`s Run Command publishes under, spelled out here
/// rather than imported from the service crate, so a wrong constant in the implementation
/// cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.ssm";
const COMMAND_STATUS_CHANGE: &str = "EC2 Command Status-change Notification";
const INVOCATION_STATUS_CHANGE: &str = "EC2 Command Invocation Status-change Notification";

/// The status a send answers with, which is the status a caller has already read and so no
/// change ("Pending: The command hasn't been sent to any managed nodes",
/// `Command$StatusDetails`).
const PENDING: &str = "Pending";

/// How long a poll loop looks for an envelope before failing the case.
///
/// Generous on purpose: the loop waits for the ENVELOPES, looked for again until they are
/// there, and this deadline only bounds a publication that never happens — so a loaded or a
/// slow host still sees one that does.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// Launch an instance that becomes a managed node and answer its id.
async fn node(emulator: &Emulator, case: &str, role: &str) -> String {
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = emulator
        .profile(case, role, &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    let reported = emulator.nodes(case, REGION).await;
    assert!(
        reported.contains_key(&instance),
        "case {case:?}: the launched instance must become a managed node first, got {:?}",
        reported.keys().collect::<Vec<_>>()
    );
    instance
}

/// A queue called `name` carrying the grant a rule's target needs — EventBridge makes the
/// target's `sqs:SendMessage` as its own service principal and relies on the queue's resource
/// policy for it — and a rule of the default bus whose pattern selects the two status-change
/// `detail-type`s, with that queue as its only target. Answers the queue's url.
async fn given_rule_queue(emulator: &Emulator, case: &str, name: &str) -> String {
    let created = emulator
        .sqs(case, "CreateQueue", &json!({"QueueName": name}))
        .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl in {created}"))
        .to_string();
    let attributes = emulator
        .sqs(
            case,
            "GetQueueAttributes",
            &json!({"QueueUrl": url, "AttributeNames": ["QueueArn"]}),
        )
        .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "events.amazonaws.com"},
            "Action": "sqs:SendMessage",
            "Resource": &arn,
        }],
    })
    .to_string();
    emulator
        .sqs(
            case,
            "SetQueueAttributes",
            &json!({"QueueUrl": url, "Attributes": {"Policy": policy}}),
        )
        .await;
    let pattern = json!({
        "source": [EVENT_SOURCE],
        "detail-type": [COMMAND_STATUS_CHANGE, INVOCATION_STATUS_CHANGE],
    })
    .to_string();
    emulator
        .events(
            case,
            "PutRule",
            &json!({"Name": name, "State": "ENABLED", "EventPattern": pattern}),
        )
        .await;
    emulator
        .events(
            case,
            "PutTargets",
            &json!({
                "Rule": name,
                "Targets": [{"Id": format!("{name}-target"), "Arn": arn}],
            }),
        )
        .await;
    url
}

/// Every envelope waiting on the queue at `url`, oldest first.
///
/// Drained in several receives because one `ReceiveMessage` answers at most ten messages and
/// a received message is invisible afterwards, so the loop sees each message once.
async fn drain(emulator: &Emulator, case: &str, url: &str) -> Vec<Value> {
    /// How many `ReceiveMessage` calls one drain makes at most.
    const MAX_RECEIVES: usize = 4;
    let mut envelopes = Vec::new();
    for _ in 0..MAX_RECEIVES {
        let received = emulator
            .sqs(
                case,
                "ReceiveMessage",
                &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
            )
            .await;
        let messages = received["Messages"].as_array().cloned().unwrap_or_default();
        if messages.is_empty() {
            break;
        }
        for message in messages {
            let raw = message["Body"].as_str().unwrap_or_default();
            envelopes.push(serde_json::from_str::<Value>(raw).unwrap_or(Value::Null));
        }
    }
    envelopes
}

/// Poll the queue at `url` until it has handed over at least `wanted` envelopes, or until
/// [`POLL_DEADLINE`] passes.
///
/// The case waits for the ENVELOPES rather than for a span: one not delivered yet is looked
/// for again, and one that is never delivered fails the case at the deadline rather than
/// hanging it. A drain takes what it reports off the queue, so what each attempt collects is
/// kept.
async fn delivered_at_least(
    emulator: &Emulator,
    case: &str,
    url: &str,
    wanted: usize,
) -> Vec<Value> {
    let deadline = Instant::now() + POLL_DEADLINE;
    let mut envelopes = Vec::new();
    loop {
        envelopes.extend(drain(emulator, case, url).await);
        if envelopes.len() >= wanted {
            return envelopes;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected at least {wanted} envelope(s) on {url:?} within \
             {POLL_DEADLINE:?}, got {envelopes:?}"
        );
        // Hand the runtime back, so anything the emulator is doing beside this task makes
        // progress between attempts rather than only when this one happens to block.
        ::tokio::task::yield_now().await;
    }
}

/// The envelopes of `detail_type` about the command `command_id`, in the order they arrived.
fn about<'a>(envelopes: &'a [Value], detail_type: &str, command_id: &str) -> Vec<&'a Value> {
    envelopes
        .iter()
        .filter(|envelope| {
            envelope["detail-type"] == json!(detail_type)
                && envelope["detail"]["command-id"] == json!(command_id)
        })
        .collect()
}

/// Hold one envelope to the half of the rule every one of them carries.
fn assert_envelope(case: &str, envelope: &Value, detail_type: &str, nodes: &[String]) {
    assert_eq!(
        envelope["source"],
        json!(EVENT_SOURCE),
        "case {case:?}: expected the source {EVENT_SOURCE:?}, got {envelope}"
    );
    assert_eq!(
        envelope["detail-type"],
        json!(detail_type),
        "case {case:?}: expected the detail-type {detail_type:?}, got {envelope}"
    );
    assert_eq!(
        envelope["account"],
        json!(ACCOUNT),
        "case {case:?}: expected the account {ACCOUNT:?}, got {envelope}"
    );
    assert_eq!(
        envelope["region"],
        json!(REGION),
        "case {case:?}: expected the region {REGION:?}, got {envelope}"
    );
    // The nodes the command was sent to, each named by the EC2 instance ARN every
    // resource-level decision about that node is made against. An envelope about a command
    // that reached no node names none, which an envelope carries as the empty list or as no
    // member at all.
    let expected_resources: Vec<String> = nodes
        .iter()
        .map(|id| format!("arn:aws:ec2:{REGION}:{ACCOUNT}:instance/{id}"))
        .collect();
    let named: Vec<String> = envelope["resources"]
        .as_array()
        .map(|resources| {
            resources
                .iter()
                .map(|resource| resource.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        named, expected_resources,
        "case {case:?}: expected the nodes {expected_resources:?} in resources, got {envelope}"
    );
    assert!(
        envelope["time"].as_str().is_some_and(|at| !at.is_empty()),
        "case {case:?}: expected the envelope to carry a time, got {envelope}"
    );
    let written = envelope["detail"]["requested-date-time"]
        .as_str()
        .unwrap_or_default();
    assert!(
        written.ends_with('Z') && written.contains('T'),
        "case {case:?}: expected the request's own ISO-8601 instant in \
         detail.requested-date-time, got {envelope}"
    );
}

/// Look at the command `command_id` until it reports a terminal status, up to a deadline far
/// longer than the span that move is owed after — the read a client watching a command makes,
/// and the one that reports the statuses it has reached.
async fn command_finished(emulator: &Emulator, case: &str, command_id: &str) -> Value {
    /// The `CommandStatus` values that are terminal, as `Command$StatusDetails` documents
    /// them.
    const TERMINAL: &[&str] = &["Success", "Cancelled", "Failed", "TimedOut"];
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, listed) = emulator
            .ssm(REGION, "ListCommands", &json!({"CommandId": command_id}))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListCommands must be served, got {status}: {listed}"
        );
        let command = listed["Commands"]
            .as_array()
            .and_then(|commands| commands.first().cloned())
            .unwrap_or_else(|| panic!("case {case:?}: the command must be listed: {listed}"));
        let reached = command["Status"].as_str().unwrap_or_default().to_string();
        if TERMINAL.contains(&reached.as_str()) {
            return command;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the command to finish with nothing but the clock \
             running, still {reached:?}: {command}"
        );
        ::tokio::task::yield_now().await;
    }
}

/// RULE: both levels of a command publish each status they reach, and neither publishes the
/// `Pending` the send itself answered.
#[tokio::test]
async fn each_status_a_command_and_its_invocation_reach_is_published() {
    let case = "a command with one invocation";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "command-event-role").await;
    let queue = given_rule_queue(&emulator, case, "command-status-changes").await;

    let command_id = send(&emulator, case, &instance, &["echo published"]).await;
    // Nothing is published for the status the send ANSWERED: the queue holds no event about
    // this command's `Pending`, which the assertions below read off what did arrive.
    let answered = finished(&emulator, case, &command_id, &instance).await;
    assert_eq!(
        answered["Status"].as_str(),
        Some("Success"),
        "case {case:?}: the invocation must finish first, got {answered}"
    );

    // One per level: the invocation's move and the command's own.
    let envelopes = delivered_at_least(&emulator, case, &queue, 2).await;
    let nodes = vec![instance.clone()];

    let invocation_events = about(&envelopes, INVOCATION_STATUS_CHANGE, &command_id);
    assert_eq!(
        invocation_events.len(),
        1,
        "case {case:?}: expected exactly one invocation event for the one move the \
         invocation made, got {envelopes:?}"
    );
    let invocation_event = invocation_events[0];
    assert_envelope(case, invocation_event, INVOCATION_STATUS_CHANGE, &nodes);
    assert_eq!(
        invocation_event["detail"]["instance-id"],
        json!(instance),
        "case {case:?}: expected the node the invocation ran on, got {invocation_event}"
    );
    assert_eq!(
        invocation_event["detail"]["status"],
        json!("Success"),
        "case {case:?}: expected the status the invocation reached, got {invocation_event}"
    );

    let command_events = about(&envelopes, COMMAND_STATUS_CHANGE, &command_id);
    assert_eq!(
        command_events.len(),
        1,
        "case {case:?}: expected exactly one command event for the one move the command \
         made, got {envelopes:?}"
    );
    let command_event = command_events[0];
    assert_envelope(case, command_event, COMMAND_STATUS_CHANGE, &nodes);
    assert_eq!(
        command_event["detail"]["instance-id"],
        Value::Null,
        "case {case:?}: the command's own event is about every node it was sent to, so it \
         names none, got {command_event}"
    );

    // The `document-name`, the `status` and the `parameters` are what the command's OWN
    // control-plane report says they are, rather than what this suite wrote.
    let command = command_finished(&emulator, case, &command_id).await;
    for (member, reported) in [
        ("document-name", command["DocumentName"].clone()),
        ("status", command["Status"].clone()),
    ] {
        assert_eq!(
            command_event["detail"][member], reported,
            "case {case:?}: expected detail.{member} to be what the command reports \
             ({reported}), got {command_event}"
        );
    }
    // The parameter values travel as the JSON TEXT of the document the send ran with, so the
    // member is one string a consumer parses — and what it parses to is the parameter
    // document the command itself reports.
    let written = command_event["detail"]["parameters"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected detail.parameters as text: {command_event}")
        });
    let parsed: Value = serde_json::from_str(written).unwrap_or(Value::Null);
    assert_eq!(
        parsed, command["Parameters"],
        "case {case:?}: expected the parameter values the send ran with, got {command_event}"
    );
    assert!(
        command_event["detail"]["expire-after"]
            .as_str()
            .is_some_and(|at| at.ends_with('Z')),
        "case {case:?}: expected the instant the command expires at, got {command_event}"
    );
    for envelope in &envelopes {
        assert_ne!(
            envelope["detail"]["status"],
            json!(PENDING),
            "case {case:?}: the status the send answered is no change, so nothing publishes \
             it, got {envelope}"
        );
    }
}

/// RULE, over a command with NO invocation: the command's own move is published and there is
/// no invocation to publish one for.
///
/// A send whose criteria describe no registered node selects none, so the command is finished
/// with nothing run — the one status it reaches, and the one event it owes.
#[tokio::test]
async fn a_command_that_selected_no_node_publishes_its_own_move_alone() {
    let case = "a command with no invocation";
    let emulator = Emulator::new();
    let queue = given_rule_queue(&emulator, case, "command-status-changes-no-nodes").await;

    let (status, answered) = emulator
        .ssm(
            REGION,
            "SendCommand",
            &json!({
                "DocumentName": "AWS-RunShellScript",
                "Targets": [{"Key": "tag:NothingCarriesThis", "Values": ["absent"]}],
                "Parameters": {"commands": ["echo nowhere"]},
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the send must be served, got {status}: {answered}"
    );
    let command_id = answered["Command"]["CommandId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the send must mint a command id: {answered}"))
        .to_string();

    // The move the clock owes a command with nothing to run, read through the report a
    // client watching it makes — which is what carries the event it owes.
    let command = command_finished(&emulator, case, &command_id).await;
    assert_eq!(
        command["Status"].as_str(),
        Some("Success"),
        "case {case:?}: a command with nothing to run is finished, got {command}"
    );
    // The ONE event this command owes: its own move off the status the send answered.
    let envelopes = delivered_at_least(&emulator, case, &queue, 1).await;
    let command_events = about(&envelopes, COMMAND_STATUS_CHANGE, &command_id);
    assert_eq!(
        command_events.len(),
        1,
        "case {case:?}: expected the command's own move to be published once, got \
         {envelopes:?}"
    );
    // No node was selected, so the envelope names none and no invocation event exists.
    assert_envelope(case, command_events[0], COMMAND_STATUS_CHANGE, &[]);
    assert_eq!(
        command_events[0]["detail"]["status"],
        command["Status"],
        "case {case:?}: expected the status the command reports, got {:?}",
        command_events[0]
    );
    assert!(
        about(&envelopes, INVOCATION_STATUS_CHANGE, &command_id).is_empty(),
        "case {case:?}: a command with no invocation publishes no invocation event, got \
         {envelopes:?}"
    );
}
