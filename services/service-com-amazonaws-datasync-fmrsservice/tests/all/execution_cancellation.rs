// SPDX-License-Identifier: CC0-1.0

//! Stopping a transfer run, and what stopping one refuses.
//!
//! RULE: a request to stop a run of a transfer task is accepted for as long as that run
//! has NOT ended, whatever it is doing — waiting its turn in its task's queue, or part way
//! through its phases — and refused once it has ended, because there is nothing left to
//! interrupt. A run that is stopped ends where it stood: it keeps what the phases behind it
//! established, never runs a phase it had not reached, ends in the terminal failure status
//! every observer of the run reports, and frees its task so the next run of it goes ahead.
//!
//! Every case goes through the same front door a client uses — `POST /` with
//! `X-Amz-Target: FmrsService.<Operation>` and an `awsJson1_1` body — against a router that
//! mounts DataSync beside this emulator's own Amazon S3 and IAM on ONE engine, so the
//! objects a run moves before it is stopped are real objects of the object store and the
//! access its prepare step resolves is a real role policy IAM holds. Nothing reaches into a
//! state struct, and nothing waits for time to pass: a case that needs a span crossed moves
//! this emulator's clock across it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

/// The Region every request in this suite signs for, and the one its SDK clients address.
const REGION: &str = "us-west-2";

/// The one bucket access role these cases transfer under.
const ROLE_NAME: &str = "datasync-cancellation";

/// That role's one inline policy.
const POLICY_NAME: &str = "bucket-access";

/// The bucket a case's source location addresses.
const SOURCE_BUCKET: &str = "datasync-cancellation-source";

/// The bucket a case's destination location addresses, which starts out empty.
const DESTINATION_BUCKET: &str = "datasync-cancellation-destination";

/// The bucket every case's task report is configured to be written to, which starts out
/// empty and holds nothing but reports.
const REPORT_BUCKET: &str = "datasync-cancellation-reports";

/// The prefix under that bucket the report configuration asks for.
const REPORT_PREFIX: &str = "reports";

/// The segment a summary report is published under inside that prefix, which is the
/// report-type segment of AWS's task report layout.
const SUMMARY_SEGMENT: &str = "Summary-Reports";

/// How long each step of a run takes, as this service's own `state::TRANSITION_SPAN`
/// declares it: one span per phase, and one to stop a run whose transfer is under way.
const TRANSITION_SPAN: Duration =
    service_com_amazonaws_datasync_fmrsservice::state::TRANSITION_SPAN;

/// The objects the source bucket holds, with two distinct sizes under two distinct
/// prefixes, so what a phase counted cannot be confused with a constant.
const SOURCE_OBJECTS: &[(&str, &[u8])] = &[
    ("first.txt", b"the first object"),
    ("nested/second.bin", b"the second object, which is longer"),
];

/// How many phases a run walks, and so how many spans carry it from its start to the end
/// of its last phase.
const PHASE_SPANS: u32 = 4;

/// DataSync, Amazon S3 and IAM on one shared engine, whose clock the case drives.
struct Aws {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Aws {
    /// Stand up the router with the three services mounted on a fresh engine, with the
    /// clock held still: nothing this service owes falls due until the case moves it, so no
    /// outcome here depends on how fast the host ran the request before it.
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_datasync_fmrsservice::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        service_common::clock::stop(&*engine).expect("the in-memory engine holds a clock");
        Self { router, engine }
    }

    /// Move this emulator's clock on by `span`, which is how a case crosses a span a step
    /// is owed after instead of waiting for it.
    fn move_the_clock(&self, span: Duration) {
        service_common::clock::advance(&*self.engine, span)
            .expect("the in-memory engine holds a clock");
    }

    /// A handle to this emulator for driving it through an AWS SDK client: the same
    /// in-process seam the handlers reach the object store and IAM through.
    fn callback(&self) -> EmbeddedEmulator {
        EmbeddedEmulator::from_router(self.router.clone())
    }

    /// An Amazon S3 client over that seam, built the one way the tree builds it.
    fn s3(&self) -> ::aws_sdk_s3::Client {
        ::service_common::s3_client::s3_client(&self.callback(), REGION)
    }

