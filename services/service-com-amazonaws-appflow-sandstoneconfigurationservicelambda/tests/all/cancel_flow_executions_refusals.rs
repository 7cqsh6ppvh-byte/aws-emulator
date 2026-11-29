// SPDX-License-Identifier: CC0-1.0

//! What `CancelFlowExecutions` answers at its edges, end to end over HTTP.
//!
//! The rule under test: this operation decides what it refuses from the STORE, not from the
//! shape of the values a request carries.
//!
//! * The flow name is RESOLVED: a name the account holds no flow for is the modelled
//!   `ResourceNotFoundException` (404) naming the flow definition it looked for, whatever
//!   that name looks like — so a name no `FlowName` could match is looked up and not found
//!   rather than refused at the boundary, where every OTHER operation that takes a flow name
//!   still refuses it.
//! * Each run id is CLASSIFIED: the runs the request named that the flow started cancelling
//!   come back in `validExecutions`, and every one it could not cancel comes back in
//!   `invalidExecutions` with the error code and the reason in
//!   `invalidExecutionsWithContext` — so a batch of ids the flow has no runs for, of any
//!   size and of any shape, is answered 200 with data rather than refused.
//! * A cancellation that names NO run has no classification to report: it ends every
//!   unfinished run of the flow and answers the empty document.
//! * What one call may cost is still clamped: this emulator's own ceiling on the ids one
//!   request classifies replaces the published maximum, and a batch past it is refused.
//! * What IS refused ahead of the handler is a body that carries no value for the required
//!   `flowName` — omitted or empty — because there is then no name to resolve: AppFlow's
//!   REST front door refuses it with its own error code and a sentence naming the member.
//!
//! The harness (`call`, `Answer`, the store seeds) is the one `flow_lifecycle` already drives
//! the service with, so these cases reach the service exactly the way a client does.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_appflow_sandstoneconfigurationservicelambda::state::{
    service_state, too_many_named_executions, ExecutionStatus, EXECUTION_NOT_CANCELLABLE_CODE,
    EXECUTION_NOT_FOUND_CODE, MAX_NAMED_EXECUTIONS_PER_CANCELLATION,
};
use smithy_server_runtime::MultiServiceRouter;

use super::flow_lifecycle::{
    appflow, appflow_with_engine, call, map_task, on_demand_trigger, s3_destination, s3_source,
    stored_execution, stored_flow, Answer,
};

/// The error code AppFlow's REST front door names for a body it refused, which no shape in
/// this service's model declares (`service_common::front_door::BAD_REQUEST_EXCEPTION`,
/// restated here so the test reads the wire value a client branches on).
const FRONT_DOOR_CODE: &str = "BadRequestException";

/// How long a cancellable seeded run is owed its terminal status for: long enough that no
/// case here can observe the clock settling it, so what each case asserts is the
/// cancellation and never a race with the host's speed.
const WELL_BEYOND_THESE_CASES: Duration = Duration::from_secs(3600);

/// The modelled maximum number of run ids one request may name
/// (`smithy_query(query="shape", shape="ExecutionIds")` — `@length(min: 0, max: 100)`).
const MODELLED_MAX_EXECUTION_IDS: usize = 100;

/// The modelled maximum length of one run id
/// (`smithy_query(query="shape", shape="ExecutionId")` — `@length(min: 0, max: 256)`).
const MODELLED_MAX_EXECUTION_ID_LENGTH: usize = 256;

/// The modelled maximum length of a flow name
/// (`smithy_query(query="shape", shape="FlowName")` — `@length(min: 0, max: 256)`).
const MODELLED_MAX_FLOW_NAME_LENGTH: usize = 256;

/// The run ids a served answer reported, sorted — the response lists are lists and nothing
/// publishes an order. An absent member is an empty list.
fn ids(answer: &Answer, member: &str) -> Vec<String> {
    let mut reported: Vec<String> = answer
        .get(member)
        .as_array()
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    reported.sort();
    reported
}

