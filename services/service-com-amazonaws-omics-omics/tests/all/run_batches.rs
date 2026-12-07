// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the run BATCH slice of this service: `StartRunBatch`,
//! `GetBatch`, `ListBatch`, `ListRunsInBatch`, `CancelRunBatch` and `DeleteBatch`.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes. The HTTP harness is the one
//! `private_workflow_runs` owns; only the batch helpers live here.
//!
//! The rule under test: a run batch is a PERSISTED resource that STARTS RUNS. `StartRunBatch`
//! resolves the shared configuration against the stores that hold the resources it names (an
//! unresolvable one is the modelled 404), answers in the modelled `CREATING`, and the clock
//! then walks the batch through `PENDING` and `SUBMITTING` into `INPROGRESS`, submitting the
//! runs the request listed into the ONE run store every run operation reads — so every run a
//! batch reports as started is a run `GetRun`, `ListRuns` and `CancelRun` serve, and every
//! count `GetBatch` reports is read off those records. A repeated `requestId` names the batch
//! the token already created rather than a second one. A cancel stops the batch and its runs;
//! a delete is admitted only once the batch has settled, and takes only the batch.

use std::collections::BTreeSet;

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::private_workflow_runs::{
    assert_absent, assert_arn, assert_members, assert_timestamp, assert_uuid, call, created_id,
    delete_workflow, emulator, error_code, get_run, items, list_runs, workflow_for_runs,
    POLL_INTERVAL, SETTLE_DEADLINE,
};

/// A role ARN satisfying the modelled `RunRoleArn` (len 1..128, `^arn:.+$`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/OmicsWorkflowRole";

/// An output URI satisfying the modelled `RunOutputUri` (len 1..750).
const OUTPUT_URI: &str = "s3://omics-emulator-bucket/batches";

/// The resource portion a run batch ARN carries before its id.
const BATCH_ARN_RESOURCE: &str = "runBatch";

/// Every value the modelled `BatchStatus` enum admits.
/// Source: `smithy_query(query="shape",shape="BatchStatus")` -> CREATING | PENDING |
/// SUBMITTING | INPROGRESS | STOPPING | CANCELLED | FAILED | PROCESSED | RUNS_DELETING |
/// RUNS_DELETE_FAILED | RUNS_DELETED.
const BATCH_STATUSES: &[&str] = &[
    "CREATING",
    "PENDING",
    "SUBMITTING",
    "INPROGRESS",
    "STOPPING",
    "CANCELLED",
    "FAILED",
    "PROCESSED",
    "RUNS_DELETING",
    "RUNS_DELETE_FAILED",
    "RUNS_DELETED",
];

/// The `BatchStatus` values a batch rests in once nothing further is owed to it — the ones
/// `DeleteBatch` documents as terminal: "DeleteBatch requires the batch to be in a terminal
/// state: PROCESSED, FAILED, CANCELLED, RUNS_DELETE_FAILED, or RUNS_DELETED."
const TERMINAL_BATCH_STATUSES: &[&str] = &[
    "PROCESSED",
    "FAILED",
    "CANCELLED",
    "RUNS_DELETE_FAILED",
    "RUNS_DELETED",
];

/// The `BatchStatus` a start answers with: "Returns CREATING while the batch is being
/// initialized."
const CREATING: &str = "CREATING";

/// The `BatchStatus` a batch holds once every run it planned has been submitted.
const INPROGRESS: &str = "INPROGRESS";

/// The `BatchStatus` a batch rests in once every run it submitted has stopped.
const PROCESSED: &str = "PROCESSED";

/// The `BatchStatus` a cancelled batch rests in.
const CANCELLED: &str = "CANCELLED";

/// The terminal `RunStatus` a run this emulator holds no definition content for ends in.
const RUN_FAILED: &str = "FAILED";

/// `POST /runBatch`.
async fn start_batch(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/runBatch", Some(body)).await
}

/// `GET /runBatch/{batchId}`.
pub(crate) async fn get_batch(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    call(router, "GET", &format!("/runBatch/{id}"), None).await
}

/// `GET /runBatch`.
async fn list_batch(router: &MultiServiceRouter, query: &str) -> (u16, Value) {
    call(router, "GET", &format!("/runBatch{query}"), None).await
}

/// `GET /runBatch/{batchId}/run`.
pub(crate) async fn list_runs_in_batch(
    router: &MultiServiceRouter,
    id: &str,
    query: &str,
) -> (u16, Value) {
    call(router, "GET", &format!("/runBatch/{id}/run{query}"), None).await
}

