// SPDX-License-Identifier: CC0-1.0

//! What a task's COLLECTED STREAMS hold: the bytes its command wrote to standard output and
//! to standard error, which is what the standard library's `stdout()` and `stderr()` name and
//! what the `read_*` functions are carried out over.
//!
//! The rule under test: a stream a task's command wrote is collected as exactly those bytes —
//! its lines separated by the newlines between them, and terminated by a newline only when
//! the command's own last write to that stream was. A write that ended no line leaves the
//! stream unterminated, and a write of an empty line leaves a newline the reader sees.
//!
//! What a run computed is read back through the object store that owns the run's output
//! location, so the values asserted here are answered by the service that holds them: this
//! suite mounts Amazon S3 beside this service on ONE engine, exactly as the assembled router
//! mounts them, and the harness is the one `run_output_objects` drives that path with.
//!
//! The rows differ along what the rule generalises over: whether the last write to a stream
//! ended a line, whether the stream's last line is empty, how many writes there were, and
//! which of the two streams a write went to.

use std::io::Write;
use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::private_workflow_runs::{created_id, POLL_INTERVAL, SETTLE_DEADLINE};

/// The Region every call of this suite is signed for. `us-east-1` is the Region a bucket is
/// created in without a location constraint, so the setup names one Region only.
const REGION: &str = "us-east-1";

/// The bucket every run of this suite writes its outputs into.
const BUCKET: &str = "omics-task-streams";

/// The prefix inside it the run's `outputUri` names.
const OUTPUT_PREFIX: &str = "runs/streams";

/// The workflow name every definition below declares, which is also the prefix the stored
/// outputs document keys each output by.
const WORKFLOW_NAME: &str = "emulated";

/// One emulator with this service and the object store mounted on the SAME engine.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(service_com_amazonaws_omics_omics::EmulatedService::new(
            Arc::clone(&engine),
        ));
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        Self { router }
    }

    /// A handle to this emulator for driving it through an AWS SDK client — the same
    /// in-process seam a handler reaches another mounted service through.
    fn callback(&self) -> smithy_server_runtime::EmbeddedEmulator {
        smithy_server_runtime::EmbeddedEmulator::from_router(self.router.clone())
    }

    /// The object store's own client, built the way this service's own delivery builds it.
    fn s3(&self) -> ::aws_sdk_s3::Client {
        ::service_common::s3_client::s3_client(&self.callback(), REGION)
    }

    /// One restJson1 call against this service.
    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let credential = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDOMICSTEST/20260101/{REGION}/omics/aws4_request, \
             SignedHeaders=host, Signature=0000"
        );
        let payload = body
            .map(|body| serde_json::to_vec(body).expect("a serializable body"))
            .unwrap_or_default();
        let request = http::Request::builder()
            .method(method)
            .uri(path)
            .header("host", format!("omics.{REGION}.amazonaws.com"))
            .header("content-type", "application/json")
            .header("authorization", credential)
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let parsed = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, parsed)
    }
}

/// A definition archive holding one document at `main.wdl`, base64-encoded as a JSON request
/// carries a blob member. Built with the maintained implementation of the format, entirely in
/// memory.
fn definition_zip(document: &str) -> String {
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive
        .start_file("main.wdl", options)
        .expect("the archive takes an entry");
    archive
        .write_all(document.as_bytes())
        .expect("the entry takes the document");
    let bytes = archive
        .finish()
        .expect("the archive finishes")
        .into_inner();
    aws_smithy_types::base64::encode(&bytes)
}

/// A definition whose one task performs `script` and reads BOTH of its streams back.
///
/// The outputs are the language's own readings of a stream file: its lines
/// (`read_lines`, which drops one terminating newline and then splits) and its whole text
/// (`read_string`, which drops one terminating newline). Between them they say what the
/// collected stream holds, including whether it was terminated at all.
fn definition(script: &str) -> String {
    let indented: String = script
        .lines()
        .map(|line| format!("    {line}\n"))
        .collect();
    format!(
        "version 1.1\n\n\
         task writer {{\n  \
           command <<<\n{indented}  >>>\n  \
           output {{\n    \
             Array[String] outLines = read_lines(stdout())\n    \
             String outText = read_string(stdout())\n    \
             Array[String] errLines = read_lines(stderr())\n    \
             String errText = read_string(stderr())\n  }}\n\
         }}\n\n\
         workflow {WORKFLOW_NAME} {{\n  \
           call writer\n  \
           output {{\n    \
             Array[String] outLines = writer.outLines\n    \
             String outText = writer.outText\n    \
             Array[String] errLines = writer.errLines\n    \
             String errText = writer.errText\n  }}\n\
         }}\n"
    )
}

