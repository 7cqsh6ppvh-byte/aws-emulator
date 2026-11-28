// SPDX-License-Identifier: CC0-1.0

//! What a client OBSERVES of a dispatched `SAGEMAKER_TRAINING` service job's occupancy, end
//! to end over the wire.
//!
//! RULE — a dispatched service job holds the capacity its request asked for until the work it
//! was dispatched as stops being done, and the work is being done for as long as its own
//! container program states it works for (the span the clock reveals of that statement
//! bounding it). So while a share's job is `RUNNING` on the sole unit a service environment
//! publishes, another share's job on the same queue stays queued — readable in
//! `DescribeServiceJob` and at the front of its share in `GetJobQueueSnapshot`'s
//! `frontOfQuotaShares` — and it is dispatched, with no re-submission, as soon as the holder
//! releases the unit: by `TerminateServiceJob`, or by its own work finishing.
//!
//! The table spans what the rule generalises over: how long the holder's container states it
//! works for (none at all, a span inside the one the clock reveals, and one far past it) and
//! therefore whether the holder has to be terminated to release the unit or ends on its own.
//!
//! Driven against Batch, SageMaker AI and Amazon S3 on ONE shared engine — what
//! `core/router` assembles — so every call travels the real wire and what is asserted is what
//! an SDK client would see. Nothing here sleeps for a transition outside a poll loop and
//! nothing asserts on elapsed wall clock: every wait looks again until the condition holds,
//! under a deadline far longer than any span these two services give a job's work.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every call is signed for.
const REGION: &str = "us-east-1";

/// The account the emulator mints its ARNs under, which the payloads below name.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The only `ServiceJobType`/`ServiceEnvironmentType` the model declares
/// (`smithy_query(query="shape", shape="ServiceJobType,ServiceEnvironmentType")`).
const SAGEMAKER_TRAINING: &str = "SAGEMAKER_TRAINING";

/// The bucket a dispatched training job writes its model artifact to.
const BUCKET: &str = "batch-quota-share-occupancy";

/// The capacity unit every limit below is measured in: "For `SAGEMAKER_TRAINING` jobs in a
/// quota management enabled service environment, specify the instance type (for example,
/// `ml.m5.large`)" (`CapacityLimit$capacityUnit`).
const INSTANCE_TYPE: &str = "ml.m5.large";

/// The SOLE unit of that capacity the environment and each share publish, so one dispatched
/// job allocates all of it and the next job of another share has to wait.
const SOLE_UNIT: i64 = 1;

/// How long a poll below gives the two clocks before the suite calls the emulator broken.
/// Far longer than any span Batch gives a service job's moves or SageMaker AI gives a
/// training run, so a loaded host still settles well inside it.
const SETTLE_DEADLINE: Duration = Duration::from_secs(180);

/// How often a poll looks again. Only the loop's condition decides when it stops.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// The `ServiceJobStatus` members a job that is still waiting for capacity carries
/// (`smithy_query(query="shape", shape="ServiceJobStatus")`: the members before `RUNNING`).
const QUEUED: [&str; 4] = ["SUBMITTED", "PENDING", "RUNNABLE", "SCHEDULED"];

/// The `ServiceJobStatus` members nothing leaves on its own.
const TERMINAL: [&str; 2] = ["SUCCEEDED", "FAILED"];

