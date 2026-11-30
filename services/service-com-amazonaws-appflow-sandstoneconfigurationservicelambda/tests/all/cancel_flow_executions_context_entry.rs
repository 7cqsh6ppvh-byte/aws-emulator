// SPDX-License-Identifier: CC0-1.0

//! The ENTRY a `CancelFlowExecutions` answer carries for each run it could not cancel, as
//! the wire carries it.
//!
//! The rule under test: every entry of `invalidExecutionsWithContext` carries exactly the
//! three members AppFlow reports — `executionId`, `errorCode` and `message` — where
//! `errorCode` is the bare token of the error CLASS the refusal belongs to (the class name,
//! not the modelled exception shape's name with its `Exception` suffix) and `message` is that
//! class's sentence: its fixed text plus the run id taken verbatim from the request and, for
//! a run the store holds, the status that run carries.
//!
//! These cases read the entries as raw JSON objects rather than through a typed view, because
//! what the rule is about is the SET of keys each entry carries and the exact text of two of
//! their values: a member named anything else is a member a client reading the answer never
//! finds. The classification itself — which ids come back and which are cancelled — is
//! `cancel_flow_executions_refusals`' subject, not this file's.
//!
//! The harness (`call`, `Answer`, the store seeds) is `flow_lifecycle`'s, so these cases
//! reach the service exactly the way a client does.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime};

use serde_json::{json, Map, Value};
use service_com_amazonaws_appflow_sandstoneconfigurationservicelambda::state::{
    service_state, ExecutionStatus,
};

use super::flow_lifecycle::{
    appflow, appflow_with_engine, call, map_task, on_demand_trigger, s3_destination, s3_source,
    stored_execution, stored_flow, Answer,
};

/// The modelled maximum number of run ids one request may name
/// (`smithy_query(query="shape", shape="ExecutionIds")` — `@length(min: 0, max: 100)`).
const MODELLED_MAX_EXECUTION_IDS: usize = 100;

/// The modelled maximum length of one run id
/// (`smithy_query(query="shape", shape="ExecutionId")` — `@length(min: 0, max: 256)`).
const MODELLED_MAX_EXECUTION_ID_LENGTH: usize = 256;

/// The members one context entry carries, and no others.
const ENTRY_MEMBERS: [&str; 3] = ["executionId", "errorCode", "message"];

/// The error-class token the entry of a run the named flow has no record of carries.
const NOT_FOUND_TOKEN: &str = "ResourceNotFound";

/// The error-class token the entry of a run of the named flow that had already finished
/// carries: the conflict class, because the run is outside the window it can be cancelled in.
const NOT_CANCELLABLE_TOKEN: &str = "Conflict";

/// How long a seeded cancellable run is owed its terminal status for: far beyond any case
/// here, so no case can observe the clock settling it and none races the host's speed.
const WELL_BEYOND_THESE_CASES: Duration = Duration::from_secs(3600);

/// The definition every flow in these cases is created from: on-demand, S3 to S3, one field
/// mapping — these cases are about the entry an answer reports, not about a definition.
fn flow_definition(flow_name: &str) -> Value {
    json!({
        "flowName": flow_name,
        "triggerConfig": on_demand_trigger(),
        "sourceFlowConfig": s3_source("cancel-in"),
        "destinationFlowConfigList": [s3_destination("cancel-out")],
        "tasks": [map_task("id", "id")]
    })
}

