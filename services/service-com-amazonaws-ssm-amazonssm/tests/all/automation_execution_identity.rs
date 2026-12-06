// SPDX-License-Identifier: CC0-1.0

//! The IDENTITY an automation execution is minted with, the members every read of one
//! always carries, and what a rate-controlled start reports about the runbook its children
//! walk.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router (`OPERATIONS.md`, "Wire protocol").
//!
//! An automation is `Pending` until the service picks it up, so a case that looks PAST that
//! instant moves the clock through the service's own state ([`pick_up`]) and then reads
//! until the walk settles, rather than sleeping for a span.
//!
//! The suites are TABLES: each row is one input along the axis the rule generalises over —
//! whether a token was supplied and in which case, how many targets a start resolves, which
//! members the start names — rather than the one start a recorded unit happened to make.

use std::sync::Arc;
use std::time::SystemTime;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::state::{automation, ComAmazonawsSsmAmazonssmState};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request signs for.
const REGION: &str = "us-west-2";

/// The `X-Amz-Target` prefix from the crate's `OPERATIONS.md` wire-protocol section.
const TARGET_PREFIX: &str = "AmazonSSM";

/// How many times a case reads an execution back while the walk is still running: one read
/// per child the biggest row starts, plus one, each read materialising what the clock owes
/// at that instant. Nothing here waits for wall-clock time.
const READS_UNTIL_SETTLED: usize = 8;

/// A router with just this service mounted, and the engine it was mounted on — the handle a
/// case moves the clock with.
fn service() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signatures are not what these tests are about; the router still reads the SigV4
    // credential scope below, which is where the Region comes from.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ssm_amazonssm::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// Call `operation`, returning `(status, body)`.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20240101/{REGION}/ssm/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=0000"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a valid test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// The wire error code of a failure body (`__type`, without its namespace).
fn error_code(body: &Value) -> String {
    let rendered = body["__type"].as_str().unwrap_or("<no __type>");
    rendered
        .split('#')
        .next_back()
        .unwrap_or(rendered)
        .to_string()
}

/// The refusal message of a failure body.
fn error_message(body: &Value) -> String {
    body["message"]
        .as_str()
        .or_else(|| body["Message"].as_str())
        .unwrap_or("<no message>")
        .to_string()
}

/// A string member of a body.
fn text(body: &Value, member: &str) -> String {
    body[member].as_str().unwrap_or("<unset>").to_string()
}