/// `POST /runBatch/cancel`.
pub(crate) async fn cancel_batch(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    call(
        router,
        "POST",
        "/runBatch/cancel",
        Some(&json!({ "batchId": id })),
    )
    .await
}

/// `DELETE /runBatch/{batchId}`.
pub(crate) async fn delete_batch(router: &MultiServiceRouter, id: &str) -> (u16, Value) {
    call(router, "DELETE", &format!("/runBatch/{id}"), None).await
}

/// `inlineSettings` naming one run per id, with no per-run override.
fn inline_settings(run_setting_ids: &[&str]) -> Value {
    Value::Array(
        run_setting_ids
            .iter()
            .map(|id| json!({ "runSettingId": id }))
            .collect(),
    )
}

/// A `StartRunBatch` body: the members every row needs, plus the row's own.
///
/// `shared_extra` is merged into `defaultRunSetting` and `batch_extra` into the request
/// itself, so one builder serves every row below.
fn batch_body(
    workflow_id: &str,
    request_id: &str,
    settings: &Value,
    shared_extra: &Value,
    batch_extra: &Value,
) -> Value {
    let mut shared = Map::new();
    shared.insert("workflowId".to_string(), json!(workflow_id));
    shared.insert("roleArn".to_string(), json!(ROLE_ARN));
    shared.insert("outputUri".to_string(), json!(OUTPUT_URI));
    for (member, value) in shared_extra
        .as_object()
        .expect("the shared members are an object")
    {
        shared.insert(member.clone(), value.clone());
    }
    let mut body = Map::new();
    body.insert("requestId".to_string(), json!(request_id));
    body.insert("defaultRunSetting".to_string(), Value::Object(shared));
    body.insert(
        "batchRunSettings".to_string(),
        json!({ "inlineSettings": settings.clone() }),
    );
    for (member, value) in batch_extra
        .as_object()
        .expect("the batch members are an object")
    {
        body.insert(member.clone(), value.clone());
    }
    Value::Object(body)
}

/// Start one batch of `run_setting_ids` on its own workflow, and answer
/// `(workflow id, batch id)`.
pub(crate) async fn batch_on_its_own_workflow(
    router: &MultiServiceRouter,
    case: &str,
    run_setting_ids: &[&str],
) -> (String, String) {
    let token = case.replace(' ', "-");
    let workflow_id = workflow_for_runs(router, &token).await;
    let body = batch_body(
        &workflow_id,
        &token,
        &inline_settings(run_setting_ids),
        &json!({}),
        &json!({}),
    );
    let (status, response) = start_batch(router, &body).await;
    let batch_id = created_id(case, status, &response);
    (workflow_id, batch_id)
}

/// The batch as `GetBatch` reports it, after asserting the read succeeded.
async fn read_batch(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, body) = get_batch(router, id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 reading batch {id}, got {body:?}"
    );
    body
}

/// The `status` member of a batch response, asserted to be one the model admits.
fn status_of(case: &str, body: &Value) -> String {
    let status = body
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: response carried no status, got {body:?}"))
        .to_string();
    assert!(
        BATCH_STATUSES.contains(&status.as_str()),
        "case {case:?}: {status:?} is not a modelled BatchStatus ({BATCH_STATUSES:?})"
    );
    status
}

