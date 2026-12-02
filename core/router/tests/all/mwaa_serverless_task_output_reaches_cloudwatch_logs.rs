// SPDX-License-Identifier: CC0-1.0

//! What a workflow run's TASKS write, and where a client reads it: the CloudWatch Logs log
//! group the workflow's `LoggingConfiguration` names.
//!
//! Cross-service, over the assembled emulator: MWAA Serverless runs the workflow, Amazon S3
//! serves the definition the version snapshots, and CloudWatch Logs holds the groups,
//! streams and events — read back through CloudWatch Logs' OWN `CreateLogGroup`,
//! `DescribeLogStreams` and `GetLogEvents`, the way a client reads a run's output.
//!
//! Three rules, each over a TABLE of inputs rather than one request:
//!
//! 1. A task instance's execution delivers what its DECLARED PROGRAM WROTE to the stream
//!    that instance reports as `LogStream` ("The CloudWatch log stream name for this task
//!    instance execution": `smithy_query(query="shape", shape="GetTaskInstanceResponse",
//!    model_path="services/service-com-amazonaws-mwaaserverless-amazonmwaaserverless/smithy-model/com-amazonaws-mwaaserverless-amazonmwaaserverless.json")`),
//!    inside the group `LoggingConfiguration.LogGroupName` names — "The name of the
//!    CloudWatch log group where workflow execution logs are stored", with logs
//!    "automatically exported to your specified CloudWatch log group" capturing
//!    "task-level information" (`smithy_query(query="doc",
//!    shape="LoggingConfiguration")`). The rows differ along the FORM of the program (one
//!    command, several lines, a command list, a sequence of words, a program that writes
//!    nothing), along the graph it sits in (one task, two levels), along the OUTCOME of the
//!    program (a status of success and one of failure) and along the form of the group name.
//! 2. The destination is the one the version a run EXECUTES configured: after
//!    `UpdateWorkflow` repoints the configuration, a run started afterwards writes its task
//!    output to the new group and the replaced group takes none of it.
//! 3. A `LogGroupName` CloudWatch Logs itself will not hold is refused by the operations
//!    that accept the configuration (`CreateWorkflow`, `UpdateWorkflow`) with the modelled
//!    `ValidationException` at HTTP 400 and the service's own fixed sentence, while the
//!    neighbour inside the grammar is accepted by both services. Every row is put to
//!    CloudWatch Logs' own `CreateLogGroup` as well, so the two services admit the same
//!    names.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The regional endpoint every request here is signed for.
const REGION: &str = "us-west-2";

/// The bucket every definition below is staged in.
const BUCKET: &str = "mwaa-serverless-task-output";

/// An IAM role ARN of this account, as the modelled `RoleARN` writes one.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/mwaa-serverless-exec";

/// The `X-Amz-Target` prefix of the CloudWatch Logs service (awsJson1.1).
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// The `WorkflowRunStatus` values a run has finished in and never leaves
/// (`smithy_query(query="shape", shape="WorkflowRunStatus")`).
const TERMINAL_RUN_STATES: &[&str] = &["SUCCESS", "FAILED", "TIMEOUT", "STOPPED"];

/// How long one poll of a run waits before asking again, and how many times. The budget is
/// deliberately generous: it bounds a CONDITION that has to hold — the run reporting a
/// status it never leaves — and not how fast the host runs, and each wait returns as soon as
/// that status is reported.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const POLLS: usize = 1_200;

/// The sentence this service refuses a logging configuration it cannot use with. Written out
/// here because the refusal's wording is the requirement under test.
const INVALID_LOGGING_CONFIGURATION: &str = "Invalid logGroupName or KmsKeyId";

/// MWAA Serverless, Amazon S3 (a definition is an object a version snapshots) and CloudWatch
/// Logs (where a run's output is exported) on ONE shared engine, exactly as
/// `core/router/src/lib.rs` mounts every service.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_mwaaserverless_amazonmwaaserverless::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20240101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=00"
    )
}

