// SPDX-License-Identifier: CC0-1.0

//! The CONTROL FLOW a Run Command script is written with, performed in the guest of the node
//! it was sent to — the forms a probe a client ships to an in-VPC machine groups its work
//! with, driven end to end with Systems Manager, Amazon EC2 and IAM on one engine.
//!
//! RULE under test: AN INVOCATION IS THE DOCUMENT'S SCRIPT PERFORMED IN THE NODE'S GUEST, so
//! the shell forms that script is written with are performed there and what the invocation
//! reports is their own outcome — a SUBSHELL (`( … )`) runs its list in an environment of its
//! own, so what it wrote is the script's output and the variables it set are gone when it
//! ends; a `case` clause runs the list of the first pattern that matches the word, and answers
//! as a command that could not be run for a pattern the comparison does not read; and a
//! command the shell did not run says why on standard error beside the status a shell gives
//! one it could not run.
//!
//! Every case goes through the front door: `AmazonSSM.SendCommand` and
//! `AmazonSSM.GetCommandInvocation` over `awsJson1_1`, with the instance launched over EC2's
//! `ec2Query` wire and its role and instance profile created over IAM's `awsQuery` wire. The
//! node is the managed node the launched instance became
//! (`tests/all/ec2_instance_managed_nodes.rs`), and the send and the read are the shared ones
//! the sibling guest suites drive (`tests/all/run_command_in_the_guest.rs`).
//!
//! The rows span what the rule generalises over: which form groups the work, what the form
//! answers (success, a failure of its own, the status of its last command), where its output
//! goes (the invocation's own stream, a file of the machine's storage), whether a variable it
//! set outlives it, which word a `case` matches on, and why a command did not run at all.

use serde_json::Value;

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use super::run_command_in_the_guest::{finish_due, finished, send};

/// The status a shell answers for a command it could not run — the status this session gives a
/// form it performs nothing of (POSIX, and
/// `service_common::posix_shell_session::Statuses::could_not_run`).
const COULD_NOT_RUN: i64 = 127;

/// One row of the table: the script sent, and what the invocation must report for it.
struct FlowCase {
    case: &'static str,
    commands: Vec<&'static str>,
    status: &'static str,
    response_code: i64,
    /// What the script wrote to standard output, exactly.
    output: &'static str,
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

/// Send one script, wait for the invocation and answer what it reported.
async fn invocation(emulator: &Emulator, case: &str, instance: &str, commands: &[&str]) -> Value {
    let command_id = send(emulator, case, instance, commands).await;
    finish_due(emulator, &command_id);
    finished(emulator, case, &command_id, instance).await
}

/// RULE: the forms a script groups its commands with are performed in the guest, and the
/// invocation reports what they came to.
#[tokio::test]
async fn the_control_flow_a_script_is_written_with_runs_in_the_guest() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "the control-flow table", "control-flow-role").await;

    let rows = [
        // A SUBSHELL around the work, which is how a probe groups a command and its
        // redirections: what it wrote is the script's output and its status is the status of
        // its last command.
        FlowCase {
            case: "a subshell whose output is the script's own",
            commands: vec!["( echo grouped )"],
            status: "Success",
            response_code: 0,
            output: "grouped\n",
        },
        FlowCase {
            case: "a subshell answering the status of its last command",
            commands: vec!["( echo before; false )", "echo rc=$?"],
            status: "Success",
            response_code: 0,
            output: "before\nrc=1\n",
        },
        // The environment of a subshell is its own: a variable it set is not there for the
        // commands after it, while the FILE it wrote is — a subshell shares the machine's
        // storage with the shell that started it.
        FlowCase {
            case: "a variable a subshell set does not outlive it",
            commands: vec![
                "KEPT=outer",
                "( KEPT=inner; echo inside=$KEPT )",
                "echo after=$KEPT",
            ],
            status: "Success",
            response_code: 0,
            output: "inside=inner\nafter=outer\n",
        },
        FlowCase {
            case: "a file a subshell wrote is there for the commands after it",
            commands: vec![
                "( printf '%s' 'from-the-subshell' > /tmp/flow_file )",
                "cat /tmp/flow_file",
            ],
            status: "Success",
            response_code: 0,
            // The subshell wrote the file with no final newline and `cat` writes those bytes
            // back as they are, so the stream the invocation reports ends where the file does
            // (`tests/all/run_command_output_bytes.rs` is the suite about that rule).
            output: "from-the-subshell",
        },
        // ... and its two streams are the script's, so a redirection of the whole group
        // collects what every command inside it wrote to standard output, while a diagnostic
        // of a command inside it is the script's own standard error.
        FlowCase {
            case: "a subshell whose output is redirected to a file",
            commands: vec![
                "( echo out; definitely-not-a-program ) > /tmp/flow_out",
                "echo rc=$?",
                "cat /tmp/flow_out",
            ],
            status: "Success",
            response_code: 0,
            output: "rc=127\nout\n",
        },
        // An `exit` inside a subshell ends the SUBSHELL, not the script around it.
        FlowCase {
            case: "an exit inside a subshell ends the subshell alone",
            commands: vec!["( exit 3 )", "echo rc=$?", "echo still-running"],
            status: "Success",
            response_code: 0,
            output: "rc=3\nstill-running\n",
        },
        // A `case` clause: the list of the FIRST pattern that matches the word.
        FlowCase {
            case: "a case clause matching a literal pattern",
            commands: vec![
                "WORD=beta",
                "case $WORD in alpha) echo first ;; beta) echo second ;; *) echo other ;; esac",
            ],
            status: "Success",
            response_code: 0,
            output: "second\n",
        },
        FlowCase {
            case: "a case clause matching a wildcard pattern",
            commands: vec![
                "case s3://bucket/key in s3://*) echo an-object ;; *) echo other ;; esac",
            ],
            status: "Success",
            response_code: 0,
            output: "an-object\n",
        },
        FlowCase {
            case: "a case clause no pattern of which matches",
            commands: vec![
                "case nothing in alpha) echo first ;; beta) echo second ;; esac",
                "echo rc=$?",
            ],
            status: "Success",
            response_code: 0,
            output: "rc=0\n",
        },
        // The status of a `case` is the status of the list it ran, which is what a script
        // branching on a value goes on with.
        FlowCase {
            case: "a case clause answering the status of the list it ran",
            commands: vec!["case x in x) false ;; esac", "echo rc=$?"],
            status: "Success",
            response_code: 0,
            output: "rc=1\n",
        },
        // A pattern the comparison does not READ is a clause the guest performs nothing of: no
        // branch runs, and the status is the one a command that could not be run answers.
        FlowCase {
            case: "a case clause carrying a bracket expression",
            commands: vec![
                "case 7 in [0-9]) echo digit ;; *) echo other ;; esac",
                "echo rc=$?",
            ],
            status: "Success",
            response_code: 0,
            output: "rc=127\n",
        },
    ];

    for row in &rows {
        let answered = invocation(&emulator, row.case, &instance, &row.commands).await;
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
            "case {:?}: expected the status the script ended on, got {answered}",
            row.case
        );
        assert_eq!(
            answered["StandardOutputContent"].as_str(),
            Some(row.output),
            "case {:?}: expected what the script wrote to standard output, got {answered}",
            row.case
        );
    }
}

