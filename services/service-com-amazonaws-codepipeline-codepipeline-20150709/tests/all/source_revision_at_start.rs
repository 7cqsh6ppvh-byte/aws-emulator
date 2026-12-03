// SPDX-License-Identifier: CC0-1.0

//! WHICH revision a pipeline execution runs, end to end over the wire each service speaks,
//! with CodePipeline, Amazon S3, CodeCommit, AWS Lambda and AWS Glue mounted on one engine.
//!
//! The rule under test: `SourceRevision` is "information about the version (or revision) of
//! a source artifact that initiated a pipeline execution", so an execution runs the revision
//! its source held when that execution STARTED — a revision pushed afterwards initiated a
//! LATER execution of the pipeline and is not this one's to deliver, and an execution whose
//! source held no revision when it started has none to source at all.
//!
//! The rows span what the rule generalises over: what started the execution (the pipeline's
//! own creation, a `StartPipelineExecution`, a start whose `sourceRevisions` override states
//! the revision itself), how many revisions land after the start, and whether the source
//! held a revision at that instant at all.
//!
//! The custom-job case the same rule decides end to end — a CodeCommit source feeding an
//! `Invoke`/`Lambda` deploy action whose function launches an AWS Glue job run — is driven
//! through this suite's harness by `tests/all/zz_probe_glue_launcher.rs`.

use std::io::Write as _;
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_codepipeline_codepipeline_20150709::state::ComAmazonawsCodepipelineCodepipeline20150709State;

/// The `X-Amz-Target` prefix OPERATIONS.md records for CodePipeline.
const PIPELINE_TARGET: &str = "CodePipeline_20150709";

/// The same, for CodeCommit (service shape `CodeCommit_20150413`).
const COMMIT_TARGET: &str = "CodeCommit_20150413";

/// The same, for AWS Glue (service shape `AWSGlue`).
const GLUE_TARGET: &str = "AWSGlue";

/// A `roleArn` satisfying `RoleArn`'s modelled pattern, for the pipeline, the function and
/// the Glue job. IAM is not mounted here, so no role lookup has an answer and the
/// declarations are accepted (only a definitive "no such role" refuses one).
pub(crate) const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/service-role/cp";

/// The module and attribute the deployment package below carries its handler as.
const HANDLER: &str = "lambda_function.lambda_handler";

/// The branch every pipeline here sources.
pub(crate) const BRANCH: &str = "main";

/// The one file every commit writes, delivered as its own object by the deploy stage.
pub(crate) const FILE: &str = "app.txt";

/// How long a wait for a condition the clock owes runs before it gives up.
///
/// Every step of an execution becomes due `state::execution::ACTION_STEP` after the one
/// before it, so this is a generous ceiling at which a test reports what it last saw rather
/// than a schedule anything is timed against.
pub(crate) const WAIT: Duration = Duration::from_secs(60);

/// How often a wait looks again.
pub(crate) const LOOK: Duration = Duration::from_millis(25);

/// How far a hold moves a step's due instant: well past anything a row does, so a step held
/// this way waits for the row to release it rather than for the clock.
const HELD_FOR: Duration = Duration::from_secs(3_600);

/// The `ActionExecutionStatus` values an action never leaves
/// (`InProgress | Abandoned | Succeeded | Failed`).
const TERMINAL: [&str; 3] = ["Succeeded", "Failed", "Abandoned"];

/// The handler the custom-job suite deploys is in `tests/all/zz_probe_glue_launcher.rs`,
/// which drives that case through this harness.
///
/// One emulator: the shared engine with CodePipeline, Amazon S3, CodeCommit, Lambda and Glue
/// on it, and the router that dispatches to all five — the execution plane reads its source
/// from CodeCommit, writes its artifacts to Amazon S3 and invokes its function through the
/// framework's in-process callback, and that function calls Glue and CodePipeline back
/// through the same emulator.
pub(crate) struct Emulator {
    router: MultiServiceRouter,
    /// The one engine every mounted service was built from, so a test can hold a step the
    /// clock owes where it is instead of racing it.
    engine: std::sync::Arc<engine::InMemoryEngine>,
}

