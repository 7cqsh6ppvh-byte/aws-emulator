// SPDX-License-Identifier: CC0-1.0

//! The capacity a MANAGED compute environment scales out to for its queues' demand, and WHEN
//! it is given back — end to end over the wire.
//!
//! RULE under test: `ComputeResource$desiredvCpus` is "the desired number of vCPUS in the
//! compute environment. Batch modifies this value between the minimum and maximum values based
//! on job queue demand" (`smithy_query(query="shape", shape="ComputeResource")`), and
//! `minvCpus` is "the minimum number of vCPUs that a compute environment should maintain". So
//! the figure a client reads is the capacity the service PROVISIONED for the jobs its queues
//! are asking for, held between those two bounds — and the instances a demand launched are not
//! torn down at the instant the last job finished with them: the scale-in is a move the clock
//! owes, one idle span later, so a client reading `DescribeComputeEnvironments` on its own
//! cadence still reads what the environment scaled out to after the demand has gone, and a job
//! that arrives inside that span is placed on capacity that is already up instead of waiting
//! for an instance again. Capacity that is no instance of the account's own — Fargate — is
//! provisioned for nothing and reports no such figure.
//!
//! The rows differ along what the rule generalises over: what the environment MAINTAINS (none,
//! two vCPUs), how much the job DEMANDS (one vCPU, two), and whose capacity it is (Amazon EC2
//! instances this service provisions, Fargate capacity it provisions nothing of).
//!
//! Nothing here asserts on the wall clock and nothing sleeps for a transition: every wait is a
//! poll for the CONDITION under a deadline many spans wide, and how long a job was held off is
//! read from the instants the SERVICE itself reports (`JobDetail$createdAt`,
//! `JobDetail$startedAt`), which a loaded host does not move.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use service_com_amazonaws_batch_awsbatchv20160810::state;

use crate::job_lifecycle::{describe_compute_environment, describe_job, job_definition, Batch};

/// How long a condition here is given to hold, polled for rather than waited out: many spans of
/// this service's clock, so a loaded host delays a case instead of breaking it.
const WITHIN: Duration = Duration::from_secs(60);

/// How long one look waits before the next: far below one span of the clock
/// (`state::JOB_PHASE_MILLIS`), so no status or figure is occupied between two looks.
const POLL_GAP: Duration = Duration::from_millis(20);

/// The terminal `JobStatus` pair (`smithy_query(query="shape", shape="JobStatus")`).
const TERMINAL: [&str; 2] = ["SUCCEEDED", "FAILED"];

/// What this service spends provisioning capacity from nothing, out of the crate's own state
/// rather than restated here: a job of an environment that maintains none waits this long to be
/// placed, and a job that arrives while that capacity is still up waits for none of it.
fn provisioning_millis() -> i64 {
    state::CAPACITY_STEPS * state::CAPACITY_STEP_MILLIS
}

/// One row: the environment's compute resources, what the job asks for, and what the
/// environment must report while that job is in flight.
struct Row {
    case: &'static str,
    suffix: &'static str,
    /// `computeResources.type`.
    compute_type: &'static str,
    /// `computeResources.minvCpus` — the vCPUs the environment MAINTAINS.
    maintained: i64,
    /// The `VCPU` the job's container reserves.
    vcpus: &'static str,
    /// The `desiredvCpus` the environment must report while the job is in flight, and `None`
    /// for capacity this service provisions none of.
    scaled_out_to: Option<i64>,
}

impl Row {
    /// Whether this row's capacity is Amazon EC2 instances this service provisions — the
    /// environments that carry a `desiredvCpus` at all. Fargate capacity is no instance of the
    /// account's own, so such an environment is created without the member and reports none.
    fn provisions_instances(&self) -> bool {
        self.compute_type != "FARGATE"
    }

    /// What the environment reports before any demand, and what it is back to once the
    /// scale-in has fallen due: the vCPUs it maintains, or nothing at all for capacity it
    /// provisions none of.
    fn baseline(&self) -> Option<i64> {
        self.provisions_instances().then_some(self.maintained)
    }

    /// The `computeResources` the row's environment is created with.
    fn compute_resources(&self) -> Value {
        let mut resources = json!({
            "type": self.compute_type,
            "maxvCpus": 16,
            "subnets": ["subnet-1111"],
            "securityGroupIds": ["sg-1111"],
        });
        if self.provisions_instances() {
            resources["minvCpus"] = json!(self.maintained);
            resources["desiredvCpus"] = json!(self.maintained);
        }
        resources
    }
}

