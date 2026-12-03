// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the EXECUTION of a run: `StartRun` carries the workflow's
//! definition out in this process, and the run's terminal status, its tasks and what those
//! tasks computed follow from that performance.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns.
//!
//! The rule under test: a run's terminal `RunStatus` is what performing its workflow came
//! to. A workflow whose work this emulator carries out in full reaches the modelled
//! `COMPLETED` and reports the tasks it really performed; a workflow whose work it cannot
//! carry out reaches the modelled `FAILED` with a reason naming what was not done. The rows
//! differ along what the rule generalises over — whether there is a definition at all, which
//! engine it declares, whether it parses, which forms it uses, whether it calls tasks, and
//! whether those tasks' commands succeed — and the value a task's command computes is
//! carried through a second command, so a run's outcome follows the WORK and not a constant.

use std::io::Write;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::private_workflow_runs::{
    await_run_status, call, created_id, create_workflow, error_code, get_run, items, start_run,
    start_run_body,
};

/// The workflow name every definition below declares, which is also the prefix a run's
/// outputs are keyed by.
const WORKFLOW_NAME: &str = "emulated";

/// A definition archive: each entry a path and the document it carries, built with the
/// maintained implementation of the format, entirely in memory, and base64-encoded as a
/// JSON request carries a blob member.
fn definition_zip(documents: &[(&str, String)]) -> String {
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (path, text) in documents {
        archive
            .start_file(*path, options)
            .expect("the archive takes an entry");
        archive
            .write_all(text.as_bytes())
            .expect("the entry takes the document");
    }
    let bytes = archive
        .finish()
        .expect("the archive finishes")
        .into_inner();
    aws_smithy_types::base64::encode(&bytes)
}

/// Create a workflow carrying `documents` as its definition, and answer its id.
async fn workflow_with(
    router: &MultiServiceRouter,
    case: &str,
    engine: &str,
    documents: &[(&str, String)],
    main: Option<&str>,
) -> String {
    let mut request = json!({
        "requestId": format!("req-{case}"),
        "name": format!("wf-{case}"),
        "engine": engine,
    });
    let members = request.as_object_mut().expect("the request is an object");
    if documents.is_empty() {
        members.insert(
            "definitionUri".to_string(),
            json!("s3://omics-emulator-bucket/absent.zip"),
        );
    } else {
        members.insert(
            "definitionZip".to_string(),
            json!(definition_zip(documents)),
        );
    }
    if let Some(main) = main {
        members.insert("main".to_string(), json!(main));
    }
    let (status, body) = create_workflow(router, &request).await;
    created_id(case, status, &body)
}

/// Start a run of `workflow_id` with `parameters`, and answer its id.
async fn run_of(
    router: &MultiServiceRouter,
    case: &str,
    workflow_id: &str,
    parameters: Option<&Value>,
) -> String {
    let extra = match parameters {
        Some(parameters) => json!({ "parameters": parameters }),
        None => json!({}),
    };
    let body = start_run_body(workflow_id, &format!("run-{case}"), &extra);
    let (status, response) = start_run(router, &body).await;
    created_id(case, status, &response)
}

/// `GET /run/{id}/task` — `ListRunTasks`.
async fn list_run_tasks(router: &MultiServiceRouter, id: &str, query: &str) -> (u16, Value) {
    call(router, "GET", &format!("/run/{id}/task{query}"), None).await
}

/// `GET /run/{id}/task/{taskId}` — `GetRunTask`.
async fn get_run_task(router: &MultiServiceRouter, id: &str, task_id: &str) -> (u16, Value) {
    call(router, "GET", &format!("/run/{id}/task/{task_id}"), None).await
}