/// Read the batch until it reports `expected`, and answer that response.
///
/// Polling the CONDITION rather than sleeping a fixed span: the status is owed to the clock,
/// so what is asserted is that it arrives, not when a single read happened to land.
async fn await_batch_status(router: &MultiServiceRouter, id: &str, expected: &str) -> Value {
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let body = read_batch(router, expected, id).await;
        if status_of(expected, &body) == expected {
            return body;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "batch {id}: expected status {expected} within {SETTLE_DEADLINE:?}, \
             last read {body:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `runs` list of a `ListRunsInBatch` page, after asserting the read succeeded.
fn runs_in(case: &str, status: u16, body: &Value) -> Vec<Value> {
    assert_eq!(status, 200, "case {case:?}: expected 200, got {body:?}");
    body.get("runs")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: response carried no runs, got {body:?}"))
        .clone()
}

/// The `runSettingId` of each entry of a `ListRunsInBatch` page, in page order.
fn setting_ids(page: &[Value]) -> Vec<String> {
    page.iter()
        .map(|entry| {
            entry
                .get("runSettingId")
                .and_then(Value::as_str)
                .unwrap_or("<no runSettingId>")
                .to_string()
        })
        .collect()
}

/// A string member of a response.
fn member(body: &Value, member: &str) -> Option<String> {
    body.get(member).and_then(Value::as_str).map(str::to_string)
}

#[tokio::test]
async fn a_started_batch_and_the_runs_it_submits_read_back_from_state() {
    let router = emulator();
    let workflow_id = workflow_for_runs(&router, "batch-workflow").await;

    // The table spans what the rule generalises over: how many runs one batch carries, which
    // members the batch itself names, which the shared configuration names, and which one run
    // of it overrides. Every row must read back from the one stored record.
    let rows: Vec<(&str, Value, Value, Value, Vec<&str>)> = vec![
        (
            "one run, nothing optional",
            inline_settings(&["only"]),
            json!({}),
            json!({}),
            vec!["only"],
        ),
        (
            "three runs with per-run overrides",
            json!([
                { "runSettingId": "first", "name": "run-first", "priority": 1 },
                { "runSettingId": "second", "outputUri": "s3://omics-emulator-bucket/second" },
                { "runSettingId": "third", "runTags": { "row": "third" } },
            ]),
            json!({ "logLevel": "ALL", "name": "shared-run-name", "priority": 7 }),
            json!({ "batchName": "three-run-batch", "tags": { "env": "test" } }),
            vec!["first", "second", "third"],
        ),
        (
            "dynamic storage and a retention mode",
            inline_settings(&["left", "right"]),
            json!({ "storageType": "DYNAMIC", "retentionMode": "REMOVE" }),
            json!({ "batchName": "dynamic-batch" }),
            vec!["left", "right"],
        ),
    ];

    for (index, (case, settings, shared_extra, batch_extra, expected_settings)) in
        rows.iter().enumerate()
    {
        let body = batch_body(
            &workflow_id,
            &format!("batch-req-{index}"),
            settings,
            shared_extra,
            batch_extra,
        );
        let (status, response) = start_batch(&router, &body).await;
        let batch_id = created_id(case, status, &response);

        // The start's own answer: the identity it minted and the status its documentation
        // names.
        assert!(
            !batch_id.is_empty()
                && batch_id.len() <= 18
                && batch_id.bytes().all(|b| b.is_ascii_digit()),
            "case {case:?}: expected the modelled BatchId (1..18 digits), got {batch_id:?}"
        );
        assert_arn(
            case,
            &member(&response, "arn").unwrap_or_default(),
            BATCH_ARN_RESOURCE,
            &batch_id,
        );
        assert_uuid(case, &member(&response, "uuid").unwrap_or_default());
        assert_members(case, "StartRunBatch", &json!({ "status": CREATING }), &response);
        let expected_tags = batch_extra.get("tags").cloned();
        match &expected_tags {
            Some(tags) => assert_members(
                case,
                "StartRunBatch",
                &json!({ "tags": tags }),
                &response,
            ),
            None => assert_absent(case, &["tags"], &response),
        }

        // `GetBatch` answers from that one record: the identity, the metadata the request
        // carried, and the shared configuration every run of the batch runs under.
        let stored = read_batch(&router, case, &batch_id).await;
        assert_members(
            case,
            "GetBatch",
            &json!({
                "id": batch_id,
                "arn": member(&response, "arn"),
                "uuid": member(&response, "uuid"),
                "totalRuns": expected_settings.len(),
            }),
            &stored,
        );
        match batch_extra.get("batchName") {
            Some(name) => assert_members(case, "GetBatch", &json!({ "name": name }), &stored),
            None => assert_absent(case, &["name"], &stored),
        }
        let shared = stored
            .get("defaultRunSetting")
            .cloned()
            .unwrap_or(Value::Null);
        assert_members(
            case,
            "GetBatch defaultRunSetting",
            &json!({
                "workflowId": workflow_id,
                "roleArn": ROLE_ARN,
                "outputUri": OUTPUT_URI,
                // The shared configuration reports the values the service resolved for a
                // request that named none: a PRIVATE workflow and the run storage the
                // workflow declared.
                "workflowType": "PRIVATE",
                "storageType": shared_extra
                    .get("storageType")
                    .and_then(Value::as_str)
                    .unwrap_or("STATIC"),
            }),
            &shared,
        );
        assert_timestamp(case, "creationTime", &stored);

        // The clock submits the runs the batch planned. Until then nothing is reported as
        // submitted: the pending count is the batch's whole plan.
        let submitting = status_of(case, &stored);
        if submitting != INPROGRESS {
            let summary = stored
                .get("submissionSummary")
                .cloned()
                .unwrap_or(Value::Null);
            assert_members(
                case,
                "GetBatch submissionSummary while being set up",
                &json!({
                    "successfulStartSubmissionCount": 0,
                    "pendingStartSubmissionCount": expected_settings.len(),
                }),
                &summary,
            );
        }

        let in_progress = await_batch_status(&router, &batch_id, INPROGRESS).await;
        assert_timestamp(case, "submittedTime", &in_progress);
        let summary = in_progress
            .get("submissionSummary")
            .cloned()
            .unwrap_or(Value::Null);
        assert_members(
            case,
            "GetBatch submissionSummary",
            &json!({
                "successfulStartSubmissionCount": expected_settings.len(),
                "failedStartSubmissionCount": 0,
                "pendingStartSubmissionCount": 0,
            }),
            &summary,
        );

        // `ListRunsInBatch` maps each `runSettingId` to the run the batch started for it, in
        // the order the request listed them.
        let (status, page) = list_runs_in_batch(&router, &batch_id, "").await;
        let entries = runs_in(case, status, &page);
        assert_eq!(
            setting_ids(&entries),
            *expected_settings,
            "case {case:?}: expected the batch's run settings in request order, got {page:?}"
        );

        // Every run it reports as started EXISTS: the run store serves it under its own id,
        // bound to this batch, and the run listing filtered by the batch reports exactly
        // those runs.
        let mut run_ids = BTreeSet::new();
        for (entry, setting_id) in entries.iter().zip(expected_settings) {
            assert_members(
                case,
                "ListRunsInBatch",
                &json!({ "submissionStatus": "SUCCESS" }),
                entry,
            );
            let run_id = member(entry, "runId").unwrap_or_else(|| {
                panic!("case {case:?}: run setting {setting_id} started no run: {entry:?}")
            });
            assert_arn(
                case,
                &member(entry, "runArn").unwrap_or_default(),
                "run",
                &run_id,
            );
            assert_uuid(case, &member(entry, "runInternalUuid").unwrap_or_default());

            let (status, run) = get_run(&router, &run_id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the batch's run {run_id} must be served by GetRun, got {run:?}"
            );
            assert_members(
                case,
                "GetRun",
                &json!({
                    "batchId": batch_id,
                    "workflowId": workflow_id,
                    "roleArn": ROLE_ARN,
                }),
                &run,
            );
            run_ids.insert(run_id);
        }

        let (status, listing) = list_runs(&router, &format!("?batchId={batch_id}")).await;
        let listed: BTreeSet<String> = items(case, status, &listing)
            .iter()
            .filter_map(|item| member(item, "id"))
            .collect();
        assert_eq!(
            listed, run_ids,
            "case {case:?}: ListRuns filtered by the batch must report exactly its runs, \
             got {listing:?}"
        );
    }
}

#[tokio::test]
async fn a_batch_rests_in_processed_once_its_runs_have_stopped() {
    let case = "processed";
    let router = emulator();
    let (_, batch_id) = batch_on_its_own_workflow(&router, case, &["alpha", "beta"]).await;

    // The last step is owed by the batch's RUNS: once each of them has stopped, the batch
    // rests in `PROCESSED` and reports the instant that happened.
    let processed = await_batch_status(&router, &batch_id, PROCESSED).await;
    let processed_time = assert_timestamp(case, "processedTime", &processed);
    let submitted_time = assert_timestamp(case, "submittedTime", &processed);
    assert!(
        submitted_time <= processed_time,
        "case {case:?}: expected submittedTime {submitted_time} at or before \
         processedTime {processed_time}, got {processed:?}"
    );
    let summary = processed.get("runSummary").cloned().unwrap_or(Value::Null);
    // Every count comes from the run store: a workflow this emulator holds no definition
    // content for ends its runs in the modelled failure status, so that is where the
    // batch's two runs are counted.
    assert_members(
        case,
        "GetBatch runSummary",
        &json!({ "failedRunCount": 2 }),
        &summary,
    );
    assert_absent(case, &["failureReason", "failedTime"], &processed);

    // A read changes nothing: a second read reports the same record.
    let again = read_batch(&router, case, &batch_id).await;
    assert_eq!(
        again, processed,
        "case {case:?}: reading a settled batch must report the same record"
    );
}

#[tokio::test]
async fn a_cancel_stops_the_batch_and_its_runs_and_is_refused_afterwards() {
    let case = "cancel";
    let router = emulator();
    let (_, batch_id) = batch_on_its_own_workflow(&router, case, &["one", "two"]).await;

    // Cancel is admitted while the batch is live: wait for a state the operation documents
    // as cancellable ("Cancel is only allowed on batches in PENDING, SUBMITTING, or
    // INPROGRESS state") rather than racing the clock.
    await_batch_status(&router, &batch_id, INPROGRESS).await;
    let (status, body) = cancel_batch(&router, &batch_id).await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected the modelled 202 for CancelRunBatch, got {body:?}"
    );
    assert_eq!(
        body,
        json!({}),
        "case {case:?}: CancelRunBatch models no output member, so its body is the empty \
         object, got {body:?}"
    );

    let cancelled = await_batch_status(&router, &batch_id, CANCELLED).await;
    let summary = cancelled
        .get("submissionSummary")
        .cloned()
        .unwrap_or(Value::Null);
    assert_members(
        case,
        "GetBatch submissionSummary",
        &json!({ "successfulCancelSubmissionCount": 2 }),
        &summary,
    );

    // Each run the batch had submitted was asked to go no further, which is the cancel
    // `CancelRun` applies to one run: every one of them rests in the cancelled end state.
    let (status, page) = list_runs_in_batch(&router, &batch_id, "").await;
    let entries = runs_in(case, status, &page);
    for entry in &entries {
        assert_members(
            case,
            "ListRunsInBatch",
            &json!({ "submissionStatus": "CANCEL_SUCCESS" }),
            entry,
        );
        let run_id = member(entry, "runId").unwrap_or_default();
        let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
        loop {
            let (status, run) = get_run(&router, &run_id).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the batch's run {run_id} must still be served, got {run:?}"
            );
            if member(&run, "status").as_deref() == Some(CANCELLED) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "case {case:?}: run {run_id} of a cancelled batch must reach {CANCELLED} \
                 within {SETTLE_DEADLINE:?}, last read {run:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    // A batch that has settled admits no cancel: the request does not apply to it as it
    // stands, which is the modelled 400 naming the state it is in.
    let (status, body) = cancel_batch(&router, &batch_id).await;
    assert_eq!(
        status, 400,
        "case {case:?}: a cancelled batch must admit no second cancel, got {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {body:?}"
    );
    let message = member(&body, "message").unwrap_or_default();
    assert!(
        message.contains(&batch_id) && message.contains(CANCELLED),
        "case {case:?}: the refusal must name the batch and the state it is in, \
         got {message:?}"
    );
}

#[tokio::test]
async fn a_delete_is_admitted_only_once_the_batch_has_settled() {
    let case = "delete";
    let router = emulator();
    let (_, batch_id) = batch_on_its_own_workflow(&router, case, &["only"]).await;

    // A delete issued while the batch is still live is refused, and the refusal leaves the
    // record in place. Pairing the answer with the state the batch is in asserts the rule
    // whichever side of the clock the call landed on: the batch is owed a terminal status
    // shortly after it starts, so a stalled runner could meet the settled batch instead.
    let before = read_batch(&router, case, &batch_id).await;
    let live = !TERMINAL_BATCH_STATUSES.contains(&status_of(case, &before).as_str());
    let (status, body) = delete_batch(&router, &batch_id).await;
    if live {
        assert_eq!(
            status, 400,
            "case {case:?}: a live batch must not be deletable, got {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body:?}"
        );
        let message = member(&body, "message").unwrap_or_default();
        assert!(
            message.contains(&batch_id),
            "case {case:?}: the refusal must name the batch, got {message:?}"
        );
        read_batch(&router, case, &batch_id).await;
    } else {
        assert_eq!(
            status, 202,
            "case {case:?}: a settled batch must be deletable, got {body:?}"
        );
    }

    // Once the batch has settled the delete is admitted, and it takes ONLY the batch: "This
    // operation does not delete the individual workflow runs."
    let processed = await_batch_status(&router, &batch_id, PROCESSED).await;
    let (status, page) = list_runs_in_batch(&router, &batch_id, "").await;
    let run_ids: Vec<String> = runs_in(case, status, &page)
        .iter()
        .filter_map(|entry| member(entry, "runId"))
        .collect();
    assert!(
        !run_ids.is_empty(),
        "case {case:?}: the batch must report the run it started, got {processed:?}"
    );

    let (status, body) = delete_batch(&router, &batch_id).await;
    assert_eq!(
        status, 202,
        "case {case:?}: a settled batch must be deletable, got {body:?}"
    );

    // "After DeleteBatch completes, the batch metadata is no longer accessible. You cannot
    // call GetBatch, ListRunsInBatch, DeleteRunBatch, or CancelRunBatch on a deleted batch."
    for (operation, answer) in [
        ("GetBatch", get_batch(&router, &batch_id).await),
        (
            "ListRunsInBatch",
            list_runs_in_batch(&router, &batch_id, "").await,
        ),
        ("CancelRunBatch", cancel_batch(&router, &batch_id).await),
        ("DeleteBatch", delete_batch(&router, &batch_id).await),
    ] {
        let (status, body) = answer;
        assert_eq!(
            status, 404,
            "case {case:?}: {operation} on a deleted batch must be the modelled 404, \
             got {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: {operation} expected ResourceNotFoundException, got {body:?}"
        );
        assert_eq!(
            member(&body, "message").as_deref(),
            Some(format!("Batch {batch_id} not found").as_str()),
            "case {case:?}: {operation} unexpected refusal message, got {body:?}"
        );
    }

    // The runs the batch started are resources of their own, with their own delete, so they
    // are still served.
    for run_id in &run_ids {
        let (status, run) = get_run(&router, run_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: run {run_id} must survive its batch's delete, got {run:?}"
        );
        assert_members(
            case,
            "GetRun",
            &json!({ "batchId": batch_id, "status": RUN_FAILED }),
            &run,
        );
    }
}

#[tokio::test]
async fn an_unresolvable_reference_is_the_modelled_404_and_a_bad_request_the_modelled_400() {
    let router = emulator();
    let workflow_id = workflow_for_runs(&router, "refusals").await;

    // A workflow a delete has reclaimed is an id this store no longer holds, so a batch
    // naming it answers as one naming an id it never held.
    let reclaimed = workflow_for_runs(&router, "reclaimed").await;
    let (status, body) = delete_workflow(&router, &reclaimed).await;
    assert_eq!(status, 202, "the spare workflow must be deletable, got {body:?}");

    // The table spans the ways a batch can name something that does not resolve: the kinds of
    // reference, the ids the modelled patterns admit, and the resource each refusal is about.
    let not_found: Vec<(&str, Value, String)> = vec![
        (
            "a workflow id this store never held",
            json!({ "workflowId": "1" }),
            "Workflow 1 not found".to_string(),
        ),
        (
            "the widest workflow id the model admits",
            json!({ "workflowId": "9".repeat(18) }),
            format!("Workflow {} not found", "9".repeat(18)),
        ),
        (
            "a deleted workflow",
            json!({ "workflowId": reclaimed.clone() }),
            format!("Workflow {reclaimed} not found"),
        ),
        (
            "a workflow owned by another account",
            json!({ "workflowOwnerId": "123456789012" }),
            format!("Workflow {workflow_id} not found"),
        ),
        (
            "a run group id no group carries",
            json!({ "runGroupId": "4242424" }),
            "Run group 4242424 not found".to_string(),
        ),
        (
            "a run cache id no cache carries",
            json!({ "cacheId": "4242424" }),
            "Run cache 4242424 not found".to_string(),
        ),
    ];
    for (index, (case, shared_extra, message)) in not_found.iter().enumerate() {
        let body = batch_body(
            &workflow_id,
            &format!("not-found-{index}"),
            &inline_settings(&["only"]),
            shared_extra,
            &json!({}),
        );
        let (status, response) = start_batch(&router, &body).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the modelled 404, got {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {response:?}"
        );
        assert_eq!(
            member(&response, "message").as_deref(),
            Some(message.as_str()),
            "case {case:?}: unexpected refusal message, got {response:?}"
        );
    }

    // A request this service cannot turn into runs at all is the modelled 400: a run with no
    // destination, and a `runSettingId` that names two of the batch's runs and so correlates
    // neither.
    let refused: Vec<(&str, Value, Value)> = vec![
        (
            "no outputUri anywhere",
            json!({ "outputUri": Value::Null }),
            inline_settings(&["only"]),
        ),
        (
            "a repeated runSettingId",
            json!({}),
            inline_settings(&["twice", "twice"]),
        ),
    ];
    for (index, (case, shared_extra, settings)) in refused.iter().enumerate() {
        let mut body = batch_body(
            &workflow_id,
            &format!("refused-{index}"),
            settings,
            &json!({}),
            &json!({}),
        );
        // `outputUri` is removed rather than overridden: the modelled member admits no null.
        if shared_extra.get("outputUri").is_some() {
            body.get_mut("defaultRunSetting")
                .and_then(Value::as_object_mut)
                .expect("the shared configuration is an object")
                .remove("outputUri");
        }
        let (status, response) = start_batch(&router, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the modelled 400, got {response:?}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {response:?}"
        );
    }

    // And an id no batch carries is the modelled 404 for every operation that resolves one.
    for (case, id) in [
        ("never minted", "1".to_string()),
        ("the widest id the model admits", "9".repeat(18)),
        ("a workflow id", workflow_id.clone()),
    ] {
        let (status, body) = get_batch(&router, &id).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected the modelled 404 for batch id {id:?}, got {body:?}"
        );
        assert_eq!(
            member(&body, "message").as_deref(),
            Some(format!("Batch {id} not found").as_str()),
            "case {case:?}: unexpected refusal message, got {body:?}"
        );
    }
}

#[tokio::test]
async fn a_repeated_request_id_names_the_one_batch() {
    let case = "idempotent";
    let router = emulator();
    let workflow_id = workflow_for_runs(&router, "idempotent").await;
    let token = "batch-token";

    let first = batch_body(
        &workflow_id,
        token,
        &inline_settings(&["original"]),
        &json!({ "name": "shared-original" }),
        &json!({ "batchName": "original-batch", "tags": { "take": "first" } }),
    );
    let (status, response) = start_batch(&router, &first).await;
    let batch_id = created_id(case, status, &response);
    let created = read_batch(&router, case, &batch_id).await;

    // The token names the batch it created: a repeated one answers with THAT batch — the same
    // id, ARN and UUID — and adds no second batch, whether the request repeats the first one
    // or differs from it.
    let rows: Vec<(&str, Value)> = vec![
        ("the same request again", first.clone()),
        (
            "a differing request under the same token",
            batch_body(
                &workflow_id,
                token,
                &inline_settings(&["replacement"]),
                &json!({ "name": "shared-replacement", "outputUri": "s3://omics-emulator-bucket/elsewhere" }),
                &json!({ "batchName": "replacement-batch", "tags": { "take": "second" } }),
            ),
        ),
    ];
    for (row, body) in &rows {
        let (status, response) = start_batch(&router, body).await;
        assert_eq!(
            status, 201,
            "case {row:?}: expected 201 from the repeated start, got {response:?}"
        );
        assert_members(
            row,
            "StartRunBatch",
            &json!({
                "id": batch_id,
                "arn": member(&created, "arn"),
                "uuid": member(&created, "uuid"),
            }),
            &response,
        );

        // The batch keeps the identity AND the metadata the call that created it set.
        let stored = read_batch(&router, row, &batch_id).await;
        assert_members(
            row,
            "GetBatch",
            &json!({
                "name": member(&created, "name"),
                "tags": created.get("tags").cloned().unwrap_or(Value::Null),
                "creationTime": created.get("creationTime").cloned().unwrap_or(Value::Null),
                "defaultRunSetting": created
                    .get("defaultRunSetting")
                    .cloned()
                    .unwrap_or(Value::Null),
            }),
            &stored,
        );

        let (status, page) = list_batch(&router, "").await;
        let listed: Vec<String> = items(row, status, &page)
            .iter()
            .filter_map(|item| member(item, "id"))
            .collect();
        assert_eq!(
            listed,
            vec![batch_id.clone()],
            "case {row:?}: a repeated requestId must leave ONE batch, got {page:?}"
        );
    }

    // The runs the batch submits are the ones the latest call under that token listed, and
    // they are submitted ONCE: the batch started exactly one run.
    let in_progress = await_batch_status(&router, &batch_id, INPROGRESS).await;
    assert_members(
        case,
        "GetBatch",
        &json!({ "totalRuns": 1 }),
        &in_progress,
    );
    let (status, page) = list_runs_in_batch(&router, &batch_id, "").await;
    let entries = runs_in(case, status, &page);
    assert_eq!(
        setting_ids(&entries),
        vec!["replacement".to_string()],
        "case {case:?}: expected the run settings of the latest call, got {page:?}"
    );

    // Once the batch HAS submitted its runs, a repeated token changes nothing about it.
    let (status, response) = start_batch(&router, &rows[0].1).await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from the repeated start, got {response:?}"
    );
    assert_members(case, "StartRunBatch", &json!({ "id": batch_id }), &response);
    let (status, page) = list_runs_in_batch(&router, &batch_id, "").await;
    assert_eq!(
        setting_ids(&runs_in(case, status, &page)),
        vec!["replacement".to_string()],
        "case {case:?}: a repeated start must not re-plan a batch that has submitted its \
         runs, got {page:?}"
    );
}

