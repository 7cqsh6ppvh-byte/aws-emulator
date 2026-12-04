// SPDX-License-Identifier: CC0-1.0

//! The CloudWatch Logs OUTPUT of a Run Command invocation, driven end to end with Systems
//! Manager, Amazon EC2, IAM and CloudWatch Logs on one engine.
//!
//! RULE under test: A SEND THAT ENABLES CLOUDWATCH OUTPUT DELIVERS WHAT ITS INVOCATIONS'
//! PLUGINS WROTE INTO A LOG GROUP OF CLOUDWATCH LOGS — "Enables Systems Manager to send
//! command output to CloudWatch Logs"
//! (`smithy_query(query="shape",shape="CloudWatchOutputConfig")`) — into the group the
//! configuration NAMES, or into the group Systems Manager creates for a configuration that
//! names none ("If you don't specify a group name, Amazon Web Services Systems Manager
//! automatically creates a log group for you. The log group uses the following naming format:
//! `aws/ssm/<SystemsManagerDocumentName>`", the `CloudWatchLogGroupName` member's own
//! documentation — under the leading separator every group a service vends carries, because
//! CloudWatch Logs holds no group whose name starts with `aws/`). The two streams stay APART,
//! as the two members reporting them do: what the
//! plugin wrote on standard output goes into a stream closing on `/stdout` and what it
//! reported it could not do into one closing on `/stderr`, each line one log event, and both
//! readable through that service's own `DescribeLogStreams` and `GetLogEvents`. A send that
//! enables none delivers nothing anywhere.
//!
//! SECOND RULE: the member carries an instruction to WRITE into a log group, so a value that
//! is no name CloudWatch Logs can hold — its `LogGroupName` is
//! `^[\.\-_/#A-Za-z0-9]+$`, `len 1..512`
//! (`smithy_query(query="shape",shape="LogGroupName")` of
//! `services/service-com-amazonaws-cloudwatchlogs-logs-20140328`) — is refused HTTP 400 and
//! mints no command, while every name inside that rule is accepted and delivered into.
//!
//! The rows span what the rules generalise over: which stream the script writes on (standard
//! output only, both), how many lines it writes, how the group is NAMED (named, named with
//! each of the punctuation characters the rule admits, at the length bound, not named at all),
//! whether output is enabled, and — for the refusal — which character outside the admitted set
//! a name carries and which side of the published length bound it falls on.
//!
//! Nothing here sleeps for a span: the delivery the clock owes is made at the instant it was
//! already owed at, and the one case that crosses that span holds the node's guest down with a
//! STORED instant ([`GUEST_COMES_UP_IN`]) rather than racing the host — so every case LOOKS
//! AGAIN until its condition holds instead of waiting a fixed time, and nothing asserts on
//! elapsed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use super::run_command_in_the_guest::{finish_due, finished};

/// The published command document a Linux node runs a shell script with.
const RUN_SHELL_SCRIPT: &str = "AWS-RunShellScript";

/// The plugin that document's step is, as the NAME OF A LOG STREAM carries it: the step name
/// its content declares (`aws:runShellScript`) with the colon CloudWatch Logs'
/// `LogStreamName` (`^[^:*]*$`) cannot carry standing as a hyphen. Written out here so a
/// changed layout in `src/` fails this suite.
const PLUGIN_IN_A_STREAM_NAME: &str = "aws-runShellScript";

/// The group a configuration that names none is delivered into, for [`RUN_SHELL_SCRIPT`]: the
/// format the member documents, under the leading separator every group a service vends
/// carries — CloudWatch Logs holds no group whose name starts with `aws/`.
const DEFAULT_GROUP: &str = "/aws/ssm/AWS-RunShellScript";

/// The expression a refused log-group name's clause states, unanchored as the service
/// publishes it.
const LOG_GROUP_PATTERN: &str = r"[\.\-_/#A-Za-z0-9]+";

/// The member path that clause names.
const LOG_GROUP_MEMBER: &str = "cloudWatchOutputConfig.cloudWatchLogGroupName";

/// The longest name CloudWatch Logs holds (`LogGroupName`, `len 1..512`).
const MAX_LOG_GROUP_NAME_CHARS: usize = 512;

/// How long a case looks for a condition to hold. Generous on purpose: nothing asserts on
/// elapsed time, and all this bound is for is that a delivery that never comes fails instead
/// of hanging.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often it looks again. Not a bound on anything.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The span the one case about a node whose guest is still coming up holds that guest down
/// for: a STORED instant of the service that owns the guest, not a wait, and well inside the
/// span the invocation's own move off `Pending` is owed after
/// (`state::commands::INVOCATION_COMPLETES_AFTER`) — so the delivery the clock owes is made
/// after that guest has come up however fast or slow the host runs.
const GUEST_COMES_UP_IN: Duration = Duration::from_secs(2);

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