/// A SigV4 credential scope naming `service`: it is what routes a request to that service.
/// The key id and signature are not credentials — this harness turns request authentication
/// off, so nothing is verified.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTEST/20240101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// Batch, SageMaker AI and Amazon S3 on ONE shared engine, the way the router mounts every
/// service.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_batch_awsbatchv20160810::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_sagemaker_sagemaker::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        Self { router }
    }

    /// One Batch call, as a client makes it: `POST /v1/<operation>` with a JSON body.
    async fn batch(&self, uri: &str, body: Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://batch.{REGION}.amazonaws.com{uri}"))
            .header("host", format!("batch.{REGION}.amazonaws.com"))
            .header("content-type", "application/json")
            .header("authorization", authorization("batch"))
            .body(bytes::Bytes::from(body.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let body = response.into_body();
        let decoded = if body.as_ref().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(body.as_ref()).unwrap_or_else(|_| {
                Value::String(String::from_utf8_lossy(body.as_ref()).into_owned())
            })
        };
        (status, decoded)
    }

    /// One Batch call that must be served.
    async fn batch_ok(&self, case: &str, uri: &str, body: Value) -> Value {
        let (status, answered) = self.batch(uri, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {uri}, got {status} with {answered}"
        );
        answered
    }

    /// `PUT /<bucket>` against the emulator's own Amazon S3 front door — `CreateBucket`.
    async fn given_bucket(&self, bucket: &str) {
        let request = http::Request::builder()
            .method("PUT")
            .uri(format!("https://s3.{REGION}.amazonaws.com/{bucket}"))
            .header("host", format!("s3.{REGION}.amazonaws.com"))
            .header("authorization", authorization("s3"))
            .body(bytes::Bytes::new())
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        assert_eq!(
            status,
            200,
            "the bucket {bucket} must be created, got {status} {}",
            String::from_utf8_lossy(response.into_body().as_ref())
        );
    }
}

/// One row of the table: how long the holder's container states it works for, and whether the
/// unit therefore has to be taken back by a `TerminateServiceJob`.
struct Row {
    case: &'static str,
    /// The suffix every resource and job name of the row is built from.
    suffix: &'static str,
    /// The seconds of work the holder's container program states, and `None` for a payload
    /// that declares no program of its own.
    works_for: Option<u64>,
    /// Whether the holder is expected to be still doing its work when the waiting job is
    /// read, i.e. whether the row proves the occupancy rather than only the release.
    holds_the_unit: bool,
}

/// The rows: a holder that states no work of its own, one that states a span inside the one
/// the clock reveals of a container's work, and one that states work far past it.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a holder whose container states no work of its own",
            suffix: "nowork",
            works_for: None,
            holds_the_unit: false,
        },
        Row {
            case: "a holder whose container states work inside the revealed span",
            suffix: "shortwork",
            works_for: Some(revealed_seconds().saturating_sub(1).max(1)),
            holds_the_unit: true,
        },
        Row {
            case: "a holder whose container states work far past the revealed span",
            suffix: "longwork",
            works_for: Some(1_800),
            holds_the_unit: true,
        },
    ]
}

/// How many seconds of a container's stated work the downstream service's clock reveals a job
/// over, read from that crate's own state rather than restated here.
fn revealed_seconds() -> u64 {
    service_com_amazonaws_sagemaker_sagemaker::state::MAX_REVEALED_CONTAINER_WORK.as_secs()
}

/// A `CreateTrainingJob` request document, as a `serviceRequestPayload` carries it: the sole
/// unit of capacity the environment publishes, and the program the row's container runs.
fn payload(training_job_name: &str, works_for: Option<u64>) -> String {
    let mut request = json!({
        "TrainingJobName": training_job_name,
        "AlgorithmSpecification": {
            "TrainingImage": format!("{ACCOUNT}.dkr.ecr.{REGION}.amazonaws.com/trainer:1"),
            "TrainingInputMode": "File",
        },
        "RoleArn": format!("arn:aws:iam::{ACCOUNT}:role/service-role/batch-training"),
        "OutputDataConfig": { "S3OutputPath": format!("s3://{BUCKET}/artifacts") },
        "ResourceConfig": {
            "InstanceType": INSTANCE_TYPE,
            "InstanceCount": SOLE_UNIT,
            "VolumeSizeInGB": 10,
        },
        // Far past the work any row states, so no row is ended on the cap instead of by the
        // terminate or by finishing.
        "StoppingCondition": { "MaxRuntimeInSeconds": 86_400 },
    });
    if let Some(seconds) = works_for {
        request["AlgorithmSpecification"]["ContainerEntrypoint"] = json!(["/bin/sh", "-c"]);
        request["AlgorithmSpecification"]["ContainerArguments"] =
            json!([format!("sleep {seconds}")]);
    }
    request.to_string()
}