impl Emulator {
    pub(crate) fn new() -> Self {
        let engine: std::sync::Arc<engine::InMemoryEngine> =
            std::sync::Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_codepipeline_codepipeline_20150709::EmulatedService::new(
                std::sync::Arc::clone(&engine),
            ),
        );
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ));
        router.register_service(
            service_com_amazonaws_codecommit_codecommit_20150413::EmulatedService::new(
                std::sync::Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(
                std::sync::Arc::clone(&engine),
            ),
        );
        router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ));
        Self { router, engine }
    }

    /// One awsJson1_1 call: the status and the parsed body.
    async fn json_rpc(
        &self,
        signing: &str,
        target_prefix: &str,
        operation: &str,
        body: &Value,
    ) -> (u16, Value) {
        let authorization = format!(
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/us-east-1/{signing}/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=0123456789abcdef"
        );
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{signing}.us-east-1.amazonaws.com/"))
            .header("host", format!("{signing}.us-east-1.amazonaws.com"))
            .header("authorization", authorization)
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("{target_prefix}.{operation}"))
            .body(bytes::Bytes::from(body.to_string()))
            .expect("a valid request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let body = response.into_body();
        let parsed = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One CodePipeline operation that must be served.
    pub(crate) async fn cp(&self, operation: &str, body: &Value) -> Value {
        let (status, answer) = self
            .json_rpc("codepipeline", PIPELINE_TARGET, operation, body)
            .await;
        assert_eq!(
            status, 200,
            "CodePipeline {operation}: expected HTTP 200, got {status} with {answer}"
        );
        answer
    }

    /// One CodeCommit operation that must be served.
    pub(crate) async fn cc(&self, operation: &str, body: &Value) -> Value {
        let (status, answer) = self
            .json_rpc("codecommit", COMMIT_TARGET, operation, body)
            .await;
        assert_eq!(
            status, 200,
            "CodeCommit {operation}: expected HTTP 200, got {status} with {answer}"
        );
        answer
    }

    /// One AWS Glue operation that must be served.
    pub(crate) async fn glue(&self, operation: &str, body: &Value) -> Value {
        let (status, answer) = self.json_rpc("glue", GLUE_TARGET, operation, body).await;
        assert_eq!(
            status, 200,
            "Glue {operation}: expected HTTP 200, got {status} with {answer}"
        );
        answer
    }

    /// One Lambda call: the service speaks restJson1, so each operation has its own method
    /// and URI.
    async fn lambda(&self, method: &str, uri: &str, body: &Value) -> (u16, Value) {
        let authorization = "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/us-east-1/lambda/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";
        let payload = if body.is_null() {
            bytes::Bytes::new()
        } else {
            bytes::Bytes::from(body.to_string())
        };
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://lambda.us-east-1.amazonaws.com{uri}"))
            .header("host", "lambda.us-east-1.amazonaws.com")
            .header("authorization", authorization)
            .header("content-type", "application/json")
            .body(payload)
            .expect("a valid request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let body = response.into_body();
        let parsed = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One Amazon S3 request, path style, the way the emulated service routes it.
    async fn s3(&self, method: &str, uri: &str, body: &[u8]) -> (u16, Vec<u8>) {
        let authorization = "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/us-east-1/s3/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://s3.us-east-1.amazonaws.com{uri}"))
            .header("host", "s3.us-east-1.amazonaws.com")
            .header("authorization", authorization)
            .body(bytes::Bytes::copy_from_slice(body))
            .expect("a valid request");
        let response = self.router.dispatch(request).await;
        let (parts, body) = response.into_parts();
        (parts.status.as_u16(), body.to_vec())
    }

    /// Create a bucket.
    pub(crate) async fn bucket(&self, name: &str) {
        let (status, body) = self.s3("PUT", &format!("/{name}"), b"").await;
        assert_eq!(
            status,
            200,
            "the bucket {name:?} must be created, got {status} with {}",
            String::from_utf8_lossy(&body)
        );
    }

    /// Write one object.
    pub(crate) async fn put_object(&self, bucket: &str, key: &str, body: &[u8]) {
        let (status, answered) = self.s3("PUT", &format!("/{bucket}/{key}"), body).await;
        assert_eq!(
            status,
            200,
            "the object {bucket}/{key} must be written, got {status} with {}",
            String::from_utf8_lossy(&answered)
        );
    }

    /// Read one object: its status and bytes.
    async fn object(&self, bucket: &str, key: &str) -> (u16, Vec<u8>) {
        self.s3("GET", &format!("/{bucket}/{key}"), b"").await
    }

    /// Commit `content` as [`FILE`] on [`BRANCH`] of `repository`, and answer the commit id.
    pub(crate) async fn commit(&self, repository: &str, content: &[u8], parent: Option<&str>) -> String {
        let mut body = json!({
            "repositoryName": repository,
            "branchName": BRANCH,
            "filePath": FILE,
            // `fileContent` is a blob, which awsJson1_1 carries base64-encoded.
            "fileContent": base64::engine::general_purpose::STANDARD.encode(content),
            "commitMessage": format!("write {} bytes", content.len()),
        });
        if let Some(parent) = parent {
            body["parentCommitId"] = json!(parent);
        }
        let answer = self.cc("PutFile", &body).await;
        answer["commitId"]
            .as_str()
            .unwrap_or_else(|| panic!("PutFile reports the commit it made, got {answer}"))
            .to_string()
    }

    /// Create a `python3.12` function running `source`, and wait until Lambda reports it
    /// `Active` — the state an invocation needs.
    pub(crate) async fn function(&self, name: &str, source: &str) {
        let (status, created) = self
            .lambda(
                "POST",
                "/2015-03-31/functions",
                &json!({
                    "FunctionName": name,
                    "Role": ROLE_ARN,
                    "Runtime": "python3.12",
                    "Handler": HANDLER,
                    "Timeout": 30,
                    // The deployment package is a blob, carried base64-encoded.
                    "Code": {
                        "ZipFile": base64::engine::general_purpose::STANDARD
                            .encode(package(source)),
                    },
                }),
            )
            .await;
        assert_eq!(
            status, 201,
            "CreateFunction {name:?} must succeed, got {status} with {created}"
        );
        let uri = format!("/2015-03-31/functions/{name}/configuration");
        let deadline = Instant::now() + WAIT;
        loop {
            let (status, configuration) = self.lambda("GET", &uri, &Value::Null).await;
            assert_eq!(
                status, 200,
                "GetFunctionConfiguration {name:?} must succeed, got {configuration}"
            );
            if configuration["State"] == json!("Active") {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the function {name:?} never became Active, last {configuration}"
            );
            tokio::time::sleep(LOOK).await;
        }
    }

    /// Move every step the execution `execution` still owes to `at`, so a row decides when
    /// its source action runs instead of racing the clock for it.
    fn hold_steps_of(&self, case: &str, execution: &str, at: SystemTime) {
        let state = self
            .engine
            .state::<ComAmazonawsCodepipelineCodepipeline20150709State>();
        let mut store = state.lock();
        let record = store
            .executions
            .get_mut(execution)
            .unwrap_or_else(|| panic!("case {case:?}: the store must hold {execution}"));
        for stage in &mut record.stages {
            stage.entry_due = stage.entry_due.map(|_| at);
            for action in &mut stage.actions {
                if action.status.is_none() {
                    action.due = Some(at);
                }
            }
        }
    }
}

