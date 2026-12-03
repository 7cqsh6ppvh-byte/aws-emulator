// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `GetTask`.
//!
//! The rules under test:
//!
//! * `GetTask` reports the one task its path names — the point of the parameter space its
//!   step's template declared — carrying that task's own id, the parameters it runs with,
//!   the run it is in, how many of its runs failed and were retried, and the instants that
//!   run started, ended and was last changed; the creating call of its job is what created
//!   it;
//! * a task is reached only through its own step, job, queue and farm, so each level this
//!   emulator does not hold is a 404 `ResourceNotFoundException` naming that level, and a
//!   task of another step — or an index past the step's parameter space — is a 404 naming
//!   the task;
//! * the single read agrees with the collection read: every member `GetTask` reports for a
//!   task is the member `ListTasks` reports in that task's summary;
//! * reading a task is a read: a second call answers the same thing.
//!
//! The harness (`Emulator`) and the fleet and worker helpers are the ones the other suites
//! drive the service with, so these tests go through routing, deserialization, constraint
//! validation, the handler and serialization, exactly as the router does in production.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::farm_queue_job::{absent_id, error_code, string_at, Emulator};
use crate::fleet::create_fleet;
use crate::worker::started_worker;

/// How long a test waits for a condition the clock owes before it gives up.
///
/// Generous on purpose: every wait here polls for the CONDITION and returns as soon as it
/// holds, so this bounds only a run in which the emulator never gets there.
const CONDITION_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop waits between looks.
const POLL_PAUSE: Duration = Duration::from_millis(20);

/// The members `GetTask` and a `ListTasks` summary both carry, from
/// `smithy_query(query="operation", operation="GetTask")` and
/// `smithy_query(query="shape", shape="TaskSummary")`: every member of the single read's
/// output, which is exactly the summary's own set.
const SHARED_MEMBERS: &[&str] = &[
    "taskId",
    "createdAt",
    "createdBy",
    "runStatus",
    "targetRunStatus",
    "failureRetryCount",
    "startedAt",
    "endedAt",
    "updatedAt",
    "updatedBy",
    "latestSessionActionId",
    "parameters",
];

/// Collection path of the task resource, from
/// `smithy_query(query="operation", operation="ListTasks")`:
/// `GET /2023-10-12/farms/{farmId}/queues/{queueId}/jobs/{jobId}/steps/{stepId}/tasks`.
fn tasks_path(farm_id: &str, queue_id: &str, job_id: &str, step_id: &str) -> String {
    format!("/2023-10-12/farms/{farm_id}/queues/{queue_id}/jobs/{job_id}/steps/{step_id}/tasks")
}

/// Instance path of the task resource, from
/// `smithy_query(query="operation", operation="GetTask")`: the collection above with the
/// `{taskId}` label appended.
fn task_path(farm_id: &str, queue_id: &str, job_id: &str, step_id: &str, task_id: &str) -> String {
    format!("{}/{task_id}", tasks_path(farm_id, queue_id, job_id, step_id))
}

/// An Open Job Description job template declaring `steps`, written in JSON.
fn template(name: &str, steps: Value) -> String {
    json!({
        "specificationVersion": "jobtemplate-2023-09",
        "name": name,
        "steps": steps,
    })
    .to_string()
}

/// One step with no parameter space: one task, with no parameters.
fn bare_step(name: &str) -> Value {
    json!({
        "name": name,
        "script": {"actions": {"onRun": {"command": "echo"}}},
    })
}

/// One step whose parameter space declares `definitions`.
fn parameter_space_step(name: &str, definitions: Value) -> Value {
    json!({
        "name": name,
        "parameterSpace": {"taskParameterDefinitions": definitions},
        "script": {"actions": {"onRun": {"command": "echo"}}},
    })
}

/// The id of the task at `index` of `step_id`, as the modeled `TaskId` pattern
/// `^task-[0-9a-f]{32}-(0|([1-9][0-9]{0,9}))$` spells it: the step's 32 hex characters with
/// the index of the task appended.
fn task_id_of(step_id: &str, index: usize) -> String {
    let hex = step_id.strip_prefix("step-").unwrap_or(step_id);
    format!("task-{hex}-{index}")
}

/// A farm, a queue, and a fleet scheduling that queue's work: the arrangement in which a
/// created job settles on the run status it was submitted with instead of being reconciled
/// away as one no fleet can pick up.
struct Scheduled {
    emulator: Emulator,
    farm_id: String,
    queue_id: String,
    fleet_id: String,
}