/// One row: the script a task performs, and what each of its two collected streams then
/// holds, as the language's two readings of the file see it.
struct Row {
    case: &'static str,
    /// The command script, one command per line. `echo` ends its line, `echo -n` does not,
    /// and `>&2` sends a write to standard error.
    script: &'static str,
    /// `read_lines(stdout())` and `read_string(stdout())`.
    out_lines: Value,
    out_text: &'static str,
    /// The same two readings of standard error.
    err_lines: Value,
    err_text: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        // Every write ended its line, so each stream is its lines each closed by one
        // newline.
        Row {
            case: "every write ended its line",
            script: "echo alpha\necho beta\necho gamma >&2",
            out_lines: json!(["alpha", "beta"]),
            out_text: "alpha\nbeta",
            err_lines: json!(["gamma"]),
            err_text: "gamma",
        },
        // The last write to each stream was an EMPTY line, so the stream ends with a newline
        // the reader sees: its last line is empty, and the text keeps the newline before it.
        Row {
            case: "the last write of each stream was an empty line",
            script: "echo alpha\necho\necho gamma >&2\necho >&2",
            out_lines: json!(["alpha", ""]),
            out_text: "alpha\n",
            err_lines: json!(["gamma", ""]),
            err_text: "gamma\n",
        },
        // The last write to each stream ended NO line, so nothing terminates the stream.
        Row {
            case: "the last write of each stream ended no line",
            script: "echo alpha\necho -n beta\necho gamma >&2\necho -n delta >&2",
            out_lines: json!(["alpha", "beta"]),
            out_text: "alpha\nbeta",
            err_lines: json!(["gamma", "delta"]),
            err_text: "gamma\ndelta",
        },
        // One unterminated write per stream and nothing else: the stream is those bytes
        // alone.
        Row {
            case: "one unterminated write to each stream",
            script: "echo -n solo\necho -n lone >&2",
            out_lines: json!(["solo"]),
            out_text: "solo",
            err_lines: json!(["lone"]),
            err_text: "lone",
        },
    ]
}

#[tokio::test]
async fn a_tasks_collected_streams_hold_the_bytes_its_command_wrote() {
    let emulator = Emulator::new();
    // The bucket is the CALLER's, created through Amazon S3's own API, so each run writes
    // into a bucket that service really holds.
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
                    "requestId": format!("wf-{index}"),
                    "name": format!("wf-{index}"),
                    "engine": "WDL",
                    "definitionZip": definition_zip(&definition(row.script)),
                })),
            )
            .await;
        let workflow_id = created_id(case, status, &created);

        let (status, started) = emulator
            .call(
                "POST",
                "/run",
                Some(&json!({
                    "workflowId": workflow_id,
                    "requestId": format!("run-{index}"),
                    "roleArn": "arn:aws:iam::000000000000:role/OmicsWorkflowRole",
                    "outputUri": format!("s3://{BUCKET}/{OUTPUT_PREFIX}"),
                })),
            )
            .await;
        let run_id = created_id(case, status, &started);

        // Poll the CONDITION — the run's terminal status — rather than waiting a span.
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let (status, body) = emulator.call("GET", &format!("/run/{run_id}"), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetRun, got {body:?}"
            );
            if body.get("status").and_then(Value::as_str) == Some("COMPLETED") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the run to complete within {SETTLE_DEADLINE:?}, \
                 last read {body:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        // What the run left at its output location, read back through Amazon S3's own API.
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
        let expected = json!({
            format!("{WORKFLOW_NAME}.outLines"): row.out_lines,
            format!("{WORKFLOW_NAME}.outText"): row.out_text,
            format!("{WORKFLOW_NAME}.errLines"): row.err_lines,
            format!("{WORKFLOW_NAME}.errText"): row.err_text,
        });
        assert_eq!(
            document, expected,
            "case {case:?}: expected the readings {expected:?} of the task's collected \
             streams, got {document:?}"
        );
    }
}
