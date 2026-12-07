// SPDX-License-Identifier: CC0-1.0

//! Where a COMPLETED run's outputs land: the object store that owns the run's output
//! location.
//!
//! A run reports `runOutputUri`, and a run this emulator carried out to `COMPLETED` has left
//! the values its performance computed THERE. That location belongs to Amazon S3, so this
//! suite mounts Amazon S3 beside this service on ONE engine — exactly as the assembled
//! router mounts them — and reads the object back through Amazon S3's own `GetObject`: what
//! it asserts is answered by the service that owns it, and by nothing of this one.
//!
//! The RULES under test:
//!
//! 1. A run that reaches the modelled `COMPLETED` has an object at the location it reports:
//!    under `runOutputUri`, keyed by the name a run's outputs are stored under, holding each
//!    of the workflow's outputs qualified by the workflow's own name — and each VALUE is
//!    what performing the definition computed, not what any request carried.
//! 2. A run whose work this emulator could not carry out reaches the modelled failure status
//!    and leaves NOTHING at that location: there is no object to find under the prefix.
//!
//! The rows differ along what the rule generalises over: which types the outputs are
//! (`String`, `Int`, `Boolean`, `Array`), whether a value is a literal, computed from a run
//! parameter, or read back out of what a task's command wrote, and whether the run completed
//! at all.

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call of this suite is signed for. `us-east-1` is the Region a bucket is
/// created in without a location constraint, so the setup names one Region only.
///
/// This module owns the harness that mounts this service BESIDE the object store that owns a
/// run's output location, so the items the suites reading a run's outputs reuse are
/// `pub(crate)`.
pub(crate) const REGION: &str = "us-east-1";

/// The bucket every run of this suite writes into.
pub(crate) const BUCKET: &str = "omics-run-outputs";

/// The prefix inside it the `outputUri` names, so the run's own prefix is nested under one.
pub(crate) const OUTPUT_PREFIX: &str = "runs/output";

/// The workflow name every definition below declares.
pub(crate) const WORKFLOW_NAME: &str = "emulated";

/// How long a poll keeps looking before it gives up: many times over the spans this
/// emulator's own lifecycle takes, so a loaded host has room while a fast one never waits.
pub(crate) const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long one look waits before looking again.
pub(crate) const POLL_PAUSE: Duration = Duration::from_millis(25);