const ROWS: &[Row] = &[
    Row {
        case: "an EC2 environment that maintains no vCPUs, for a job asking for one",
        suffix: "none1",
        compute_type: "EC2",
        maintained: 0,
        vcpus: "1",
        scaled_out_to: Some(1),
    },
    Row {
        case: "an EC2 environment that maintains no vCPUs, for a job asking for two",
        suffix: "none2",
        compute_type: "EC2",
        maintained: 0,
        vcpus: "2",
        scaled_out_to: Some(2),
    },
    Row {
        // "between the minimum and maximum values": a demand BELOW what the environment
        // maintains leaves the figure at that minimum, and there is nothing scaled out to give
        // back.
        case: "an EC2 environment maintaining more vCPUs than the job asks for",
        suffix: "maintained",
        compute_type: "EC2",
        maintained: 2,
        vcpus: "1",
        scaled_out_to: Some(2),
    },
    Row {
        case: "a Fargate environment, whose capacity is no instance of this account's",
        suffix: "fargate",
        compute_type: "FARGATE",
        maintained: 0,
        vcpus: "1",
        scaled_out_to: None,
    },
];

/// Create the row's MANAGED compute environment, polled until it reports `VALID`; answers its
/// name.
async fn environment_of(batch: &Batch, row: &Row) -> String {
    let name = format!("ce-idle-{}", row.suffix);
    batch
        .ok(
            "/v1/createcomputeenvironment",
            json!({
                "computeEnvironmentName": &name,
                "type": "MANAGED",
                "state": "ENABLED",
                "computeResources": row.compute_resources(),
            }),
        )
        .await;
    let deadline = Instant::now() + WITHIN;
    loop {
        let described = describe_compute_environment(batch, &name).await;
        if described["status"].as_str() == Some(state::STATUS_VALID) {
            return name;
        }
        assert!(
            Instant::now() < deadline,
            "case {}: the compute environment must reach VALID, last {described}",
            row.case
        );
        tokio::time::sleep(POLL_GAP).await;
    }
}

/// Submit one job of `row` into `queue` through `definition`; answers its id.
async fn submit(batch: &Batch, row: &Row, queue: &str, definition: &str, name: &str) -> String {
    let answered = batch
        .ok(
            "/v1/submitjob",
            json!({
                "jobName": name,
                "jobQueue": queue,
                "jobDefinition": definition,
            }),
        )
        .await;
    answered["jobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {}: expected a jobId, got {answered}", row.case))
        .to_string()
}

/// The `desiredvCpus` the environment `name` reports, and `None` when it reports none.
async fn desired_vcpus(batch: &Batch, name: &str) -> Option<i64> {
    describe_compute_environment(batch, name).await["computeResources"]["desiredvCpus"].as_i64()
}

/// Whether `status` is one of the terminal pair.
fn is_terminal(status: &str) -> bool {
    TERMINAL.contains(&status)
}

/// How long the SERVICE reports it held `detail` off before its work started.
fn held_off_millis(case: &str, detail: &Value) -> i64 {
    let created = detail["createdAt"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case}: expected a createdAt, got {detail}"));
    let started = detail["startedAt"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case}: expected a startedAt, got {detail}"));
    started - created
}

