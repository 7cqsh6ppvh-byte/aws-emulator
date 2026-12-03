// SPDX-License-Identifier: CC0-1.0

//! A probe of the revision a pipeline execution runs, on the assembled services the
//! CodeCommit -> CodePipeline -> Lambda -> AWS Glue launcher topology is built from.
//!
//! The rule under test: `SourceRevision` is "information about the version (or revision) of
//! a source artifact that initiated a pipeline execution", so an execution runs the revision
//! its source held when it STARTED. A commit pushed afterwards initiated a LATER execution
//! and is not this one's to deliver — which is what keeps one change to one run of the work
//! each of the pipeline's actions performs, the Glue job run a custom-job deploy action
//! launches included (that whole topology is driven in
//! `services/service-com-amazonaws-codepipeline-codepipeline-20150709/tests/all/
//! source_revision_at_start.rs`, where the deployment package a function needs can be
//! archived).
//!
//! Three crates have to agree for the rule to hold — CodePipeline runs the execution,
//! CodeCommit holds the revisions and Amazon S3 holds the artifacts — so the rows are driven
//! over one router with all three mounted, each over the wire its own model declares
//! (CodePipeline and CodeCommit awsJson1_1, Amazon S3 REST).

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// CodePipeline's `X-Amz-Target` prefix, from that service's own model (service shape
/// `CodePipeline_20150709`).
const PIPELINE_TARGET: &str = "CodePipeline_20150709";

/// CodeCommit's, from its own model (service shape `CodeCommit_20150413`).
const COMMIT_TARGET: &str = "CodeCommit_20150413";

/// A `roleArn` inside `RoleArn`'s modelled pattern. IAM is not mounted here, so no role
/// lookup has an answer and the declaration is accepted.
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/service-role/cp";

/// The branch the pipeline sources.
const BRANCH: &str = "main";

/// The one file each commit writes, which the deploy stage delivers as its own object.
const FILE: &str = "app.txt";

/// How long a wait for a condition the clock owes runs before it gives up: a generous
/// ceiling, not a schedule.
const WAIT: Duration = Duration::from_secs(60);

/// How often a wait looks again.
const LOOK: Duration = Duration::from_millis(25);

/// The three services this topology's control path is made of, on ONE engine, as
/// `router/src/lib.rs` mounts them.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_codepipeline_codepipeline_20150709::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_codecommit_codecommit_20150413::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// One awsJson1_1 call that must be served.
async fn json_rpc(
    router: &MultiServiceRouter,
    signing: &str,
    target_prefix: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing}.{REGION}.amazonaws.com/"))
        .header("host", format!("{signing}.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing}/aws4_request, \
                 SignedHeaders=host, Signature=abc"
            ),
        )
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let body = response.into_body();
    let parsed: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "{signing} {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// One CodePipeline operation that must be served.
async fn pipeline(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    json_rpc(router, "codepipeline", PIPELINE_TARGET, operation, body).await
}

/// One CodeCommit operation that must be served.
async fn commit_api(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    json_rpc(router, "codecommit", COMMIT_TARGET, operation, body).await
}

/// One Amazon S3 request, path style, the way the emulated service routes it.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str) -> (u16, Vec<u8>) {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://s3.{REGION}.amazonaws.com{path}"))
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/s3/aws4_request, \
                 SignedHeaders=host, Signature=abc"
            ),
        )
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let (parts, body) = response.into_parts();
    (parts.status.as_u16(), body.to_vec())
}

/// Create a bucket.
async fn bucket(router: &MultiServiceRouter, name: &str) {
    let (status, body) = s3(router, "PUT", &format!("/{name}")).await;
    assert_eq!(
        status,
        200,
        "the bucket {name:?} must be created, got {status} with {}",
        String::from_utf8_lossy(&body)
    );
}

/// Commit `content` as [`FILE`] on [`BRANCH`] of `repository`, and answer the commit id.
async fn commit(
    router: &MultiServiceRouter,
    repository: &str,
    content: &[u8],
    parent: Option<&str>,
) -> String {
    let mut body = json!({
        "repositoryName": repository,
        "branchName": BRANCH,
        "filePath": FILE,
        // `fileContent` is a blob, which awsJson1_1 carries base64-encoded.
        "fileContent": ::aws_smithy_types::base64::encode(content),
        "commitMessage": "write the file",
    });
    if let Some(parent) = parent {
        body["parentCommitId"] = json!(parent);
    }
    let answered = commit_api(router, "PutFile", &body).await;
    answered["commitId"]
        .as_str()
        .unwrap_or_else(|| panic!("PutFile reports the commit it made, got {answered}"))
        .to_string()
}

/// The declaration: a CodeCommit source action feeding a deploy action that EXTRACTS the
/// artifact into `delivered`, so the object delivered says which revision ran.
fn declaration(name: &str, repository: &str, artifacts: &str, delivered: &str) -> Value {
    json!({"pipeline": {
        "name": name,
        "roleArn": ROLE_ARN,
        "pipelineType": "V2",
        "artifactStore": {"type": "S3", "location": artifacts},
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
            {
                "name": "Deploy",
                "actions": [{
                    "name": "Dep",
                    "actionTypeId": {
                        "category": "Deploy", "owner": "AWS", "provider": "S3", "version": "1",
                    },
                    "configuration": {"BucketName": delivered, "Extract": "true"},
                    "inputArtifacts": [{"name": "src"}],
                }],
            },
        ],
    }})
}

