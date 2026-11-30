// SPDX-License-Identifier: CC0-1.0

//! How long a dispatched `SAGEMAKER_TRAINING` service job's occupancy of its quota share's
//! capacity is OBSERVABLE for, measured against what a client has to do to observe it.
//!
//! RULE under test: a dispatched service job holds the capacity its request asked for until the
//! work it was dispatched as stops being done — `CapacityLimit$maxCapacity` is the capacity a
//! service environment publishes and `ServiceJobStatus` reports where each job of it stands
//! (`smithy_query(query="shape", shape="CapacityLimit,ServiceJobStatus")`) — and the work is
//! being done for as long as its own container program states it works for, the window the
//! downstream service's clock reveals of that statement bounding it. That window is what every
//! client observation of CONTENTION has to fit inside, and a client cannot make its
//! observations in no time: each claimant it submits behind the holder makes a move of its own
//! that this service's clock owes a span to
//! (`state::SERVICE_JOB_DISPATCH_MILLIS`), and the client has to read the
//! holder again afterwards. So the window has to outlast several of those spans, not one — and
//! while it lasts, EVERY claimant submitted behind the holder stays queued, is reported at the
//! front of its own share by `GetJobQueueSnapshot`, and is dispatched only once the holder lets
//! the unit go.
//!
//! The table spans what the rule generalises over: how MANY claimants the client queues behind
//! the holder (one, two) — each one costing the window a span of the service-job plane's clock
//! before the holder is read again.
//!
//! Driven against Batch, SageMaker AI and Amazon S3 on ONE shared engine — what `core/router`
//! assembles — so every call travels the real wire. Nothing here sleeps for a transition and
//! nothing asserts on elapsed wall clock: every wait looks again until the CONDITION holds,
//! under a deadline many spans wide, and the one quantity this suite does compare against the
//! clock is a comparison of two of the emulator's OWN constants.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_batch_awsbatchv20160810::state;

/// The region every call is signed for.
const REGION: &str = "us-east-1";

/// The account the emulator mints its ARNs under, which the payloads below name.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The only `ServiceJobType`/`ServiceEnvironmentType` the model declares
/// (`smithy_query(query="shape", shape="ServiceJobType,ServiceEnvironmentType")`).
pub(crate) const SAGEMAKER_TRAINING: &str = "SAGEMAKER_TRAINING";

/// The bucket a dispatched training job writes its model artifact to.
pub(crate) const BUCKET: &str = "batch-service-job-occupancy";

/// The capacity unit every limit below is measured in: "for `SAGEMAKER_TRAINING` jobs in a
/// quota management enabled service environment, specify the instance type"
/// (`CapacityLimit$capacityUnit`).
pub(crate) const INSTANCE_TYPE: &str = "ml.m5.large";

/// The SOLE unit of that capacity the environment and each share publish, so one dispatched job
/// allocates all of it and every other share's job has to wait.
pub(crate) const SOLE_UNIT: i64 = 1;

/// How long the holder's container program states it works for: far past any window this
/// emulator reveals of it, so what bounds the observation is the emulator's own ceiling and
/// never this number.
pub(crate) const HOLDER_WORKS_FOR: u64 = 1_800;

/// How long a poll below gives the two clocks before the suite calls the emulator broken.
const SETTLE_DEADLINE: Duration = Duration::from_secs(180);

/// How often a poll looks again. Only the loop's condition decides when it stops.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The `ServiceJobStatus` members a job that is still waiting for capacity carries
/// (`smithy_query(query="shape", shape="ServiceJobStatus")`: the members before `RUNNING`).
pub(crate) const QUEUED: [&str; 4] = ["SUBMITTED", "PENDING", "RUNNABLE", "SCHEDULED"];

/// How many moves of the service-job plane's own clock a client pays while it acts on an
/// occupancy it has just read: queueing the next claimant behind the holder, letting that
/// claimant make its own first move, and reading the holder again.
///
/// Stated here as the rule's own figure rather than read off a constant under test: it is what
/// the revealed window has to outlast for contention to be observable at all.
const CLIENT_STEPS_BEHIND_THE_HOLDER: u32 = 3;

