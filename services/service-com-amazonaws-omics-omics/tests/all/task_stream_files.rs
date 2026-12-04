// SPDX-License-Identifier: CC0-1.0

//! The two STREAM FILES a task's command leaves behind — the ones `stdout()` and `stderr()`
//! name — read back through the values a completed run stores at its own output location.
//!
//! The rule under test:
//!
//! > A stream file of a finished command holds the BYTES that command wrote: the lines it
//! > wrote, separated by the newlines between them, terminated by one only when the command's
//! > own last write was — and a stream nothing was written on holds no bytes at all. So the
//! > language's own readings of such a file see exactly what the program wrote: `read_string`
//! > removes one trailing newline and nothing more, and `read_lines` answers the lines that
//! > are left, a blank one the program wrote included.
//!
//! The rows differ along what the rule generalises over: how many lines the command wrote,
//! whether its LAST write ended a line (`echo`) or did not (`printf '%s'`), whether the last
//! line it wrote was blank, and which of the two streams it wrote on — so no row passes by
//! the two streams being read the same way, or by every write being assumed to end a line.
//!
//! Everything is driven through the real operations: `CreateWorkflow` and `StartRun` carry
//! the definition out in this process, and what the run computed is read back from the object
//! store that OWNS the run's output location, through Amazon S3's own `GetObject`. Every wait
//! polls for the run's terminal status rather than sleeping a span out. The harness that mounts
//! the two services on one engine is the one [`super::run_output_objects`] owns.

use std::time::Instant;

use serde_json::{json, Value};

// The harness that mounts this service BESIDE the object store that owns a run's output
// location, and the definition archive a create carries, both owned by the suite that reads a
// run's outputs — reused rather than copied, so the two suites cannot drift on how a run is
// started or where its outputs are read from.
use crate::run_output_objects::{
    definition_zip, Emulator, POLL_DEADLINE, POLL_PAUSE, WORKFLOW_NAME,
};

/// The bucket every run of THIS suite writes its outputs into, and the prefix inside it: its
/// own, so no run of it reads an object another suite's run left.
const BUCKET: &str = "omics-task-streams";
const OUTPUT_PREFIX: &str = "runs/streams";

/// One row: the lines of a task's command, and what the language's own readings of that task's
/// two stream files then have to answer.
struct Row {
    case: &'static str,
    /// The lines of the task's `command` section, performed in order.
    command: &'static [&'static str],
    /// `read_string(stdout())`: the file's bytes with ONE trailing newline removed.
    said: &'static str,
    /// `read_lines(stdout())`: the lines left after that one removal — `None` for a row whose
    /// standard output holds no bytes at all, whose line reading is this emulator's affair
    /// rather than this rule's.
    lines: Option<&'static [&'static str]>,
    /// `read_string(stderr())` for the same file of the other stream.
    noted: &'static str,
}

/// The rows, each a command whose last write differs from the others'.
const ROWS: &[Row] = &[
    Row {
        case: "one write, which ended its line",
        command: &["echo one"],
        said: "one",
        lines: Some(&["one"]),
        noted: "",
    },
    Row {
        case: "two writes, the last of which ended its line",
        command: &["echo one", "echo two"],
        said: "one\ntwo",
        lines: Some(&["one", "two"]),
        noted: "",
    },
    Row {
        case: "a last write that ended a BLANK line, which is a line of the file",
        command: &["echo one", "echo"],
        said: "one\n",
        lines: Some(&["one", ""]),
        noted: "",
    },
    Row {
        case: "a last write that did not end a line at all",
        command: &["printf '%s' part"],
        said: "part",
        lines: Some(&["part"]),
        noted: "",
    },
    Row {
        case: "a write that ended no line after one that did",
        command: &["echo one", "printf '%s' part"],
        said: "one\npart",
        lines: Some(&["one", "part"]),
        noted: "",
    },
    Row {
        case: "a command writing on the DIAGNOSTIC stream, whose file is read the same way",
        command: &["echo note 1>&2"],
        said: "",
        lines: None,
        noted: "note",
    },
    Row {
        case: "the diagnostic stream's own last write ending a blank line",
        command: &["echo note 1>&2", "echo 1>&2"],
        said: "",
        lines: None,
        noted: "note\n",
    },
];

