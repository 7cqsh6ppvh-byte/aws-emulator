// SPDX-License-Identifier: CC0-1.0

//! A schedule whose target names a SAGEMAKER PIPELINE is INVOKED: end to end over the real
//! `MultiServiceRouter`, with Amazon SageMaker and IAM mounted beside EventBridge Scheduler
//! on ONE engine — so the run is asserted where a client observes it, in what
//! `ListPipelineExecutions`, `DescribePipelineExecution` and
//! `ListPipelineParametersForExecution` report for that pipeline.
//!
//! RULE: `Target$SageMakerPipelineParameters` is "the templated target type for the Amazon
//! SageMaker `StartPipelineExecution` API operation", so a schedule whose `Target.Arn` names
//! a pipeline invokes it by STARTING one run of that pipeline — at the occurrence its
//! `ScheduleExpression` names, acting as `Target.RoleArn` — carrying as the run's
//! `PipelineParameters` exactly the `Name`/`Value` pairs its `PipelineParameterList` states,
//! and nothing else. A call that role's permissions withhold starts no run at all.
//!
//! The rows span the class rather than one recorded case: they differ along the parameter
//! list the target states (no block at all, an empty list, one pair, one of two, two pairs),
//! and one case drives the refusal half — a grant scoped to another pipeline. One further
//! case drives the whole flow a client drives, under the MINIMUM privileges AWS documents
//! for a caller that authors such a trigger: an assumed-role session holding the five
//! schedule actions and an `iam:PassRole` scoped by `iam:PassedToService`. The recurring
//! form is covered by an `#[ignore]`d case, for the reason stated on it.
//!
//! Nothing here waits for a fixed span: a test watches for the CONDITION it expects until a
//! generous deadline, and the one that expects NO run watches a second schedule whose
//! occurrence is LATER — once that one's run is there, the clock has run past the instant
//! the schedule under test named.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::schedule_invocation::{
    at_expression_body, given_execution_role_granting, iam, seconds_from_now, POLL_INTERVAL,
    REGION,
};
use crate::wire_harness::{account_id, call_in, encode_label, xml_text};

/// How long a test watches for the run it expects. Every schedule below names an instant
/// seconds ahead — except the `#[ignore]`d recurring one, whose series recurs a minute on —
/// so this is room for that plus the clock's tick, the call and the run's own settling, and
/// not a latency expectation of its own.
const PATIENCE: Duration = Duration::from_secs(110);

/// How far ahead a one-time schedule's occurrence is placed.
const OCCURRENCE_IN: u64 = 4;

/// How far ahead the SENTINEL schedule of a test that expects no run is placed: later than
/// the schedule under test, so its own run proves the clock has already performed — or
/// declined — the occurrence under test.
const SENTINEL_IN: u64 = 9;

/// The only pipeline-definition schema version SageMaker Pipelines publishes.
const DEFINITION_VERSION: &str = "2020-12-01";

/// The action a schedule's pipeline target is invoked by, and the one its execution role
/// therefore has to allow.
const START_PIPELINE_EXECUTION_ACTION: &str = "sagemaker:StartPipelineExecution";

/// The service principal a PIPELINE's own execution role has to trust: a run's steps are
/// performed as that role, so a pipeline whose role SageMaker cannot assume fails the step
/// that needed it rather than succeeding.
const SAGEMAKER_PRINCIPAL: &str = "sagemaker.amazonaws.com";

/// The terminal `PipelineExecutionStatus` a run of condition steps alone reaches: every step
/// it reached was performed (`smithy_query(query="shape",
/// shape="PipelineExecutionStatus")` lists `CompletedWithFailures | Executing | Failed |
/// Stopped | Stopping | Succeeded`).
const SUCCEEDED: &str = "Succeeded";

/// The non-terminal status a started run is reported in until the clock settles it.
const EXECUTING: &str = "Executing";

