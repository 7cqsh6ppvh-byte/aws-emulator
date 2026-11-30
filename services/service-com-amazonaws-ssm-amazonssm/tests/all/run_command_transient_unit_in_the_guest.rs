// SPDX-License-Identifier: CC0-1.0

//! A Run Command script that hands a command to the node's INIT SYSTEM as a transient unit,
//! driven end to end with Systems Manager, Amazon EC2 and IAM on one engine.
//!
//! RULE under test: `systemd-run` IS A WRAPPER, SO THE COMMAND IT NAMES IS THE COMMAND THE
//! GUEST PERFORMS — the words it consumes are its own options, the command's work reaches the
//! machine (a file it writes, a server it leaves listening), and what the INVOCATION answers
//! for it is the transient unit's contract: a unit nothing asked to wait for is started and
//! left running, so the invocation reports that it started rather than what the command came
//! to, and the command's output reaches the init system's journal instead of the invocation's
//! streams — while an invocation that WAITS for the unit reports the command's own exit code,
//! and one that CONNECTS the unit's streams to the caller reports what the command wrote.
//!
//! Every case goes through the front door: `AmazonSSM.SendCommand` and
//! `AmazonSSM.GetCommandInvocation` over `awsJson1_1`, with the instance launched over EC2's
//! `ec2Query` wire and its role and instance profile created over IAM's `awsQuery` wire. The
//! node is the managed node the launched instance became
//! (`tests/all/ec2_instance_managed_nodes.rs`), and the send and the read are the shared ones
//! of the sibling guest suite (`tests/all/run_command_in_the_guest.rs`).
//!
//! The rows span what the rule generalises over: which invocation form the unit is started in
//! (a service left running, one waited for, a scope, a connected one), how its options are
//! spelled (glued to a value, taking the next word, ended by `--`), whether another wrapper
//! stands in front of it, whether the command it names is one the guest has at all, and
//! whether it names one.

use serde_json::json;

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use super::run_command_in_the_guest::{finish_due, finished, send};

/// The status a shell answers for a utility it could not find, and for a command FORM the
/// guest's session performs nothing of (POSIX, and
/// `service_common::posix_shell_session::Statuses::could_not_run`).
const COULD_NOT_RUN: i64 = 127;

/// The diagnostic the guest's shell writes for a command name nothing of the machine resolved.
const NOT_FOUND: &str = "sh: definitely-not-a-program: command not found\n";

/// One row: the script sent, the status the invocation ends in, the exit code it reports, and
/// what it wrote on each of its two streams.
struct TransientCase {
    case: &'static str,
    commands: Vec<&'static str>,
    status: &'static str,
    response_code: i64,
    output: &'static str,
    errors: &'static str,
}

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

/// Send one script, let the clock owe its invocations their terminal status now, and answer
/// what the invocation reported.
async fn ran(
    emulator: &Emulator,
    case: &str,
    instance: &str,
    commands: &[&str],
) -> serde_json::Value {
    let command_id = send(emulator, case, instance, commands).await;
    finish_due(emulator, &command_id);
    finished(emulator, case, &command_id, instance).await
}