/// A SigV4 credential scope naming `service`: it is what routes a request to that service. The
/// key id and signature are not credentials — this harness turns request authentication off, so
/// nothing is verified.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTEST/20240101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// Batch, SageMaker AI and Amazon S3 on ONE shared engine, the way the router mounts every
/// service.
pub(crate) struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    pub(crate) fn new() -> Self {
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
    pub(crate) async fn batch(&self, case: &str, uri: &str, body: Value) -> Value {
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
        let decoded: Value = if body.as_ref().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(body.as_ref()).unwrap_or_else(|_| {
                Value::String(String::from_utf8_lossy(body.as_ref()).into_owned())
            })
        };
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {uri}, got {status} with {decoded}"
        );
        decoded
    }

    /// `PUT /<bucket>` against the emulator's own Amazon S3 front door — `CreateBucket`.
    pub(crate) async fn given_bucket(&self, bucket: &str) {
        let request = http::Request::builder()
            .method("PUT")
            .uri(format!("https://s3.{REGION}.amazonaws.com/{bucket}"))
            .header("host", format!("s3.{REGION}.amazonaws.com"))
            .header("authorization", authorization("s3"))
            .body(bytes::Bytes::new())
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "the bucket {bucket} must be created"
        );
    }
}

/// A `CreateTrainingJob` request document, as a `serviceRequestPayload` carries it.
///
/// `works_for` is the seconds the container's program states its work takes, and `None` is a
/// payload that declares no program of its own.
pub(crate) fn payload(training_job_name: &str, works_for: Option<u64>) -> String {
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
        // Far past the work the holder states, so nothing here is ended on the cap.
        "StoppingCondition": { "MaxRuntimeInSeconds": 86_400 },
    });
    if let Some(seconds) = works_for {
        request["AlgorithmSpecification"]["ContainerEntrypoint"] = json!(["/bin/sh", "-c"]);
        request["AlgorithmSpecification"]["ContainerArguments"] = json!([format!("sleep {seconds}")]);
    }
    request.to_string()
}