/// The emulator: EventBridge Scheduler, Amazon SageMaker, IAM and the token service on ONE
/// engine — the shape `core/router/src/lib.rs` mounts them in.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_scheduler_awschronosservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sagemaker_sagemaker::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// One awsJson1_1 call against Amazon SageMaker (`SageMaker.<Operation>`), in the Region
/// every resource below lives in. Its endpoint prefix is `api.sagemaker` while it signs
/// under `sagemaker`, which is what routes the request.
async fn sagemaker(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("api.sagemaker.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("SageMaker.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/sagemaker/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The same call, asserted to have been served.
async fn sagemaker_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answered) = sagemaker(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: SageMaker {operation} answered {status} {answered}"
    );
    answered
}

/// A role SageMaker may assume to run a pipeline's steps, and its ARN — what
/// `CreatePipeline$RoleArn` names.
async fn given_pipeline_role(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": SAGEMAKER_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, created) = iam(
        router,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole answered {status}: {created}"
    );
    format!("arn:aws:iam::{}:role/{name}", account_id())
}

/// A pipeline called `name` declaring `parameters` and one CONDITION step over the first of
/// them — the kind of step this emulator performs, so a run of it settles `Succeeded` — and
/// its ARN, which is what a schedule's `Target.Arn` names.
async fn given_pipeline(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    parameters: &[&str],
) -> String {
    let declared: Vec<Value> = parameters
        .iter()
        .map(|parameter| json!({ "Name": parameter, "Type": "String", "DefaultValue": "unset" }))
        .collect();
    let gate = parameters.first().map_or_else(
        || json!({ "Type": "Equals", "LeftValue": 1, "RightValue": 1 }),
        |parameter| {
            json!({
                "Type": "Equals",
                "LeftValue": { "Get": format!("Parameters.{parameter}") },
                "RightValue": "go",
            })
        },
    );
    let definition = json!({
        "Version": DEFINITION_VERSION,
        "Metadata": {},
        "Parameters": declared,
        "Steps": [{
            "Name": "Check",
            "Type": "Condition",
            "Arguments": { "Conditions": [gate], "IfSteps": [], "ElseSteps": [] },
        }],
    })
    .to_string();
    let created = sagemaker_ok(
        router,
        case,
        "CreatePipeline",
        &json!({
            "PipelineName": name,
            "PipelineDefinition": definition,
            // `ClientRequestToken` is modelled `@length 32..128`, so the seed is padded
            // to that minimum.
            "ClientRequestToken": format!("{name:-<32}"),
            "RoleArn": role_arn,
        }),
    )
    .await;
    created["PipelineArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no PipelineArn in {created}"))
        .to_string()
}

/// A role EventBridge Scheduler may assume, granted `sagemaker:StartPipelineExecution` on
/// `pipeline` — the resource that action is performed on — which is the grant AWS documents
/// for a schedule's pipeline target.
async fn given_start_role(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    pipeline: &str,
) -> String {
    given_execution_role_granting(
        router,
        case,
        name,
        &[(START_PIPELINE_EXECUTION_ACTION, pipeline)],
    )
    .await
}

/// Write one schedule called `name`.
async fn given_schedule(router: &MultiServiceRouter, case: &str, name: &str, body: Value) {
    let (status, created) = call_in(
        router,
        "POST",
        &format!("/schedules/{name}"),
        REGION,
        Some(body),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule answered {status} {created}"
    );
}

/// The body of a one-time schedule `in_seconds` ahead, pointed at `pipeline` under `role`,
/// carrying `parameters` as its `SageMakerPipelineParameters` where it states a block.
fn one_time(pipeline: &str, role: &str, parameters: Option<Value>, in_seconds: u64) -> Value {
    let mut target = json!({ "Arn": pipeline, "RoleArn": role });
    if let Some(parameters) = parameters {
        target["SageMakerPipelineParameters"] = parameters;
    }
    json!({
        "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(in_seconds))),
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "ENABLED",
        "Target": target,
    })
}