/// One emulator with this service and the object store mounted on the SAME engine, exactly
/// as the assembled router mounts them.
pub(crate) struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    pub(crate) fn new() -> Self {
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

    /// The assembled router this emulator serves, for a call whose wire form the JSON
    /// [`Emulator::call`] cannot express: a request header, or a success whose body is a
    /// stored file's bytes rather than a document.
    pub(crate) fn router(&self) -> &MultiServiceRouter {
        &self.router
    }

    /// The object store's own client, built the way this service's own delivery builds it.
    pub(crate) fn s3(&self) -> ::aws_sdk_s3::Client {
        ::service_common::s3_client::s3_client(&self.callback(), REGION)
    }

    /// One restJson1 call against this service.
    pub(crate) async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> (u16, Value) {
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
pub(crate) fn definition_zip(document: &str) -> String {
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

/// One row: a definition, the parameters a run of it carries, and what the run must leave
/// behind at its output location.
struct Row {
    case: &'static str,
    document: String,
    parameters: Value,
    /// The terminal `RunStatus` the run must reach.
    /// Source: `smithy_query(query="shape",shape="RunStatus")` -> PENDING | STARTING |
    /// RUNNING | STOPPING | COMPLETED | DELETED | CANCELLED | FAILED.
    status: &'static str,
    /// The outputs document the run must leave, or `Value::Null` for a run that leaves none.
    outputs: Value,
}

fn rows() -> Vec<Row> {
    vec![
        // Outputs of four types, each computed: two from the run's own parameters, one from
        // a private declaration, and one a literal array.
        Row {
            case: "outputs computed from the run's parameters",
            document: format!(
                "version 1.1\n\n\
                 workflow {WORKFLOW_NAME} {{\n  \
                   input {{\n    String name\n    Int count\n  }}\n  \
                   Int doubled = count * 2\n  \
                   output {{\n    \
                     String greeting = \"hello ~{{name}}\"\n    \
                     Int total = doubled + 1\n    \
                     Boolean plenty = doubled > 10\n    \
                     Array[Int] steps = [1, doubled]\n  }}\n\
                 }}\n"
            ),
            parameters: json!({ "emulated.name": "ada", "emulated.count": 21 }),
            status: "COMPLETED",
            outputs: json!({
                "emulated.greeting": "hello ada",
                "emulated.total": 43,
                "emulated.plenty": true,
                "emulated.steps": [1, 42],
            }),
        },
        // An output read back out of what a TASK's command wrote, so the stored value is
        // what really ran and not what any request carried.
        Row {
            case: "an output read out of what a task's command wrote",
            document: format!(
                "version 1.1\n\n\
                 task emit {{\n  \
                   input {{\n    String word\n  }}\n  \
                   command <<<\n    echo ~{{word}}-done\n  >>>\n  \
                   output {{\n    String said = read_string(stdout())\n  }}\n\
                 }}\n\n\
                 workflow {WORKFLOW_NAME} {{\n  \
                   input {{\n    String word\n  }}\n  \
                   call emit {{ input: word = word }}\n  \
                   output {{\n    String said = emit.said\n  }}\n\
                 }}\n"
            ),
            parameters: json!({ "emulated.word": "spoken" }),
            status: "COMPLETED",
            outputs: json!({ "emulated.said": "spoken-done" }),
        },
        // A run whose work this emulator cannot carry out leaves nothing behind.
        Row {
            case: "a run whose work was not carried out",
            document: format!(
                "version 1.1\n\n\
                 workflow {WORKFLOW_NAME} {{\n  \
                   scatter (item in [1, 2]) {{\n    Int doubled = item * 2\n  }}\n\
                 }}\n"
            ),
            parameters: json!({}),
            status: "FAILED",
            outputs: Value::Null,
        },
    ]
}

#[tokio::test]
async fn a_completed_runs_outputs_are_objects_in_the_store_that_owns_its_output_location() {
    let emulator = Emulator::new();
    // The bucket is the CALLER's, created through Amazon S3's own API, so the run writes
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
            .expect("CreateWorkflow reports the workflow id")
            .to_string();

        let (status, started) = emulator
            .call(
                "POST",
                "/run",
                Some(&json!({
                    "workflowId": workflow_id,
                    "requestId": format!("run-{index}"),
                    "roleArn": "arn:aws:iam::000000000000:role/OmicsWorkflowRole",
                    "outputUri": format!("s3://{BUCKET}/{OUTPUT_PREFIX}"),
                    "parameters": row.parameters,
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
            .expect("StartRun reports the run id")
            .to_string();
        let run_output_uri = started
            .get("runOutputUri")
            .and_then(Value::as_str)
            .expect("StartRun reports where the run's outputs go")
            .to_string();
        assert_eq!(
            run_output_uri,
            format!("s3://{BUCKET}/{OUTPUT_PREFIX}/{run_id}"),
            "case {case:?}: the run's output location is its own prefix under the request's"
        );

        // Poll the CONDITION — the run's terminal status — rather than waiting a span.
        let deadline = Instant::now() + POLL_DEADLINE;
        let settled = loop {
            let (status, body) = emulator.call("GET", &format!("/run/{run_id}"), None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetRun, got {body:?}"
            );
            if body.get("status").and_then(Value::as_str) == Some(row.status) {
                break body;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the run to settle {} within {POLL_DEADLINE:?}, \
                 last read {body:?}",
                row.status
            );
            tokio::time::sleep(POLL_PAUSE).await;
        };
        assert_eq!(
            settled.get("runOutputUri").and_then(Value::as_str),
            Some(run_output_uri.as_str()),
            "case {case:?}: a read must report the same output location the start did"
        );

        // What Amazon S3 holds under that location, read through its OWN API.
        let key = format!("{OUTPUT_PREFIX}/{run_id}/outputs.json");
        let answered = emulator
            .s3()
            .get_object()
            .bucket(BUCKET)
            .key(&key)
            .send()
            .await;
        match row.outputs {
            Value::Null => {
                assert!(
                    answered.is_err(),
                    "case {case:?}: a run that did not complete must leave no object at \
                     {key}"
                );
            }
            expected => {
                let object = answered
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
                    document, expected,
                    "case {case:?}: expected the outputs document {expected:?} at {key}, \
                     got {document:?}"
                );
            }
        }
    }
}