/// RULE: the environment reports the capacity its queue's demand raised, keeps reporting it
/// while it is idle, and gives it back only once the scale-in the clock owes falls due.
#[tokio::test]
async fn scaled_out_capacity_outlives_the_demand_that_raised_it() {
    for row in ROWS {
        let case = row.case;
        let batch = Batch::new();
        let environment = environment_of(&batch, row).await;
        let queue = format!("q-idle-{}", row.suffix);
        batch
            .ok(
                "/v1/createjobqueue",
                json!({
                    "jobQueueName": &queue,
                    "priority": 1,
                    "computeEnvironmentOrder": [
                        {"order": 1, "computeEnvironment": &environment},
                    ],
                }),
            )
            .await;
        let (definition, _) = job_definition(
            &batch,
            &format!("jd-idle-{}", row.suffix),
            json!({
                "image": "busybox",
                "command": ["echo", "hi"],
                "resourceRequirements": [
                    {"type": "VCPU", "value": row.vcpus},
                    {"type": "MEMORY", "value": "512"},
                ],
            }),
        )
        .await;

        // Before any demand: the environment reports the vCPUs it was created with.
        assert_eq!(
            desired_vcpus(&batch, &environment).await,
            row.baseline(),
            "case {case}: an environment nothing is queued on reports the vCPUs it maintains"
        );

        let first = submit(&batch, row, &queue, &definition, &format!("idle-{}-a", row.suffix)).await;
        // ONE loop reads the job and the environment together, so the figure asserted on is
        // the one the environment reported at the instant the job was in that status. The
        // first pass that finds the job terminal is what proves the capacity is NOT given back
        // where the last job of it finished.
        let deadline = Instant::now() + WITHIN;
        let mut while_live: Option<Option<i64>> = None;
        let settled = loop {
            let detail = describe_job(&batch, &first).await;
            let reported = desired_vcpus(&batch, &environment).await;
            let status = detail["status"].as_str().unwrap_or_default().to_string();
            if is_terminal(&status) {
                break (detail, reported);
            }
            if status == "RUNNABLE" || status == "STARTING" || status == "RUNNING" {
                while_live = Some(reported);
            }
            assert!(
                Instant::now() < deadline,
                "case {case}: the job must settle, last {detail}"
            );
            tokio::time::sleep(POLL_GAP).await;
        };
        assert_eq!(
            while_live,
            Some(row.scaled_out_to),
            "case {case}: expected the environment to report the capacity the queued job's \
             demand raised while that job was live, got {while_live:?}"
        );
        assert_eq!(
            settled.1, row.scaled_out_to,
            "case {case}: the capacity a demand raised is given back on the CLOCK, not at the \
             instant the last job of it finished, so the first read that found the job terminal \
             must still report it, got {:?} with {}",
            settled.1, settled.0
        );

        // A job that arrives while that capacity is still up is placed on it: the service
        // reports it held off for less than provisioning one would take, where the first job —
        // which had to wait for an instance — reports at least that.
        let second = submit(
            &batch,
            row,
            &queue,
            &definition,
            &format!("idle-{}-b", row.suffix),
        )
        .await;
        let second_detail = until_terminal(&batch, case, &second).await;
        if row.maintained == 0 && row.scaled_out_to.is_some() {
            assert!(
                held_off_millis(case, &settled.0) >= provisioning_millis(),
                "case {case}: the first job waited for an instance to be provisioned, so the \
                 service reports it held off at least {} ms, got {} ms in {}",
                provisioning_millis(),
                held_off_millis(case, &settled.0),
                settled.0
            );
            assert!(
                held_off_millis(case, &second_detail) < provisioning_millis(),
                "case {case}: a job arriving while the capacity is still up waits for none of \
                 the {} ms provisioning it, got {} ms in {second_detail}",
                provisioning_millis(),
                held_off_millis(case, &second_detail)
            );
        }

        // And the scale-in itself falls due: once nothing of the queue is outstanding the
        // environment is back to the vCPUs it maintains, and a read reports the same figure
        // twice.
        let released = until_desired(&batch, case, &environment, row.baseline()).await;
        assert_eq!(
            released,
            desired_vcpus(&batch, &environment).await,
            "case {case}: a second read reports the same capacity, got {released:?}"
        );
    }
}

/// Look again until `job_id` reports a terminal status, and answer that `JobDetail`.
async fn until_terminal(batch: &Batch, case: &str, job_id: &str) -> Value {
    let deadline = Instant::now() + WITHIN;
    loop {
        let detail = describe_job(batch, job_id).await;
        if is_terminal(detail["status"].as_str().unwrap_or_default()) {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: expected a terminal status, last {detail}"
        );
        tokio::time::sleep(POLL_GAP).await;
    }
}

/// Look again until `environment` reports `wanted` as its `desiredvCpus`, and answer it.
async fn until_desired(
    batch: &Batch,
    case: &str,
    environment: &str,
    wanted: Option<i64>,
) -> Option<i64> {
    let deadline = Instant::now() + WITHIN;
    loop {
        let reported = desired_vcpus(batch, environment).await;
        if reported == wanted {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: expected the environment to be back to the vCPUs it maintains \
             ({wanted:?}), last {reported:?}"
        );
        tokio::time::sleep(POLL_GAP).await;
    }
}