/// The estate one row is driven against: a quota-share scheduling policy, a service
/// environment publishing the sole unit, a `SAGEMAKER_TRAINING` queue over it and two shares
/// on that queue.
struct Estate {
    /// The queue both jobs are submitted to.
    queue: String,
    /// The share whose job takes the sole unit.
    holding: String,
    /// The share whose job waits behind it.
    waiting: String,
    /// The ARN AWS Batch minted for each share, in the order they were created, as the
    /// create itself reported it — the identifier its own update and delete take.
    share_arns: Vec<String>,
}

/// Build [`Estate`] for `row`.
async fn estate(emulator: &Emulator, row: &Row) -> Estate {
    let case = row.case;
    let environment = format!("se-{}", row.suffix);
    let queue = format!("jq-{}", row.suffix);
    let holding = format!("qshigh-{}", row.suffix);
    let waiting = format!("qslow-{}", row.suffix);
    let policy = emulator
        .batch_ok(
            case,
            "/v1/createschedulingpolicy",
            json!({
                "name": format!("sp-{}", row.suffix),
                "quotaSharePolicy": {"idleResourceAssignmentStrategy": "FIFO"},
            }),
        )
        .await;
    emulator
        .batch_ok(
            case,
            "/v1/createserviceenvironment",
            json!({
                "serviceEnvironmentName": &environment,
                "serviceEnvironmentType": SAGEMAKER_TRAINING,
                "capacityLimits": [{"maxCapacity": SOLE_UNIT, "capacityUnit": INSTANCE_TYPE}],
            }),
        )
        .await;
    emulator
        .batch_ok(
            case,
            "/v1/createjobqueue",
            json!({
                "jobQueueName": &queue,
                "priority": 1,
                "jobQueueType": SAGEMAKER_TRAINING,
                "schedulingPolicyArn": policy["arn"].as_str().unwrap_or_default(),
                "serviceEnvironmentOrder": [{"order": 1, "serviceEnvironment": &environment}],
            }),
        )
        .await;
    // The holder RESERVES the unit it is given; the waiter LENDS its own, so the bound that
    // holds it back is the environment's sole unit rather than one of its own.
    let mut share_arns = Vec::new();
    for (share, strategy) in [(&holding, "RESERVE"), (&waiting, "LEND")] {
        let created = emulator
            .batch_ok(
                case,
                "/v1/createquotashare",
                json!({
                    "quotaShareName": share,
                    "jobQueue": &queue,
                    "capacityLimits": [{"maxCapacity": SOLE_UNIT, "capacityUnit": INSTANCE_TYPE}],
                    "resourceSharingConfiguration": {"strategy": strategy},
                    "preemptionConfiguration": {"inSharePreemption": "DISABLED"},
                }),
            )
            .await;
        share_arns.push(
            created["quotaShareArn"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a quotaShareArn, got {created}")
                })
                .to_string(),
        );
    }
    Estate {
        queue,
        holding,
        waiting,
        share_arns,
    }
}

/// Submit one service job into `share`; answers its `jobId`.
async fn submit(
    emulator: &Emulator,
    row: &Row,
    queue: &str,
    share: &str,
    name: &str,
    works_for: Option<u64>,
) -> String {
    let accepted = emulator
        .batch_ok(
            row.case,
            "/v1/submitservicejob",
            json!({
                "jobName": name,
                "jobQueue": queue,
                "serviceJobType": SAGEMAKER_TRAINING,
                "serviceRequestPayload": payload(&format!("t-{name}"), works_for),
                "quotaShareName": share,
            }),
        )
        .await;
    accepted["jobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: expected a jobId, got {accepted}", row.case))
        .to_string()
}

/// `DescribeServiceJob` once.
async fn described(emulator: &Emulator, case: &str, job_id: &str) -> Value {
    emulator
        .batch_ok(case, "/v1/describeservicejob", json!({ "jobId": job_id }))
        .await
}

/// The `status` a read reports.
fn status_of(detail: &Value) -> String {
    detail["status"].as_str().unwrap_or_default().to_string()
}