impl Scheduled {
    async fn new(name: &str) -> Self {
        let emulator = Emulator::new();
        let farm_id = emulator.farm(name).await;
        let queue_id = emulator.queue(&farm_id, name).await;
        let fleet_id = create_fleet(&emulator, &farm_id, name).await;
        let (status, body) = emulator
            .call(
                "PUT",
                &format!("/2023-10-12/farms/{farm_id}/queue-fleet-associations"),
                Some(json!({"queueId": queue_id, "fleetId": fleet_id})),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "CreateQueueFleetAssociation {name}: expected 200, got {status} with {body}"
        );
        Self {
            emulator,
            farm_id,
            queue_id,
            fleet_id,
        }
    }

    /// Create a job from the template declaring `steps` and return its id.
    async fn job(&self, name: &str, steps: Value) -> String {
        let (status, created) = self
            .emulator
            .post(
                &format!(
                    "/2023-10-12/farms/{}/queues/{}/jobs",
                    self.farm_id, self.queue_id
                ),
                json!({
                    "template": template(name, steps),
                    "templateType": "JSON",
                    "priority": 50,
                }),
            )
            .await;
        assert_eq!(
            status, 201,
            "CreateJob {name}: expected 201, got {status} with {created}"
        );
        string_at(&created, "jobId")
    }

    /// Poll `GetJob` until the member `member` reads `wanted`, and answer the job then.
    ///
    /// The moves a created job makes are owed by the clock, so this waits for the CONDITION
    /// rather than for a span: it looks again until the job is there or the deadline passes.
    async fn job_until(&self, case: &str, job_id: &str, member: &str, wanted: &str) -> Value {
        let path = format!(
            "/2023-10-12/farms/{}/queues/{}/jobs/{job_id}",
            self.farm_id, self.queue_id
        );
        let deadline = Instant::now() + CONDITION_DEADLINE;
        loop {
            let (status, job) = self.emulator.get(&path).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected GetJob to answer 200, got {status} with {job}"
            );
            if job.get(member).and_then(Value::as_str) == Some(wanted) {
                return job;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {member} {wanted:?} within the deadline, last read {job}"
            );
            tokio::time::sleep(POLL_PAUSE).await;
        }
    }

    /// The step ids `ListSteps` reports for `job_id`, in declared order.
    async fn step_ids(&self, case: &str, job_id: &str) -> Vec<String> {
        let path = format!(
            "/2023-10-12/farms/{}/queues/{}/jobs/{job_id}/steps",
            self.farm_id, self.queue_id
        );
        let (status, body) = self.emulator.get(&path).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListSteps to answer 200, got {status} with {body}"
        );
        body["steps"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a steps list in {body}"))
            .iter()
            .map(|summary| string_at(summary, "stepId"))
            .collect()
    }

    /// `GetTask` for `task_id`, which must succeed.
    async fn get_task(&self, case: &str, job_id: &str, step_id: &str, task_id: &str) -> Value {
        let (status, body) = self
            .emulator
            .get(&task_path(
                &self.farm_id,
                &self.queue_id,
                job_id,
                step_id,
                task_id,
            ))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetTask to answer 200, got {status} with {body}"
        );
        body
    }

    /// The summaries `ListTasks` reports for `step_id`, in enumerated order.
    async fn list_tasks(&self, case: &str, job_id: &str, step_id: &str) -> Vec<Value> {
        let (status, body) = self
            .emulator
            .get(&tasks_path(&self.farm_id, &self.queue_id, job_id, step_id))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListTasks to answer 200, got {status} with {body}"
        );
        body["tasks"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a tasks list in {body}"))
            .clone()
    }
}