/// The `PipelineExecutionArn`s `ListPipelineExecutions` reports for `pipeline`, in the order
/// it reports them.
async fn runs_of(router: &MultiServiceRouter, case: &str, pipeline: &str) -> Vec<String> {
    let listed = sagemaker_ok(
        router,
        case,
        "ListPipelineExecutions",
        &json!({ "PipelineName": pipeline }),
    )
    .await;
    listed["PipelineExecutionSummaries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|summary| {
            summary["PipelineExecutionArn"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// The runs of `pipeline` once there are at least `wanted` of them, or whatever there is
/// when [`PATIENCE`] runs out — so a test waits for the CONDITION rather than for a span.
async fn runs_once(
    router: &MultiServiceRouter,
    case: &str,
    pipeline: &str,
    wanted: usize,
) -> Vec<String> {
    let began = Instant::now();
    loop {
        let held = runs_of(router, case, pipeline).await;
        if held.len() >= wanted || began.elapsed() >= PATIENCE {
            return held;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The run `arn` as `DescribePipelineExecution` reports it once it has left `Executing` —
/// the status the clock owes it — or as it stands when [`PATIENCE`] runs out.
async fn settled(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let began = Instant::now();
    loop {
        let described = sagemaker_ok(
            router,
            case,
            "DescribePipelineExecution",
            &json!({ "PipelineExecutionArn": arn }),
        )
        .await;
        let status = described["PipelineExecutionStatus"].as_str().unwrap_or_default();
        if status != EXECUTING || began.elapsed() >= PATIENCE {
            return described;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The parameters `ListPipelineParametersForExecution` reports for the run `arn`, as the
/// list it reports them in.
async fn parameters_of(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let listed = sagemaker_ok(
        router,
        case,
        "ListPipelineParametersForExecution",
        &json!({ "PipelineExecutionArn": arn }),
    )
    .await;
    listed["PipelineParameters"].clone()
}

/// One row of the start table: the parameter block the target states, the parameters the
/// pipeline declares, and the run's own parameters the reads then report.
///
/// What a run is reported to carry is every parameter ITS PIPELINE declares, resolved to the
/// value the start assigned it or to the declared default where it assigned none (that
/// service's own `pipeline_execution_parameters`), so a row that states a pair is read back
/// by that pair's value and a row that states none by the declared default `unset` — which
/// is what tells a run the target parameterised from one it did not.
struct Row {
    case: &'static str,
    /// The parameters the pipeline's definition declares, which is what a run may pass.
    declared: &'static [&'static str],
    /// `Target.SageMakerPipelineParameters`, for a row that states a block.
    parameters: fn() -> Option<Value>,
    /// What `ListPipelineParametersForExecution` reports for the started run.
    reported: fn() -> Value,
}

const ROWS: &[Row] = &[
    Row {
        // A pipeline target stating no parameter block at all: the run passes nothing, so
        // every declared parameter is reported at the default the definition gave it.
        case: "no parameter block at all",
        declared: &["RunLabel"],
        parameters: || None,
        reported: || json!([{ "Name": "RunLabel", "Value": "unset" }]),
    },
    Row {
        // The block with an EMPTY list, which `PipelineParameterList` admits
        // (modelled `@length 0..200`): the run passes nothing either way.
        case: "an empty parameter list",
        declared: &["RunLabel"],
        parameters: || Some(json!({ "PipelineParameterList": [] })),
        reported: || json!([{ "Name": "RunLabel", "Value": "unset" }]),
    },
    Row {
        // One pair, which the run carries instead of that parameter's default.
        case: "one parameter",
        declared: &["RunLabel"],
        parameters: || {
            Some(json!({
                "PipelineParameterList": [{ "Name": "RunLabel", "Value": "nightly-7" }],
            }))
        },
        reported: || json!([{ "Name": "RunLabel", "Value": "nightly-7" }]),
    },
    Row {
        // One pair of the TWO the definition declares: the pair the target passed, and the
        // other parameter at its own default.
        case: "one of the two parameters the pipeline declares",
        declared: &["RunLabel", "Window"],
        parameters: || {
            Some(json!({
                "PipelineParameterList": [{ "Name": "RunLabel", "Value": "nightly-9" }],
            }))
        },
        reported: || {
            json!([
                { "Name": "RunLabel", "Value": "nightly-9" },
                { "Name": "Window", "Value": "unset" },
            ])
        },
    },
    Row {
        // Two pairs, in the order the target states them.
        case: "two parameters",
        declared: &["RunLabel", "Window"],
        parameters: || {
            Some(json!({
                "PipelineParameterList": [
                    { "Name": "RunLabel", "Value": "nightly-8" },
                    { "Name": "Window", "Value": "PT1H" },
                ],
            }))
        },
        reported: || {
            json!([
                { "Name": "RunLabel", "Value": "nightly-8" },
                { "Name": "Window", "Value": "PT1H" },
            ])
        },
    },
];

/// Every row: the occurrence starts ONE run of the pipeline its ARN names, the schedule
/// holds the parameter block it was written with, the run reaches its terminal status, and
/// the run's parameters are exactly the pairs the target passed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pipeline_target_starts_a_run_carrying_the_parameters_it_states() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        let name = format!("report{index}");
        let pipeline_role = given_pipeline_role(&emulator, case, "pipelinerunner").await;
        let pipeline =
            given_pipeline(&emulator, case, &name, &pipeline_role, row.declared).await;
        let role = given_start_role(&emulator, case, &format!("starter{index}"), &pipeline).await;
        let parameters = (row.parameters)();
        let body = one_time(&pipeline, &role, parameters.clone(), OCCURRENCE_IN);
        let schedule = format!("start{index}");
        given_schedule(&emulator, case, &schedule, body).await;

        // Before the occurrence is waited for: the listing of a pipeline that has not run
        // yet answers the EMPTY list rather than a refusal, and the schedule holds the
        // block it was written with — the parameters the run is started with are the ones
        // the schedule HOLDS.
        let (status, read) = call_in(
            &emulator,
            "GET",
            &format!("/schedules/{schedule}?groupName=default"),
            REGION,
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetSchedule answered {status} {read}"
        );
        let held = read["Target"].get("SageMakerPipelineParameters").cloned();
        assert_eq!(
            held, parameters,
            "case {case:?}: expected the SageMakerPipelineParameters read back unchanged, \
             got {read}"
        );

        let started = runs_once(&emulator, case, &pipeline, 1).await;
        assert_eq!(
            started.len(),
            1,
            "case {case:?}: expected the one occurrence to start one run, got {started:?}"
        );
        let run = &started[0];
        assert!(
            run.starts_with(&format!("{pipeline}/execution/")),
            "case {case:?}: expected the run's ARN to extend the pipeline's, got {run}"
        );
        let described = settled(&emulator, case, run).await;
        assert_eq!(
            described["PipelineExecutionStatus"].as_str(),
            Some(SUCCEEDED),
            "case {case:?}: expected the started run to reach {SUCCEEDED}, got {described}"
        );
        let carried = parameters_of(&emulator, case, run).await;
        assert_eq!(
            carried,
            (row.reported)(),
            "case {case:?}: expected the run's parameters to be {}, got {carried}",
            (row.reported)()
        );
    }
}

/// A RECURRING pipeline target starts a NEW run at each occurrence: a `rate(1 minute)`
/// series opens at the instant it is written and recurs a minute later, so the pipeline
/// holds two runs rather than one.
///
/// `#[ignore]`: the shortest recurrence `ScheduleExpression` can state is one minute, so the
/// second occurrence cannot be observed in less than that, and a minute of polling on the
/// shared host this workspace's suites run on buys nothing the rows above do not already
/// prove about WHICH call an occurrence makes. That a series invokes its target at every
/// occurrence is the clock's own rule, asserted without a pipeline in
/// `tests/all/schedule_invocation.rs`. Run it with `cargo test -p … -- --ignored`.
#[ignore = "waits a whole minute for the second occurrence of the shortest rate series"]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recurring_pipeline_target_starts_a_run_at_each_occurrence() {
    let case = "a rate series starting a run at each occurrence";
    let emulator = emulator();
    let pipeline_role = given_pipeline_role(&emulator, case, "pipelinerunner").await;
    let pipeline =
        given_pipeline(&emulator, case, "recurring", &pipeline_role, &["RunLabel"]).await;
    let role = given_start_role(&emulator, case, "recurringstarter", &pipeline).await;
    given_schedule(
        &emulator,
        case,
        "recurring",
        json!({
            "ScheduleExpression": "rate(1 minute)",
            "FlexibleTimeWindow": { "Mode": "OFF" },
            "State": "ENABLED",
            "Target": {
                "Arn": pipeline,
                "RoleArn": role,
                "SageMakerPipelineParameters": {
                    "PipelineParameterList": [{ "Name": "RunLabel", "Value": "hourly" }],
                },
            },
        }),
    )
    .await;

    let started = runs_once(&emulator, case, &pipeline, 2).await;
    assert!(
        started.len() >= 2,
        "case {case:?}: expected a run at each occurrence of the series, got {started:?}"
    );
}

/// A start the schedule's own permissions withhold runs NOTHING: a grant on ANOTHER
/// pipeline authorizes no run of this one, and the sentinel proves the clock performed the
/// occurrence all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_the_execution_role_withholds_runs_no_pipeline() {
    let case = "a grant scoped to another pipeline";
    let emulator = emulator();
    let pipeline_role = given_pipeline_role(&emulator, case, "pipelinerunner").await;
    let withheld =
        given_pipeline(&emulator, case, "withheld", &pipeline_role, &["RunLabel"]).await;
    let elsewhere =
        given_pipeline(&emulator, case, "elsewhere", &pipeline_role, &["RunLabel"]).await;
    let sentinel =
        given_pipeline(&emulator, case, "sentinel", &pipeline_role, &["RunLabel"]).await;
    // Granted the action, but only on the OTHER pipeline.
    let withheld_role = given_start_role(&emulator, case, "withheldstarter", &elsewhere).await;
    let sentinel_role = given_start_role(&emulator, case, "sentinelstarter", &sentinel).await;
    given_schedule(
        &emulator,
        case,
        "withheld",
        one_time(&withheld, &withheld_role, None, OCCURRENCE_IN),
    )
    .await;
    given_schedule(
        &emulator,
        case,
        "sentinel",
        one_time(&sentinel, &sentinel_role, None, SENTINEL_IN),
    )
    .await;

    let started = runs_once(&emulator, case, &sentinel, 1).await;
    assert_eq!(
        started.len(),
        1,
        "case {case:?}: the granted schedule was never invoked, so nothing is known about \
         the withheld one: got {started:?}"
    );
    let refused = runs_of(&emulator, case, &withheld).await;
    assert!(
        refused.is_empty(),
        "case {case:?}: expected a start the role withholds to run no pipeline, got {refused:?}"
    );
    // ...and no run reached the pipeline the grant DID name either: the schedule names the
    // pipeline it points at, not whatever its role happens to allow.
    let allowed = runs_of(&emulator, case, &elsewhere).await;
    assert!(
        allowed.is_empty(),
        "case {case:?}: expected no run of the pipeline the grant names, got {allowed:?}"
    );
}

/// The API version the token service is called at.
const STS_VERSION: &str = "2011-06-15";

/// The access key id the account's own administrative calls present: the account holds no
/// record of it, so it resolves to the account's own published credential.
const ACCOUNT_KEY: &str = "AKIDTESTTESTTEST";

/// One awsQuery call against `signing_name` presenting `access_key_id`, which is what
/// selects the principal the request speaks for.
async fn query_as(
    router: &MultiServiceRouter,
    access_key_id: &str,
    signing_name: &str,
    version: &str,
    action: &str,
    parameters: &[(&str, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in parameters {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&encode_label(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=0"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("a well-formed awsQuery request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One restJson1 call against EventBridge Scheduler presenting `access_key_id`.
async fn scheduler_as(
    router: &MultiServiceRouter,
    access_key_id: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(bytes::Bytes::new, |json| {
        bytes::Bytes::from(json.to_string())
    });
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("scheduler.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/scheduler/\
                 aws4_request, SignedHeaders=host, Signature=0"
            ),
        )
        .body(payload)
        .expect("a well-formed restJson1 request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The DOCUMENTED minimum policy for a caller that authors a schedule triggering a pipeline:
/// the five schedule actions of this service's own API, and `iam:PassRole` scoped by
/// `iam:PassedToService` to this service — the scoping AWS guidance tells such a caller to
/// write.
fn minimum_trigger_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Effect": "Allow",
                "Action": [
                    "scheduler:ListSchedules",
                    "scheduler:GetSchedule",
                    "scheduler:CreateSchedule",
                    "scheduler:UpdateSchedule",
                    "scheduler:DeleteSchedule",
                ],
                "Resource": "*",
            },
            {
                "Effect": "Allow",
                "Action": "iam:PassRole",
                "Resource": "arn:aws:iam::*:role/*",
                "Condition": {
                    "StringLike": { "iam:PassedToService": "scheduler.amazonaws.com" },
                },
            },
        ],
    })
    .to_string()
}

/// The whole flow a client drives, under the MINIMUM privileges AWS documents for it: a
/// caller holding only [`minimum_trigger_policy`] authors the trigger from an assumed-role
/// session, reads its own schedule back, and the run appears where the pipeline's own reads
/// report it.
///
/// Every call answers on its own: there is nothing in the chain a client polls for other than
/// the run itself, which the occurrence's own instant decides.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_minimum_privilege_caller_authors_a_trigger_whose_run_appears() {
    let case = "the documented minimum trigger policy";
    let emulator = emulator();
    let pipeline_role = given_pipeline_role(&emulator, case, "pipelinerunner").await;
    let pipeline = given_pipeline(&emulator, case, "triggered", &pipeline_role, &["RunLabel"]).await;
    let target_role = given_start_role(&emulator, case, "triggerstarter", &pipeline).await;

    // The CALLER: a role the account root may assume, carrying only the documented minimum.
    let caller_role = "trigger-author";
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": format!("arn:aws:iam::{}:root", account_id()) },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, created) = iam(
        &emulator,
        "CreateRole",
        &[
            ("RoleName", caller_role),
            ("AssumeRolePolicyDocument", &trust),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole {caller_role} answered {status}: {created}"
    );
    let (status, written) = iam(
        &emulator,
        "PutRolePolicy",
        &[
            ("RoleName", caller_role),
            ("PolicyName", "minimum-trigger"),
            ("PolicyDocument", &minimum_trigger_policy()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRolePolicy answered {status}: {written}"
    );
    let (status, assumed) = query_as(
        &emulator,
        ACCOUNT_KEY,
        "sts",
        STS_VERSION,
        "AssumeRole",
        &[
            (
                "RoleArn",
                format!("arn:aws:iam::{}:role/{caller_role}", account_id()),
            ),
            ("RoleSessionName", "author".to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: AssumeRole answered {status}: {assumed}"
    );
    let session_key = xml_text(&assumed, "AccessKeyId")
        .unwrap_or_else(|| panic!("case {case:?}: AssumeRole answered no AccessKeyId: {assumed}"));

    // Authored by the SESSION, not by the account: the minimum policy is what serves it.
    let parameters = json!({
        "PipelineParameterList": [{ "Name": "RunLabel", "Value": "minimum-privilege" }],
    });
    let (status, authored) = scheduler_as(
        &emulator,
        &session_key,
        "POST",
        "/schedules/triggered",
        Some(one_time(
            &pipeline,
            &target_role,
            Some(parameters.clone()),
            OCCURRENCE_IN,
        )),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSchedule by the minimum-privilege caller answered {status} \
         {authored}"
    );
    let (status, read) = scheduler_as(
        &emulator,
        &session_key,
        "GET",
        "/schedules/triggered?groupName=default",
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetSchedule by the minimum-privilege caller answered {status} {read}"
    );
    assert_eq!(
        read["Target"]["SageMakerPipelineParameters"], parameters,
        "case {case:?}: expected the stored target to echo the parameters, got {read}"
    );
    // Before the occurrence: the pipeline has no run, and the listing says so with a 200 and
    // an empty list rather than a refusal.
    assert!(
        runs_of(&emulator, case, &pipeline).await.is_empty(),
        "case {case:?}: expected no run before the occurrence"
    );

    let started = runs_once(&emulator, case, &pipeline, 1).await;
    assert_eq!(
        started.len(),
        1,
        "case {case:?}: expected the occurrence to start one run, got {started:?}"
    );
    let described = settled(&emulator, case, &started[0]).await;
    assert_eq!(
        described["PipelineExecutionStatus"].as_str(),
        Some(SUCCEEDED),
        "case {case:?}: expected the started run to reach {SUCCEEDED}, got {described}"
    );
    let carried = parameters_of(&emulator, case, &started[0]).await;
    assert_eq!(
        carried,
        json!([{ "Name": "RunLabel", "Value": "minimum-privilege" }]),
        "case {case:?}: expected the run to carry the parameter the target passed, got {carried}"
    );
}
