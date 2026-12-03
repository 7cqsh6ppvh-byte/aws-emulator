// SPDX-License-Identifier: CC0-1.0

//! What a Run Command invocation reports as the two streams of the plugin that ran, driven end
//! to end with Systems Manager, Amazon EC2 and IAM on one engine.
//!
//! RULE under test: THE REPORTED STREAMS ARE THE BYTES THE PLUGIN WROTE — `StandardOutputContent`
//! is "the first 24,000 characters written by the plugin to `stdout`" and `StandardErrorContent`
//! "the first 8,000 characters written by the plugin to `stderr`"
//! (`smithy_query(query="doc",shape="GetCommandInvocationResult",member="StandardOutputContent")`,
//! whose targets are modelled `len 0..24000` and `len 0..8000`), so each member carries the
//! captured bytes verbatim: the lines separated by the newlines the plugin wrote between them,
//! ending with a newline only where the plugin's own last write ended with one, cut to the
//! modelled maximum and terminated by nothing the service added. A command whose last write
//! carried no line ending is reported without one, a stream nothing was written on is the empty
//! string, and the two streams answer that question independently of each other.
//!
//! Every case goes through the front door: `AmazonSSM.SendCommand` and
//! `AmazonSSM.GetCommandInvocation` over `awsJson1_1`, with the instance launched over EC2's
//! `ec2Query` wire and its role and instance profile created over IAM's `awsQuery` wire. The node
//! is the managed node the launched instance became (`tests/all/ec2_instance_managed_nodes.rs`),
//! and the send and the read are the shared ones the sibling guest suites drive
//! (`tests/all/run_command_in_the_guest.rs`).
//!
//! The rows span what the rule generalises over: which utility wrote the bytes (`echo`, `echo -n`,
//! `printf`, `cat` of a file the same script wrote), whether the last write ended with a newline,
//! how many lines the stream carries (none, one, several), a stream ending in a blank line, which
//! of the two streams the write went to, and a write far past the modelled maximum.

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use super::run_command_in_the_guest::{finish_due, finished, send};

/// The modelled maximum of `GetCommandInvocationResult$StandardOutputContent`: its target is
/// `StandardOutputContent`, `@length(min: 0, max: 24000)`
/// (`smithy_query(query="shape",shape="StandardOutputContent")`), documented as "the first 24,000
/// characters written by the plugin to `stdout`".
const MAX_STANDARD_OUTPUT_CHARACTERS: usize = 24_000;

/// The ten-character group the long-output case writes over and over, so the bytes that case
/// expects are the ones it can state: the first characters of that repetition.
const LONG_OUTPUT_GROUP: &str = "0123456789";

/// How many times the long-output case DOUBLES that group, which is what makes its one line far
/// longer than the member reporting it may carry: ten characters doubled twelve times is 40,960.
const LONG_OUTPUT_DOUBLINGS: usize = 12;