/// A task's `parameters`, in an order a comparison does not depend on: each name mapped to
/// the `TaskParameterValue` member it carries and that member's text.
fn parameters_of(task: &Value) -> BTreeMap<String, (String, String)> {
    task.get("parameters")
        .and_then(Value::as_object)
        .map(|parameters| {
            parameters
                .iter()
                .map(|(name, value)| {
                    let (member, text) = value
                        .as_object()
                        .and_then(|value| value.iter().next())
                        .map(|(member, text)| {
                            (member.clone(), text.as_str().unwrap_or_default().to_string())
                        })
                        .unwrap_or_default();
                    (name.clone(), (member, text))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One expected point of a parameter space: each parameter's name, the
/// `TaskParameterValue` member its declared type maps to, and the text it carries.
fn point(entries: &[(&str, &str, &str)]) -> BTreeMap<String, (String, String)> {
    entries
        .iter()
        .map(|(name, member, text)| (name.to_string(), (member.to_string(), text.to_string())))
        .collect()
}

/// One row of the table below: the case, the single step its template declares, and the
/// parameters of each task that step's space enumerates, in enumerated order.
type EnumeratedCase = (
    &'static str,
    Value,
    Vec<BTreeMap<String, (String, String)>>,
);

#[tokio::test]
async fn get_task_reports_the_point_of_the_parameter_space_it_stands_for() {
    let scheduled = Scheduled::new("get-task").await;

    // The rule: the task a path names is the point of its step's declared parameter space at
    // that index, and the read reports that point's parameters, the run the task is in and
    // the creating call of its job. The rows differ along what the rule generalises over:
    // whether a space is declared at all, how many parameters it declares, how many values
    // each declares, the form the range is written in, and the declared type each value is
    // carried as — `INT`/`FLOAT`/`STRING`/`PATH` map to the `int`/`float`/`string`/`path`
    // members of `TaskParameterValue`, from
    // `smithy_query(query="shape", shape="TaskParameterValue")`.
    let cases: Vec<EnumeratedCase> = vec![
        (
            "a step with no parameter space runs once with no parameters",
            bare_step("Solo"),
            vec![BTreeMap::new()],
        ),
        (
            "one INT parameter listed as a range array",
            parameter_space_step(
                "Frames",
                json!([{"name": "Frame", "type": "INT", "range": [1, 2, 3]}]),
            ),
            vec![
                point(&[("Frame", "int", "1")]),
                point(&[("Frame", "int", "2")]),
                point(&[("Frame", "int", "3")]),
            ],
        ),
        (
            "two parameters: the product, the last varying fastest",
            parameter_space_step(
                "Tiles",
                json!([
                    {"name": "Frame", "type": "INT", "range": [7, 8]},
                    {"name": "Side", "type": "STRING", "range": ["left", "right"]},
                ]),
            ),
            vec![
                point(&[("Frame", "int", "7"), ("Side", "string", "left")]),
                point(&[("Frame", "int", "7"), ("Side", "string", "right")]),
                point(&[("Frame", "int", "8"), ("Side", "string", "left")]),
                point(&[("Frame", "int", "8"), ("Side", "string", "right")]),
            ],
        ),
        (
            "an INT range expression declaring a stride",
            parameter_space_step(
                "Strided",
                json!([{"name": "Frame", "type": "INT", "range": "1-5:2"}]),
            ),
            vec![
                point(&[("Frame", "int", "1")]),
                point(&[("Frame", "int", "3")]),
                point(&[("Frame", "int", "5")]),
            ],
        ),
        (
            "a FLOAT and a PATH parameter, a type the issue did not cite",
            parameter_space_step(
                "Mixed",
                json!([
                    {"name": "Scale", "type": "FLOAT", "range": ["0.5", "1.25"]},
                    {"name": "Scene", "type": "PATH", "range": ["/assets/a.blend"]},
                ]),
            ),
            vec![
                point(&[
                    ("Scale", "float", "0.5"),
                    ("Scene", "path", "/assets/a.blend"),
                ]),
                point(&[
                    ("Scale", "float", "1.25"),
                    ("Scene", "path", "/assets/a.blend"),
                ]),
            ],
        ),
    ];

    for (case, step, expected) in &cases {
        let job_id = scheduled.job("enumerated", json!([step])).await;
        // Once the job's creation has converged its tasks carry the status it was submitted
        // with, which is the default `READY`: the one state every row can be read in.
        let job = scheduled
            .job_until(case, &job_id, "lifecycleStatus", "CREATE_COMPLETE")
            .await;
        let step_ids = scheduled.step_ids(case, &job_id).await;
        assert_eq!(
            step_ids.len(),
            1,
            "case {case:?}: expected the one declared step, got {step_ids:?}"
        );
        let step_id = &step_ids[0];

        for (index, wanted) in expected.iter().enumerate() {
            let task_id = task_id_of(step_id, index);
            let task = scheduled.get_task(case, &job_id, step_id, &task_id).await;

            assert_eq!(
                task.get("taskId").and_then(Value::as_str),
                Some(task_id.as_str()),
                "case {case:?}: expected the read to report the task its path named, got {task}"
            );
            assert_eq!(
                parameters_of(&task),
                *wanted,
                "case {case:?}: expected the parameters of point {index}, got {task}"
            );
            assert_eq!(
                task.get("runStatus").and_then(Value::as_str),
                Some("READY"),
                "case {case:?}: expected task {index} to carry the status the job settled \
                 on, got {task}"
            );
            assert_eq!(
                task.get("failureRetryCount").and_then(Value::as_i64),
                Some(0),
                "case {case:?}: expected no retries on task {index} before anything ran, \
                 got {task}"
            );
            // Nothing has run the task, so its run has neither started nor ended and no
            // session action has been assigned to it, and the job's lifecycle has settled,
            // so no target is being worked towards.
            assert!(
                task.get("startedAt").is_none()
                    && task.get("endedAt").is_none()
                    && task.get("latestSessionActionId").is_none(),
                "case {case:?}: expected no run members on task {index} before anything \
                 ran, got {task}"
            );
            assert!(
                task.get("targetRunStatus").is_none(),
                "case {case:?}: expected no target once the lifecycle settled on task \
                 {index}, got {task}"
            );
            assert!(
                task.get("updatedAt").is_none() && task.get("updatedBy").is_none(),
                "case {case:?}: expected no update members on task {index} before an \
                 update, got {task}"
            );
            // The tasks are minted by the call that created the job, so that call is what
            // created them.
            assert_eq!(
                (
                    task.get("createdAt").cloned(),
                    task.get("createdBy").cloned(),
                ),
                (job.get("createdAt").cloned(), job.get("createdBy").cloned()),
                "case {case:?}: expected the creating call of the job on task {index}, got \
                 {task} against {job}"
            );

            // A read does not change what the next reader sees.
            let again = scheduled.get_task(case, &job_id, step_id, &task_id).await;
            assert_eq!(
                again, task,
                "case {case:?}: a second GetTask answered differently on task {index}: \
                 {task} then {again}"
            );
        }

        // Every member the single read reports for a task is the member the collection read
        // reports in that task's summary: two readers of one task, one answer.
        let summaries = scheduled.list_tasks(case, &job_id, step_id).await;
        assert_eq!(
            summaries.len(),
            expected.len(),
            "case {case:?}: expected one summary per enumerated point, got {summaries:?}"
        );
        for (index, summary) in summaries.iter().enumerate() {
            let task_id = string_at(summary, "taskId");
            let task = scheduled.get_task(case, &job_id, step_id, &task_id).await;
            for member in SHARED_MEMBERS {
                assert_eq!(
                    task.get(member).cloned(),
                    summary.get(member).cloned(),
                    "case {case:?}: expected GetTask and ListTasks to agree on {member} of \
                     task {index}, got {task} against {summary}"
                );
            }
        }
    }
}

#[tokio::test]
async fn get_task_is_reached_only_through_its_own_step_job_queue_and_farm() {
    let scheduled = Scheduled::new("own-step").await;
    let other_queue_id = scheduled.emulator.queue(&scheduled.farm_id, "other").await;

    let case = "nesting";
    let job_id = scheduled
        .job(
            "own-step",
            json!([
                bare_step("Solo"),
                parameter_space_step(
                    "Frames",
                    json!([{"name": "Frame", "type": "INT", "range": [1, 2, 3]}]),
                ),
            ]),
        )
        .await;
    let other_job_id = scheduled.job("other", json!([bare_step("Other")])).await;
    for job in [&job_id, &other_job_id] {
        scheduled
            .job_until(case, job, "lifecycleStatus", "CREATE_COMPLETE")
            .await;
    }
    let step_ids = scheduled.step_ids(case, &job_id).await;
    let other_step_ids = scheduled.step_ids(case, &other_job_id).await;

    let no_farm = absent_id("farm", "0000000000000000000000000000000a");
    let no_queue = absent_id("queue", "0000000000000000000000000000000b");
    let no_job = absent_id("job", "0000000000000000000000000000000c");
    let no_step = absent_id("step", "0000000000000000000000000000000d");
    // A task id that is well formed for the modeled `TaskId` pattern and belongs to no step
    // this emulator holds.
    let no_task = format!("task-{}-0", "0".repeat(31) + "e");
    // The index one past the parameter space of the three-point step: a task its step does
    // not hold.
    let past_the_space = task_id_of(&step_ids[1], 3);
    // A task of the OTHER step of the same job, read under the first step's path.
    let other_steps_task = task_id_of(&step_ids[1], 0);

    // The rule: every level of the path is reported as itself when this emulator does not
    // hold it, and a task reached through a step that does not hold it is not found.
    let cases: Vec<(&str, String, &str, String)> = vec![
        (
            "an unheld farm",
            task_path(
                &no_farm,
                &scheduled.queue_id,
                &job_id,
                &step_ids[0],
                &task_id_of(&step_ids[0], 0),
            ),
            "farm",
            no_farm.clone(),
        ),
        (
            "an unheld queue",
            task_path(
                &scheduled.farm_id,
                &no_queue,
                &job_id,
                &step_ids[0],
                &task_id_of(&step_ids[0], 0),
            ),
            "queue",
            no_queue.clone(),
        ),
        (
            "an unheld job",
            task_path(
                &scheduled.farm_id,
                &scheduled.queue_id,
                &no_job,
                &step_ids[0],
                &task_id_of(&step_ids[0], 0),
            ),
            "job",
            no_job.clone(),
        ),
        (
            "an unheld step",
            task_path(
                &scheduled.farm_id,
                &scheduled.queue_id,
                &job_id,
                &no_step,
                &task_id_of(&no_step, 0),
            ),
            "step",
            no_step.clone(),
        ),
        (
            "a task of no step at all",
            task_path(
                &scheduled.farm_id,
                &scheduled.queue_id,
                &job_id,
                &step_ids[0],
                &no_task,
            ),
            "task",
            no_task.clone(),
        ),
        (
            "an index past the step's parameter space",
            task_path(
                &scheduled.farm_id,
                &scheduled.queue_id,
                &job_id,
                &step_ids[1],
                &past_the_space,
            ),
            "task",
            past_the_space.clone(),
        ),
        (
            "a task of another step of the same job",
            task_path(
                &scheduled.farm_id,
                &scheduled.queue_id,
                &job_id,
                &step_ids[0],
                &other_steps_task,
            ),
            "task",
            other_steps_task.clone(),
        ),
        (
            "a step of another job of the same queue",
            task_path(
                &scheduled.farm_id,
                &scheduled.queue_id,
                &job_id,
                &other_step_ids[0],
                &task_id_of(&other_step_ids[0], 0),
            ),
            "step",
            other_step_ids[0].clone(),
        ),
        (
            "a job of another queue of the same farm",
            task_path(
                &scheduled.farm_id,
                &other_queue_id,
                &job_id,
                &step_ids[0],
                &task_id_of(&step_ids[0], 0),
            ),
            "job",
            job_id.clone(),
        ),
    ];
    for (case, path, resource_type, resource_id) in &cases {
        let (status, body) = scheduled.emulator.get(path).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected GetTask to answer 404, got {status} with {body}"
        );
        assert_eq!(
            (
                error_code(&body),
                string_at(&body, "resourceType"),
                string_at(&body, "resourceId"),
                string_at(&body, "message"),
            ),
            (
                "ResourceNotFoundException".to_string(),
                resource_type.to_string(),
                resource_id.clone(),
                format!("Resource of type {resource_type} with id {resource_id} does not exist."),
            ),
            "case {case:?}: expected the 404 to name that level, got {body}"
        );
    }

    // The task the first step DOES hold is still readable: the refusals above are about the
    // path, not about the step.
    let held = task_id_of(&step_ids[0], 0);
    let task = scheduled.get_task(case, &job_id, &step_ids[0], &held).await;
    assert_eq!(
        task.get("taskId").and_then(Value::as_str),
        Some(held.as_str()),
        "case {case:?}: expected the step's own task to still read back, got {task}"
    );
}

/// Report every session action the worker is handed as succeeded until a poll hands it
/// nothing.
async fn run_every_task(case: &str, scheduled: &Scheduled, worker_id: &str, max_polls: usize) {
    let path = format!(
        "/2023-10-12/farms/{}/fleets/{}/workers/{worker_id}/schedule",
        scheduled.farm_id, scheduled.fleet_id
    );
    for poll in 0..max_polls {
        let (status, response) = scheduled
            .emulator
            .call("PATCH", &path, Some(json!({})), None)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: poll {poll} expected UpdateWorkerSchedule to answer 200, got \
             {status} with {response}"
        );
        let mut reported = Map::new();
        let sessions = response
            .get("assignedSessions")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for session in sessions.values() {
            let actions = session
                .get("sessionActions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for action in actions {
                let action_id = string_at(&action, "sessionActionId");
                let runs_a_task = action
                    .get("definition")
                    .and_then(|definition| definition.get("taskRun"))
                    .is_some();
                let info = if runs_a_task {
                    json!({"completedStatus": "SUCCEEDED", "processExitCode": 0})
                } else {
                    json!({"completedStatus": "SUCCEEDED"})
                };
                reported.insert(action_id, info);
            }
        }
        if reported.is_empty() {
            return;
        }
        let (status, body) = scheduled
            .emulator
            .call(
                "PATCH",
                &path,
                Some(json!({"updatedSessionActions": Value::Object(reported)})),
                None,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: poll {poll} expected the report to answer 200, got {status} with \
             {body}"
        );
    }
    panic!("case {case:?}: the worker was still being handed work after {max_polls} polls");
}

#[tokio::test]
async fn a_read_tasks_run_follows_what_the_worker_did() {
    let scheduled = Scheduled::new("ran").await;
    let worker_id = started_worker(
        &scheduled.emulator,
        &scheduled.farm_id,
        &scheduled.fleet_id,
    )
    .await;

    // One step per task count, so the rule — a read task reports the run IT is in — is read
    // off a step with one task and a step with several.
    let case = "every task of every step succeeded";
    let job_id = scheduled
        .job(
            "ran",
            json!([
                bare_step("Solo"),
                parameter_space_step(
                    "Frames",
                    json!([{"name": "Frame", "type": "INT", "range": [1, 2]}]),
                ),
            ]),
        )
        .await;
    scheduled
        .job_until(case, &job_id, "taskRunStatus", "READY")
        .await;
    let step_ids = scheduled.step_ids(case, &job_id).await;

    run_every_task(case, &scheduled, &worker_id, 32).await;
    scheduled
        .job_until(case, &job_id, "taskRunStatus", "SUCCEEDED")
        .await;

    for (step_id, tasks) in step_ids.iter().zip([1usize, 2usize]) {
        for index in 0..tasks {
            let task_id = task_id_of(step_id, index);
            let task = scheduled.get_task(case, &job_id, step_id, &task_id).await;
            assert_eq!(
                task.get("runStatus").and_then(Value::as_str),
                Some("SUCCEEDED"),
                "case {case:?}: expected the reported run on task {index} of {step_id}, got \
                 {task}"
            );
            // The task's run started when the worker took it and ended when it reported it,
            // and nothing failed, so nothing was retried.
            assert!(
                task.get("startedAt").and_then(Value::as_str).is_some()
                    && task.get("endedAt").and_then(Value::as_str).is_some(),
                "case {case:?}: expected a started and an ended instant on task {index} of \
                 {step_id}, got {task}"
            );
            assert_eq!(
                task.get("failureRetryCount").and_then(Value::as_i64),
                Some(0),
                "case {case:?}: expected no retries on task {index} of {step_id}, got {task}"
            );
            // The task ran in a session action, and the worker's report is what moved it, so
            // the task carries when it was last changed and no principal that changed it.
            let action_id = string_at(&task, "latestSessionActionId");
            let hex = action_id
                .strip_prefix("sessionaction-")
                .and_then(|rest| rest.split_once('-'))
                .map(|(hex, _)| hex.to_string())
                .unwrap_or_default();
            assert!(
                hex.len() == 32 && hex.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')),
                "case {case:?}: expected a ^sessionaction-[0-9a-f]{{32}}-[0-9]+$ id on task \
                 {index} of {step_id}, got {action_id:?}"
            );
            assert!(
                task.get("updatedAt").and_then(Value::as_str).is_some()
                    && task.get("updatedBy").is_none(),
                "case {case:?}: expected a service-made update on task {index} of {step_id}, \
                 got {task}"
            );
        }

        // The single read still agrees with the collection read once the run has moved every
        // member it reports.
        let summaries = scheduled.list_tasks(case, &job_id, step_id).await;
        for summary in &summaries {
            let task_id = string_at(summary, "taskId");
            let task = scheduled.get_task(case, &job_id, step_id, &task_id).await;
            for member in SHARED_MEMBERS {
                assert_eq!(
                    task.get(member).cloned(),
                    summary.get(member).cloned(),
                    "case {case:?}: expected GetTask and ListTasks to agree on {member} of \
                     {task_id}, got {task} against {summary}"
                );
            }
        }
    }
}