/// RULE: the command `systemd-run` names is the command the guest performs, and what the
/// invocation answers for it is the transient unit's own contract.
#[tokio::test]
async fn a_transient_unit_runs_the_command_it_names() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "the transient-unit table", "transient-unit-role").await;

    let rows = [
        // A transient SERVICE is started and left running: the invocation answers that it
        // started, and what the command wrote went to the journal rather than to the
        // invocation's standard output.
        TransientCase {
            case: "a service left running reports that it started",
            commands: vec!["systemd-run --unit=probe-started echo started"],
            status: "Success",
            response_code: 0,
            output: "",
            errors: "",
        },
        // The same, with the wrapper's options spelled as separate words: each of those values
        // is the WRAPPER's, so the command is still the one after them.
        TransientCase {
            case: "the wrapper's option values are its own words",
            commands: vec![
                "systemd-run --unit probe-valued -p RuntimeMaxSec=30 --description Probe \
                 echo started",
            ],
            status: "Success",
            response_code: 0,
            output: "",
            errors: "",
        },
        // `--` ends the wrapper's own options, so the word after it is the command whatever it
        // starts with.
        TransientCase {
            case: "the options end at a double dash",
            commands: vec!["systemd-run --collect -- echo started"],
            status: "Success",
            response_code: 0,
            output: "",
            errors: "",
        },
        // An invocation that WAITS for the unit answers the exit code the command ended on.
        TransientCase {
            case: "a waited-for unit answers the command's failure",
            commands: vec!["systemd-run --wait --collect false"],
            status: "Failed",
            response_code: 1,
            output: "",
            errors: "",
        },
        TransientCase {
            case: "a waited-for unit answers the command's success",
            commands: vec!["systemd-run --wait true"],
            status: "Success",
            response_code: 0,
            output: "",
            errors: "",
        },
        // A SCOPE runs the command in the caller's own context, so its streams are the
        // caller's: what the command wrote is what the invocation wrote.
        TransientCase {
            case: "a scope writes what the command wrote",
            commands: vec!["systemd-run --scope echo in-the-caller"],
            status: "Success",
            response_code: 0,
            output: "in-the-caller\n",
            errors: "",
        },
        // ... as does a service whose streams the invocation CONNECTED.
        TransientCase {
            case: "a connected unit writes what the command wrote",
            commands: vec!["systemd-run --pipe --wait echo piped"],
            status: "Success",
            response_code: 0,
            output: "piped\n",
            errors: "",
        },
        // The privilege wrapper in front of it is still a wrapper: the chain resolves to the
        // same command.
        TransientCase {
            case: "the privilege wrapper in front of it",
            commands: vec!["sudo systemd-run --scope echo as-root"],
            status: "Success",
            response_code: 0,
            output: "as-root\n",
            errors: "",
        },
        // The job the init system was handed is started whatever the program inside it turns
        // out to be, so an invocation nothing waits for reports that it started — and the
        // guest's own diagnostic about the program it has none of is still written, because a
        // command this emulator does not have has to be tellable from one that ran.
        TransientCase {
            case: "a service naming a program the machine has none of still starts",
            commands: vec!["systemd-run --unit=probe-missing definitely-not-a-program"],
            status: "Success",
            response_code: 0,
            output: "",
            errors: NOT_FOUND,
        },
        // ... while the invocation that WAITS for that unit answers what the command came to.
        TransientCase {
            case: "a waited-for unit answers for a program the machine has none of",
            commands: vec!["systemd-run --wait definitely-not-a-program"],
            status: "Failed",
            response_code: COULD_NOT_RUN,
            output: "",
            errors: NOT_FOUND,
        },
        // An invocation naming no command at all runs nothing, which is the wrapper's own
        // usage failure.
        TransientCase {
            case: "an invocation naming no command runs nothing",
            commands: vec!["systemd-run --unit=probe-none"],
            status: "Failed",
            response_code: COULD_NOT_RUN,
            output: "",
            errors: "",
        },
    ];

    for row in rows {
        let answered = ran(&emulator, row.case, &instance, &row.commands).await;
        assert_eq!(
            answered["Status"].as_str(),
            Some(row.status),
            "case {:?}: expected status {:?}, got {answered}",
            row.case,
            row.status
        );
        assert_eq!(
            answered["ResponseCode"].as_i64(),
            Some(row.response_code),
            "case {:?}: expected exit code {}, got {answered}",
            row.case,
            row.response_code
        );
        assert_eq!(
            answered["StandardOutputContent"].as_str(),
            Some(row.output),
            "case {:?}: expected the invocation to report {:?} on standard output, got \
             {answered}",
            row.case,
            row.output
        );
        assert_eq!(
            answered["StandardErrorContent"].as_str(),
            Some(row.errors),
            "case {:?}: expected the invocation to report {:?} on standard error, got \
             {answered}",
            row.case,
            row.errors
        );
    }
}