    /// An IAM client over that same seam.
    fn iam(&self) -> ::aws_sdk_iam::Client {
        ::service_common::iam_client::iam_client_through(&self.callback(), REGION)
    }

    /// One `awsJson1_1` DataSync call, returning the HTTP status and the parsed body.
    async fn call(&self, operation: &str, body: Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("FmrsService.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDDATASYNCTEST/20260101/{REGION}\
                     /datasync/aws4_request, SignedHeaders=host;x-amz-target, Signature=00"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let payload = response.into_body();
        let parsed = if payload.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&payload)
                .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
        };
        (status, parsed)
    }

    /// A DataSync call that must succeed, returning its body.
    async fn ok(&self, operation: &str, body: Value, case: &str) -> Value {
        let (status, parsed) = self.call(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {operation} to answer 200, got {status} with {parsed}"
        );
        parsed
    }

    /// Ask for the run `execution_arn` names to be stopped.
    async fn cancel(&self, execution_arn: &str) -> (u16, Value) {
        self.call(
            "CancelTaskExecution",
            json!({ "TaskExecutionArn": execution_arn }),
        )
        .await
    }

    /// Ask for that run to be stopped, where the request must be accepted.
    async fn cancel_ok(&self, execution_arn: &str, case: &str) {
        let (status, body) = self.cancel(execution_arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the stop to be accepted, got {status} with {body}"
        );
        assert!(
            body.as_object().is_some_and(|members| members.is_empty()),
            "case {case:?}: CancelTaskExecution reports nothing of its own, got {body}"
        );
    }

    /// Create `bucket` and put every object of `objects` in it.
    async fn seed_bucket(&self, bucket: &str, objects: &[(&str, &[u8])], case: &str) {
        let created = self
            .s3()
            .create_bucket()
            .bucket(bucket)
            .create_bucket_configuration(
                ::aws_sdk_s3::types::CreateBucketConfiguration::builder()
                    .location_constraint(::aws_sdk_s3::types::BucketLocationConstraint::from(
                        REGION,
                    ))
                    .build(),
            )
            .send()
            .await;
        assert!(
            created.is_ok(),
            "case {case:?}: Amazon S3 must create the bucket {bucket}, got {created:?}"
        );
        for (key, body) in objects {
            let stored = self
                .s3()
                .put_object()
                .bucket(bucket)
                .key(*key)
                .body(::aws_sdk_s3::primitives::ByteStream::from(body.to_vec()))
                .send()
                .await;
            assert!(
                stored.is_ok(),
                "case {case:?}: Amazon S3 must store {key} in {bucket}, got {stored:?}"
            );
        }
    }

    /// The keys `bucket` holds now, in key order.
    async fn bucket_keys(&self, bucket: &str) -> Vec<String> {
        let listed = self
            .s3()
            .list_objects_v2()
            .bucket(bucket)
            .send()
            .await
            .expect("Amazon S3 lists a bucket this suite created");
        let mut keys: Vec<String> = listed
            .contents()
            .iter()
            .map(|object| object.key().unwrap_or_default().to_string())
            .collect();
        keys.sort();
        keys
    }

    /// The JSON object the report `key` holds, read back out of the object store.
    async fn report_body(&self, key: &str, case: &str) -> Value {
        let read = self
            .s3()
            .get_object()
            .bucket(REPORT_BUCKET)
            .key(key)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: Amazon S3 must serve the report {key}, got {error:?}")
            });
        let body = read
            .body
            .collect()
            .await
            .expect("the report arrives in full")
            .into_bytes();
        serde_json::from_slice(&body).unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the report must be JSON, got {error} for {body:?}",
                body = String::from_utf8_lossy(&body)
            )
        })
    }

    /// Create the bucket access role, with an inline policy over both buckets.
    async fn create_role(&self) -> String {
        let trust = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "Service": "datasync.amazonaws.com" },
                "Action": "sts:AssumeRole",
            }],
        });
        let created = self
            .iam()
            .create_role()
            .role_name(ROLE_NAME)
            .assume_role_policy_document(trust.to_string())
            .send()
            .await
            .expect("IAM creates the bucket access role");
        let resources: Vec<String> = [SOURCE_BUCKET, DESTINATION_BUCKET, REPORT_BUCKET]
            .iter()
            .flat_map(|bucket| {
                [
                    format!("arn:aws:s3:::{bucket}"),
                    format!("arn:aws:s3:::{bucket}/*"),
                ]
            })
            .collect();
        let document = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Action": ["s3:ListBucket", "s3:GetObject", "s3:PutObject", "s3:DeleteObject"],
                "Resource": resources,
            }],
        });
        self.iam()
            .put_role_policy()
            .role_name(ROLE_NAME)
            .policy_name(POLICY_NAME)
            .policy_document(document.to_string())
            .send()
            .await
            .expect("IAM stores the role's inline policy");
        created
            .role()
            .expect("the created role is reported")
            .arn()
            .to_string()
    }

    /// A task that copies [`SOURCE_OBJECTS`] from a seeded source bucket into an empty
    /// destination bucket, configured with a task report so every case can read what the
    /// report of the run it stops came to.
    async fn task(&self, case: &str) -> String {
        self.seed_bucket(SOURCE_BUCKET, SOURCE_OBJECTS, case).await;
        self.seed_bucket(DESTINATION_BUCKET, &[], case).await;
        self.seed_bucket(REPORT_BUCKET, &[], case).await;
        let role_arn = self.create_role().await;
        let mut locations = Vec::new();
        for bucket in [SOURCE_BUCKET, DESTINATION_BUCKET] {
            let created = self
                .ok(
                    "CreateLocationS3",
                    json!({
                        "S3BucketArn": format!("arn:aws:s3:::{bucket}"),
                        "S3Config": { "BucketAccessRoleArn": role_arn },
                    }),
                    case,
                )
                .await;
            locations.push(string(&created, "LocationArn", case));
        }
        let created = self
            .ok(
                "CreateTask",
                json!({
                    "SourceLocationArn": locations[0],
                    "DestinationLocationArn": locations[1],
                    "Name": "cancellation",
                    "TaskReportConfig": {
                        "Destination": {
                            "S3": {
                                "S3BucketArn": format!("arn:aws:s3:::{REPORT_BUCKET}"),
                                "BucketAccessRoleArn": role_arn,
                                "Subdirectory": REPORT_PREFIX,
                            },
                        },
                        "OutputType": "STANDARD",
                        "ReportLevel": "ERRORS_ONLY",
                    },
                }),
                case,
            )
            .await;
        string(&created, "TaskArn", case)
    }

    /// Start a run of `task_arn`, returning its `TaskExecutionArn`.
    async fn start_run(&self, task_arn: &str, case: &str) -> String {
        let started = self
            .ok("StartTaskExecution", json!({ "TaskArn": task_arn }), case)
            .await;
        string(&started, "TaskExecutionArn", case)
    }

    /// What `DescribeTaskExecution` reports for one run.
    async fn describe_run(&self, execution_arn: &str, case: &str) -> Value {
        self.ok(
            "DescribeTaskExecution",
            json!({ "TaskExecutionArn": execution_arn }),
            case,
        )
        .await
    }

    /// The status `DescribeTaskExecution` reports for one run.
    async fn run_status(&self, execution_arn: &str, case: &str) -> String {
        let described = self.describe_run(execution_arn, case).await;
        string(&described, "Status", case)
    }

    /// The status `DescribeTask` reports for one task.
    async fn task_status(&self, task_arn: &str, case: &str) -> String {
        let described = self
            .ok("DescribeTask", json!({ "TaskArn": task_arn }), case)
            .await;
        string(&described, "Status", case)
    }

    /// The status the `ListTaskExecutions` summary of `task_arn` reports for one run.
    async fn listed_status(&self, task_arn: &str, execution_arn: &str, case: &str) -> String {
        let page = self
            .ok("ListTaskExecutions", json!({ "TaskArn": task_arn }), case)
            .await;
        let entry = page["TaskExecutions"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a TaskExecutions list, got {page}"))
            .iter()
            .find(|entry| entry["TaskExecutionArn"].as_str() == Some(execution_arn))
            .unwrap_or_else(|| panic!("case {case:?}: {execution_arn} is not listed in {page}"))
            .clone();
        string(&entry, "Status", case)
    }
}