/// A .zip deployment package holding `source` as `lambda_function.py`, written in memory the
/// way a caller uploads one.
fn package(source: &str) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("lambda_function.py", options)
            .expect("the entry starts");
        writer
            .write_all(source.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// A declaration: a CodeCommit source action on [`BRANCH`] of `repository`, feeding the
/// `deploy` stage the caller states.
pub(crate) fn declaration(pipeline: &str, repository: &str, bucket: &str, deploy: Value) -> Value {
    json!({"pipeline": {
        "name": pipeline,
        "roleArn": ROLE_ARN,
        "pipelineType": "V2",
        "artifactStore": {"type": "S3", "location": bucket},
        "stages": [
            {
                "name": "Source",
                "actions": [{
                    "name": "Src",
                    "actionTypeId": {
                        "category": "Source", "owner": "AWS",
                        "provider": "CodeCommit", "version": "1",
                    },
                    "configuration": {
                        "RepositoryName": repository,
                        "BranchName": BRANCH,
                        "PollForSourceChanges": "false",
                    },
                    "outputArtifacts": [{"name": "src"}],
                }],
            },
            deploy,
        ],
    }})
}

/// A deploy stage that EXTRACTS the source artifact into `bucket`, so the revision's own
/// file is delivered as its own object and what was delivered says which revision ran.
fn extracting_deploy(bucket: &str) -> Value {
    json!({
        "name": "Deploy",
        "actions": [{
            "name": "Dep",
            "actionTypeId": {
                "category": "Deploy", "owner": "AWS", "provider": "S3", "version": "1"
            },
            "configuration": {"BucketName": bucket, "Extract": "true"},
            "inputArtifacts": [{"name": "src"}],
        }],
    })
}

/// Every execution summary `ListPipelineExecutions` reports for `pipeline`.
async fn summaries(emulator: &Emulator, pipeline: &str) -> Vec<Value> {
    let listed = emulator
        .cp("ListPipelineExecutions", &json!({"pipelineName": pipeline}))
        .await;
    listed["pipelineExecutionSummaries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The id of the execution the pipeline's own CREATION started, waited for: creating a
/// pipeline runs it once, and that run carries the `CreatePipeline` trigger type.
async fn creation_run(emulator: &Emulator, case: &str, pipeline: &str) -> String {
    let deadline = Instant::now() + WAIT;
    loop {
        let found = summaries(emulator, pipeline)
            .await
            .into_iter()
            .find(|summary| summary["trigger"]["triggerType"] == json!("CreatePipeline"))
            .and_then(|summary| summary["pipelineExecutionId"].as_str().map(str::to_string));
        if let Some(id) = found {
            return id;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the creation of {pipeline} never reported a run of its own"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The action execution `ListActionExecutions` reports for `action` of `execution`, waited
/// for until its status is terminal.
pub(crate) async fn terminal_action(
    emulator: &Emulator,
    case: &str,
    pipeline: &str,
    execution: &str,
    action: &str,
) -> Value {
    let deadline = Instant::now() + WAIT;
    let mut last = Value::Null;
    loop {
        let listed = emulator
            .cp(
                "ListActionExecutions",
                &json!({
                    "pipelineName": pipeline,
                    "filter": {"pipelineExecutionId": execution},
                }),
            )
            .await;
        let detail = listed["actionExecutionDetails"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|detail| detail["actionName"] == json!(action))
            .cloned();
        if let Some(detail) = detail {
            last = detail.clone();
            let status = detail["status"].as_str().unwrap_or_default();
            if TERMINAL.contains(&status) {
                return detail;
            }
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the {action} action of {execution} never settled, last {last}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The `sourceRevisions` revision id `ListPipelineExecutions` reports for `execution`.
async fn reported_revision(emulator: &Emulator, pipeline: &str, execution: &str) -> Option<String> {
    summaries(emulator, pipeline)
        .await
        .into_iter()
        .find(|summary| summary["pipelineExecutionId"] == json!(execution))
        .and_then(|summary| {
            summary["sourceRevisions"][0]["revisionId"]
                .as_str()
                .map(str::to_string)
        })
}

/// How the execution under test was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Started {
    /// By the pipeline's own creation, before the second commit was pushed.
    TheCreation,
    /// By a `StartPipelineExecution` made after the second commit was pushed.
    AStart,
    /// By a `StartPipelineExecution` whose `sourceRevisions` override states the FIRST
    /// commit, while the branch's tip is the second.
    AStartOverridingTheRevision,
}

/// RULE: an execution runs the revision its source held when it STARTED — the revision that
/// initiated it — so a commit pushed afterwards is not delivered by it, and a start that
/// states the revision itself runs the stated one.
///
/// The rows differ along what started the execution and along which revision that leaves it
/// running: the earlier commit for a run that started before the later one existed, the
/// later commit for a start made once it did, and the stated commit for a start that pinned
/// it.
#[tokio::test]
async fn an_execution_runs_the_revision_its_source_held_when_it_started() {
    // (case, how the execution started, which commit it must deliver)
    let rows: Vec<(&str, Started, &str)> = vec![
        (
            "the run the creation started, with a newer commit pushed after it",
            Started::TheCreation,
            "first",
        ),
        (
            "a start made after the newer commit",
            Started::AStart,
            "second",
        ),
        (
            "a start whose COMMIT_ID override states the earlier commit",
            Started::AStartOverridingTheRevision,
            "first",
        ),
    ];

    for (row, (case, started, expected)) in rows.into_iter().enumerate() {
        let emulator = Emulator::new();
        let pipeline = format!("revision-at-start-{row}");
        let repository = format!("revision-repo-{row}");
        let artifacts = format!("revision-artifacts-{row}");
        let delivered = format!("revision-delivered-{row}");
        emulator.bucket(&artifacts).await;
        emulator.bucket(&delivered).await;
        emulator
            .cc("CreateRepository", &json!({"repositoryName": repository}))
            .await;

        // The revision the branch holds BEFORE the pipeline exists, and the one pushed
        // after it: two commits whose files differ, so what the deploy delivers says which
        // of them ran.
        let first = emulator.commit(&repository, b"first", None).await;
        emulator
            .cp(
                "CreatePipeline",
                &declaration(
                    &pipeline,
                    &repository,
                    &artifacts,
                    extracting_deploy(&delivered),
                ),
            )
            .await;
        let created = creation_run(&emulator, case, &pipeline).await;
        // The run the creation owes is held at its first step until the second commit
        // exists, so every row faces the same ordering however fast the host runs: the
        // commit is pushed while that run has not read its source yet.
        emulator.hold_steps_of(case, &created, SystemTime::now() + HELD_FOR);
        let second = emulator
            .commit(&repository, b"second", Some(&first))
            .await;
        emulator.hold_steps_of(case, &created, SystemTime::now());

        let (execution, expected_commit) = match started {
            Started::TheCreation => (created.clone(), first.clone()),
            Started::AStart => {
                let answer = emulator
                    .cp("StartPipelineExecution", &json!({"name": pipeline}))
                    .await;
                let id = answer["pipelineExecutionId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: the start reports an id"))
                    .to_string();
                (id, second.clone())
            }
            Started::AStartOverridingTheRevision => {
                let answer = emulator
                    .cp(
                        "StartPipelineExecution",
                        &json!({
                            "name": pipeline,
                            "sourceRevisions": [{
                                "actionName": "Src",
                                // `SourceRevisionType` `COMMIT_ID`: the value is the commit
                                // the action is to source.
                                "revisionType": "COMMIT_ID",
                                "revisionValue": first,
                            }],
                        }),
                    )
                    .await;
                let id = answer["pipelineExecutionId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: the start reports an id"))
                    .to_string();
                (id, first.clone())
            }
        };
        assert_eq!(
            expected_commit,
            if expected == "first" {
                first.clone()
            } else {
                second.clone()
            },
            "case {case:?}: the row states which commit it expects"
        );

        // The revision the source action really ran: the provider reports the commit as the
        // external execution of that action.
        let source = terminal_action(&emulator, case, &pipeline, &execution, "Src").await;
        assert_eq!(
            source["status"],
            json!("Succeeded"),
            "case {case:?}: the source action must succeed, got {source}"
        );
        assert_eq!(
            source["output"]["executionResult"]["externalExecutionId"],
            json!(expected_commit),
            "case {case:?}: expected the action to report the commit {expected_commit}, got \
             {source}"
        );
        assert_eq!(
            reported_revision(&emulator, &pipeline, &execution).await,
            Some(expected_commit.clone()),
            "case {case:?}: expected the execution to report the revision it ran"
        );

        // And the files it delivered are that revision's: the deploy extracts the source
        // artifact, so the object carries the bytes the commit wrote.
        let deploy = terminal_action(&emulator, case, &pipeline, &execution, "Dep").await;
        assert_eq!(
            deploy["status"],
            json!("Succeeded"),
            "case {case:?}: the deploy action must succeed, got {deploy}"
        );
        let (status, bytes) = emulator.object(&delivered, FILE).await;
        assert_eq!(
            (status, String::from_utf8_lossy(&bytes).to_string()),
            (200, expected.to_string()),
            "case {case:?}: expected the {expected} revision's file to be delivered"
        );
    }
}

/// RULE, the other half: an execution whose source held NO revision when it started has none
/// to source — a commit pushed afterwards initiated a later execution, so this one fails its
/// source action and delivers nothing, while the execution started once the revision existed
/// runs it.
///
/// The rows differ along what the branch holds by the time the action runs: nothing at all,
/// and the commit pushed after the execution started.
#[tokio::test]
async fn an_execution_whose_source_held_no_revision_at_its_start_sources_none() {
    let emulator = Emulator::new();
    let pipeline = "no-revision-at-start";
    let repository = "no-revision-repo";
    let artifacts = "no-revision-artifacts";
    let delivered = "no-revision-delivered";
    emulator.bucket(artifacts).await;
    emulator.bucket(delivered).await;
    // The repository is created EMPTY, so it holds no branch at all.
    emulator
        .cc("CreateRepository", &json!({"repositoryName": repository}))
        .await;
    emulator
        .cp(
            "CreatePipeline",
            &declaration(pipeline, repository, artifacts, extracting_deploy(delivered)),
        )
        .await;

    // Row one: the branch is never seeded, so the run the creation owes reports the
    // provider's own statement that the branch is not there.
    let case = "the branch holds nothing at all";
    let created = creation_run(&emulator, case, pipeline).await;
    let source = terminal_action(&emulator, case, pipeline, &created, "Src").await;
    assert_eq!(
        source["status"],
        json!("Failed"),
        "case {case:?}: a source that holds no branch cannot be sourced, got {source}"
    );
    let summary = source["output"]["executionResult"]["externalExecutionSummary"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        summary.contains(BRANCH) && summary.contains(repository),
        "case {case:?}: expected the provider's statement about the branch, got {summary:?}"
    );

    // Row two: a start made while the branch still holds nothing, seeded before its source
    // action runs. The boundary is CLOSED first, so the execution waits outside the stage
    // until this row opens it — the commit lands while the execution has not read its
    // source, whatever the host's speed.
    let case = "the branch is seeded after the execution started";
    emulator
        .cp(
            "DisableStageTransition",
            &json!({
                "pipelineName": pipeline,
                "stageName": "Source",
                "transitionType": "Inbound",
                "reason": "holding the execution outside the stage for this case",
            }),
        )
        .await;
    let waiting = emulator
        .cp("StartPipelineExecution", &json!({"name": pipeline}))
        .await["pipelineExecutionId"]
        .as_str()
        .expect("the start reports an execution id")
        .to_string();
    let commit = emulator.commit(repository, b"seeded", None).await;
    emulator
        .cp(
            "EnableStageTransition",
            &json!({
                "pipelineName": pipeline,
                "stageName": "Source",
                "transitionType": "Inbound",
            }),
        )
        .await;
    let source = terminal_action(&emulator, case, pipeline, &waiting, "Src").await;
    assert_eq!(
        source["status"],
        json!("Failed"),
        "case {case:?}: a revision pushed after the execution started is not its own, got \
         {source}"
    );
    assert_ne!(
        source["output"]["executionResult"]["externalExecutionId"],
        json!(commit),
        "case {case:?}: the execution must not report a revision that did not exist when it \
         started, got {source}"
    );
    assert_eq!(
        reported_revision(&emulator, pipeline, &waiting).await,
        None,
        "case {case:?}: an execution with no revision reports none"
    );
    let (status, _) = emulator.object(delivered, FILE).await;
    assert_eq!(
        status, 404,
        "case {case:?}: an execution with no revision to source delivers nothing"
    );

    // ... and the start made once the revision existed runs it, so the commit is delivered
    // by the execution it initiated.
    let case = "a start made once the revision existed";
    let running = emulator
        .cp("StartPipelineExecution", &json!({"name": pipeline}))
        .await["pipelineExecutionId"]
        .as_str()
        .expect("the start reports an execution id")
        .to_string();
    let source = terminal_action(&emulator, case, pipeline, &running, "Src").await;
    assert_eq!(
        (
            source["status"].clone(),
            source["output"]["executionResult"]["externalExecutionId"].clone()
        ),
        (json!("Succeeded"), json!(commit)),
        "case {case:?}: expected the execution to run the commit that initiated it, got \
         {source}"
    );
    let deploy = terminal_action(&emulator, case, pipeline, &running, "Dep").await;
    assert_eq!(
        deploy["status"],
        json!("Succeeded"),
        "case {case:?}: the deploy action must succeed, got {deploy}"
    );
    let (status, bytes) = emulator.object(delivered, FILE).await;
    assert_eq!(
        (status, String::from_utf8_lossy(&bytes).to_string()),
        (200, "seeded".to_string()),
        "case {case:?}: expected the seeded revision's file to be delivered"
    );
}