/// One path-style request to the emulator's Amazon S3 front door.
async fn s3(router: &MultiServiceRouter, path: &str, body: &[u8]) -> u16 {
    let request = http::Request::builder()
        .method("PUT")
        .uri(format!("https://s3.{REGION}.amazonaws.com{path}"))
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("a well-formed request");
    router.dispatch(request).await.status().as_u16()
}

/// Create [`BUCKET`], naming its location constraint.
async fn create_bucket(router: &MultiServiceRouter) {
    let status = s3(
        router,
        &format!("/{BUCKET}"),
        format!(
            "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             <LocationConstraint>{REGION}</LocationConstraint>\
             </CreateBucketConfiguration>"
        )
        .as_bytes(),
    )
    .await;
    assert_eq!(status, 200, "setup: the bucket must be created, got {status}");
}

/// Store `content` at `key` in [`BUCKET`].
async fn stage(router: &MultiServiceRouter, key: &str, content: &str) {
    let status = s3(router, &format!("/{BUCKET}/{key}"), content.as_bytes()).await;
    assert_eq!(
        status, 200,
        "setup {key:?}: the definition must be stored, got {status}"
    );
}

/// Call one MWAA Serverless operation over its `awsJson1_0` wire.
async fn call(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let payload = serde_json::to_vec(&body).expect("serialize the request body");
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("airflow-serverless.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonMWAAServerless.{operation}"))
        .header("authorization", authorization("airflow-serverless"))
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Call one CloudWatch Logs operation over its `awsJson1_1` wire.
async fn logs(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("logs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{LOGS_TARGET_PREFIX}.{operation}"))
        .header("authorization", authorization("logs"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The messages of one stream, oldest first, as a client reading that stream sees them.
async fn stream_messages(
    router: &MultiServiceRouter,
    log_group: &str,
    log_stream: &str,
) -> Vec<String> {
    let (status, read) = logs(
        router,
        "GetLogEvents",
        json!({
            "logGroupName": log_group,
            "logStreamName": log_stream,
            "startFromHead": true,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "GetLogEvents({log_group:?}, {log_stream:?}) must succeed, got {status} {read:?}"
    );
    read["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["message"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Every message every stream of `log_group` holds, which is what a reader scanning the
/// whole group sees.
async fn group_messages(router: &MultiServiceRouter, log_group: &str) -> Vec<String> {
    let (status, described) = logs(
        router,
        "DescribeLogStreams",
        json!({"logGroupName": log_group}),
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeLogStreams({log_group:?}) must succeed, got {status} {described:?}"
    );
    let streams: Vec<String> = described["logStreams"]
        .as_array()
        .map(|streams| {
            streams
                .iter()
                .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut messages = Vec::new();
    for stream in streams {
        messages.extend(stream_messages(router, log_group, &stream).await);
    }
    messages
}

/// Create one workflow whose definition is the object `key`, configuring `log_group`, and
/// answer its ARN.
async fn create_workflow(
    router: &MultiServiceRouter,
    name: &str,
    key: &str,
    log_group: &str,
) -> String {
    let (status, created) = call(
        router,
        "CreateWorkflow",
        json!({
            "Name": name,
            "DefinitionS3Location": {"Bucket": BUCKET, "ObjectKey": key},
            "RoleArn": ROLE_ARN,
            "LoggingConfiguration": {"LogGroupName": log_group},
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup {name:?}: expected CreateWorkflow to succeed, got {status} {created:?}"
    );
    created["WorkflowArn"]
        .as_str()
        .expect("a created workflow has an ARN")
        .to_string()
}

/// Start one run of `arn` and answer its `RunId`.
async fn start_run(router: &MultiServiceRouter, arn: &str, case: &str) -> String {
    let (status, started) = call(router, "StartWorkflowRun", json!({"WorkflowArn": arn})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected StartWorkflowRun to succeed, got {status} {started:?}"
    );
    started["RunId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a started run has a RunId"))
        .to_string()
}

/// Poll `GetWorkflowRun` until the run reports a status it never leaves, and answer that
/// whole answer. The loop waits for the CONDITION, so it returns as soon as the run has
/// settled.
async fn settled_run(router: &MultiServiceRouter, arn: &str, run_id: &str, case: &str) -> Value {
    let mut last = Value::Null;
    for _ in 0..POLLS {
        let (status, report) = call(
            router,
            "GetWorkflowRun",
            json!({"WorkflowArn": arn, "RunId": run_id}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetWorkflowRun to succeed, got {status} {report:?}"
        );
        let state = report["RunDetail"]["RunState"].as_str().unwrap_or_default();
        if TERMINAL_RUN_STATES.contains(&state) {
            return report;
        }
        last = report;
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the run never settled; last answer {last:?}")
}

/// Which stream each DECLARED task of a settled run wrote to, keyed by the `TaskId` the
/// instance names: read through `GetTaskInstance`, the only reader that reports `TaskId` and
/// `LogStream` together.
async fn streams_by_task(
    router: &MultiServiceRouter,
    arn: &str,
    run_id: &str,
    report: &Value,
    case: &str,
) -> BTreeMap<String, String> {
    let instances: Vec<String> = report["RunDetail"]["TaskInstances"]
        .as_array()
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut by_task = BTreeMap::new();
    for id in instances {
        let (status, read) = call(
            router,
            "GetTaskInstance",
            json!({"WorkflowArn": arn, "RunId": run_id, "TaskInstanceId": id}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: an instance the run reports must be readable, got {status} {read:?}"
        );
        let task_id = read["TaskId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: instance {id:?} must name the task it executes, got {read:?}")
            })
            .to_string();
        let stream = read["LogStream"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: an instance that executed names the stream its attempt \
                     wrote to, got {read:?}"
                )
            })
            .to_string();
        by_task.insert(task_id, stream);
    }
    by_task
}

/// One row of the delivery table: a definition, and what each of its tasks must be seen to
/// have written.
struct Row {
    case: &'static str,
    /// The definition content staged in Amazon S3.
    definition: &'static str,
    /// The log group the workflow configures, in the forms CloudWatch Logs holds.
    log_group: &'static str,
    /// The `RunState` the run must finish in.
    expected_state: &'static str,
    /// Per declared task: the lines its own program wrote, in order. A task whose program
    /// wrote nothing carries an empty list.
    expected_output: &'static [(&'static str, &'static [&'static str])],
}

/// The table. The rows differ along what the rule generalises over: the FORM of the declared
/// program, the number of tasks and the dependency levels they sit in, the OUTCOME the
/// program answers, and the form of the configured group name.
const ROWS: &[Row] = &[
    Row {
        case: "one task writing one line",
        definition: "tasks:\n  - id: say_marker\n    operator: BashOperator\n    \
                     bash_command: \"echo probe-line-one\"\n",
        log_group: "mwaa-serverless-task-output-one",
        expected_state: "SUCCESS",
        expected_output: &[("say_marker", &["probe-line-one"])],
    },
    Row {
        // The Apache Airflow YAML shape: the DAG's own id, its tasks one mapping in, the
        // program written over several lines.
        case: "a program written over several lines, under the DAG's own mapping",
        definition: "output_dag:\n  start_date: \"2024-01-01\"\n  schedule: null\n  \
                     tasks:\n    only_task:\n      operator: \
                     airflow.providers.standard.operators.bash.BashOperator\n      \
                     bash_command: |\n        echo first-line\n        echo second-line\n",
        log_group: "/aws/mwaa-serverless/task-output-lines",
        expected_state: "SUCCESS",
        expected_output: &[("only_task", &["first-line", "second-line"])],
    },
    Row {
        // The shell's own command list: both commands run, so the program wrote both lines.
        case: "a command list writing twice",
        definition: "tasks:\n  - id: listed\n    bash_command: \"echo left; echo right\"\n",
        log_group: "/aws/vendedlogs/mwaa-serverless/task-output-list",
        expected_state: "SUCCESS",
        expected_output: &[("listed", &["left", "right"])],
    },
    Row {
        case: "a command declared as a sequence of words",
        definition: "tasks:\n  - id: worded\n    operator: BashOperator\n    command:\n      \
                     - echo\n      - worded-output\n",
        log_group: "mwaa.serverless_task-output/4#4",
        expected_state: "SUCCESS",
        expected_output: &[("worded", &["worded-output"])],
    },
    Row {
        // Two levels: each task writes its own line to its OWN stream.
        case: "a chain of two levels, each task writing its own line",
        definition: "tasks:\n  - id: extract\n    bash_command: \"echo extracted\"\n  \
                     - id: load\n    dependencies: [extract]\n    bash_command: \"echo \
                     loaded\"\n",
        log_group: "mwaa-serverless-task-output-chain",
        expected_state: "SUCCESS",
        expected_output: &[("extract", &["extracted"]), ("load", &["loaded"])],
    },
    Row {
        // A program that writes and then answers FAILURE: the lines it wrote are still what
        // it wrote, and the run fails on the task.
        case: "a program that writes and then answers failure",
        definition: "tasks:\n  - id: failing\n    bash_command: \"echo wrote-before-failing\
                     \\nfalse\"\n",
        log_group: "mwaa-serverless-task-output-failing",
        expected_state: "FAILED",
        expected_output: &[("failing", &["wrote-before-failing"])],
    },
    Row {
        // A task that declares no command at all runs, and writes nothing of its own.
        case: "a task declaring no command writes nothing",
        definition: "tasks:\n  - id: empty\n    operator: EmptyOperator\n",
        log_group: "mwaa-serverless-task-output-empty",
        expected_state: "SUCCESS",
        expected_output: &[("empty", &[])],
    },
];

/// The lines of `stream` that are neither the attempt's own transition lines nor any other
/// task's: what the attempt WROTE, in the order it wrote it.
fn written_lines(messages: &[String], transition_marker: &str) -> Vec<String> {
    messages
        .iter()
        .filter(|message| !message.starts_with(transition_marker))
        .cloned()
        .collect()
}

#[tokio::test]
async fn a_task_instances_declared_program_output_reaches_the_configured_log_group() {
    let router = emulator();
    create_bucket(&router).await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let key = format!("dags/task-output-{index}.yaml");
        stage(&router, &key, row.definition).await;
        let arn = create_workflow(
            &router,
            &format!("taskOutput{index}"),
            &key,
            row.log_group,
        )
        .await;
        let run_id = start_run(&router, &arn, case).await;
        let report = settled_run(&router, &arn, &run_id, case).await;
        assert_eq!(
            report["RunDetail"]["RunState"].as_str(),
            Some(row.expected_state),
            "case {case:?}: expected RunState {:?}, got {:?}",
            row.expected_state,
            report["RunDetail"]["RunState"]
        );

        let streams = streams_by_task(&router, &arn, &run_id, &report, case).await;
        for (task_id, expected) in row.expected_output {
            let stream = streams.get(*task_id).unwrap_or_else(|| {
                panic!("case {case:?}: the run must hold an instance of task {task_id:?}, got \
                        {streams:?}")
            });
            let messages = stream_messages(&router, row.log_group, stream).await;
            // The attempt's own transition lines are the two this service writes for it;
            // everything else in the stream is what the program wrote.
            let wrote = written_lines(&messages, &format!("Task {task_id} attempt"));
            assert_eq!(
                wrote,
                expected.iter().map(|line| line.to_string()).collect::<Vec<_>>(),
                "case {case:?}: expected the stream {stream:?} of task {task_id:?} to carry \
                 exactly what its program wrote, got {messages:?}"
            );

            // The lines sit between the line saying the attempt started and the line saying
            // how it ended, because that is when the attempt wrote them.
            let started = messages
                .iter()
                .position(|message| message.contains("RUNNING"))
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the stream {stream:?} must report the attempt \
                            starting, got {messages:?}")
                });
            let ended = messages.len() - 1;
            for line in *expected {
                let at = messages
                    .iter()
                    .position(|message| message == line)
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: {line:?} must be in {stream:?}, got {messages:?}")
                    });
                assert!(
                    at > started && at <= ended,
                    "case {case:?}: expected {line:?} to be written while the attempt ran, got \
                     {messages:?}"
                );
            }

            // What one task wrote is that task's own: no other task's stream carries it.
            for (other_task, other_stream) in &streams {
                if other_task == task_id {
                    continue;
                }
                let other = stream_messages(&router, row.log_group, other_stream).await;
                for line in *expected {
                    assert!(
                        !other.contains(&(*line).to_string()),
                        "case {case:?}: {line:?} is task {task_id:?}'s own output, so the \
                         stream {other_stream:?} of {other_task:?} must not carry it, got \
                         {other:?}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn task_output_follows_the_log_group_the_executed_version_configured() {
    let router = emulator();
    create_bucket(&router).await;

    const FIRST_GROUP: &str = "/aws/mwaa-serverless/repointed-first";
    const SECOND_GROUP: &str = "/aws/mwaa-serverless/repointed-second";
    let first_key = "dags/repointed-v1.yaml";
    let second_key = "dags/repointed-v2.yaml";
    stage(
        &router,
        first_key,
        "tasks:\n  - id: emit\n    operator: BashOperator\n    bash_command: \"echo \
         before-the-update\"\n",
    )
    .await;
    stage(
        &router,
        second_key,
        "tasks:\n  - id: emit\n    operator: BashOperator\n    bash_command: \"echo \
         after-the-update\"\n",
    )
    .await;

    let arn = create_workflow(&router, "repointedLogging", first_key, FIRST_GROUP).await;
    // Both groups are held by the account before anything runs, the way a client that
    // created them does, so the replaced group below is one a reader can really ask about.
    for group in [FIRST_GROUP, SECOND_GROUP] {
        let (status, created) = logs(&router, "CreateLogGroup", json!({"logGroupName": group})).await;
        assert_eq!(
            status, 200,
            "setup: CloudWatch Logs must hold the group {group:?}, got {status} {created:?}"
        );
    }
    let (status, updated) = call(
        &router,
        "UpdateWorkflow",
        json!({
            "WorkflowArn": arn,
            "DefinitionS3Location": {"Bucket": BUCKET, "ObjectKey": second_key},
            "RoleArn": ROLE_ARN,
            "LoggingConfiguration": {"LogGroupName": SECOND_GROUP},
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: expected UpdateWorkflow to succeed, got {status} {updated:?}"
    );

    let case = "a run of the version the update appended";
    let run_id = start_run(&router, &arn, case).await;
    let report = settled_run(&router, &arn, &run_id, case).await;
    assert_eq!(
        report["RunDetail"]["RunState"].as_str(),
        Some("SUCCESS"),
        "case {case:?}: expected the run to succeed, got {:?}",
        report["RunDetail"]["RunState"]
    );

    let streams = streams_by_task(&router, &arn, &run_id, &report, case).await;
    let stream = streams
        .get("emit")
        .unwrap_or_else(|| panic!("case {case:?}: the run executed the declared task"));
    let delivered = stream_messages(&router, SECOND_GROUP, stream).await;
    assert!(
        delivered.iter().any(|message| message == "after-the-update"),
        "case {case:?}: expected the CURRENT group {SECOND_GROUP:?} to carry what the task \
         wrote, got {delivered:?}"
    );

    // The negative control: the replaced group takes nothing of this run — neither the
    // task's output nor the run's own lines.
    let replaced = group_messages(&router, FIRST_GROUP).await;
    assert!(
        !replaced
            .iter()
            .any(|message| message.contains("after-the-update") || message.contains(&run_id)),
        "case {case:?}: expected the replaced group {FIRST_GROUP:?} to take nothing of the \
         run, got {replaced:?}"
    );
}

/// One refusal row: a log group name, and whether CloudWatch Logs — and so this service —
/// holds a group under it.
///
/// Source of the admitted set: the shared reading of the CloudWatch Logs rule, which holds a
/// group under 1 to 512 characters of letters, digits and `. - _ / #`.
struct NameRow {
    case: &'static str,
    name: &'static str,
    admitted: bool,
}

const NAME_ROWS: &[NameRow] = &[
    NameRow {
        case: "a colon",
        name: "sim2real-xsvc-mwaas:out",
        admitted: false,
    },
    NameRow {
        case: "the dash-spelled neighbour of that name",
        name: "sim2real-xsvc-mwaas-out",
        admitted: true,
    },
    NameRow {
        case: "a space",
        name: "log group",
        admitted: false,
    },
    NameRow {
        case: "a non-ASCII letter",
        name: "grüße",
        admitted: false,
    },
    NameRow {
        case: "a star",
        name: "logs/*",
        admitted: false,
    },
    NameRow {
        case: "every punctuation character of the set",
        name: "a.b-c_d/e#f",
        admitted: true,
    },
];

#[tokio::test]
async fn a_log_group_name_cloudwatch_logs_refuses_is_refused_with_the_services_own_sentence() {
    let router = emulator();
    create_bucket(&router).await;
    let key = "dags/logging-names.yaml";
    stage(&router, key, "tasks:\n  - id: emit\n").await;

    // The workflow every row's UPDATE leg is applied to, created with a name both services
    // admit, so each row's answer is about the name that row carries.
    let updated = create_workflow(
        &router,
        "loggingNames",
        key,
        "/aws/mwaa-serverless/logging-names",
    )
    .await;

    for (index, row) in NAME_ROWS.iter().enumerate() {
        let case = row.case;

        // What CloudWatch Logs itself does with the name, which is the grammar this
        // service's member has to satisfy.
        let (logs_status, created_group) = logs(
            &router,
            "CreateLogGroup",
            json!({"logGroupName": row.name}),
        )
        .await;
        if row.admitted {
            assert_eq!(
                logs_status, 200,
                "case {case:?}: CloudWatch Logs must hold a group under {:?}, got {logs_status} \
                 {created_group:?}",
                row.name
            );
        } else {
            assert_eq!(
                logs_status, 400,
                "case {case:?}: CloudWatch Logs must refuse {:?}, got {logs_status} \
                 {created_group:?}",
                row.name
            );
        }

        let expected_status = if row.admitted { 200 } else { 400 };
        for (operation, body) in [
            (
                "CreateWorkflow",
                json!({
                    "Name": format!("loggingName{index}"),
                    "DefinitionS3Location": {"Bucket": BUCKET, "ObjectKey": key},
                    "RoleArn": ROLE_ARN,
                    "LoggingConfiguration": {"LogGroupName": row.name},
                }),
            ),
            (
                "UpdateWorkflow",
                json!({
                    "WorkflowArn": updated,
                    "DefinitionS3Location": {"Bucket": BUCKET, "ObjectKey": key},
                    "RoleArn": ROLE_ARN,
                    "LoggingConfiguration": {"LogGroupName": row.name},
                }),
            ),
        ] {
            let (status, answered) = call(&router, operation, body).await;
            assert_eq!(
                status, expected_status,
                "case {case:?}: expected {operation} to answer {expected_status}, got {status} \
                 {answered:?}"
            );
            if row.admitted {
                continue;
            }
            assert_eq!(
                answered["Message"].as_str(),
                Some(INVALID_LOGGING_CONFIGURATION),
                "case {case:?}: expected {operation} to refuse with the service's own sentence, \
                 got {:?}",
                answered["Message"]
            );
            assert_eq!(
                answered["FieldList"][0]["Name"].as_str(),
                Some("LoggingConfiguration.LogGroupName"),
                "case {case:?}: expected {operation} to name the member at fault, got \
                 {answered:?}"
            );
        }
    }
}