/// A required string member of a response body.
fn string(body: &Value, member: &str, case: &str) -> String {
    body[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string {member}, got {body}"))
        .to_string()
}

/// The three members of `Result` that report what each phase of a run established, in the
/// order the phases run.
const PHASE_MEMBERS: [&str; 3] = ["PrepareStatus", "TransferStatus", "VerifyStatus"];

/// The `Result.ErrorCode` a run that was stopped while an operation of its own was under
/// way reports, and the `Result.ErrorDetail` beside it.
const INTERRUPTED_ERROR_CODE: &str = "InvalidOpOnCancelledTask";
const INTERRUPTED_ERROR_DETAIL: &str = "Invalid operation on a cancelled task";

/// The same pair for a run that was stopped before it ever launched: nothing of it had
/// begun, so the cancellation itself is the whole of what it reports.
const CANCELLED_ERROR_CODE: &str = "SyncCancelled";
const CANCELLED_ERROR_DETAIL: &str = "This task execution was cancelled";

/// The `ReportResult.ErrorCode` and `ReportResult.ErrorDetail` a run that generated no
/// task report at all reports.
const NO_REPORTS_CODE: &str = "TaskReportNoReportsGenerated";
const NO_REPORTS_DETAIL: &str = "Execution error occurred prior to generating any task reports";

/// One row of the stop table: a run is stopped once `spans` of its spans have been
/// crossed, where it reports `status_before`, and afterwards the phases that had already
/// run report `phases` and the destination holds `copied` of the source's objects.
struct StopRow {
    case: &'static str,
    spans: u32,
    status_before: &'static str,
    phases: [&'static str; 3],
    copied: usize,
}

/// One row per step of a run that can still be stopped — every value of the modelled
/// `TaskExecutionStatus` a run under way reports — with what the run keeps reporting
/// afterwards.
const STOP_ROWS: [StopRow; 4] = [
    StopRow {
        case: "stopped before any phase of it had run",
        spans: 0,
        status_before: "LAUNCHING",
        phases: ["PENDING", "PENDING", "PENDING"],
        copied: 0,
    },
    StopRow {
        case: "stopped while sizing up the work",
        spans: 1,
        status_before: "PREPARING",
        phases: ["PENDING", "PENDING", "PENDING"],
        copied: 0,
    },
    StopRow {
        case: "stopped while moving the objects",
        spans: 2,
        status_before: "TRANSFERRING",
        phases: ["SUCCESS", "PENDING", "PENDING"],
        copied: 0,
    },
    StopRow {
        case: "stopped while comparing the two sides",
        spans: 3,
        status_before: "VERIFYING",
        phases: ["SUCCESS", "SUCCESS", "PENDING"],
        copied: SOURCE_OBJECTS.len(),
    },
];

/// A run under way is stopped wherever the clock left it: it reports the stop while it is
/// being carried out, then ends in the failure status, keeping what its phases had
/// established and never running one they had not reached.
#[tokio::test]
async fn a_run_under_way_is_stopped_wherever_the_clock_left_it() {
    for row in &STOP_ROWS {
        let case = row.case;
        let aws = Aws::new();
        let task_arn = aws.task(case).await;
        let run = aws.start_run(&task_arn, case).await;
        for _ in 0..row.spans {
            aws.move_the_clock(TRANSITION_SPAN);
        }
        assert_eq!(
            aws.run_status(&run, case).await,
            row.status_before,
            "case {case:?}: the run must stand at {expected:?} before it is stopped",
            expected = row.status_before
        );

        aws.cancel_ok(&run, case).await;
        assert_eq!(
            aws.run_status(&run, case).await,
            "CANCELLING",
            "case {case:?}: the run reports the stop being carried out"
        );
        assert_eq!(
            aws.task_status(&task_arn, case).await,
            "RUNNING",
            "case {case:?}: the task is busy until the run it holds has ended"
        );

        aws.move_the_clock(TRANSITION_SPAN);
        let ended = aws.describe_run(&run, case).await;
        assert_eq!(
            string(&ended, "Status", case),
            "ERROR",
            "case {case:?}: a stopped run ends in the failure status, got {ended}"
        );
        assert!(
            !ended["EndTime"].is_null(),
            "case {case:?}: a run that has ended reports when it ended, got {ended}"
        );
        for (index, member) in PHASE_MEMBERS.iter().enumerate() {
            assert_eq!(
                ended["Result"][member].as_str(),
                Some(row.phases[index]),
                "case {case:?}: {member} must report {expected:?}, got {ended}",
                expected = row.phases[index]
            );
        }
        // The task report describes the transfer the run made, and a run that was stopped
        // made none: no report is written for it, and what every observer reads is that no
        // complete report could be made.
        assert_eq!(
            ended["ReportResult"]["Status"].as_str(),
            Some("ERROR"),
            "case {case:?}: no complete task report can be made for a stopped run, got {ended}"
        );
        assert_eq!(
            ended["ReportResult"]["ErrorCode"].as_str(),
            Some(NO_REPORTS_CODE),
            "case {case:?}: the report result states that no report was generated, got {ended}"
        );
        assert_eq!(
            ended["ReportResult"]["ErrorDetail"].as_str(),
            Some(NO_REPORTS_DETAIL),
            "case {case:?}: the report result describes why none was generated, got {ended}"
        );
        let reports = aws.bucket_keys(REPORT_BUCKET).await;
        assert!(
            reports.is_empty(),
            "case {case:?}: a stopped run writes no task report, got {reports:?}"
        );
        // A run that was part way through an operation of its own when it was stopped
        // reports that operation being made invalid by the cancellation.
        assert_eq!(
            ended["Result"]["ErrorCode"].as_str(),
            Some(INTERRUPTED_ERROR_CODE),
            "case {case:?}: expected the interrupted-run class, got {ended}"
        );
        assert_eq!(
            ended["Result"]["ErrorDetail"].as_str(),
            Some(INTERRUPTED_ERROR_DETAIL),
            "case {case:?}: the run describes the error it ended on, got {ended}"
        );
        assert_eq!(
            aws.listed_status(&task_arn, &run, case).await,
            "ERROR",
            "case {case:?}: the run's list entry reports the status it ended in"
        );
        assert_eq!(
            aws.task_status(&task_arn, case).await,
            "AVAILABLE",
            "case {case:?}: the stopped run has ended, so its task is free again"
        );
        if row.phases[0] == "SUCCESS" {
            assert_eq!(
                ended["EstimatedFilesToTransfer"].as_i64(),
                Some(SOURCE_OBJECTS.len() as i64),
                "case {case:?}: what the prepare step found stands, got {ended}"
            );
        }
        let copied = aws.bucket_keys(DESTINATION_BUCKET).await;
        assert_eq!(
            copied.len(),
            row.copied,
            "case {case:?}: the destination holds what the phases that ran moved, got {copied:?}"
        );

        // Nothing it owed before is owed any more: however far the clock goes, no later
        // phase of a stopped run ever runs.
        for _ in 0..PHASE_SPANS + 2 {
            aws.move_the_clock(TRANSITION_SPAN);
        }
        let later = aws.describe_run(&run, case).await;
        assert_eq!(
            string(&later, "Status", case),
            "ERROR",
            "case {case:?}: a stopped run never finishes its work, got {later}"
        );
        let copied_later = aws.bucket_keys(DESTINATION_BUCKET).await;
        assert_eq!(
            copied_later, copied,
            "case {case:?}: a stopped run moves nothing more, got {copied_later:?}"
        );
    }
}

/// A run still waiting its turn has no transfer to interrupt, so stopping it ends it at
/// once, without it ever launching — and the run ahead of it carries on and copies.
#[tokio::test]
async fn a_run_still_waiting_its_turn_is_stopped_without_ever_launching() {
    let case = "a queued run is stopped";
    let aws = Aws::new();
    let task_arn = aws.task(case).await;
    let ahead = aws.start_run(&task_arn, case).await;
    let waiting = aws.start_run(&task_arn, case).await;
    assert_eq!(
        aws.run_status(&waiting, case).await,
        "QUEUED",
        "case {case:?}: the second run of a task waits for the first"
    );

    aws.cancel_ok(&waiting, case).await;
    let stopped = aws.describe_run(&waiting, case).await;
    assert_eq!(
        string(&stopped, "Status", case),
        "ERROR",
        "case {case:?}: a run with nothing to interrupt ends at once, got {stopped}"
    );
    assert!(
        stopped["LaunchTime"].is_null(),
        "case {case:?}: a run stopped before its turn never launched, got {stopped}"
    );
    assert!(
        !stopped["EndTime"].is_null(),
        "case {case:?}: a run that has ended reports when it ended, got {stopped}"
    );
    // Nothing of this run had begun, so what it reports is the cancellation itself rather
    // than an operation of its own that the stop made invalid.
    assert_eq!(
        stopped["Result"]["ErrorCode"].as_str(),
        Some(CANCELLED_ERROR_CODE),
        "case {case:?}: expected the plain cancellation class, got {stopped}"
    );
    assert_eq!(
        stopped["Result"]["ErrorDetail"].as_str(),
        Some(CANCELLED_ERROR_DETAIL),
        "case {case:?}: the run describes the error it ended on, got {stopped}"
    );
    assert_eq!(
        stopped["ReportResult"]["Status"].as_str(),
        Some("ERROR"),
        "case {case:?}: a run that never transferred has no report to make, got {stopped}"
    );
    assert_eq!(
        stopped["ReportResult"]["ErrorCode"].as_str(),
        Some(NO_REPORTS_CODE),
        "case {case:?}: the report result states that no report was generated, got {stopped}"
    );
    assert_eq!(
        stopped["ReportResult"]["ErrorDetail"].as_str(),
        Some(NO_REPORTS_DETAIL),
        "case {case:?}: the report result describes why none was generated, got {stopped}"
    );
    assert_eq!(
        aws.listed_status(&task_arn, &waiting, case).await,
        "ERROR",
        "case {case:?}: the stopped run's list entry reports the status it ended in"
    );
    assert_eq!(
        aws.run_status(&ahead, case).await,
        "LAUNCHING",
        "case {case:?}: stopping the run behind it leaves the run ahead where it was"
    );
    assert_eq!(
        aws.task_status(&task_arn, case).await,
        "RUNNING",
        "case {case:?}: the task is still busy with the run ahead"
    );

    for _ in 0..PHASE_SPANS {
        aws.move_the_clock(TRANSITION_SPAN);
    }
    assert_eq!(
        aws.run_status(&ahead, case).await,
        "SUCCESS",
        "case {case:?}: the run ahead finishes its work"
    );
    assert_eq!(
        aws.run_status(&waiting, case).await,
        "ERROR",
        "case {case:?}: the stopped run never runs, whatever the clock does"
    );
    assert_eq!(
        aws.task_status(&task_arn, case).await,
        "AVAILABLE",
        "case {case:?}: both runs have ended, so the task is free again"
    );
    let copied = aws.bucket_keys(DESTINATION_BUCKET).await;
    let expected: Vec<String> = SOURCE_OBJECTS
        .iter()
        .map(|(key, _)| (*key).to_string())
        .collect();
    assert_eq!(
        copied, expected,
        "case {case:?}: the run ahead copied the source, got {copied:?}"
    );

    // The run that DID transfer has a report, and the report is an object of this
    // emulator's own object store saying what that run did.
    let ahead_report = aws.describe_run(&ahead, case).await;
    assert_eq!(
        ahead_report["ReportResult"]["Status"].as_str(),
        Some("SUCCESS"),
        "case {case:?}: the report of the run that finished is complete, got {ahead_report}"
    );
    let reports = aws.bucket_keys(REPORT_BUCKET).await;
    assert_eq!(
        reports,
        vec![report_key(&ahead)],
        "case {case:?}: exactly the finished run's report is written, got {reports:?}"
    );
    let report = aws.report_body(&report_key(&ahead), case).await;
    assert_eq!(
        report["TaskExecutionId"].as_str(),
        Some(ahead.rsplit('/').next().unwrap_or(ahead.as_str())),
        "case {case:?}: the report names the run it describes, got {report}"
    );
    assert_eq!(
        report["Result"]["FilesTransferred"].as_i64(),
        ahead_report["FilesTransferred"].as_i64(),
        "case {case:?}: the report states what the run transferred, got {report}"
    );
}

/// The key the report of `execution_arn` is written under: the prefix the configuration
/// asked for, the segment of the report's own type, then the task and the run the report
/// describes.
fn report_key(execution_arn: &str) -> String {
    let id = execution_arn.rsplit('/').next().unwrap_or(execution_arn);
    let task = execution_arn
        .split('/')
        .nth(1)
        .unwrap_or_else(|| panic!("a task execution ARN nests under its task: {execution_arn}"));
    format!("{REPORT_PREFIX}/{SUMMARY_SEGMENT}/{task}/{id}/{id}.summary.json")
}

/// A task whose run was stopped runs again: the next run of it copies the source in full.
#[tokio::test]
async fn the_run_after_a_stopped_one_copies_the_source_in_full() {
    let case = "the next run of a task whose run was stopped";
    let aws = Aws::new();
    let task_arn = aws.task(case).await;
    let stopped = aws.start_run(&task_arn, case).await;
    aws.cancel_ok(&stopped, case).await;
    aws.move_the_clock(TRANSITION_SPAN);
    assert_eq!(
        aws.run_status(&stopped, case).await,
        "ERROR",
        "case {case:?}: the first run was stopped before it moved anything"
    );
    let after_stop = aws.bucket_keys(DESTINATION_BUCKET).await;
    assert!(
        after_stop.is_empty(),
        "case {case:?}: a run stopped before it transferred moves nothing, got {after_stop:?}"
    );

    let next = aws.start_run(&task_arn, case).await;
    assert_ne!(
        next, stopped,
        "case {case:?}: the next run of the task is a run of its own"
    );
    for _ in 0..PHASE_SPANS {
        aws.move_the_clock(TRANSITION_SPAN);
    }
    let finished = aws.describe_run(&next, case).await;
    assert_eq!(
        string(&finished, "Status", case),
        "SUCCESS",
        "case {case:?}: the next run finishes its work, got {finished}"
    );
    assert_eq!(
        finished["ReportResult"]["Status"].as_str(),
        Some("SUCCESS"),
        "case {case:?}: the task report of a run that finished is complete, got {finished}"
    );
    let reports = aws.bucket_keys(REPORT_BUCKET).await;
    assert_eq!(
        reports,
        vec![report_key(&next)],
        "case {case:?}: only the run that finished has a report, got {reports:?}"
    );
    let copied = aws.bucket_keys(DESTINATION_BUCKET).await;
    let expected: Vec<String> = SOURCE_OBJECTS
        .iter()
        .map(|(key, _)| (*key).to_string())
        .collect();
    assert_eq!(
        copied, expected,
        "case {case:?}: the next run copies the whole source, got {copied:?}"
    );
    assert_eq!(
        aws.run_status(&stopped, case).await,
        "ERROR",
        "case {case:?}: the run that was stopped stays where it ended"
    );
}

/// Asking again for a run that is already being stopped changes nothing: the run still
/// ends one span after the FIRST request, not after the last one.
#[tokio::test]
async fn asking_twice_does_not_move_where_a_run_ends() {
    let case = "two stop requests for one run";
    let aws = Aws::new();
    let task_arn = aws.task(case).await;
    let run = aws.start_run(&task_arn, case).await;
    aws.cancel_ok(&run, case).await;

    // Part way through the stop, with the run still being stopped, ask again.
    aws.move_the_clock(TRANSITION_SPAN / 2);
    assert_eq!(
        aws.run_status(&run, case).await,
        "CANCELLING",
        "case {case:?}: the stop is still being carried out"
    );
    aws.cancel_ok(&run, case).await;

    // One whole span after the FIRST request the run has ended, which it could not have if
    // the second request had started the stop over.
    aws.move_the_clock(TRANSITION_SPAN / 2);
    assert_eq!(
        aws.run_status(&run, case).await,
        "ERROR",
        "case {case:?}: the run ends a span after the first request, not after the last"
    );
}

/// One row of the refusal table: a stop this service will not accept, and the whole
/// message it is refused with.
struct RefusalRow {
    case: &'static str,
    /// How many spans are crossed before the stop is asked for.
    spans: u32,
    /// Whether the run is stopped (and its stop carried out) before the case asks.
    stopped_first: bool,
    /// The status the run is in when the case asks.
    status: &'static str,
    /// The class discriminator both code members carry, when this refusal class has one.
    error_code: Option<&'static str>,
}

/// The one message a stop of a run that has ENDED is refused with: the status it states is
/// the internal status every ended run is in, not the one `DescribeTaskExecution` reports.
const ENDED_RUN_REFUSAL: &str = "Sync task cannot be cancelled in its current status: COMPLETED.";

/// A run that has ENDED cannot be stopped, whichever way it ended.
const REFUSAL_ROWS: [RefusalRow; 2] = [
    RefusalRow {
        case: "a run that finished its work",
        spans: PHASE_SPANS,
        stopped_first: false,
        status: "SUCCESS",
        error_code: None,
    },
    RefusalRow {
        case: "a run that was already stopped",
        spans: 0,
        stopped_first: true,
        status: "ERROR",
        error_code: None,
    },
];

/// A run that has ended is refused with a client error naming the status it is in, and the
/// refusal changes nothing about the run.
#[tokio::test]
async fn a_run_that_has_ended_cannot_be_stopped() {
    for row in &REFUSAL_ROWS {
        let case = row.case;
        let aws = Aws::new();
        let task_arn = aws.task(case).await;
        let run = aws.start_run(&task_arn, case).await;
        if row.stopped_first {
            aws.cancel_ok(&run, case).await;
        }
        for _ in 0..row.spans.max(1) {
            aws.move_the_clock(TRANSITION_SPAN);
        }
        assert_eq!(
            aws.run_status(&run, case).await,
            row.status,
            "case {case:?}: the run must have ended in {expected:?} before the case asks",
            expected = row.status
        );

        let (status, body) = aws.cancel(&run).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a run that has ended is refused, got {status} with {body}"
        );
        assert!(
            body["__type"]
                .as_str()
                .unwrap_or_default()
                .contains("InvalidRequestException"),
            "case {case:?}: expected an InvalidRequestException, got {body}"
        );
        let execution_id = run.rsplit('/').next().unwrap_or(&run);
        assert_eq!(
            body["message"].as_str(),
            Some(ENDED_RUN_REFUSAL),
            "case {case:?}: the refusal states the internal status of an ended run and \
             names neither the run nor its API status, got {body}"
        );
        assert!(
            !body["message"]
                .as_str()
                .unwrap_or_default()
                .contains(execution_id),
            "case {case:?}: the refusal never names the run it refused, got {body}"
        );
        assert_eq!(
            body["errorCode"].as_str(),
            row.error_code,
            "case {case:?}: expected the refusal class {expected:?}, got {body}",
            expected = row.error_code
        );
        assert_eq!(
            body["datasyncErrorCode"].as_str(),
            row.error_code,
            "case {case:?}: both code members carry the refusal class, got {body}"
        );
        assert_eq!(
            aws.run_status(&run, case).await,
            row.status,
            "case {case:?}: a refused stop changes nothing about the run"
        );
    }
}

/// An ARN naming no run this account holds is refused with the not-found class of the
/// surface that holds runs, which identifies the run by its bare resource id.
#[tokio::test]
async fn a_stop_of_a_run_the_account_does_not_hold_is_refused() {
    let case = "an ARN naming no run";
    let aws = Aws::new();
    let task_arn = aws.task(case).await;
    let unheld = format!("{task_arn}/execution/exec-0a1b2c3d4e5f60718");

    let (status, body) = aws.cancel(&unheld).await;
    assert_eq!(
        status, 400,
        "case {case:?}: an unresolvable run is refused, got {status} with {body}"
    );
    assert_eq!(
        body["message"].as_str(),
        Some("Task execution exec-0a1b2c3d4e5f60718 is not found."),
        "case {case:?}: the refusal names the run by its bare id, got {body}"
    );
    for member in ["errorCode", "datasyncErrorCode"] {
        assert_eq!(
            body[member].as_str(),
            Some("SyncTaskNotFound"),
            "case {case:?}: {member} carries the not-found class of the run surface, got {body}"
        );
    }
}