/// The id of the run the pipeline's own creation owes, waited for: creating a pipeline runs
/// it once, under the `CreatePipeline` trigger type.
async fn creation_run(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let deadline = Instant::now() + WAIT;
    loop {
        let listed = pipeline(router, "ListPipelineExecutions", &json!({"pipelineName": name})).await;
        let found = listed["pipelineExecutionSummaries"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|summary| summary["trigger"]["triggerType"] == json!("CreatePipeline"))
            .and_then(|summary| summary["pipelineExecutionId"].as_str().map(str::to_string));
        if let Some(id) = found {
            return id;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the creation of {name} never reported a run of its own"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The action execution reported for `action` of `execution`, waited for until its status is
/// terminal (`ActionExecutionStatus` = `InProgress | Abandoned | Succeeded | Failed`).
async fn terminal_action(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    execution: &str,
    action: &str,
) -> Value {
    let deadline = Instant::now() + WAIT;
    let mut last = Value::Null;
    loop {
        let listed = pipeline(
            router,
            "ListActionExecutions",
            &json!({
                "pipelineName": name,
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
            if matches!(status, "Succeeded" | "Failed" | "Abandoned") {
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

/// RULE: on the assembled services, each execution of a pipeline delivers the revision its
/// source held when that execution started — the run the creation owes delivers the commit
/// that was there when the pipeline was created, a start made after a newer commit delivers
/// that newer one, and an execution whose source held nothing at its start delivers nothing
/// at all.
#[tokio::test]
async fn each_execution_delivers_the_revision_its_source_held_when_it_started() {
    let router = router();
    let name = "assembled-revision-at-start";
    let repository = "assembled-revision-repo";
    let artifacts = "assembled-revision-artifacts";
    let delivered = "assembled-revision-delivered";
    bucket(&router, artifacts).await;
    bucket(&router, delivered).await;
    commit_api(
        &router,
        "CreateRepository",
        &json!({"repositoryName": repository}),
    )
    .await;

    // Case one: the branch holds NOTHING when the pipeline is created, so the run that
    // creation owes has no revision to source and delivers nothing.
    let case = "the run the creation owes, with nothing on the branch";
    pipeline(
        &router,
        "CreatePipeline",
        &declaration(name, repository, artifacts, delivered),
    )
    .await;
    let created = creation_run(&router, case, name).await;
    let source = terminal_action(&router, case, name, &created, "Src").await;
    assert_eq!(
        source["status"],
        json!("Failed"),
        "case {case:?}: an execution whose source held no revision sources none, got {source}"
    );
    let (status, _) = s3(&router, "GET", &format!("/{delivered}/{FILE}")).await;
    assert_eq!(
        status, 404,
        "case {case:?}: an execution with no revision to source delivers nothing"
    );

    // Case two: a start made once the branch holds a commit runs that commit...
    let case = "a start made once the branch holds a commit";
    let first = commit(&router, repository, b"first", None).await;
    let running = pipeline(&router, "StartPipelineExecution", &json!({"name": name})).await
        ["pipelineExecutionId"]
        .as_str()
        .expect("the start reports an execution id")
        .to_string();
    let source = terminal_action(&router, case, name, &running, "Src").await;
    assert_eq!(
        (
            source["status"].clone(),
            source["output"]["executionResult"]["externalExecutionId"].clone(),
        ),
        (json!("Succeeded"), json!(first)),
        "case {case:?}: expected the execution to run the commit that initiated it, got {source}"
    );
    let deploy = terminal_action(&router, case, name, &running, "Dep").await;
    assert_eq!(
        deploy["status"],
        json!("Succeeded"),
        "case {case:?}: the deploy action must succeed, got {deploy}"
    );
    let (status, bytes) = s3(&router, "GET", &format!("/{delivered}/{FILE}")).await;
    assert_eq!(
        (status, String::from_utf8_lossy(&bytes).to_string()),
        (200, "first".to_string()),
        "case {case:?}: expected that revision's file to be delivered"
    );

    // ... and case three: a commit pushed after that execution finished is delivered by the
    // execution IT initiates, not by the one before it.
    let case = "a start made after a second commit";
    let second = commit(&router, repository, b"second", Some(&first)).await;
    let later = pipeline(&router, "StartPipelineExecution", &json!({"name": name})).await
        ["pipelineExecutionId"]
        .as_str()
        .expect("the start reports an execution id")
        .to_string();
    let source = terminal_action(&router, case, name, &later, "Src").await;
    assert_eq!(
        (
            source["status"].clone(),
            source["output"]["executionResult"]["externalExecutionId"].clone(),
        ),
        (json!("Succeeded"), json!(second)),
        "case {case:?}: expected the newer commit to be the newer execution's revision, got \
         {source}"
    );
    let deploy = terminal_action(&router, case, name, &later, "Dep").await;
    assert_eq!(
        deploy["status"],
        json!("Succeeded"),
        "case {case:?}: the deploy action must succeed, got {deploy}"
    );
    let (status, bytes) = s3(&router, "GET", &format!("/{delivered}/{FILE}")).await;
    assert_eq!(
        (status, String::from_utf8_lossy(&bytes).to_string()),
        (200, "second".to_string()),
        "case {case:?}: expected the newer revision's file to be delivered"
    );
    // The earlier execution kept the revision it ran: a later commit did not rewrite it.
    let earlier = terminal_action(&router, case, name, &running, "Src").await;
    assert_eq!(
        earlier["output"]["executionResult"]["externalExecutionId"],
        json!(first),
        "case {case:?}: the earlier execution still reports the revision it ran, got {earlier}"
    );
}