#[tokio::test]
async fn the_batch_listing_pages_and_filters_over_the_stored_batches() {
    let case = "listing";
    let router = emulator();
    let workflow_id = workflow_for_runs(&router, "listing").await;

    // A run group to filter by, created through its own operation so the filter resolves a
    // record this emulator really holds.
    let (status, group) = crate::run_groups::create_group(
        &router,
        &json!({ "requestId": "listing-group", "name": "listing-group" }),
    )
    .await;
    let group_id = created_id("the listing's run group", status, &group);

    let mut ids = Vec::new();
    for (index, (name, shared_extra)) in [
        ("first-batch", json!({})),
        ("second-batch", json!({ "runGroupId": group_id.clone() })),
        ("third-batch", json!({})),
    ]
    .iter()
    .enumerate()
    {
        let body = batch_body(
            &workflow_id,
            &format!("listing-{index}"),
            &inline_settings(&["only"]),
            shared_extra,
            &json!({ "batchName": name }),
        );
        let (status, response) = start_batch(&router, &body).await;
        ids.push(created_id(name, status, &response));
    }

    // The store's key order IS creation order, so the listing enumerates the batches in the
    // order they were started.
    let (status, page) = list_batch(&router, "").await;
    let listed: Vec<String> = items(case, status, &page)
        .iter()
        .filter_map(|item| member(item, "id"))
        .collect();
    assert_eq!(
        listed, ids,
        "case {case:?}: expected every batch in creation order, got {page:?}"
    );
    let first_item = items(case, status, &page)[0].clone();
    assert_members(
        case,
        "ListBatch",
        &json!({
            "id": ids[0],
            "name": "first-batch",
            "totalRuns": 1,
            "workflowId": workflow_id,
        }),
        &first_item,
    );
    assert_timestamp(case, "createdAt", &first_item);

    // Each filter narrows the listing to the batches carrying exactly that value.
    for (row, query, expected) in [
        ("by name", "?name=second-batch".to_string(), vec![ids[1].clone()]),
        (
            "by a name no batch carries",
            "?name=no-such-batch".to_string(),
            Vec::new(),
        ),
        (
            "by run group",
            format!("?runGroupId={group_id}"),
            vec![ids[1].clone()],
        ),
        (
            "by a status no batch holds",
            "?status=RUNS_DELETED".to_string(),
            Vec::new(),
        ),
    ] {
        let (status, page) = list_batch(&router, &query).await;
        let listed: Vec<String> = items(row, status, &page)
            .iter()
            .filter_map(|item| member(item, "id"))
            .collect();
        assert_eq!(
            listed, expected,
            "case {row:?}: ListBatch{query:?} must report exactly {expected:?}, got {page:?}"
        );
    }

    // One batch per page: the token names where the next page resumes, and the last page
    // carries none.
    let mut paged = Vec::new();
    let mut query = "?maxItems=1".to_string();
    loop {
        let (status, page) = list_batch(&router, &query).await;
        let items = items(case, status, &page);
        assert!(
            items.len() <= 1,
            "case {case:?}: a page of one must carry at most one batch, got {page:?}"
        );
        paged.extend(items.iter().filter_map(|item| member(item, "id")));
        match member(&page, "nextToken") {
            Some(token) => query = format!("?maxItems=1&startingToken={token}"),
            None => break,
        }
    }
    assert_eq!(
        paged, ids,
        "case {case:?}: paging must walk every batch exactly once in creation order"
    );

    // A token this listing did not issue is the modelled 400 rather than a page from
    // somewhere else.
    let (status, body) = list_batch(&router, "?startingToken=not-a-token").await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the modelled 400 for a foreign token, got {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {body:?}"
    );

    // `ListRunsInBatch` supports "only one filter per call", and each filter it does support
    // narrows the batch's own runs.
    let (status, page) = list_runs_in_batch(&router, &ids[0], "?runSettingId=only").await;
    assert_eq!(
        setting_ids(&runs_in(case, status, &page)),
        vec!["only".to_string()],
        "case {case:?}: expected the run setting the filter names, got {page:?}"
    );
    let (status, page) = list_runs_in_batch(&router, &ids[0], "?runSettingId=other").await;
    assert!(
        runs_in(case, status, &page).is_empty(),
        "case {case:?}: a filter no run of the batch matches must report none, got {page:?}"
    );
    let (status, body) =
        list_runs_in_batch(&router, &ids[0], "?runSettingId=only&runId=1000500").await;
    assert_eq!(
        status, 400,
        "case {case:?}: two filters at once must be the modelled 400, got {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {body:?}"
    );
}