/// RULE: the command of a transient unit really RAN in the guest, so what it did to the
/// machine is there for a later invocation to read — the file it wrote is on the instance's own
/// storage even though its output went to the journal.
#[tokio::test]
async fn a_transient_unit_leaves_its_work_on_the_machine() {
    let case = "the transient unit's file";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "transient-unit-file-role").await;

    let started = ran(
        &emulator,
        case,
        &instance,
        &["systemd-run --unit=probe-writer sh -c 'echo persisted > /var/tmp/probe-written'"],
    )
    .await;
    assert_eq!(
        (
            started["Status"].as_str(),
            started["StandardOutputContent"].as_str()
        ),
        (Some("Success"), Some("")),
        "case {case:?}: the unit must start and report nothing of its own output, got {started}"
    );

    let read = ran(&emulator, case, &instance, &["cat /var/tmp/probe-written"]).await;
    assert_eq!(
        read["StandardOutputContent"].as_str(),
        Some("persisted\n"),
        "case {case:?}: the later invocation must read what the unit's command wrote, got {read}"
    );
}

/// RULE: a server a transient unit starts is left LISTENING on the machine, which is the whole
/// point of handing it to the init system — so the machine's own socket report shows the port
/// after the invocation that started it has ended.
#[tokio::test]
async fn a_transient_unit_leaves_the_machine_listening() {
    let case = "the transient unit's server";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "transient-unit-server-role").await;

    let started = ran(
        &emulator,
        case,
        &instance,
        &["systemd-run --unit=probe-http python3 -m http.server 8080"],
    )
    .await;
    assert_eq!(
        started["Status"].as_str(),
        Some("Success"),
        "case {case:?}: the unit must start, got {started}"
    );

    let listening = ran(&emulator, case, &instance, &["ss -ltn"]).await;
    let reported = listening["StandardOutputContent"]
        .as_str()
        .unwrap_or_default();
    assert!(
        reported.contains(":8080"),
        "case {case:?}: expected the machine to be listening on the port the unit's server \
         took, got {reported:?}"
    );
}

/// RULE: the stream a redirection collects is the one the invocation has, so a journalled
/// unit's output never reaches the file its line redirects while a connected one's does.
#[tokio::test]
async fn the_units_streams_reach_a_file_only_where_the_invocation_connects_them() {
    let case = "the transient unit's redirection";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "transient-unit-redirect-role").await;

    let answered = ran(
        &emulator,
        case,
        &instance,
        &[
            "systemd-run --unit=probe-journalled echo journalled > /var/tmp/probe-journalled",
            "systemd-run --scope echo connected > /var/tmp/probe-connected",
            "cat /var/tmp/probe-journalled",
            "cat /var/tmp/probe-connected",
        ],
    )
    .await;
    assert_eq!(
        (
            answered["Status"].as_str(),
            answered["StandardOutputContent"].as_str(),
        ),
        (Some("Success"), Some("connected\n")),
        "case {case:?}: expected the journalled unit's file to be empty and the connected \
         one's to carry what the command wrote, got {answered}"
    );

    // ... and the file the journalled unit's line redirected is there, holding nothing: the
    // redirection was opened, and the unit's output went elsewhere.
    let (status, listed) = emulator
        .ssm(
            REGION,
            "ListCommandInvocations",
            &json!({"CommandId": answered["CommandId"].clone(), "Details": true}),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the invocation listing must be served, got {status}: {listed}"
    );
    assert_eq!(
        listed["CommandInvocations"][0]["CommandPlugins"][0]["ResponseCode"].as_i64(),
        Some(0),
        "case {case:?}: the step the agent ran reports the script's own exit code, got {listed}"
    );
}