/// One row: the script sent, and the bytes each of the invocation's two streams must report.
struct StreamCase {
    case: &'static str,
    commands: Vec<&'static str>,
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

/// RULE: each stream is reported as the bytes the plugin wrote, so a newline is there only where
/// the plugin wrote one.
#[tokio::test]
async fn the_reported_streams_are_the_bytes_the_plugin_wrote() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "the stream-bytes table", "stream-bytes-role").await;

    let rows = [
        // A utility that terminates its line is reported with that terminator: `echo` "shall
        // write … a <newline> character".
        StreamCase {
            case: "a write the command terminated",
            commands: vec!["echo terminated"],
            output: "terminated\n",
            errors: "",
        },
        // ... and one that does NOT is reported without one: `printf` writes its format and
        // nothing else, so the bytes end where the format does.
        StreamCase {
            case: "a write the command did not terminate",
            commands: vec!["printf '%s' unterminated"],
            output: "unterminated",
            errors: "",
        },
        // The same from the other utility that can write an unterminated line: `echo -n`
        // "shall not write the trailing <newline>".
        StreamCase {
            case: "echo asked for no trailing newline",
            commands: vec!["echo -n no-terminator"],
            output: "no-terminator",
            errors: "",
        },
        // SEVERAL lines, the last of them terminated: the newlines between the lines are the
        // ones the plugin wrote, and so is the one it closed on.
        StreamCase {
            case: "several lines whose last is terminated",
            commands: vec![r"printf 'first\nsecond\n'"],
            output: "first\nsecond\n",
            errors: "",
        },
        // ... and the same lines with the last one left open.
        StreamCase {
            case: "several lines whose last is not terminated",
            commands: vec![r"printf 'first\nsecond'"],
            output: "first\nsecond",
            errors: "",
        },
        // A stream that ends in a BLANK line keeps both newlines: what the plugin wrote is two
        // line endings, not one.
        StreamCase {
            case: "a stream ending in a blank line",
            commands: vec![r"printf 'kept\n\n'"],
            output: "kept\n\n",
            errors: "",
        },
        // Lines written by SEPARATE commands of one script are one stream, read the same way:
        // the terminator of the last write is the stream's.
        StreamCase {
            case: "two commands, the second leaving the line open",
            commands: vec!["echo first", "printf '%s' second"],
            output: "first\nsecond",
            errors: "",
        },
        // The round trip the rule is read for: a file whose bytes end WITHOUT a newline, read
        // back by the plugin, is reported byte for byte — what an automation comparing stdout
        // to the payload it wrote asserts on.
        StreamCase {
            case: "a file with no final newline, read back",
            commands: vec![
                "printf '%s' payload-without-newline > /tmp/stream-bytes-open",
                "cat /tmp/stream-bytes-open",
            ],
            output: "payload-without-newline",
            errors: "",
        },
        // ... and the same file written WITH one keeps it.
        StreamCase {
            case: "a file with a final newline, read back",
            commands: vec![
                r"printf '%s\n' payload-with-newline > /tmp/stream-bytes-closed",
                "cat /tmp/stream-bytes-closed",
            ],
            output: "payload-with-newline\n",
            errors: "",
        },
        // A stream nothing was written on holds no bytes at all, so it is the empty string and
        // not a lone newline.
        StreamCase {
            case: "a command that wrote on neither stream",
            commands: vec!["true"],
            output: "",
            errors: "",
        },
        // Standard ERROR is read the same way, for a write the command left open ...
        StreamCase {
            case: "an unterminated write on standard error",
            commands: vec!["printf '%s' open-diagnostic >&2"],
            output: "",
            errors: "open-diagnostic",
        },
        // ... and for one it terminated.
        StreamCase {
            case: "a terminated write on standard error",
            commands: vec![r"printf '%s\n' closed-diagnostic >&2"],
            output: "",
            errors: "closed-diagnostic\n",
        },
        // The two streams answer the question INDEPENDENTLY: the script's last write of all
        // closed its line on standard error, which says nothing about where standard output
        // ended.
        StreamCase {
            case: "the two streams end differently",
            commands: vec![
                "printf '%s' open-output",
                r"printf '%s\n' closed-error >&2",
            ],
            output: "open-output",
            errors: "closed-error\n",
        },
    ];

    for row in rows {
        let command_id = send(&emulator, row.case, &instance, &row.commands).await;
        finish_due(&emulator, &command_id);
        let answered = finished(&emulator, row.case, &command_id, &instance).await;
        assert_eq!(
            answered["StandardOutputContent"].as_str(),
            Some(row.output),
            "case {:?}: expected the bytes the plugin wrote to stdout {:?}, got {:?}",
            row.case,
            row.output,
            answered["StandardOutputContent"].as_str()
        );
        assert_eq!(
            answered["StandardErrorContent"].as_str(),
            Some(row.errors),
            "case {:?}: expected the bytes the plugin wrote to stderr {:?}, got {:?}",
            row.case,
            row.errors,
            answered["StandardErrorContent"].as_str()
        );
    }
}

/// RULE: a plugin that wrote more than the member may carry is reported by its FIRST characters —
/// cut to the modelled maximum, and terminated by nothing the service added.
#[tokio::test]
async fn output_past_the_modelled_maximum_is_cut_to_its_first_characters() {
    let case = "the long-output case";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "stream-bytes-long-role").await;

    // One line far longer than the member may carry, built by the script itself so the request
    // stays the size a request is: the group doubled until it is 40,960 characters, written with
    // no trailing newline.
    let commands = [
        format!("LINE={LONG_OUTPUT_GROUP}"),
        format!("for step in $(seq 1 {LONG_OUTPUT_DOUBLINGS}); do LINE=\"$LINE$LINE\"; done"),
        "printf '%s' \"$LINE\"".to_string(),
    ];
    let lines: Vec<&str> = commands.iter().map(String::as_str).collect();
    let command_id = send(&emulator, case, &instance, &lines).await;
    finish_due(&emulator, &command_id);
    let answered = finished(&emulator, case, &command_id, &instance).await;

    // The first 24,000 characters of that repetition, which is what the member may carry.
    let expected =
        LONG_OUTPUT_GROUP.repeat(MAX_STANDARD_OUTPUT_CHARACTERS / LONG_OUTPUT_GROUP.len());
    let reported = answered["StandardOutputContent"].as_str().unwrap_or_default();
    assert_eq!(
        reported.len(),
        MAX_STANDARD_OUTPUT_CHARACTERS,
        "case {case:?}: expected the first {MAX_STANDARD_OUTPUT_CHARACTERS} characters, got {} \
         characters",
        reported.len()
    );
    assert_eq!(
        reported, expected,
        "case {case:?}: expected the plugin's own first characters, got {:?}",
        reported.get(..40)
    );
    assert!(
        !reported.ends_with('\n'),
        "case {case:?}: the cut must add no terminator, got a stream ending {:?}",
        reported.get(reported.len().saturating_sub(4)..)
    );
}