/// The `(name, status)` of every task a run reports, in the order it reports them.
async fn reported_tasks(router: &MultiServiceRouter, case: &str, id: &str) -> Vec<(String, String)> {
    let (status, body) = list_run_tasks(router, id, "").await;
    items(case, status, &body)
        .iter()
        .map(|item| {
            (
                item.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                item.get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

/// A WDL document declaring only a workflow, with `body` as that workflow's items.
fn workflow_document(body: &str) -> String {
    format!("version 1.1\n\nworkflow {WORKFLOW_NAME} {{\n{body}\n}}\n")
}

/// One row of the execution table.
struct Case {
    case: &'static str,
    /// The `WorkflowEngine` the workflow declares.
    /// Source: `smithy_query(query="shape",shape="WorkflowEngine")` -> WDL | NEXTFLOW | CWL
    /// | WDL_LENIENT.
    engine: &'static str,
    /// The archive entries, or none at all for a workflow created from a URI alone.
    documents: Vec<(&'static str, String)>,
    /// The `main` the create names, or none.
    main: Option<&'static str>,
    parameters: Option<Value>,
    /// The terminal `RunStatus` the run must reach.
    status: &'static str,
    /// The `failureReason` it must carry, or `None` for a run that completed.
    failure_reason: Option<&'static str>,
    /// The `(name, status)` of every task the run must report.
    tasks: Vec<(&'static str, &'static str)>,
}

fn execution_cases() -> Vec<Case> {
    vec![
        // A task-free workflow whose only output is a literal: there is nothing to run but
        // the output declaration, and carrying that out is a completed run.
        Case {
            case: "literal-output",
            engine: "WDL",
            documents: vec![(
                "main.wdl",
                workflow_document("  output {\n    String greeting = \"hello\"\n  }"),
            )],
            main: None,
            parameters: None,
            status: "COMPLETED",
            failure_reason: None,
            tasks: vec![],
        },
        // The same, with the outputs computed from the run's own parameters through a
        // private declaration — and with the entry point named by `main` rather than found
        // by convention.
        Case {
            case: "computed-output",
            engine: "WDL_LENIENT",
            documents: vec![(
                "workflow/main.wdl",
                workflow_document(
                    "  input {\n    String name\n    Int count\n  }\n  \
                     Int doubled = count * 2\n  output {\n    \
                     String greeting = \"hello ~{name}\"\n    Int total = doubled + 1\n  }",
                ),
            )],
            main: Some("workflow/main.wdl"),
            parameters: Some(json!({ "emulated.name": "ada", "emulated.count": 21 })),
            status: "COMPLETED",
            failure_reason: None,
            tasks: vec![],
        },
        // One task whose command writes a line, read back by the task's own output through
        // the standard library's `stdout`.
        Case {
            case: "one-task",
            engine: "WDL",
            documents: vec![("main.wdl", speaking_document("echo spoken"))],
            main: None,
            parameters: None,
            status: "COMPLETED",
            failure_reason: None,
            tasks: vec![("speak", "COMPLETED")],
        },
        // A task whose command writes a FILE, read back from the execution directory.
        Case {
            case: "task-writes-a-file",
            engine: "WDL",
            documents: vec![(
                "main.wdl",
                format!(
                    "version 1.1\n\n\
                     task store {{\n  \
                       command <<<\n    echo stored > kept.txt\n  >>>\n  \
                       output {{\n    String kept = read_string(\"kept.txt\")\n  }}\n\
                     }}\n\n\
                     workflow {WORKFLOW_NAME} {{\n  \
                       call store\n  \
                       output {{\n    String kept = store.kept\n  }}\n\
                     }}\n"
                ),
            )],
            main: None,
            parameters: None,
            status: "COMPLETED",
            failure_reason: None,
            tasks: vec![("store", "COMPLETED")],
        },
        // A task whose command RAN and ended with a status its definition does not admit:
        // that task was carried out and it failed, so the run failed with it.
        Case {
            case: "task-command-fails",
            engine: "WDL",
            documents: vec![("main.wdl", speaking_document("false"))],
            main: None,
            parameters: None,
            status: "FAILED",
            failure_reason: Some("A task of the workflow did not succeed."),
            tasks: vec![("speak", "FAILED")],
        },
        // A command naming something nothing in this environment provides did not run at
        // all, so nothing is reported about it as if it had.
        Case {
            case: "task-command-unresolved",
            engine: "WDL",
            documents: vec![("main.wdl", speaking_document("cromwell-run --all"))],
            main: None,
            parameters: None,
            status: "FAILED",
            failure_reason: Some("The workflow needs work this emulator cannot do."),
            tasks: vec![],
        },
        // A form this emulator does not perform: the run says so rather than claiming an
        // outcome nothing produced.
        Case {
            case: "scatter-statement",
            engine: "WDL",
            documents: vec![(
                "main.wdl",
                workflow_document(
                    "  scatter (item in [1, 2]) {\n    Int doubled = item * 2\n  }",
                ),
            )],
            main: None,
            parameters: None,
            status: "FAILED",
            failure_reason: Some("The workflow needs work this emulator cannot do."),
            tasks: vec![],
        },
        // An engine this emulator runs nothing for.
        Case {
            case: "nextflow-engine",
            engine: "NEXTFLOW",
            documents: vec![("main.nf", "workflow { }\n".to_string())],
            main: Some("main.nf"),
            parameters: None,
            status: "FAILED",
            failure_reason: Some("No engine for this workflow is emulated."),
            tasks: vec![],
        },
        // A definition that is no document of its language.
        Case {
            case: "unparseable-definition",
            engine: "WDL",
            documents: vec![("main.wdl", "this is not a workflow\n".to_string())],
            main: None,
            parameters: None,
            status: "FAILED",
            failure_reason: Some("The workflow definition could not be read."),
            tasks: vec![],
        },
        // A `main` naming an entry the archive does not carry: there is no document to
        // enter the definition at.
        Case {
            case: "main-names-nothing",
            engine: "WDL",
            documents: vec![(
                "main.wdl",
                workflow_document("  output {\n    String greeting = \"hello\"\n  }"),
            )],
            main: Some("other.wdl"),
            parameters: None,
            status: "FAILED",
            failure_reason: Some("The workflow definition could not be read."),
            tasks: vec![],
        },
        // No definition content at all: a workflow created from a URI alone is one this
        // emulator read no archive for, so a run of it has nothing to carry out.
        Case {
            case: "no-definition-content",
            engine: "WDL",
            documents: vec![],
            main: None,
            parameters: None,
            status: "FAILED",
            failure_reason: Some("This emulator holds no definition for the workflow."),
            tasks: vec![],
        },
    ]
}

/// A document declaring one task whose command is `command_text`, called by the workflow.
fn speaking_document(command_text: &str) -> String {
    format!(
        "version 1.1\n\n\
         task speak {{\n  \
           command <<<\n    {command_text}\n  >>>\n  \
           output {{\n    String said = read_string(stdout())\n  }}\n\
         }}\n\n\
         workflow {WORKFLOW_NAME} {{\n  \
           call speak\n  \
           output {{\n    String said = speak.said\n  }}\n\
         }}\n"
    )
}

#[tokio::test]
async fn a_runs_terminal_status_is_what_performing_its_workflow_came_to() {
    let router = crate::private_workflow_runs::emulator();

    for row in execution_cases() {
        let case = row.case;
        let workflow_id =
            workflow_with(&router, case, row.engine, &row.documents, row.main).await;
        let run_id = run_of(&router, case, &workflow_id, row.parameters.as_ref()).await;
        let settled = await_run_status(&router, &run_id, row.status).await;

        assert_eq!(
            settled.get("status").and_then(Value::as_str),
            Some(row.status),
            "case {case:?}: expected the run to settle {}, got {settled:?}",
            row.status
        );
        assert_eq!(
            settled.get("failureReason").and_then(Value::as_str),
            row.failure_reason,
            "case {case:?}: expected failureReason {:?}, got {settled:?}",
            row.failure_reason
        );
        // Whatever the outcome, the run SAYS what was or was not carried out, inside the
        // bounds the modelled members declare.
        let message = settled
            .get("statusMessage")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            !message.is_empty() && !message.contains('\n'),
            "case {case:?}: expected a one-line statusMessage, got {message:?}"
        );
        if let Some(reason) = row.failure_reason {
            assert!(
                !reason.is_empty() && reason.len() <= 64,
                "case {case:?}: failureReason must fit the modelled RunFailureReason \
                 length 1..64, got {} characters: {reason:?}",
                reason.len()
            );
        }

        let reported = reported_tasks(&router, case, &run_id).await;
        let expected: Vec<(String, String)> = row
            .tasks
            .iter()
            .map(|(name, status)| (name.to_string(), status.to_string()))
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the run to report tasks {expected:?}, got {reported:?}"
        );
    }
}

/// How a value computed by one command reaches the next: the row's `expected` is what the
/// second task's command compares the first task's output against, so the run completes
/// exactly when the value really flowed.
struct ChainCase {
    case: &'static str,
    /// The word the first task's command writes.
    word: &'static str,
    /// The word the second task's command requires to find.
    expected: &'static str,
    status: &'static str,
}

/// The reason a run carries when its workflow needs work this emulator does not carry out.
const WORK_NOT_CARRIED_OUT: &str = "The workflow needs work this emulator cannot do.";

/// The reason a run carries when a task of it ran and did not succeed.
const TASK_DID_NOT_SUCCEED: &str = "A task of the workflow did not succeed.";

/// The RULE this pins: caller-supplied definition text reaches no host program, no host
/// path, no host environment and no network. The two catalogs the performance offers — the
/// standard-library functions it performs, and the commands the in-process session provides
/// — are the whole of what a definition can name; everything else is work that was not
/// carried out, never a run reported complete.
#[tokio::test]
async fn caller_definition_text_reaches_no_host_program_path_or_environment() {
    let router = crate::private_workflow_runs::emulator();

    // Each row is an escape attempted FROM the caller's own definition: a command that
    // would reach the network, the AWS command line, a host interpreter or the host
    // environment resolves to nothing at all, a command that reads a host PATH finds
    // nothing there (the session's tree is in memory and holds only what the command
    // itself wrote), and a standard-library function outside the performed catalog is not
    // performed either.
    let rows = [
        (
            "a network client",
            speaking_document("curl https://example.invalid/"),
            WORK_NOT_CARRIED_OUT,
        ),
        (
            "an AWS command-line client",
            speaking_document("aws s3 ls"),
            WORK_NOT_CARRIED_OUT,
        ),
        (
            "a host interpreter",
            speaking_document("python3 -c \"import os\""),
            WORK_NOT_CARRIED_OUT,
        ),
        (
            "the host environment",
            speaking_document("env"),
            WORK_NOT_CARRIED_OUT,
        ),
        (
            "a host filesystem path",
            speaking_document("cat /etc/passwd"),
            TASK_DID_NOT_SUCCEED,
        ),
        (
            "a function outside the performed catalog",
            workflow_document("  output {\n    Array[String] found = glob(\"/etc/*\")\n  }"),
            WORK_NOT_CARRIED_OUT,
        ),
    ];

    for (case, document, expected) in rows {
        let token = case.replace(' ', "-");
        let workflow_id =
            workflow_with(&router, &token, "WDL", &[("main.wdl", document)], None).await;
        let run_id = run_of(&router, &token, &workflow_id, None).await;
        let settled = await_run_status(&router, &run_id, "FAILED").await;
        assert_eq!(
            settled.get("failureReason").and_then(Value::as_str),
            Some(expected),
            "case {case:?}: an escape attempted from the definition must leave the run \
             failed for {expected:?}, got {settled:?}"
        );
    }
}

#[tokio::test]
async fn a_definition_past_a_bound_one_run_may_spend_does_not_complete() {
    let router = crate::private_workflow_runs::emulator();

    // One declaration that doubles the one before it: a few of those ask for more memory
    // than any step budget alone would stop, so what a run may HOLD is bounded in its own
    // right. The rows differ along WHICH bound the definition asks past.
    let mut doubling = String::from("  String part0 = \"0123456789abcdef\"\n");
    for step in 1..24 {
        doubling.push_str(&format!(
            "  String part{step} = part{} + part{}\n",
            step - 1,
            step - 1
        ));
    }
    doubling.push_str("  output {\n    String last = part23\n  }");

    // More calls than one run performs, each of a task whose command really runs.
    let mut many_calls = String::from(
        "version 1.1\n\n\
         task tick {\n  \
           command <<<\n    echo tick\n  >>>\n  \
           output {\n    String said = read_string(stdout())\n  }\n\
         }\n\n",
    );
    many_calls.push_str(&format!("workflow {WORKFLOW_NAME} {{\n"));
    for call in 0..40 {
        many_calls.push_str(&format!("  call tick as tick{call}\n"));
    }
    many_calls.push_str("}\n");

    // A string whose placeholder holds a string whose placeholder holds another: each level
    // nests the evaluation's own recursion, which is why the depth is counted ACROSS the
    // interpolation boundary rather than restarted at it.
    let mut nested = String::from("\"x\"");
    for _ in 0..48 {
        nested = format!("\"~{{{nested}}}\"");
    }

    // The same chain through a placeholder's OPTION: each level's `default` text carries
    // another placeholder carrying another option, which recurses through a different set
    // of helpers than the plain interpolation above.
    let mut nested_option = String::from("\"x\"");
    for _ in 0..48 {
        nested_option = format!("\"~{{default={nested_option} None}}\"");
    }

    let rows = [
        (
            "more memory than one run may hold",
            workflow_document(&doubling),
            "more memory than one run may hold",
        ),
        (
            "more tasks than one run may perform",
            many_calls,
            "more tasks than one run may perform",
        ),
        (
            "an expression nested deeper than one run may",
            workflow_document(&format!("  output {{\n    String deep = {nested}\n  }}")),
            "an expression nested deeper than one run may",
        ),
        (
            "a placeholder option nested deeper than one run may",
            workflow_document(&format!(
                "  output {{\n    String deep = {nested_option}\n  }}"
            )),
            "an expression nested deeper than one run may",
        ),
    ];

    for (case, document, bound) in rows {
        let workflow_id =
            workflow_with(&router, case, "WDL", &[("main.wdl", document)], None).await;
        let run_id = run_of(&router, case, &workflow_id, None).await;
        let settled = await_run_status(&router, &run_id, "FAILED").await;
        assert_eq!(
            settled.get("failureReason").and_then(Value::as_str),
            Some(WORK_NOT_CARRIED_OUT),
            "case {case:?}: a run past a bound must report the work it could not do, \
             got {settled:?}"
        );
        let message = settled
            .get("statusMessage")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(
            message.contains(bound),
            "case {case:?}: expected the statusMessage to name {bound:?}, got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_value_a_command_wrote_reaches_the_next_commands_own_test() {
    let router = crate::private_workflow_runs::emulator();
    // One document for every row: the first task writes its input word, its output reads
    // that line back, and the second task's command TESTS it against what the run asked
    // for. Nothing but a real performance of both commands can decide between the rows.
    let document = format!(
        "version 1.1\n\n\
         task emit {{\n  \
           input {{\n    String word\n  }}\n  \
           command <<<\n    echo ~{{word}}\n  >>>\n  \
           output {{\n    String said = read_string(stdout())\n  }}\n\
         }}\n\n\
         task check {{\n  \
           input {{\n    String value\n    String expected\n  }}\n  \
           command <<<\n    test \"~{{value}}\" = \"~{{expected}}\"\n  >>>\n  \
           output {{\n    Boolean matched = true\n  }}\n\
         }}\n\n\
         workflow {WORKFLOW_NAME} {{\n  \
           input {{\n    String word\n    String expected\n  }}\n  \
           call emit {{ input: word = word }}\n  \
           call check {{ input: value = emit.said, expected = expected }}\n  \
           output {{\n    String said = emit.said\n  }}\n\
         }}\n"
    );

    // The rows differ along the VALUE the chain carries: one where the second command finds
    // what the first wrote, and one where it does not.
    let rows = [
        ChainCase {
            case: "the value reaches the second command",
            word: "spoken",
            expected: "spoken",
            status: "COMPLETED",
        },
        ChainCase {
            case: "another value does not",
            word: "spoken",
            expected: "unspoken",
            status: "FAILED",
        },
    ];

    for row in &rows {
        let case = row.case;
        let token = case.replace(' ', "-");
        let workflow_id = workflow_with(
            &router,
            &token,
            "WDL",
            &[("main.wdl", document.clone())],
            None,
        )
        .await;
        let parameters = json!({
            "emulated.word": row.word,
            "emulated.expected": row.expected,
        });
        let run_id = run_of(&router, &token, &workflow_id, Some(&parameters)).await;
        let settled = await_run_status(&router, &run_id, row.status).await;
        assert_eq!(
            settled.get("status").and_then(Value::as_str),
            Some(row.status),
            "case {case:?}: expected the run to settle {}, got {settled:?}",
            row.status
        );

        // Both commands ran either way: the first task completed, and the second carries
        // the outcome of its own test.
        let reported = reported_tasks(&router, case, &run_id).await;
        let expected_tasks = vec![
            ("emit".to_string(), "COMPLETED".to_string()),
            (
                "check".to_string(),
                if row.status == "COMPLETED" {
                    "COMPLETED".to_string()
                } else {
                    "FAILED".to_string()
                },
            ),
        ];
        assert_eq!(
            reported, expected_tasks,
            "case {case:?}: expected tasks {expected_tasks:?}, got {reported:?}"
        );
    }
}

#[tokio::test]
async fn a_run_task_reports_what_its_definition_declared_and_its_command_did() {
    let router = crate::private_workflow_runs::emulator();
    // The compute a task declares is an EXPRESSION, so what the task reports for it is what
    // that expression came to: three CPUs from `2 + 1`, four gibibytes from the string form
    // the language allows for memory, and no GPU where the definition declares none.
    let document = format!(
        "version 1.1\n\n\
         task sized {{\n  \
           command <<<\n    echo sized\n  >>>\n  \
           runtime {{\n    cpu: 2 + 1\n    memory: \"4 GB\"\n  }}\n  \
           output {{\n    String said = read_string(stdout())\n  }}\n\
         }}\n\n\
         workflow {WORKFLOW_NAME} {{\n  \
           call sized\n  \
           output {{\n    String said = sized.said\n  }}\n\
         }}\n"
    );
    let workflow_id =
        workflow_with(&router, "sized", "WDL", &[("main.wdl", document)], None).await;
    let run_id = run_of(&router, "sized", &workflow_id, None).await;
    let run = await_run_status(&router, &run_id, "COMPLETED").await;

    let (status, page) = list_run_tasks(&router, &run_id, "").await;
    let listed = items("sized", status, &page);
    assert_eq!(listed.len(), 1, "expected one task, got {page:?}");
    let task_id = listed[0]
        .get("taskId")
        .and_then(Value::as_str)
        .expect("a listed task carries its id")
        .to_string();

    let (status, task) = get_run_task(&router, &run_id, &task_id).await;
    assert_eq!(status, 200, "expected 200 from GetRunTask, got {task:?}");
    for (member, expected) in [
        ("name", json!("sized")),
        ("status", json!("COMPLETED")),
        ("cpus", json!(3)),
        ("memory", json!(4)),
        ("cacheHit", json!(false)),
        ("taskId", json!(task_id.clone())),
    ] {
        assert_eq!(
            task.get(member),
            Some(&expected),
            "expected {member} = {expected:?}, got {task:?}"
        );
    }
    // The members nothing here produces are absent rather than filled in: no container
    // image is pulled, no log stream is created and no instance is provisioned.
    for member in ["gpus", "instanceType", "logStream", "imageDetails", "failureReason"] {
        assert!(
            task.get(member).is_none(),
            "expected no {member} on a task performed in this process, got {task:?}"
        );
    }
    // The task's own span is the span the run reports, so neither can report work outside
    // the other's.
    assert_eq!(
        task.get("startTime"),
        run.get("startTime"),
        "a task's startTime must be the run's own, got {task:?}"
    );
    assert_eq!(
        task.get("stopTime"),
        run.get("stopTime"),
        "a task's stopTime must be the run's own, got {task:?}"
    );
    // The listing and the single read report the same record.
    assert_eq!(
        listed[0].get("uuid"),
        task.get("uuid"),
        "ListRunTasks and GetRunTask must report one task's one uuid"
    );
}

#[tokio::test]
async fn a_run_reports_no_task_before_it_has_started_any_work() {
    let router = crate::private_workflow_runs::emulator();
    let workflow_id = workflow_with(
        &router,
        "not-started",
        "WDL",
        &[("main.wdl", speaking_document("echo spoken"))],
        None,
    )
    .await;
    let run_id = run_of(&router, "not-started", &workflow_id, None).await;

    // Read the run and its tasks together: while the run has not reached `RUNNING` it has
    // started no work, so it lists no task. The assertion is on the pair, so a machine fast
    // enough to have advanced the run already cannot turn it into a timing failure.
    let (status, run) = get_run(&router, &run_id).await;
    assert_eq!(status, 200, "expected 200 from GetRun, got {run:?}");
    let reported = reported_tasks(&router, "not-started", &run_id).await;
    if run.get("startTime").is_none() {
        assert!(
            reported.is_empty(),
            "a run that has not started reports no task, got {reported:?}"
        );
    }

    // Once the clock has taken it to the end, the task its performance produced is reported
    // under the status that performance settled on.
    await_run_status(&router, &run_id, "COMPLETED").await;
    let reported = reported_tasks(&router, "not-started", &run_id).await;
    assert_eq!(
        reported,
        vec![("speak".to_string(), "COMPLETED".to_string())],
        "a stopped run reports the task it performed, got {reported:?}"
    );
}

#[tokio::test]
async fn the_task_readers_page_filter_and_refuse_what_reaches_nothing() {
    let router = crate::private_workflow_runs::emulator();
    let document = format!(
        "version 1.1\n\n\
         task first {{\n  \
           command <<<\n    echo one\n  >>>\n  \
           output {{\n    String said = read_string(stdout())\n  }}\n\
         }}\n\n\
         task second {{\n  \
           command <<<\n    echo two\n  >>>\n  \
           output {{\n    String said = read_string(stdout())\n  }}\n\
         }}\n\n\
         workflow {WORKFLOW_NAME} {{\n  \
           call first\n  \
           call second\n  \
           output {{\n    String said = second.said\n  }}\n\
         }}\n"
    );
    let workflow_id =
        workflow_with(&router, "two-tasks", "WDL", &[("main.wdl", document)], None).await;
    let run_id = run_of(&router, "two-tasks", &workflow_id, None).await;
    await_run_status(&router, &run_id, "COMPLETED").await;

    // One task per page, with the token naming where the next page starts, and nothing
    // repeated or dropped between the pages.
    let (status, page) = list_run_tasks(&router, &run_id, "?maxResults=1").await;
    let first = items("first page", status, &page);
    assert_eq!(first.len(), 1, "expected one task on the page, got {page:?}");
    let token = page
        .get("nextToken")
        .and_then(Value::as_str)
        .expect("a page that does not end the listing carries a token")
        .to_string();
    let (status, page) =
        list_run_tasks(&router, &run_id, &format!("?maxResults=1&startingToken={token}")).await;
    let second = items("second page", status, &page);
    assert_eq!(second.len(), 1, "expected one task on the page, got {page:?}");
    assert!(
        page.get("nextToken").is_none(),
        "the last page carries no token, got {page:?}"
    );
    assert_ne!(
        first[0].get("taskId"),
        second[0].get("taskId"),
        "the two pages must report different tasks"
    );

    // The status filter narrows the listing to the tasks holding one `TaskStatus`, and a
    // status no task of the run holds is an empty page rather than a refusal.
    // Source: `smithy_query(query="shape",shape="TaskStatus")` -> PENDING | STARTING |
    // RUNNING | STOPPING | COMPLETED | CANCELLED | FAILED.
    for (filter, expected) in [("COMPLETED", 2usize), ("FAILED", 0), ("PENDING", 0)] {
        let (status, page) = list_run_tasks(&router, &run_id, &format!("?status={filter}")).await;
        let filtered = items(filter, status, &page);
        assert_eq!(
            filtered.len(),
            expected,
            "case {filter:?}: expected {expected} task(s), got {page:?}"
        );
    }

    // An unreadable page token is this operation's own 400, never a resume from nowhere.
    let (status, body) = list_run_tasks(&router, &run_id, "?startingToken=not-a-token").await;
    assert_eq!(status, 400, "expected a 400 for a foreign token, got {body:?}");
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "expected ValidationException, got {body:?}"
    );

    // A run nothing holds, and a task id that run does not carry, are both the modelled
    // 404 — worded for the ids the request carried.
    let absent_run = "9999999";
    for (case, answered, expected) in [
        (
            "ListRunTasks on a run nothing holds",
            list_run_tasks(&router, absent_run, "").await,
            format!("Run {absent_run} not found"),
        ),
        (
            "GetRunTask on a run nothing holds",
            get_run_task(&router, absent_run, "1000000").await,
            format!("Run {absent_run} not found"),
        ),
        (
            "GetRunTask on a task the run does not carry",
            get_run_task(&router, &run_id, "4242424").await,
            format!("Task 4242424 of run {run_id} not found"),
        ),
    ] {
        let (status, body) = answered;
        assert_eq!(status, 404, "case {case:?}: expected a 404, got {body:?}");
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body:?}"
        );
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: expected {expected:?}, got {body:?}"
        );
    }
}