/// Send one script to `instance` carrying `cloud_watch` as its `CloudWatchOutputConfig`,
/// answered as the HTTP status and the body — so an accepted send and a refused one are made
/// the same way.
async fn send(
    emulator: &Emulator,
    instance: &str,
    commands: &[&str],
    cloud_watch: &Value,
) -> (u16, Value) {
    let mut body = json!({
        "DocumentName": RUN_SHELL_SCRIPT,
        "InstanceIds": [instance],
        "Parameters": {"commands": commands},
    });
    if !cloud_watch.is_null() {
        body["CloudWatchOutputConfig"] = cloud_watch.clone();
    }
    emulator.ssm(REGION, "SendCommand", &body).await
}

/// The command id of a send that must have been served, with its invocation finished.
async fn ran(
    emulator: &Emulator,
    case: &str,
    instance: &str,
    commands: &[&str],
    cloud_watch: &Value,
) -> String {
    let (status, answered) = send(emulator, instance, commands, cloud_watch).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the send must be served, got {status}: {answered}"
    );
    let command_id = answered["Command"]["CommandId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the send must mint a command id: {answered}"))
        .to_string();
    finish_due(emulator, &command_id);
    finished(emulator, case, &command_id, instance).await;
    command_id
}

/// The names of the log streams `group` holds, in the order CloudWatch Logs reports them —
/// empty for a group that service holds none of, which is the answer for a group nothing was
/// ever delivered into.
async fn streams(emulator: &Emulator, group: &str) -> Vec<String> {
    let (status, answered) = emulator
        .logs("DescribeLogStreams", &json!({"logGroupName": group}))
        .await;
    if status != 200 {
        return Vec::new();
    }
    answered["logStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
        .collect()
}

/// The messages of the log events `stream` of `group` holds, oldest first — empty where
/// CloudWatch Logs holds no such group or stream yet, which is the answer before the delivery
/// that creates them has been made.
async fn events(emulator: &Emulator, group: &str, stream: &str) -> Vec<String> {
    let (status, answered) = emulator
        .logs(
            "GetLogEvents",
            &json!({"logGroupName": group, "logStreamName": stream, "startFromHead": true}),
        )
        .await;
    if status != 200 {
        return Vec::new();
    }
    answered["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .collect()
}

/// Look again until `group` holds `expected`, and answer the names it then holds.
async fn streams_when_delivered(
    emulator: &Emulator,
    case: &str,
    group: &str,
    expected: &[String],
) -> Vec<String> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = streams(emulator, group).await;
        if expected.iter().all(|name| held.contains(name)) {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {group:?} to hold {expected:?}, it holds {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until `stream` of `group` holds exactly `expected`, which is the condition a
/// client watching the group waits for — the stream is created as the delivery is made, so a
/// look that catches it between the two reads no event yet.
async fn events_when_delivered(
    emulator: &Emulator,
    case: &str,
    group: &str,
    stream: &str,
    expected: &[&str],
) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = events(emulator, group, stream).await;
        if held == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {stream:?} of {group:?} to hold {expected:?}, it holds \
             {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The stream one invocation writes `stream` to, as the rule names it.
fn stream_name(command_id: &str, instance: &str, stream: &str) -> String {
    format!("{command_id}/{instance}/{PLUGIN_IN_A_STREAM_NAME}/{stream}")
}

/// One row of the delivery table.
struct DeliveryCase {
    case: &'static str,
    /// The `CloudWatchOutputConfig` the send carries, or `Value::Null` for a send that carries
    /// none at all.
    cloud_watch: Value,
    /// The lines the script runs.
    commands: Vec<&'static str>,
    /// The group the output has to be delivered into, or `None` where nothing is delivered.
    group: Option<String>,
    /// The log events the `/stdout` stream has to hold, in order.
    output: Vec<&'static str>,
    /// The log events the `/stderr` stream has to hold, in order; empty where the script
    /// wrote nothing on it, which is no stream at all.
    errors: Vec<&'static str>,
}

/// RULE: a send that enables CloudWatch output delivers each invocation's two streams into
/// the log group the configuration names, or into the group Systems Manager creates for one
/// that names none; a send that enables none delivers nothing.
#[tokio::test]
async fn an_invocations_output_is_streamed_into_the_log_group_the_send_asked_for() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "the CloudWatch output table", "cw-output-role").await;

    let rows = vec![
        DeliveryCase {
            case: "a script writing on standard output only",
            cloud_watch: json!({
                "CloudWatchOutputEnabled": true,
                "CloudWatchLogGroupName": "run-command-quiet",
            }),
            commands: vec!["echo quiet"],
            group: Some("run-command-quiet".to_string()),
            output: vec!["quiet"],
            errors: Vec::new(),
        },
        DeliveryCase {
            case: "a script writing on both streams",
            cloud_watch: json!({
                "CloudWatchOutputEnabled": true,
                "CloudWatchLogGroupName": "/aws/ssm/run-command-both",
            }),
            commands: vec!["echo written", "definitely-not-a-program"],
            group: Some("/aws/ssm/run-command-both".to_string()),
            output: vec!["written"],
            errors: vec!["sh: definitely-not-a-program: command not found"],
        },
        DeliveryCase {
            case: "a script writing several lines, into a name carrying every admitted mark",
            cloud_watch: json!({
                "CloudWatchOutputEnabled": true,
                "CloudWatchLogGroupName": "run.command-lines_/#1",
            }),
            commands: vec!["echo first", "echo second", "echo third"],
            group: Some("run.command-lines_/#1".to_string()),
            output: vec!["first", "second", "third"],
            errors: Vec::new(),
        },
        DeliveryCase {
            case: "a configuration that enables output without naming a group",
            cloud_watch: json!({"CloudWatchOutputEnabled": true}),
            commands: vec!["echo defaulted"],
            group: Some(DEFAULT_GROUP.to_string()),
            output: vec!["defaulted"],
            errors: Vec::new(),
        },
        DeliveryCase {
            case: "a configuration naming a group with output NOT enabled",
            cloud_watch: json!({
                "CloudWatchOutputEnabled": false,
                "CloudWatchLogGroupName": "run-command-disabled",
            }),
            commands: vec!["echo unstreamed"],
            group: None,
            output: Vec::new(),
            errors: Vec::new(),
        },
        DeliveryCase {
            case: "a send carrying no CloudWatch configuration at all",
            cloud_watch: Value::Null,
            commands: vec!["echo unconfigured"],
            group: None,
            output: Vec::new(),
            errors: Vec::new(),
        },
    ];

    for row in rows {
        let command_id = ran(
            &emulator,
            row.case,
            &instance,
            &row.commands,
            &row.cloud_watch,
        )
        .await;
        let Some(group) = row.group.as_deref() else {
            // Nothing was enabled, so nothing is delivered: neither the group the
            // configuration named nor the default one is there to read.
            for unwritten in ["run-command-disabled", DEFAULT_GROUP] {
                let held = streams(&emulator, unwritten).await;
                assert!(
                    held.iter()
                        .all(|name| !name.starts_with(&format!("{command_id}/"))),
                    "case {:?}: expected no stream of {command_id} anywhere, {unwritten:?} \
                     holds {held:?}",
                    row.case
                );
            }
            continue;
        };
        let standard_output = stream_name(&command_id, &instance, "stdout");
        let standard_error = stream_name(&command_id, &instance, "stderr");
        events_when_delivered(&emulator, row.case, group, &standard_output, &row.output).await;
        if row.errors.is_empty() {
            // A stream the script wrote nothing on is no stream: the group carries the one
            // the plugin wrote and nothing else.
            let held = streams(&emulator, group).await;
            assert!(
                !held.contains(&standard_error),
                "case {:?}: expected no {standard_error:?} for a script that wrote nothing on \
                 standard error, {group:?} holds {held:?}",
                row.case
            );
        } else {
            events_when_delivered(&emulator, row.case, group, &standard_error, &row.errors).await;
        }
    }
}

/// RULE: the delivery a send leaves owed is owed to the CLOCK, so a client that watches the
/// log group and calls nothing else of Systems Manager still reads the output — a node whose
/// guest had not come up when the send reached it has its command taken once that guest does.
///
/// Nothing is seeded: the instance is launched, its guest held down for a stored span, and the
/// command sent while that guest is still coming up — which is what a client that sends as soon
/// as the node is reported does, since a node is reported from its launch. From the send on, the
/// only calls this case makes are reads of CloudWatch Logs, so nothing but the clock can deliver
/// the output. [`GUEST_COMES_UP_IN`] is a stored instant, not a wait, and it is well inside the
/// span the invocation's own move off `Pending` is owed after.
#[tokio::test]
async fn output_reaches_the_log_group_for_a_node_whose_guest_was_still_coming_up() {
    let case = "a node whose guest was still coming up";
    let group = "run-command-still-booting";
    let emulator = Emulator::new();
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = emulator
        .profile(case, "cw-booting-role", &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.guest_not_up_for(&instance, GUEST_COMES_UP_IN);
    let reported = emulator.nodes(case, REGION).await;
    assert!(
        reported.contains_key(&instance),
        "case {case:?}: the launched instance must be reported as a managed node at once, got \
         {:?}",
        reported.keys().collect::<Vec<_>>()
    );

    let (status, answered) = send(
        &emulator,
        &instance,
        &["echo booted"],
        &json!({
            "CloudWatchOutputEnabled": true,
            "CloudWatchLogGroupName": group,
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

    let standard_output = stream_name(&command_id, &instance, "stdout");
    events_when_delivered(&emulator, case, group, &standard_output, &["booted"]).await;
}

/// RULE: every name inside CloudWatch Logs' own rule for a log group name is accepted and
/// delivered into, at each end of the published length bound.
#[tokio::test]
async fn a_log_group_name_inside_the_published_rule_is_delivered_into() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "the admitted-name table", "cw-admitted-role").await;

    // One row per shape of an admitted name: the shortest the rule admits, each punctuation
    // character the published set carries, a digit-only name, and the length bound itself.
    let rows: Vec<(&str, String)> = vec![
        ("the shortest name the rule admits", "a".to_string()),
        ("a dotted name", "run.command.output".to_string()),
        ("a hyphenated name", "run-command-output".to_string()),
        ("an underscored name", "run_command_output".to_string()),
        ("a path-shaped name", "/aws/ssm/run/command".to_string()),
        ("a name carrying a hash", "run#command#output".to_string()),
        ("a digits-only name", "20261127".to_string()),
        (
            "a name at the published length bound",
            "g".repeat(MAX_LOG_GROUP_NAME_CHARS),
        ),
    ];

    for (case, group) in rows {
        let command_id = ran(
            &emulator,
            case,
            &instance,
            &["echo admitted"],
            &json!({
                "CloudWatchOutputEnabled": true,
                "CloudWatchLogGroupName": group,
            }),
        )
        .await;
        let standard_output = stream_name(&command_id, &instance, "stdout");
        streams_when_delivered(
            &emulator,
            case,
            &group,
            std::slice::from_ref(&standard_output),
        )
        .await;
        events_when_delivered(&emulator, case, &group, &standard_output, &["admitted"]).await;
    }
}

/// RULE: a `CloudWatchLogGroupName` that is no name CloudWatch Logs can hold is refused HTTP
/// 400 and mints no command.
#[tokio::test]
async fn a_log_group_name_outside_the_published_rule_is_refused() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "the refused-name table", "cw-refused-role").await;

    // One row per way a value falls outside the published set: the space and the exclamation
    // mark of the reported case, each other kind of character the set excludes, and a name
    // one character past the published length bound.
    let rows: Vec<(&str, String, bool)> = vec![
        (
            "a name carrying a space and an exclamation mark",
            "run-command-output out!".to_string(),
            true,
        ),
        ("a name carrying a space", "run command".to_string(), true),
        ("a name carrying a plus", "run+command".to_string(), true),
        ("a name carrying a colon", "run:command".to_string(), true),
        ("a name carrying an asterisk", "run*command".to_string(), true),
        (
            "a name carrying a character outside ASCII",
            "ausführen".to_string(),
            true,
        ),
        (
            "a name one character past the published length bound",
            "g".repeat(MAX_LOG_GROUP_NAME_CHARS + 1),
            // The length is a MODELLED constraint, so the framework's own walk refuses it
            // with its own clause rather than this one.
            false,
        ),
    ];

    for (case, group, states_the_pattern) in rows {
        let before = commands_held(&emulator, case).await;
        let (status, answered) = send(
            &emulator,
            &instance,
            &["echo refused"],
            &json!({
                "CloudWatchOutputEnabled": true,
                "CloudWatchLogGroupName": group,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {answered}"
        );
        if states_the_pattern {
            let expected = format!(
                "1 validation error detected: Value '{group}' at '{LOG_GROUP_MEMBER}' failed to \
                 satisfy constraint: Member must satisfy regular expression pattern: \
                 {LOG_GROUP_PATTERN}"
            );
            assert_eq!(
                message(&answered),
                expected,
                "case {case:?}: expected the member and the expression stated, got {answered}"
            );
        }
        assert_eq!(
            commands_held(&emulator, case).await,
            before,
            "case {case:?}: a refused send must mint no command, got {answered}"
        );
        assert!(
            streams(&emulator, &group).await.is_empty(),
            "case {case:?}: a refused send must leave no log group behind"
        );
    }
}

/// The refusal message of a failure body.
fn message(body: &Value) -> String {
    body["Message"]
        .as_str()
        .or_else(|| body["message"].as_str())
        .unwrap_or("<no message>")
        .to_string()
}

/// How many commands this endpoint holds, read through `ListCommands` — so a refused send is
/// held to minting none through the reader a client would notice it with.
async fn commands_held(emulator: &Emulator, case: &str) -> usize {
    let (status, answered) = emulator.ssm(REGION, "ListCommands", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the command history must be served, got {status}: {answered}"
    );
    answered["Commands"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default()
}
