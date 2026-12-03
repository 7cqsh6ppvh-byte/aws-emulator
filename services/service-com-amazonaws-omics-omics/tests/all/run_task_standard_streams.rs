// SPDX-License-Identifier: CC0-1.0

//! What a run's TASK leaves on its two standard streams, and what a definition reads back out
//! of them.
//!
//! A task of a run is a command performed in this process, and the task's execution directory
//! holds that command's standard output and standard error under the names the standard
//! library's `stdout` and `stderr` give them. The RULE under test: each of those two files
//! holds exactly what the command's program wrote — the lines it wrote, separated by the
//! newlines between them and closed by one only when the program's own last write was — so
//! every value a definition computes with `read_string`/`read_lines` over them is the
//! program's own, and a run that completes carries those values to its output location.
//!
//! The rows differ along what the rule generalises over: which of the two streams the command
//! wrote, how many lines it wrote, whether its last write ended a line, whether the output
//! closes with a blank line, and whether the other stream was written at all.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — and reads the outputs back
//! through Amazon S3's own `GetObject`, mounted on the same engine as the assembled router
//! mounts it. The harness is the one `run_output_objects` owns.

use std::time::Instant;

use serde_json::{json, Value};

use crate::run_output_objects::{
    definition_zip, Emulator, BUCKET, OUTPUT_PREFIX, POLL_DEADLINE, POLL_PAUSE, WORKFLOW_NAME,
};

/// A document whose one task runs `command` and reads its STANDARD OUTPUT back, both as the
/// whole text and as the lines of it.
fn reading_stdout(command: &str) -> String {
    format!(
        "version 1.1\n\n\
         task speak {{\n  \
           command <<<\n{command}\n  >>>\n  \
           output {{\n    \
             String said = read_string(stdout())\n    \
             Array[String] lines = read_lines(stdout())\n  }}\n\
         }}\n\n\
         workflow {WORKFLOW_NAME} {{\n  \
           call speak\n  \
           output {{\n    \
             String said = speak.said\n    \
             Array[String] lines = speak.lines\n  }}\n\
         }}\n"
    )
}

/// A document whose one task runs `command` and reads BOTH of its streams back.
fn reading_both_streams(command: &str) -> String {
    format!(
        "version 1.1\n\n\
         task speak {{\n  \
           command <<<\n{command}\n  >>>\n  \
           output {{\n    \
             String said = read_string(stdout())\n    \
             String reported = read_string(stderr())\n  }}\n\
         }}\n\n\
         workflow {WORKFLOW_NAME} {{\n  \
           call speak\n  \
           output {{\n    \
             String said = speak.said\n    \
             String reported = speak.reported\n  }}\n\
         }}\n"
    )
}

/// One row: a definition whose task writes to its streams, and the outputs document the run
/// must leave behind once it has carried that out.
struct Row {
    case: &'static str,
    document: String,
    /// The outputs the run's performance must have computed, keyed as the language qualifies
    /// a workflow's outputs.
    outputs: Value,
}

fn rows() -> Vec<Row> {
    vec![
        // A write that ENDS a line: the file holds the line and the newline closing it, which
        // the language's own read of a whole file drops.
        Row {
            case: "one write that ends a line",
            document: reading_stdout("    echo spoken"),
            outputs: json!({
                "emulated.said": "spoken",
                "emulated.lines": ["spoken"],
            }),
        },
        // The same text written WITHOUT a closing newline: the file holds no newline the
        // program did not write, and the value read out of it is the same text.
        Row {
            case: "one write that does not end a line",
            document: reading_stdout("    echo -n spoken"),
            outputs: json!({
                "emulated.said": "spoken",
                "emulated.lines": ["spoken"],
            }),
        },
        // Two writes: the file holds both lines, separated by the newline between them.
        Row {
            case: "two writes, each ending a line",
            document: reading_stdout("    echo one\n    echo two"),
            outputs: json!({
                "emulated.said": "one\ntwo",
                "emulated.lines": ["one", "two"],
            }),
        },
        // A program whose last write is an EMPTY line: the file ends with two newlines, so the
        // lines read out of it close with a blank one. This is the row the closing newline
        // decides — a file that dropped it would read as one line instead of two.
        Row {
            case: "a write whose last line is blank",
            document: reading_stdout("    echo kept\n    echo"),
            outputs: json!({
                "emulated.said": "kept\n",
                "emulated.lines": ["kept", ""],
            }),
        },
        // A diagnostic the program sent to standard ERROR: that is the file `stderr` names,
        // and standard output holds nothing, because the two streams are separate.
        Row {
            case: "a write to standard error only",
            document: reading_both_streams("    echo warned 1>&2"),
            outputs: json!({
                "emulated.said": "",
                "emulated.reported": "warned",
            }),
        },
        // Both streams written: each file holds its own program's writes and neither carries
        // the other's.
        Row {
            case: "both streams written",
            document: reading_both_streams("    echo spoken\n    echo warned 1>&2"),
            outputs: json!({
                "emulated.said": "spoken",
                "emulated.reported": "warned",
            }),
        },
    ]
}

#[tokio::test]
async fn a_tasks_standard_streams_are_what_its_command_wrote() {
    let emulator = Emulator::new();
    emulator
        .s3()
        .create_bucket()
        .bucket(BUCKET)
        .send()
        .await
        .expect("the object store takes the bucket");

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let (status, created) = emulator
            .call(
                "POST",
                "/workflow",
                Some(&json!({
                    "requestId": format!("streams-wf-{index}"),
                    "name": format!("streams-wf-{index}"),
                    "engine": "WDL",
                    "definitionZip": definition_zip(&row.document),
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
            .unwrap_or_else(|| panic!("case {case:?}: CreateWorkflow reported no id"))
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
            .unwrap_or_else(|| panic!("case {case:?}: StartRun reported no id"))
            .to_string();

        // Poll the CONDITION — the run's terminal status — rather than waiting a span.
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
                "case {case:?}: expected the run to settle COMPLETED within \
                 {POLL_DEADLINE:?}, last read {body:?}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        };
        assert_eq!(
            settled.get("failureReason"),
            None,
            "case {case:?}: a run whose task was carried out reports no failureReason, \
             got {settled:?}"
        );

        // The task that really ran is readable, and reports the terminal status the
        // performance established for it.
        let (status, tasks) = emulator
            .call("GET", &format!("/run/{run_id}/task"), None)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListRunTasks, got {tasks:?}"
        );
        let listed = tasks
            .get("items")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: ListRunTasks reported no items: {tasks:?}"))
            .clone();
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: expected the run to report its one task, got {listed:?}"
        );
        let task_id = listed[0]
            .get("taskId")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: the listed task carried no taskId"))
            .to_string();
        let (status, task) = emulator
            .call("GET", &format!("/run/{run_id}/task/{task_id}"), None)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetRunTask, got {task:?}"
        );
        assert_eq!(
            (
                task.get("name").and_then(Value::as_str),
                task.get("status").and_then(Value::as_str),
            ),
            (Some("speak"), Some("COMPLETED")),
            "case {case:?}: expected the performed task speak reported COMPLETED, got {task:?}"
        );

        // What the run left at its output location, read through the service that owns it.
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
        let document: Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|error| panic!("case {case:?}: {key} is JSON: {error}"));
        assert_eq!(
            document, row.outputs,
            "case {case:?}: expected the outputs document {:?} at {key}, got {document:?}",
            row.outputs
        );
    }
}