/// The WDL document one row drives: a task whose command is the row's lines, whose outputs are
/// the language's readings of its two stream files, and a workflow that calls it and reports
/// them.
fn document(row: &Row) -> String {
    let mut command = String::new();
    for line in row.command {
        command.push_str("    ");
        command.push_str(line);
        command.push('\n');
    }
    format!(
        "version 1.1\n\n\
         task emit {{\n  \
           command <<<\n{command}  >>>\n  \
           output {{\n    \
             String said = read_string(stdout())\n    \
             Array[String] lines = read_lines(stdout())\n    \
             String noted = read_string(stderr())\n  \
           }}\n\
         }}\n\n\
         workflow {WORKFLOW_NAME} {{\n  \
           call emit\n  \
           output {{\n    \
             String said = emit.said\n    \
             Array[String] lines = emit.lines\n    \
             String noted = emit.noted\n  \
           }}\n\
         }}\n"
    )
}

/// RULE: a task's stream file holds the bytes its command wrote — terminated by a newline only
/// when the command's own last write was — so the language's readings of that file answer what
/// the program wrote and not what joining its lines would make up.
#[tokio::test]
async fn a_tasks_stream_files_hold_the_bytes_its_command_wrote() {
    let emulator = Emulator::new();
    // The bucket is the CALLER's, created through Amazon S3's own API, so each run writes into
    // a bucket that service really holds.
    emulator
        .s3()
        .create_bucket()
        .bucket(BUCKET)
        .send()
        .await
        .expect("the object store takes the bucket");

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let (status, created) = emulator
            .call(
                "POST",
                "/workflow",
                Some(&json!({
                    "requestId": format!("streams-wf-{index}"),
                    "name": format!("streams-wf-{index}"),
                    "engine": "WDL",
                    "definitionZip": definition_zip(&document(row)),
                })),
            )
            .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateWorkflow, got {created:?}"
        );
        let workflow_id = created
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: CreateWorkflow reports an id, got {created:?}"))
            .to_string();

        let (status, started) = emulator
            .call(
                "POST",
                "/run",
                Some(&json!({
                    "workflowId": workflow_id,
                    "requestId": format!("streams-run-{index}"),
                    "roleArn": "arn:aws:iam::000000000000:role/OmicsWorkflowRole",
                    "outputUri": format!("s3://{BUCKET}/{OUTPUT_PREFIX}"),
                })),
            )
            .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from StartRun, got {started:?}"
        );
        let run_id = started
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: StartRun reports an id, got {started:?}"))
            .to_string();

        // Poll the CONDITION — the run's terminal status — rather than waiting a span out.
        let deadline = Instant::now() + POLL_DEADLINE;
        let settled = loop {
            let (status, body) = emulator.call("GET", &format!("/run/{run_id}"), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetRun, got {body:?}"
            );
            if body.get("status").and_then(Value::as_str) == Some("COMPLETED") {
                break body;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the run to reach COMPLETED, last read {body:?}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        };
        assert_eq!(
            settled.get("status").and_then(Value::as_str),
            Some("COMPLETED"),
            "case {case:?}: expected a completed run, got {settled:?}"
        );

        // What the run left at its own output location, read through the service that owns it.
        let key = format!("{OUTPUT_PREFIX}/{run_id}/outputs.json");
        let object = emulator
            .s3()
            .get_object()
            .bucket(BUCKET)
            .key(&key)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: {key} must exist: {error}"));
        let bytes = object
            .body
            .collect()
            .await
            .expect("the object's bytes are readable")
            .into_bytes();
        let outputs: Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|error| panic!("case {case:?}: {key} is JSON: {error}"));

        // The two stream files' own bytes, as the language's readings of them answer.
        for (member, expected) in [("said", row.said), ("noted", row.noted)] {
            let read = outputs
                .get(format!("{WORKFLOW_NAME}.{member}"))
                .and_then(Value::as_str);
            assert_eq!(
                read,
                Some(expected),
                "case {case:?}: expected {member} to be {expected:?}, got {outputs:?}"
            );
        }
        // …and the lines left of standard output, for a row whose command wrote any bytes on
        // it: what the lines of a file holding NO bytes are is not what this rule decides.
        if let Some(lines) = row.lines {
            let read = outputs.get(format!("{WORKFLOW_NAME}.lines"));
            assert_eq!(
                read,
                Some(&json!(lines)),
                "case {case:?}: expected the lines {lines:?}, got {outputs:?}"
            );
        }
    }
}