/// Create an Automation runbook of `name` with `content`, asserting it succeeded.
async fn runbook(router: &MultiServiceRouter, name: &str, content: &Value) {
    let (status, created) = call(
        router,
        "CreateDocument",
        &json!({
            "Name": name,
            "DocumentType": "Automation",
            "Content": content.to_string(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the runbook {name} must be created first, got {status} with {created:?}"
    );
}

/// A runbook of two steps, each binding one declared parameter into an action that waits out
/// no time at all, so a start of it walks to the end as soon as it is picked up.
fn two_step_runbook() -> Value {
    json!({
        "schemaVersion": "0.3",
        "description": "Waits twice.",
        "parameters": {
            "Node": {"type": "String", "description": "(Required) The node this run is for."},
            "Pause": {"type": "String", "default": "PT0S"},
        },
        "mainSteps": [
            {"name": "first", "action": "aws:sleep", "inputs": {"Duration": "{{ Pause }}"}},
            {"name": "second", "action": "aws:sleep", "inputs": {"Duration": "{{ Pause }}"}},
        ],
    })
}

/// Start an automation, asserting it succeeded, and answering the id it was served with.
async fn started(router: &MultiServiceRouter, case: &str, body: &Value) -> String {
    let (status, response) = call(router, "StartAutomationExecution", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from StartAutomationExecution, got {status} with \
         {response:?}"
    );
    let id = text(&response, "AutomationExecutionId");
    assert_eq!(
        id.chars().count(),
        36,
        "case {case:?}: expected the modelled 36-character execution id, got {id:?}"
    );
    id
}

/// Read one execution back, asserting the read succeeded.
async fn read(router: &MultiServiceRouter, case: &str, execution_id: &str) -> Value {
    let (status, response) = call(
        router,
        "GetAutomationExecution",
        &json!({"AutomationExecutionId": execution_id}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetAutomationExecution, got {status} with \
         {response:?}"
    );
    response["AutomationExecution"].clone()
}

/// The metadata the execution report carries for `execution_id`, found by the report's own
/// `ExecutionId` filter.
async fn reported(router: &MultiServiceRouter, case: &str, execution_id: &str) -> Value {
    let (status, response) = call(
        router,
        "DescribeAutomationExecutions",
        &json!({"Filters": [{"Key": "ExecutionId", "Values": [execution_id]}]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeAutomationExecutions, got {status} \
         with {response:?}"
    );
    let listed = response["AutomationExecutionMetadataList"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        listed.len(),
        1,
        "case {case:?}: expected the report to hold exactly the execution {execution_id}, \
         got {response:?}"
    );
    listed[0].clone()
}

/// An instant well in the past, which is what the clock is moved to below.
///
/// FIXED rather than taken from the clock, so every execution one [`pick_up`] moves is moved
/// to the SAME instant: a report ordered by start time then reads the executions it released
/// in their own order rather than in an order decided by how fast the host ran.
fn long_ago() -> SystemTime {
    SystemTime::UNIX_EPOCH
}

/// Let the clock reach the pickup every execution of the Region is waiting for.
///
/// The service owes a started automation ONE transition, a span after the start
/// (`automation::PICKUP_DELAY`); a case that asserts what the walk does moves the clock to
/// it through the store rather than sleeping for it.
fn pick_up(engine: &Arc<engine::InMemoryEngine>) {
    let state = engine.state::<ComAmazonawsSsmAmazonssmState>();
    let mut store = state.lock();
    for ((held, _), execution) in store.automation_executions.iter_mut() {
        if held == REGION && execution.runnable_at.is_some() {
            execution.runnable_at = Some(long_ago());
        }
    }
}

/// Each step of an execution as `(name, action, status)`, in the order the read reports them.
fn steps(execution: &Value) -> Vec<(String, String, String)> {
    execution["StepExecutions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|step| {
            (
                text(step, "StepName"),
                text(step, "Action"),
                text(step, "StepStatus"),
            )
        })
        .collect()
}

/// RULE: the `ClientToken` a start carries IS the identity of the execution it starts — the
/// execution is served, read and reported under that token's own value — and a start that
/// carries none is served a minted id. The token names at most one execution: a retry
/// carrying it is answered with the SAME execution, whatever case it is spelled in, and a
/// retry carrying it with different members is refused.
///
/// The rows differ along the token: an all-lowercase UUID, one carrying upper-case
/// hexadecimal, one of digits only, and no token at all.
#[tokio::test]
async fn a_start_is_served_under_the_token_it_carried() {
    let (router, engine) = service();
    runbook(&router, "Waiting", &two_step_runbook()).await;

    // (case, the token the start carries, whether the id is that token)
    let rows: &[(&str, Option<&str>, bool)] = &[
        (
            "an all-lowercase token",
            Some("5a6b7c8d-9e0f-4a1b-8c2d-b2dd55defcfa"),
            true,
        ),
        (
            "a token carrying upper-case hexadecimal",
            Some("AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE"),
            true,
        ),
        (
            "a token of digits only",
            Some("00000000-1111-2222-3333-444444444444"),
            true,
        ),
        ("no token at all", None, false),
    ];

    let mut served: Vec<String> = Vec::new();
    for (case, token, derived) in rows {
        let mut body = json!({"DocumentName": "Waiting", "Parameters": {"Node": ["a"]}});
        if let Some(token) = token {
            body["ClientToken"] = json!(token);
        }
        let id = started(&router, case, &body).await;
        if *derived {
            let token = token.expect("a row that derives the id carries a token");
            assert_eq!(
                id, token,
                "case {case:?}: expected the execution id to be the token itself, got {id:?}"
            );
        } else {
            assert!(
                !served.contains(&id),
                "case {case:?}: expected a minted id of its own, got {id:?}"
            );
        }
        // The id the start answered with is the id every read of that execution reports.
        let execution = read(&router, case, &id).await;
        assert_eq!(
            text(&execution, "AutomationExecutionId"),
            id,
            "case {case:?}: expected the read to echo the id the start served, got {execution}"
        );
        let metadata = reported(&router, case, &id).await;
        assert_eq!(
            text(&metadata, "AutomationExecutionId"),
            id,
            "case {case:?}: expected the report to carry the same id, got {metadata}"
        );
        served.push(id);
    }

    // A retry of the FIRST row, spelled in the other case: the same execution, and no second
    // one started.
    let before = engine
        .state::<ComAmazonawsSsmAmazonssmState>()
        .lock()
        .automation_executions
        .len();
    let retried = started(
        &router,
        "the same token spelled in upper case",
        &json!({
            "DocumentName": "Waiting",
            "Parameters": {"Node": ["a"]},
            "ClientToken": "5A6B7C8D-9E0F-4A1B-8C2D-B2DD55DEFCFA",
        }),
    )
    .await;
    assert_eq!(
        retried, served[0],
        "case \"the same token spelled in upper case\": expected the execution the token \
         already started, got {retried:?}"
    );
    let after = engine
        .state::<ComAmazonawsSsmAmazonssmState>()
        .lock()
        .automation_executions
        .len();
    assert_eq!(
        after, before,
        "case \"the same token spelled in upper case\": expected no second execution to be \
         started, got {before} then {after}"
    );

    // The same token with DIFFERENT members is not a retry of the same call.
    let (status, refused) = call(
        &router,
        "StartAutomationExecution",
        &json!({
            "DocumentName": "Waiting",
            "Parameters": {"Node": ["another"]},
            "ClientToken": "5a6b7c8d-9e0f-4a1b-8c2d-b2dd55defcfa",
        }),
    )
    .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "IdempotentParameterMismatch"),
        "case \"the same token with other parameters\": expected the mismatch refusal, got \
         {status} with {refused:?}"
    );
    assert!(
        error_message(&refused).contains(&served[0]),
        "case \"the same token with other parameters\": expected the refusal to name the \
         execution the token already started, got {refused:?}"
    );
}

/// RULE: every execution the report lists carries its `LogFile`, its `Outputs`, its
/// `Targets` and its `ResolvedTargets` — holding the documented empty value for an execution
/// no file was written for, a runbook that declares no output and a start that named no
/// target — rather than leaving any of the four out, and the execution read agrees with the
/// report about all four.
///
/// The rows differ along what the start named: nothing but the runbook, a token, parameters,
/// and a rate-controlled start whose targets resolve to several values.
#[tokio::test]
async fn an_execution_always_reports_its_log_file_outputs_and_targets() {
    let (router, _engine) = service();
    runbook(&router, "Waiting", &two_step_runbook()).await;

    // (case, the start's body, the values its targets resolve to)
    let rows: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "a start that names nothing but the runbook",
            json!({"DocumentName": "Waiting", "Parameters": {"Node": ["a"]}}),
            vec![],
        ),
        (
            "a start carrying an idempotency token",
            json!({
                "DocumentName": "Waiting",
                "Parameters": {"Node": ["a"]},
                "ClientToken": "1b2c3d4e-5f6a-4b7c-8d9e-0f1a2b3c4d5e",
            }),
            vec![],
        ),
        (
            "a rate-controlled start over one target value",
            json!({
                "DocumentName": "Waiting",
                "TargetParameterName": "Node",
                "Targets": [{"Key": "ParameterValues", "Values": ["only"]}],
            }),
            vec!["only"],
        ),
        (
            "a rate-controlled start over three target values",
            json!({
                "DocumentName": "Waiting",
                "TargetParameterName": "Node",
                "Targets": [{"Key": "ParameterValues", "Values": ["a", "b", "c"]}],
            }),
            vec!["a", "b", "c"],
        ),
    ];

    for (case, body, resolved) in rows {
        let id = started(&router, case, &body).await;
        let metadata = reported(&router, case, &id).await;
        let execution = read(&router, case, &id).await;

        assert_eq!(
            metadata["LogFile"],
            json!(""),
            "case {case:?}: expected the log-file member holding no file, got {metadata}"
        );
        assert_eq!(
            metadata["Outputs"],
            json!({}),
            "case {case:?}: expected the outputs member holding no output, got {metadata}"
        );
        assert_eq!(
            metadata["ResolvedTargets"],
            json!({"ParameterValues": resolved, "Truncated": false}),
            "case {case:?}: expected the values the targets resolved to, got {metadata}"
        );
        let expected_targets = body["Targets"].clone();
        assert_eq!(
            metadata["Targets"],
            if expected_targets.is_null() {
                json!([])
            } else {
                expected_targets
            },
            "case {case:?}: expected the targets the start named, got {metadata}"
        );
        // One execution reads alike through either read.
        for member in ["Outputs", "ResolvedTargets", "Targets"] {
            assert_eq!(
                metadata[member], execution[member],
                "case {case:?}: expected the report and the read to agree about {member}, \
                 got {metadata} and {execution}"
            );
        }
    }
}

/// RULE: an automation runs with the whole target set as its error threshold when the start
/// names no `MaxErrors`, and with the value the start named when it names one — reported
/// alike by the read and by the report.
///
/// The rows differ along what the start named: nothing, a count, a percentage and the zero
/// the member's pattern admits.
#[tokio::test]
async fn an_execution_reports_the_error_threshold_it_runs_with() {
    let (router, _engine) = service();
    runbook(&router, "Waiting", &two_step_runbook()).await;

    // (case, the MaxErrors the start names, the threshold the execution runs with)
    let rows: Vec<(&str, Option<&str>, &str)> = vec![
        ("a start that names none", None, automation::DEFAULT_MAX_ERRORS),
        ("a count", Some("4"), "4"),
        ("a percentage", Some("50%"), "50%"),
        ("the zero the pattern admits", Some("0"), "0"),
    ];

    for (case, named, expected) in rows {
        let mut body = json!({
            "DocumentName": "Waiting",
            "TargetParameterName": "Node",
            "Targets": [{"Key": "ParameterValues", "Values": ["a", "b"]}],
        });
        if let Some(named) = named {
            body["MaxErrors"] = json!(named);
        }
        let id = started(&router, case, &body).await;
        let execution = read(&router, case, &id).await;
        let metadata = reported(&router, case, &id).await;
        assert_eq!(
            (
                text(&execution, "MaxErrors").as_str(),
                text(&metadata, "MaxErrors").as_str()
            ),
            (expected, expected),
            "case {case:?}: expected the threshold {expected:?} through both reads, got \
             {execution} and {metadata}"
        );
    }
    assert_eq!(
        automation::DEFAULT_MAX_ERRORS, "100%",
        "a start that names no MaxErrors runs with the whole target set as its threshold"
    );
}

/// RULE: a rate-controlled execution reports the FAN-OUT as its own step executions — one
/// `aws:executeAutomation` entry per resolved target, named by the target's value and
/// carrying the resolved target parameter bound to it, each reporting where the child it
/// invoked stands — beside the summary of the children it started.
///
/// The rows differ along how many target values the start resolves, which is how many
/// children walk the runbook under the one parent, and so how many fan-out steps the parent
/// reports.
#[tokio::test]
async fn a_rate_controlled_execution_reports_the_steps_its_children_walk() {
    let (router, engine) = service();
    runbook(&router, "Waiting", &two_step_runbook()).await;

    // (case, the target values, how many children the parent starts)
    let rows: Vec<(&str, Vec<&str>, usize)> = vec![
        ("one target value", vec!["only"], 1),
        ("two target values", vec!["a", "b"], 2),
        ("four target values", vec!["a", "b", "c", "d"], 4),
    ];

    for (case, values, children) in rows {
        let id = started(
            &router,
            case,
            &json!({
                "DocumentName": "Waiting",
                "TargetParameterName": "Node",
                "MaxConcurrency": "2",
                "Targets": [{"Key": "ParameterValues", "Values": values}],
            }),
        )
        .await;

        // Before the service picks anything up: one fan-out step per resolved target, in
        // the order the targets resolved, none of them begun, and one target counted per
        // resolved value.
        let parent = read(&router, case, &id).await;
        assert_eq!(
            steps(&parent),
            values
                .iter()
                .map(|value| (
                    (*value).to_string(),
                    "aws:executeAutomation".to_string(),
                    "Pending".to_string()
                ))
                .collect::<Vec<(String, String, String)>>(),
            "case {case:?}: expected one fan-out step per target, none begun, got {parent}"
        );
        // "Fully-resolved values passed into the step before execution": the target
        // parameter bound to that step's own target value.
        assert_eq!(
            parent["StepExecutions"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|step| step["Inputs"].clone())
                .collect::<Vec<Value>>(),
            values
                .iter()
                .map(|value| json!({"Node": value}))
                .collect::<Vec<Value>>(),
            "case {case:?}: expected each fan-out step to carry its resolved target \
             parameter, got {parent}"
        );
        assert_eq!(
            parent["TargetsSummary"]["TotalCount"],
            json!(children),
            "case {case:?}: expected one target counted per resolved value, got {parent}"
        );

        // Then let the clock reach every pickup and read until the walk settles: the parent's
        // steps carry what the children did with them, so a step is reported finished only
        // once every child has finished it.
        pick_up(&engine);
        let mut parent = read(&router, case, &id).await;
        for _ in 0..READS_UNTIL_SETTLED {
            if text(&parent, "AutomationExecutionStatus") == "Success" {
                break;
            }
            pick_up(&engine);
            parent = read(&router, case, &id).await;
        }
        assert_eq!(
            text(&parent, "AutomationExecutionStatus"),
            "Success",
            "case {case:?}: expected every child to succeed, got {parent}"
        );
        assert_eq!(
            steps(&parent)
                .into_iter()
                .map(|(name, _, status)| (name, status))
                .collect::<Vec<(String, String)>>(),
            values
                .iter()
                .map(|value| ((*value).to_string(), "Success".to_string()))
                .collect::<Vec<(String, String)>>(),
            "case {case:?}: expected each fan-out step to report where its child got to, \
             got {parent}"
        );
        assert_eq!(
            parent["TargetsSummary"]["SuccessfulCount"],
            json!(children),
            "case {case:?}: expected every target counted as successful, got {parent}"
        );
        // The step report and the execution read agree about the parent's steps.
        let (status, report) = call(
            &router,
            "DescribeAutomationStepExecutions",
            &json!({"AutomationExecutionId": id}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeAutomationStepExecutions, got \
             {status} with {report:?}"
        );
        let through_the_report: Vec<(String, String, String)> = report["StepExecutions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|step| {
                (
                    text(step, "StepName"),
                    text(step, "Action"),
                    text(step, "StepStatus"),
                )
            })
            .collect();
        assert_eq!(
            through_the_report,
            steps(&parent),
            "case {case:?}: expected both reads to report the same steps, got {report:?}"
        );
    }
}

/// RULE: a parameter the caller supplies through its `TargetMaps` — the mapping of runbook
/// parameters to target resources — is supplied for the declared-parameter check, exactly as
/// one named through `Parameters` or bound by `TargetParameterName` is; a parameter supplied
/// NO way at all is what is missing from the user inputs.
///
/// The rows differ along how the runbook's one required parameter reaches the service, and
/// along the operation that takes those execution inputs.
#[tokio::test]
async fn a_parameter_a_target_map_binds_counts_as_supplied() {
    let (router, _engine) = service();
    runbook(&router, "Waiting", &two_step_runbook()).await;

    // (case, how the required parameter is supplied, whether the request is served)
    let rows: Vec<(&str, Value, bool)> = vec![
        (
            "through the parameters map",
            json!({"Parameters": {"Node": ["a"]}}),
            true,
        ),
        (
            "through one target map",
            json!({"TargetMaps": [{"Node": ["a"]}]}),
            true,
        ),
        (
            "through several target maps",
            json!({"TargetMaps": [{"Node": ["a"]}, {"Node": ["b"]}]}),
            true,
        ),
        (
            "bound to the targets",
            json!({
                "TargetParameterName": "Node",
                "Targets": [{"Key": "ParameterValues", "Values": ["a"]}],
            }),
            true,
        ),
        ("no way at all", json!({}), false),
    ];

    for (case, supplied, served) in rows {
        let mut start = json!({"DocumentName": "Waiting"});
        for (member, value) in supplied.as_object().cloned().unwrap_or_default() {
            start[member] = value;
        }
        let (status, answered) = call(&router, "StartAutomationExecution", &start).await;
        let preview = json!({
            "DocumentName": "Waiting",
            "ExecutionInputs": {"Automation": supplied.clone()},
        });
        let (preview_status, previewed) = call(&router, "StartExecutionPreview", &preview).await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the start to be served, got {status} with {answered:?}"
            );
            assert_eq!(
                preview_status, 200,
                "case {case:?}: expected the preview to be served, got {preview_status} with \
                 {previewed:?}"
            );
            continue;
        }
        let expected = "Missing required parameter: Node in user inputs.";
        assert_eq!(
            (status, error_message(&answered).as_str()),
            (400, expected),
            "case {case:?}: expected the start to be refused stating {expected:?}, got \
             {status} with {answered:?}"
        );
        assert_eq!(
            (preview_status, error_message(&previewed).as_str()),
            (400, expected),
            "case {case:?}: expected the preview to be refused stating {expected:?}, got \
             {preview_status} with {previewed:?}"
        );
    }
}