/// The context entries a served answer reported, as (errorCode, errorMessage) keyed by the
/// run id — the pairing is what the member is for, so it is read as a map.
fn context_by_id(answer: &Answer) -> BTreeMap<String, (String, String)> {
    answer
        .get("invalidExecutionsWithContext")
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let id = entry.get("executionId").and_then(Value::as_str)?;
                    let code = entry.get("errorCode").and_then(Value::as_str)?;
                    let message = entry.get("errorMessage").and_then(Value::as_str)?;
                    Some((id.to_string(), (code.to_string(), message.to_string())))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The status of each of a flow's runs, keyed by run id, read back through
/// `DescribeFlowExecutionRecords` — the operation a client reads a run's status with.
async fn run_statuses(router: &MultiServiceRouter, flow_name: &str) -> BTreeMap<String, String> {
    let records = call(
        router,
        "/describe-flow-execution-records",
        &json!({ "flowName": flow_name }),
    )
    .await;
    assert!(
        records.is_ok(),
        "expected DescribeFlowExecutionRecords for {flow_name:?} to succeed, got {} {:?}",
        records.status,
        records.body
    );
    records
        .get("flowExecutions")
        .as_array()
        .map(|runs| {
            runs.iter()
                .filter_map(|run| {
                    let id = run.get("executionId").and_then(Value::as_str)?;
                    let status = run.get("executionStatus").and_then(Value::as_str)?;
                    Some((id.to_string(), status.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The definition every flow in these cases is created from: on-demand, S3 to S3, one field
/// mapping — these cases are about a flow's RUNS and its name, not its definition.
fn flow_definition(flow_name: &str) -> Value {
    json!({
        "flowName": flow_name,
        "triggerConfig": on_demand_trigger(),
        "sourceFlowConfig": s3_source("cancel-in"),
        "destinationFlowConfigList": [s3_destination("cancel-out")],
        "tasks": [map_task("id", "id")]
    })
}

/// The code and the sentence this operation reports for a run id the named flow has no run
/// for.
fn no_such_run(execution_id: &str) -> (String, String) {
    (
        EXECUTION_NOT_FOUND_CODE.to_string(),
        format!("No Flow Execution with execution id found: {execution_id}"),
    )
}

/// A batch of `count` run ids no flow has ever recorded.
fn unrecorded_ids(count: usize) -> Vec<String> {
    (0..count).map(|index| format!("run-{index:04}")).collect()
}

/// A batch of named runs is CLASSIFIED and answered 200, whatever the batch's size and
/// whatever the ids look like.
///
/// The rows differ along the two things this half of the rule generalises over: how many ids
/// the request names — on both sides of the published maximum, which this operation does not
/// apply — and the SHAPE of an id, including ids no `ExecutionId` could match. None of them
/// is a run the flow has, so every one comes back reported.
#[tokio::test]
async fn a_named_batch_is_classified_whatever_its_size_and_shape() {
    let router = appflow();
    let flow_name = "classified-batch-flow";
    let created = call(&router, "/create-flow", &flow_definition(flow_name)).await;
    assert!(
        created.is_ok(),
        "expected CreateFlow to succeed, got {} {:?}",
        created.status,
        created.body
    );

    let cases: Vec<(&str, Vec<String>)> = vec![
        ("one id", unrecorded_ids(1)),
        (
            "one id short of the published maximum",
            unrecorded_ids(MODELLED_MAX_EXECUTION_IDS - 1),
        ),
        (
            "a full batch, at the published maximum",
            unrecorded_ids(MODELLED_MAX_EXECUTION_IDS),
        ),
        (
            "one id past the published maximum",
            unrecorded_ids(MODELLED_MAX_EXECUTION_IDS + 1),
        ),
        (
            "half again as many ids as the published maximum",
            unrecorded_ids(MODELLED_MAX_EXECUTION_IDS + MODELLED_MAX_EXECUTION_IDS / 2),
        ),
        // Shapes no `ExecutionId` could match: whitespace is outside its `^\S+$`, and the
        // last is one character past its published length maximum.
        ("an id carrying a space", vec!["two words".to_string()]),
        ("an id that is only a tab", vec!["\t".to_string()]),
        (
            "an id one character past the published maximum length",
            vec!["r".repeat(MODELLED_MAX_EXECUTION_ID_LENGTH + 1)],
        ),
        (
            "one id past that maximum among ids that are not",
            vec![
                "run-0000".to_string(),
                "r".repeat(MODELLED_MAX_EXECUTION_ID_LENGTH + 1),
                "run-0001".to_string(),
            ],
        ),
    ];

    for (case, named) in &cases {
        let answer = call(
            &router,
            "/cancel-flow-executions",
            &json!({ "flowName": flow_name, "executionIds": named }),
        )
        .await;
        assert_eq!(
            (answer.status, answer.error.as_str()),
            (200, ""),
            "case {case:?}: expected the batch to be served, got {} {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            ids(&answer, "validExecutions"),
            Vec::<String>::new(),
            "case {case:?}: expected no named run to have been cancelled, got {:?}",
            answer.get("validExecutions")
        );
        let mut expected = named.clone();
        expected.sort();
        assert_eq!(
            ids(&answer, "invalidExecutions"),
            expected,
            "case {case:?}: expected every named run to be reported back, got {:?}",
            answer.get("invalidExecutions")
        );
        let context = context_by_id(&answer);
        for id in named {
            assert_eq!(
                context.get(id),
                Some(&no_such_run(id)),
                "case {case:?}: expected the context of {id:?} to say the flow has no such run, got {:?}",
                context.get(id)
            );
        }
        assert_eq!(
            context.len(),
            expected.len(),
            "case {case:?}: expected one context entry per reported run, got {:?}",
            answer.get("invalidExecutionsWithContext")
        );
    }
}

/// What one call may cost is still clamped, by this emulator's own ceiling on the ids one
/// request classifies rather than by the published maximum: a batch at the ceiling is served
/// and a longer one is refused with the modelled `ValidationException` naming both numbers.
///
/// The rows are the ceiling and one past it, which is where the clamp has to be.
#[tokio::test]
async fn the_ids_one_request_classifies_are_clamped_by_this_emulators_ceiling() {
    let router = appflow();
    let flow_name = "clamped-batch-flow";
    let created = call(&router, "/create-flow", &flow_definition(flow_name)).await;
    assert!(
        created.is_ok(),
        "expected CreateFlow to succeed, got {} {:?}",
        created.status,
        created.body
    );

    let at_the_ceiling = call(
        &router,
        "/cancel-flow-executions",
        &json!({
            "flowName": flow_name,
            "executionIds": unrecorded_ids(MAX_NAMED_EXECUTIONS_PER_CANCELLATION)
        }),
    )
    .await;
    assert_eq!(
        (at_the_ceiling.status, at_the_ceiling.error.as_str()),
        (200, ""),
        "case {:?}: expected a batch at the ceiling to be served, got {} {:?}",
        "as many ids as the ceiling admits",
        at_the_ceiling.status,
        at_the_ceiling.error
    );
    assert_eq!(
        ids(&at_the_ceiling, "invalidExecutions").len(),
        MAX_NAMED_EXECUTIONS_PER_CANCELLATION,
        "case {:?}: expected every named run to be reported back, got {} of them",
        "as many ids as the ceiling admits",
        ids(&at_the_ceiling, "invalidExecutions").len()
    );

    let past_the_ceiling = MAX_NAMED_EXECUTIONS_PER_CANCELLATION + 1;
    let refused = call(
        &router,
        "/cancel-flow-executions",
        &json!({
            "flowName": flow_name,
            "executionIds": unrecorded_ids(past_the_ceiling)
        }),
    )
    .await;
    assert_eq!(
        (refused.status, refused.error.as_str()),
        (400, "ValidationException"),
        "case {:?}: expected the ceiling to clamp the request, got {} {:?}",
        "one id past the ceiling",
        refused.status,
        refused.body
    );
    assert_eq!(
        refused.string("message"),
        too_many_named_executions(past_the_ceiling, MAX_NAMED_EXECUTIONS_PER_CANCELLATION),
        "case {:?}: expected the sentence to name both numbers, got {:?}",
        "one id past the ceiling",
        refused.get("message")
    );
}

/// One row of the classification table: the status a recorded run carries when the
/// cancellation arrives, and what this flow can do with it.
struct RunCase {
    execution_id: &'static str,
    status: ExecutionStatus,
    cancellable: bool,
}

/// The classification table. Its rows differ along the one thing the rule generalises over:
/// the status the named run carries — every value of the model's `ExecutionStatus` enum
/// (`smithy_query(query="shape", shape="ExecutionStatus")`).
fn run_cases() -> Vec<RunCase> {
    vec![
        RunCase {
            execution_id: "context-in-progress",
            status: ExecutionStatus::InProgress,
            cancellable: true,
        },
        RunCase {
            execution_id: "context-cancel-started",
            status: ExecutionStatus::CancelStarted,
            cancellable: true,
        },
        RunCase {
            execution_id: "context-canceled",
            status: ExecutionStatus::Canceled,
            cancellable: false,
        },
        RunCase {
            execution_id: "context-errored",
            status: ExecutionStatus::Error,
            cancellable: false,
        },
        RunCase {
            execution_id: "context-successful",
            status: ExecutionStatus::Successful,
            cancellable: false,
        },
    ]
}

/// A batch reports the runs it cancelled, and for each one it could not, WHY.
#[tokio::test]
async fn a_batch_reports_what_it_cancelled_and_the_reason_for_each_run_it_could_not() {
    let (router, engine) = appflow_with_engine();
    let flow_name = "classification-context-flow";
    let unrecorded = "context-never-recorded";

    // Seeded straight into the store rather than created over HTTP: a flow can hold only
    // ONE run in progress when it is driven through `StartFlow`, and what this table is
    // about is the status a run carries when the cancellation reaches it. A cancellable run
    // is owed its terminal status well beyond this case, so nothing here races the clock.
    {
        let state = service_state(&*engine).expect("the AppFlow store is on this engine");
        let mut store = state.lock();
        let first_started = SystemTime::now();
        let mut flow = stored_flow(flow_name);
        for (index, case) in run_cases().iter().enumerate() {
            let mut execution = stored_execution(
                case.execution_id,
                first_started + Duration::from_millis(index as u64),
            );
            execution.execution_status = case.status;
            execution.settles_at = case
                .cancellable
                .then(|| SystemTime::now() + WELL_BEYOND_THESE_CASES);
            flow.record_execution(execution);
        }
        store.flows.insert(flow_name.to_string(), flow);
    }

    let named: Vec<String> = run_cases()
        .iter()
        .map(|case| case.execution_id.to_string())
        .chain([unrecorded.to_string()])
        .collect();
    let answer = call(
        &router,
        "/cancel-flow-executions",
        &json!({ "flowName": flow_name, "executionIds": named }),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error.as_str()),
        (200, ""),
        "expected the cancellation to be served, got {} {:?}",
        answer.status,
        answer.body
    );

    let mut expected_valid: Vec<String> = run_cases()
        .iter()
        .filter(|case| case.cancellable)
        .map(|case| case.execution_id.to_string())
        .collect();
    expected_valid.sort();
    assert_eq!(
        ids(&answer, "validExecutions"),
        expected_valid,
        "case {:?}: expected exactly the runs this flow started cancelling, got {:?}",
        "every run status, plus a run nothing recorded",
        answer.get("validExecutions")
    );

    let mut expected_invalid: Vec<String> = run_cases()
        .iter()
        .filter(|case| !case.cancellable)
        .map(|case| case.execution_id.to_string())
        .chain([unrecorded.to_string()])
        .collect();
    expected_invalid.sort();
    assert_eq!(
        ids(&answer, "invalidExecutions"),
        expected_invalid,
        "case {:?}: expected exactly the runs it could not cancel, got {:?}",
        "every run status, plus a run nothing recorded",
        answer.get("invalidExecutions")
    );

    // The reason for each one: a run of this flow that had already finished names the
    // status that made it ineligible, and an id the flow has no run for says so.
    let context = context_by_id(&answer);
    for case in run_cases().iter().filter(|case| !case.cancellable) {
        let expected = (
            EXECUTION_NOT_CANCELLABLE_CODE.to_string(),
            format!(
                "Flow Execution {} is not in progress: {}",
                case.execution_id,
                case.status.as_str()
            ),
        );
        assert_eq!(
            context.get(case.execution_id),
            Some(&expected),
            "case {:?}: expected the context to name the status, got {:?}",
            case.execution_id,
            context.get(case.execution_id)
        );
    }
    assert_eq!(
        context.get(unrecorded),
        Some(&no_such_run(unrecorded)),
        "case {unrecorded:?}: expected the context to say the flow has no such run, got {:?}",
        context.get(unrecorded)
    );
    assert_eq!(
        context.len(),
        expected_invalid.len(),
        "expected one context entry per reported run, got {:?}",
        answer.get("invalidExecutionsWithContext")
    );

    // The classification is backed by the store: every run it reported as cancelled is
    // cancelling, and every run it reported back is where it was.
    let statuses = run_statuses(&router, flow_name).await;
    for case in run_cases() {
        let expected = if case.cancellable {
            ExecutionStatus::CancelStarted
        } else {
            case.status
        };
        assert_eq!(
            statuses.get(case.execution_id).map(String::as_str),
            Some(expected.as_str()),
            "case {:?}: expected the run to read as {}, got {:?}",
            case.execution_id,
            expected.as_str(),
            statuses.get(case.execution_id)
        );
    }
}

/// A cancellation that names no run reports no classification at all: its body carries no
/// member, whether or not the flow had a run to cancel.
#[tokio::test]
async fn a_cancellation_that_names_no_run_answers_the_empty_document() {
    let router = appflow();
    let idle_flow = "cancel-all-empty-body-flow";
    let running_flow = "cancel-all-running-flow";
    for flow_name in [idle_flow, running_flow] {
        let created = call(&router, "/create-flow", &flow_definition(flow_name)).await;
        assert!(
            created.is_ok(),
            "case {flow_name:?}: expected CreateFlow to succeed, got {} {:?}",
            created.status,
            created.body
        );
    }
    let started = call(
        &router,
        "/start-flow",
        &json!({ "flowName": running_flow }),
    )
    .await;
    assert!(
        started.is_ok(),
        "expected StartFlow to succeed, got {} {:?}",
        started.status,
        started.body
    );
    let run = started.string("executionId").to_string();

    for (case, flow_name) in [
        ("a flow with no run at all", idle_flow),
        ("a flow with a run to cancel", running_flow),
    ] {
        let answer = call(
            &router,
            "/cancel-flow-executions",
            &json!({ "flowName": flow_name }),
        )
        .await;
        assert_eq!(
            (answer.status, answer.error.as_str()),
            (200, ""),
            "case {case:?}: expected the cancellation to be served, got {} {:?}",
            answer.status,
            answer.body
        );
        let members = answer.body.as_object().map_or(0, serde_json::Map::len);
        assert_eq!(
            members, 0,
            "case {case:?}: expected a body with no member at all, got {:?}",
            answer.body
        );
    }

    // What the cancel-all DID is read back through the store: the flow's own run is no
    // longer running. Either cancellation status satisfies that — the clock owes a
    // cancelling run its `Canceled` status, and a case must not depend on whether it has
    // already materialised it.
    let statuses = run_statuses(&router, running_flow).await;
    let reported = statuses.get(&run).cloned().unwrap_or_default();
    assert!(
        reported == ExecutionStatus::CancelStarted.as_str()
            || reported == ExecutionStatus::Canceled.as_str(),
        "case {:?}: expected the flow's own run to be cancelling or cancelled, got {reported:?}",
        "the run a cancel-all ended"
    );
}

/// A flow the account does not hold is NOT FOUND whatever the name looks like, and the
/// sentence names the flow definition it looked for with the name taken from the request.
///
/// The rows differ along the one thing the rule generalises over: the SHAPE of the name —
/// a name a `FlowName` could match, and names it could not, on each side of the published
/// pattern and of the published length maximum.
#[tokio::test]
async fn an_unheld_flow_is_not_found_whatever_the_name_looks_like() {
    let router = appflow();
    // The bounds are the model's own
    // (`smithy_query(query="shape", shape="FlowName")`: `@length(min: 0, max: 256)`,
    // `@pattern ^[a-zA-Z0-9][\w!@#.-]+$`).
    let cases: Vec<(&str, String)> = vec![
        ("a name no flow was created under", "no-such-flow".to_string()),
        ("a name starting outside the name class", "-leading-hyphen".to_string()),
        ("a name carrying a space", "two words".to_string()),
        (
            "a name carrying a character the class admits nowhere",
            "orders$flow".to_string(),
        ),
        ("a name of a single character", "a".to_string()),
        (
            "a name at the published length maximum",
            "f".repeat(MODELLED_MAX_FLOW_NAME_LENGTH),
        ),
        (
            "a name one character past the published length maximum",
            "f".repeat(MODELLED_MAX_FLOW_NAME_LENGTH + 1),
        ),
    ];

    for (case, flow_name) in &cases {
        for (named, body) in [
            ("naming no run", json!({ "flowName": flow_name })),
            (
                "naming a run",
                json!({ "flowName": flow_name, "executionIds": ["some-run"] }),
            ),
        ] {
            let answer = call(&router, "/cancel-flow-executions", &body).await;
            assert_eq!(
                (answer.status, answer.error.as_str()),
                (404, "ResourceNotFoundException"),
                "case {case:?} ({named}): expected the lookup to answer not found, got {} {:?}",
                answer.status,
                answer.body
            );
            assert_eq!(
                answer.string("message"),
                format!("No Flow Definition with flow name found: {flow_name}"),
                "case {case:?} ({named}): expected AppFlow's cancel-path sentence, got {:?}",
                answer.body
            );
        }
    }

    // Nothing else is relaxed: the SAME name on an operation that does front-validate it is
    // still refused in the framework's constraint envelope
    // ([`the_relaxation_belongs_to_this_operation_alone`] spans that half).
}

/// The relaxation belongs to this ONE operation: every other operation that takes the same
/// `FlowName` still refuses a name outside its published pattern, in the framework's
/// constraint envelope.
///
/// The rows differ along the operation addressed and along the name, so what this fix
/// relaxes is pinned as one operation's rule rather than as a hole in the shape.
#[tokio::test]
async fn the_relaxation_belongs_to_this_operation_alone() {
    let router = appflow();
    for (case, flow_name) in [
        ("a name starting outside the name class", "-leading-hyphen"),
        ("a name carrying a space", "two words"),
        (
            "a name carrying a character the class admits nowhere",
            "orders$flow",
        ),
    ] {
        for (operation, path) in [
            ("DescribeFlow", "/describe-flow"),
            ("StartFlow", "/start-flow"),
            ("StopFlow", "/stop-flow"),
            ("DeleteFlow", "/delete-flow"),
            (
                "DescribeFlowExecutionRecords",
                "/describe-flow-execution-records",
            ),
        ] {
            let refused = call(&router, path, &json!({ "flowName": flow_name })).await;
            assert_eq!(
                (refused.status, refused.error.as_str()),
                (400, "ValidationException"),
                "case {case:?} via {operation}: expected the name to be refused, got {} {:?}",
                refused.status,
                refused.body
            );
        }
    }
}

/// A body that carries no value for the required `flowName` is refused by AppFlow's front
/// door: its own error code, and a sentence naming the member and no value.
///
/// The rows differ along HOW the body carries no value for it — omitted or empty — and
/// along what else the body carries, because the refusal is about the member with no value.
/// (A member sent as JSON `null` is not one of them: that body does not READ as this input
/// at all, and the codec refuses it in the framework's own envelope.)
#[tokio::test]
async fn a_body_with_no_flow_name_is_refused_by_the_front_door() {
    let router = appflow();
    for (case, body) in [
        ("an empty body", json!({})),
        (
            "a body naming runs and no flow",
            json!({ "executionIds": ["some-run", "another-run"] }),
        ),
        (
            "a body whose only member is unmodelled",
            json!({ "notAMember": "ignored" }),
        ),
        ("an empty flow name", json!({ "flowName": "" })),
        (
            "an empty flow name beside named runs",
            json!({ "flowName": "", "executionIds": ["some-run"] }),
        ),
    ] {
        let refused = call(&router, "/cancel-flow-executions", &body).await;
        assert_eq!(
            (refused.status, refused.error.as_str()),
            (400, FRONT_DOOR_CODE),
            "case {case:?}: expected the front door's refusal, got {} {:?}",
            refused.status,
            refused.body
        );
        assert_eq!(
            refused.string("message"),
            "Missing flowName in request body",
            "case {case:?}: expected the front door's sentence, got {:?}",
            refused.body
        );
    }
}