/// Look again until `job_id` reports `wanted`, answering the read that saw it.
async fn polled_until_status(emulator: &Emulator, case: &str, job_id: &str, wanted: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let detail = described(emulator, case, job_id).await;
        let status = status_of(&detail);
        if status == wanted {
            return detail;
        }
        assert!(
            !TERMINAL.contains(&status.as_str()),
            "case {case:?}: expected the status {wanted:?}, but the job ended at {detail}"
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the status {wanted:?}, last read {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The job ARNs `GetJobQueueSnapshot` reports at the front of the quota share `share`.
async fn front_of_share(emulator: &Emulator, case: &str, queue: &str, share: &str) -> Vec<String> {
    let snapshot = emulator
        .batch_ok(case, "/v1/getjobqueuesnapshot", json!({ "jobQueue": queue }))
        .await;
    snapshot["frontOfQuotaShares"]["quotaShares"][share]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry["jobArn"].as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Look again until `condition` holds, naming what was waited for when it never does.
async fn polled_until<F, Fut>(case: &str, waited_for: &str, mut condition: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        if condition().await {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {waited_for}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a dispatched service job holds its share's capacity for as long as the work it was
/// dispatched as is being done, so another share's job on the same queue stays queued behind
/// it — and is dispatched with no re-submission once the unit comes back, whether the holder
/// was terminated or its own work finished.
#[tokio::test]
async fn a_dispatched_service_job_holds_the_sole_unit_until_its_work_stops() {
    for row in &rows() {
        let case = row.case;
        let emulator = Emulator::new();
        emulator.given_bucket(BUCKET).await;
        let estate = estate(&emulator, row).await;
        let (queue, holding, waiting) = (&estate.queue, &estate.holding, &estate.waiting);

        let holder = submit(
            &emulator,
            row,
            queue,
            holding,
            &format!("sjhold{}", row.suffix),
            row.works_for,
        )
        .await;
        // The holder is dispatched, so it is doing its work and holding the sole unit.
        polled_until_status(&emulator, case, &holder, "RUNNING").await;

        // The waiter asks for the same unit, so nothing dispatches it while the holder has
        // it: it stays queued, and the snapshot reports it at the front of its own share.
        let waiter = submit(
            &emulator,
            row,
            queue,
            waiting,
            &format!("sjwait{}", row.suffix),
            None,
        )
        .await;
        let waiter_arn = described(&emulator, case, &waiter).await["jobArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if row.holds_the_unit {
            // The waiter's own first move — `SUBMITTED` to `RUNNABLE` — is the clock's, and
            // the snapshot reports the first RUNNABLE job of each share, so the loop looks
            // again until that read lands. It asserts the waiter is NOT dispatched, which is
            // the rule under test; the evidence that the holder still has the unit is then
            // taken in ONE read beside it, rather than once per look.
            let deadline = Instant::now() + SETTLE_DEADLINE;
            loop {
                let read = described(&emulator, case, &waiter).await;
                let status = status_of(&read);
                assert!(
                    QUEUED.contains(&status.as_str()),
                    "case {case:?}: the sole unit is allocated to the other share, so this job \
                     must stay queued rather than be dispatched, got {read}"
                );
                let front = front_of_share(&emulator, case, queue, waiting).await;
                if front.contains(&waiter_arn) {
                    let held = described(&emulator, case, &holder).await;
                    assert_eq!(
                        status_of(&held),
                        "RUNNING",
                        "case {case:?}: the holder's work states {:?} seconds, so it must still \
                         be RUNNING while the other share's job waits behind it, got {held}",
                        row.works_for
                    );
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "case {case:?}: the withheld share must report its first queued job at the \
                     front of the share, got {front:?} for {waiter_arn}"
                );
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }

        // Once the unit comes back the waiting job is dispatched, with no re-submission: by
        // the holder's own work finishing for a row that states none, and by the terminate
        // otherwise.
        if row.holds_the_unit {
            emulator
                .batch_ok(
                    case,
                    "/v1/terminateservicejob",
                    json!({"jobId": &holder, "reason": "the caller asked for it"}),
                )
                .await;
        }
        polled_until_status(&emulator, case, &waiter, "RUNNING").await;
        // And the waiter's own work still settles, so a client waiting one out terminates.
        let settled = polled_until_status(&emulator, case, &waiter, "SUCCEEDED").await;
        assert!(
            settled["startedAt"].as_i64().unwrap_or_default() > 0
                && settled["stoppedAt"].as_i64().unwrap_or_default() > 0,
            "case {case:?}: a settled service job reports when its work started and stopped, \
             got {settled}"
        );
    }
}

/// RULE: the estate a client built for a quota share comes back down while that share's work
/// is still in flight — the share, the queue and the service environment each leave once the
/// call that asks for them to go has had the precondition that call documents, and the service
/// jobs a deleted share carried end rather than outliving it.
#[tokio::test]
async fn the_estate_a_dispatched_service_job_runs_on_comes_back_down() {
    let row = Row {
        case: "an estate torn down under a dispatched job",
        suffix: "teardown",
        works_for: Some(1_800),
        holds_the_unit: true,
    };
    let case = row.case;
    let emulator = Emulator::new();
    emulator.given_bucket(BUCKET).await;
    let estate = estate(&emulator, &row).await;
    let queue = &estate.queue;
    let job = submit(
        &emulator,
        &row,
        queue,
        &estate.holding,
        "sjteardown",
        row.works_for,
    )
    .await;
    polled_until_status(&emulator, case, &job, "RUNNING").await;

    // Each share has to be DISABLED before it can go ("you must first disable submissions for
    // the share by updating the state to DISABLED"), and the removal itself is the clock's, so
    // the listing is read again until the queue holds no share at all. Each share is addressed
    // by the ARN its own create answered.
    for share_arn in &estate.share_arns {
        emulator
            .batch_ok(
                case,
                "/v1/updatequotashare",
                json!({"quotaShareArn": share_arn, "state": "DISABLED"}),
            )
            .await;
        emulator
            .batch_ok(
                case,
                "/v1/deletequotashare",
                json!({"quotaShareArn": share_arn}),
            )
            .await;
    }
    polled_until(case, "the queue holds no quota share", || async {
        let listed = emulator
            .batch_ok(case, "/v1/listquotashares", json!({"jobQueue": queue}))
            .await;
        listed["quotaShares"]
            .as_array()
            .is_some_and(|shares| shares.is_empty())
    })
    .await;
    // The job the deleted share carried does not outlive it.
    let ended = described(&emulator, case, &job).await;
    assert!(
        TERMINAL.contains(&status_of(&ended).as_str()),
        "case {case:?}: a service job of a share that has been deleted must end, got {ended}"
    );

    // The queue goes the same way: disabled first ("you must first disable submissions for a
    // queue with the UpdateJobQueue operation"), then deleted, then gone.
    emulator
        .batch_ok(
            case,
            "/v1/updatejobqueue",
            json!({"jobQueue": queue, "state": "DISABLED"}),
        )
        .await;
    emulator
        .batch_ok(case, "/v1/deletejobqueue", json!({"jobQueue": queue}))
        .await;
    polled_until(case, "the queue is gone", || async {
        let held = emulator
            .batch_ok(case, "/v1/describejobqueues", json!({"jobQueues": [queue]}))
            .await;
        held["jobQueues"]
            .as_array()
            .is_some_and(|queues| queues.is_empty())
    })
    .await;

    // And so does the service environment the queue ordered.
    let environment = format!("se-{}", row.suffix);
    emulator
        .batch_ok(
            case,
            "/v1/updateserviceenvironment",
            json!({"serviceEnvironment": &environment, "state": "DISABLED"}),
        )
        .await;
    emulator
        .batch_ok(
            case,
            "/v1/deleteserviceenvironment",
            json!({"serviceEnvironment": &environment}),
        )
        .await;
    polled_until(case, "the service environment is gone", || async {
        let held = emulator
            .batch_ok(
                case,
                "/v1/describeserviceenvironments",
                json!({"serviceEnvironments": [&environment]}),
            )
            .await;
        held["serviceEnvironments"]
            .as_array()
            .is_some_and(|environments| environments.is_empty())
    })
    .await;
}