/// RULE: a command the shell did NOT run says why on standard error, beside the status a shell
/// gives one it could not run — so a client reading a failed invocation can tell a form this
/// guest performs nothing of from a command that ran and wrote nothing. A program that RAN
/// answers for its own status, whatever that status is, and nothing is said for it.
///
/// The rows differ along WHY the command did not run: a name nothing resolved, a form the
/// shell performs nothing of, a word whose expansion it cannot resolve, and a `case` pattern
/// the comparison does not read.
#[tokio::test]
async fn a_command_that_did_not_run_says_why() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "the diagnostic table", "diagnostic-role").await;

    // (case, the script, the text standard error must carry)
    let rows: [(&str, &str, &str); 4] = [
        (
            "a name nothing resolved",
            "definitely-not-a-program --now",
            "definitely-not-a-program: command not found",
        ),
        (
            "a command form the shell performs nothing of",
            "(( 1 + 1 ))",
            "is not performed",
        ),
        (
            "a word whose expansion the shell cannot resolve",
            "echo ${WORD/alpha/beta}",
            "bad substitution",
        ),
        (
            "a case pattern the comparison does not read",
            "case 7 in [0-9]) echo digit ;; esac",
            "[0-9]: this pattern is not performed",
        ),
    ];

    for (case, script, carried) in rows {
        let answered = invocation(&emulator, case, &instance, &[script]).await;
        assert_eq!(
            answered["ResponseCode"].as_i64(),
            Some(COULD_NOT_RUN),
            "case {case:?}: expected the status a shell gives a command it could not run, got \
             {answered}"
        );
        let errors = answered["StandardErrorContent"].as_str().unwrap_or_default();
        assert!(
            errors.contains(carried),
            "case {case:?}: expected standard error to carry {carried:?}, got {errors:?}"
        );
    }

    // ... and a PROGRAM that ran to that very status answers for it itself: the interpreter the
    // guest provides exited 127 on the program's own `sys.exit`, so nothing is said about a
    // command the shell did not perform.
    let answered = invocation(
        &emulator,
        "a program that exits with that status itself",
        &instance,
        &["python3 -c 'import sys; sys.exit(127)'"],
    )
    .await;
    assert_eq!(
        answered["ResponseCode"].as_i64(),
        Some(COULD_NOT_RUN),
        "a program's own status is what the invocation reports, got {answered}"
    );
    assert_eq!(
        answered["StandardErrorContent"].as_str(),
        Some(""),
        "nothing is said about a program that ran, got {answered}"
    );
}