/// The entries a served answer reported, as raw JSON objects keyed by the run id each one
/// names — the one member every entry is read by.
fn entries_by_id(answer: &Answer) -> BTreeMap<String, Map<String, Value>> {
    answer
        .get("invalidExecutionsWithContext")
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let entry = entry.as_object()?;
                    let id = entry.get("executionId").and_then(Value::as_str)?;
                    Some((id.to_string(), entry.clone()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Assert one entry against the rule: exactly the three members, the class token, the
/// sentence.
fn assert_entry(
    case: &str,
    entries: &BTreeMap<String, Map<String, Value>>,
    execution_id: &str,
    expected_code: &str,
    expected_message: &str,
) {
    let Some(entry) = entries.get(execution_id) else {
        panic!(
            "case {case:?}: expected an entry for {execution_id:?}, got the ids {:?}",
            entries.keys().collect::<Vec<_>>()
        );
    };
    let members: BTreeSet<&str> = entry.keys().map(String::as_str).collect();
    assert_eq!(
        members,
        ENTRY_MEMBERS.into_iter().collect::<BTreeSet<&str>>(),
        "case {case:?}: expected the entry of {execution_id:?} to carry exactly {:?}, got {:?}",
        ENTRY_MEMBERS,
        entry
    );
    assert_eq!(
        entry.get("errorCode").and_then(Value::as_str),
        Some(expected_code),
        "case {case:?}: expected the entry of {execution_id:?} to name the class {expected_code:?}, got {:?}",
        entry.get("errorCode")
    );
    assert_eq!(
        entry.get("message").and_then(Value::as_str),
        Some(expected_message),
        "case {case:?}: expected the entry of {execution_id:?} to state {expected_message:?}, got {:?}",
        entry.get("message")
    );
    assert_eq!(
        entry.get("executionId").and_then(Value::as_str),
        Some(execution_id),
        "case {case:?}: expected the entry to echo the id the request named, got {:?}",
        entry.get("executionId")
    );
}

/// The sentence this operation states for a run id the named flow has no run for: fixed text
/// plus the id the request named, at the end.
fn no_record_sentence(execution_id: &str) -> String {
    format!("No record found for ExecutionId: {execution_id}")
}

/// A batch of `count` run ids no flow has ever recorded.
fn unrecorded_ids(count: usize) -> Vec<String> {
    (0..count).map(|index| format!("run-{index:04}")).collect()
}

/// A run the named flow has no record of is reported with the not-found class and its
/// sentence, whatever the batch and whatever the id looks like.
///
/// The rows differ along the two things the rule generalises over: HOW MANY ids one request
/// names — on both sides of the published maximum, which this operation does not apply — and
/// the SHAPE of an id, including ids no `ExecutionId` could match, since such an id is still
/// classified rather than refused and is echoed into the sentence verbatim.
#[tokio::test]
async fn an_unrecorded_run_is_reported_with_the_not_found_class_and_its_sentence() {
    let router = appflow();
    let flow_name = "entry-shape-flow";
    let created = call(&router, "/create-flow", &flow_definition(flow_name)).await;
    assert!(
        created.is_ok(),
        "expected CreateFlow to succeed, got {} {:?}",
        created.status,
        created.body
    );

    // The bounds are the model's own (`ExecutionIds` `@length(max: 100)`, `ExecutionId`
    // `@length(max: 256)` and `@pattern ^\S+$`), so the shapes below sit on each side of
    // them.
    let cases: Vec<(&str, Vec<String>)> = vec![
        ("one id", unrecorded_ids(1)),
        ("two ids", unrecorded_ids(2)),
        (
            "a full batch, at the published maximum",
            unrecorded_ids(MODELLED_MAX_EXECUTION_IDS),
        ),
        (
            "one id past the published maximum",
            unrecorded_ids(MODELLED_MAX_EXECUTION_IDS + 1),
        ),
        ("an id carrying a space", vec!["two words".to_string()]),
        ("an id that is only whitespace", vec![" \t ".to_string()]),
        (
            "an id carrying a character no name class admits",
            vec!["run$0000".to_string()],
        ),
        (
            "an id at the published maximum length",
            vec!["r".repeat(MODELLED_MAX_EXECUTION_ID_LENGTH)],
        ),
        (
            "an id one character past the published maximum length",
            vec!["r".repeat(MODELLED_MAX_EXECUTION_ID_LENGTH + 1)],
        ),
        (
            "ids of several shapes in one batch",
            vec![
                "run-0000".to_string(),
                "two words".to_string(),
                "run$0001".to_string(),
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
            "case {case:?}: expected the cancellation to be served, got {} {:?}",
            answer.status,
            answer.body
        );
        let entries = entries_by_id(&answer);
        assert_eq!(
            entries.len(),
            named.len(),
            "case {case:?}: expected one entry per named run, got {:?}",
            answer.get("invalidExecutionsWithContext")
        );
        for execution_id in named {
            assert_entry(
                case,
                &entries,
                execution_id,
                NOT_FOUND_TOKEN,
                &no_record_sentence(execution_id),
            );
        }
    }
}

/// A run of the named flow that had already reached a terminal status is reported in the
/// SAME entry shape, with the conflict class and the sentence naming the status that made it
/// ineligible — so the entry's members are the operation's, not one refusal class's.
///
/// The rows differ along the one thing this half of the rule generalises over: the terminal
/// status the named run carries. A run the clock still owes its terminal status is cancelled
/// and so reports no entry at all, which is asserted beside them.
#[tokio::test]
async fn a_finished_run_is_reported_with_the_conflict_class_in_the_same_entry_shape() {
    let (router, engine) = appflow_with_engine();
    let flow_name = "entry-shape-status-flow";
    let unrecorded = "entry-never-recorded";
    // Every terminal value of the model's `ExecutionStatus`
    // (`smithy_query(query="shape", shape="ExecutionStatus")`), plus the two a cancellation
    // can still act on.
    let finished = [
        ExecutionStatus::Canceled,
        ExecutionStatus::Error,
        ExecutionStatus::Successful,
    ];
    let cancellable = [ExecutionStatus::InProgress, ExecutionStatus::CancelStarted];

    // Seeded straight into the store rather than created over HTTP: a flow driven through
    // `StartFlow` holds only ONE run in progress, and what these rows are about is the
    // status a run carries when the cancellation reaches it. A cancellable run is owed its
    // terminal status well beyond this case, so nothing here races the clock.
    let mut named: Vec<String> = Vec::new();
    {
        let state = service_state(&*engine).expect("the AppFlow store is on this engine");
        let mut store = state.lock();
        let first_started = SystemTime::now();
        let mut flow = stored_flow(flow_name);
        for (index, status) in finished.iter().chain(cancellable.iter()).enumerate() {
            let execution_id = format!("entry-{}", status.as_str());
            let mut execution = stored_execution(
                &execution_id,
                first_started + Duration::from_millis(index as u64),
            );
            execution.execution_status = *status;
            execution.settles_at = cancellable
                .contains(status)
                .then(|| SystemTime::now() + WELL_BEYOND_THESE_CASES);
            flow.record_execution(execution);
            named.push(execution_id);
        }
        store.flows.insert(flow_name.to_string(), flow);
    }
    named.push(unrecorded.to_string());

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

    let entries = entries_by_id(&answer);
    for status in finished {
        let execution_id = format!("entry-{}", status.as_str());
        let expected = format!(
            "Flow Execution {execution_id} is not in progress: {}",
            status.as_str()
        );
        assert_entry(
            status.as_str(),
            &entries,
            &execution_id,
            NOT_CANCELLABLE_TOKEN,
            &expected,
        );
    }
    assert_entry(
        "a run nothing recorded",
        &entries,
        unrecorded,
        NOT_FOUND_TOKEN,
        &no_record_sentence(unrecorded),
    );
    assert_eq!(
        entries.len(),
        finished.len() + 1,
        "expected an entry for each finished run and for the run nothing recorded, got {:?}",
        answer.get("invalidExecutionsWithContext")
    );
    for status in cancellable {
        let execution_id = format!("entry-{}", status.as_str());
        assert!(
            !entries.contains_key(&execution_id),
            "case {:?}: expected a run the cancellation acted on to report no entry, got {:?}",
            status.as_str(),
            entries.get(&execution_id)
        );
    }
}