/// The estate one row is driven against: a quota-share scheduling policy, a service environment
/// publishing the sole unit, a `SAGEMAKER_TRAINING` queue over it, and the two shares; answers
/// the queue's name, the share that holds the unit and the share that waits for it.
pub(crate) async fn estate(
    emulator: &Emulator,
    case: &str,
    suffix: &str,
) -> (String, String, String) {
    let environment = format!("se-{suffix}");
    let queue = format!("jq-{suffix}");
    let holding = format!("qshigh-{suffix}");
    let waiting = format!("qslow-{suffix}");
    let policy = emulator
        .batch(
            case,
            "/v1/createschedulingpolicy",
            json!({
                "name": format!("sp-{suffix}"),
                "quotaSharePolicy": {"idleResourceAssignmentStrategy": "FIFO"},
            }),
        )
        .await;
    emulator
        .batch(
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
        .batch(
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
    // The holder RESERVES the unit it is given; the waiters' share LENDS its own, so what holds
    // them back is the environment's sole unit rather than a bound of their own.
    for (share, strategy) in [(&holding, "RESERVE"), (&waiting, "LEND")] {
        emulator
            .batch(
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
    }
    (queue, holding, waiting)
}

/// Submit one service job into `share`; answers its `jobId`.
pub(crate) async fn submit(
    emulator: &Emulator,
    case: &str,
    queue: &str,
    share: &str,
    name: &str,
    works_for: Option<u64>,
) -> String {
    let accepted = emulator
        .batch(
            case,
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
        .unwrap_or_else(|| panic!("case {case:?}: expected a jobId, got {accepted}"))
        .to_string()
}

/// `DescribeServiceJob` once.
pub(crate) async fn described(emulator: &Emulator, case: &str, job_id: &str) -> Value {
    emulator
        .batch(case, "/v1/describeservicejob", json!({ "jobId": job_id }))
        .await
}

/// The `status` a read reports.
pub(crate) fn status_of(detail: &Value) -> String {
    detail["status"].as_str().unwrap_or_default().to_string()
}

/// Look again until `job_id` reports one of `wanted`, answering the read that saw it.
pub(crate) async fn polled_until_status(
    emulator: &Emulator,
    case: &str,
    job_id: &str,
    wanted: &[&str],
) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let detail = described(emulator, case, job_id).await;
        if wanted.contains(&status_of(&detail).as_str()) {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected one of {wanted:?}, last read {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The job ARNs `GetJobQueueSnapshot` reports at the front of the quota share `share`.
async fn front_of_share(emulator: &Emulator, case: &str, queue: &str, share: &str) -> Vec<String> {
    let snapshot = emulator
        .batch(case, "/v1/getjobqueuesnapshot", json!({ "jobQueue": queue }))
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

/// RULE, on the two constants themselves: the window the clock reveals a dispatched service
/// job's work over must OUTLAST the moves a client makes while it acts on the occupancy that
/// work holds — so a window narrowed back under them fails here, and not only as a race in the
/// suite below.
#[test]
fn the_revealed_window_outlasts_the_moves_a_client_makes_behind_the_holder() {
    let revealed = service_com_amazonaws_sagemaker_sagemaker::state::MAX_REVEALED_CONTAINER_WORK;
    let one_step = Duration::from_millis(
        u64::try_from(state::SERVICE_JOB_DISPATCH_MILLIS).unwrap_or_default(),
    );
    let steps = one_step.saturating_mul(CLIENT_STEPS_BEHIND_THE_HOLDER);
    assert!(
        revealed >= steps,
        "case \"the revealed window\": a client acting on what a dispatched service job holds \
         pays {CLIENT_STEPS_BEHIND_THE_HOLDER} moves of {one_step:?} each, so the work must be \
         revealed over at least {steps:?}, got {revealed:?}"
    );
}

/// RULE: while the holder's work is being done, every claimant the client queues behind it
/// stays queued and is reported at the front of its own share — the holder still RUNNING when
/// the client reads it again — and the unit goes to a waiting claimant, with no re-submission,
/// once the holder lets it go.
#[tokio::test]
async fn every_claimant_queued_behind_a_holder_waits_for_the_unit_it_holds() {
    // The rows: how many claimants the client queues behind the holder before reading it again.
    for claimants in [1_usize, 2] {
        let case = if claimants == 1 {
            "one claimant queued behind the holder"
        } else {
            "two claimants queued behind the holder"
        };
        let suffix = format!("occupancy{claimants}");
        let emulator = Emulator::new();
        emulator.given_bucket(BUCKET).await;
        let (queue, holding, waiting) = estate(&emulator, case, &suffix).await;

        let holder = submit(
            &emulator,
            case,
            &queue,
            &holding,
            &format!("sjhold{suffix}"),
            Some(HOLDER_WORKS_FOR),
        )
        .await;
        polled_until_status(&emulator, case, &holder, &["RUNNING"]).await;

        // Each claimant is queued in turn, and the client waits for that claimant's OWN
        // clock-owed move before it submits the next one: the window has to outlast all of it.
        let mut waiters: Vec<String> = Vec::with_capacity(claimants);
        for index in 0..claimants {
            let waiter = submit(
                &emulator,
                case,
                &queue,
                &waiting,
                &format!("sjwait{suffix}x{index}"),
                None,
            )
            .await;
            let read = polled_until_status(&emulator, case, &waiter, &["RUNNABLE"]).await;
            assert!(
                QUEUED.contains(&status_of(&read).as_str()),
                "case {case:?}: the sole unit is allocated to the other share, so this job must \
                 stay queued rather than be dispatched, got {read}"
            );
            waiters.push(waiter);
        }

        // The snapshot reports the first queued job of the withheld share, and the holder is
        // STILL running the work that holds the unit — read after all of the above.
        let first_arn = described(&emulator, case, &waiters[0]).await["jobArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let front = front_of_share(&emulator, case, &queue, &waiting).await;
            if front.contains(&first_arn) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the withheld share must report its first queued job at the \
                 front of the share, got {front:?} for {first_arn}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        let held = described(&emulator, case, &holder).await;
        assert_eq!(
            status_of(&held),
            "RUNNING",
            "case {case:?}: the holder's work states {HOLDER_WORKS_FOR} seconds, so it must \
             still be RUNNING after the client has queued {claimants} claimant(s) behind it and \
             read the queue, got {held}"
        );
        for waiter in &waiters {
            let read = described(&emulator, case, waiter).await;
            assert!(
                QUEUED.contains(&status_of(&read).as_str()),
                "case {case:?}: every claimant behind the holder is still queued while the \
                 holder has the unit, got {read}"
            );
        }

        // The unit comes back when the holder lets it go, and a claimant that was already
        // queued is dispatched on it with no re-submission.
        emulator
            .batch(
                case,
                "/v1/terminateservicejob",
                json!({"jobId": &holder, "reason": "the caller asked for it"}),
            )
            .await;
        let dispatched = polled_until_status(&emulator, case, &waiters[0], &["RUNNING"]).await;
        assert!(
            dispatched["startedAt"].as_i64().unwrap_or_default() > 0,
            "case {case:?}: a claimant dispatched on the freed unit reports when its work \
             started, got {dispatched}"
        );
    }
}
