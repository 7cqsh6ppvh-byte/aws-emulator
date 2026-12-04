// SPDX-License-Identifier: CC0-1.0

//! Where a run publishes its task report, and what the report says.
//!
//! RULE: a run configured with a task report publishes each report object below the
//! subdirectory its destination names, under a segment naming the report's TYPE —
//! `Summary-Reports` for the summary every configured run publishes — keyed below that by
//! the task and the run it describes and suffixed `.json`; the summary document states the
//! account, the run, the status the run ended in, the two locations it copied between, what
//! it transferred and the filters it applied. A run that ended with no complete transfer to
//! describe publishes nothing and reports that NO report was generated, with the error that
//! outcome carries.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: FmrsService.<Operation>` and an `awsJson1_1` body — against a router that
//! mounts DataSync beside this emulator's own Amazon S3 and IAM on ONE engine, so a report
//! an observer is told about is an object the object store really holds and is read back
//! with an Amazon S3 client. Nothing reaches into a state struct, and nothing waits for time
//! to pass: a case that needs a span crossed moves this emulator's clock across it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

/// The Region every request in this suite signs for, and the one its SDK clients address.
const REGION: &str = "us-west-2";

/// The role every case transfers and reports under.
const ROLE_NAME: &str = "datasync-task-reports";

/// The buckets a case uses: the source it copies, the destination it copies into, and the
/// one its reports are published to.
const SOURCE_BUCKET: &str = "datasync-report-source";
const DESTINATION_BUCKET: &str = "datasync-report-destination";
const REPORT_BUCKET: &str = "datasync-report-destination-reports";

/// The objects the source holds, with two distinct sizes so a counter the report states
/// cannot be confused with a constant.
const SOURCE_OBJECTS: &[(&str, &[u8])] = &[
    ("first.txt", b"the first object"),
    ("nested/second.bin", b"the second object, which is longer"),
];

/// How long each step of a run takes, as this service's own `state::TRANSITION_SPAN`
/// declares it.
const TRANSITION_SPAN: Duration =
    service_com_amazonaws_datasync_fmrsservice::state::TRANSITION_SPAN;

/// How many spans carry a run from its start past the end of its last phase.
const PHASE_SPANS: u32 = 4;

/// The report-type segment a SUMMARY report is published under, from AWS's task report
/// layout: summary reports sit under this segment of the subdirectory, detailed ones under
/// `Detailed-Reports` beside it.
const SUMMARY_SEGMENT: &str = "Summary-Reports";

/// The account id every ARN this emulator mints carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The `ReportResult.ErrorCode` and `ReportResult.ErrorDetail` a run that generated no task
/// report at all reports.
const NO_REPORTS_CODE: &str = "TaskReportNoReportsGenerated";
const NO_REPORTS_DETAIL: &str = "Execution error occurred prior to generating any task reports";

/// DataSync, Amazon S3 and IAM on one shared engine, whose clock the case drives.
struct Aws {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Aws {
    /// Stand up the router with the three services on a fresh engine, with the clock held
    /// still: nothing this service owes falls due until the case moves it.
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

    /// Move this emulator's clock on by `spans` of a run's own step.
    fn move_the_clock(&self, spans: u32) {
        service_common::clock::advance(&*self.engine, TRANSITION_SPAN * spans)
            .expect("the in-memory engine holds a clock");
    }

    /// A handle to this emulator for driving it through an AWS SDK client.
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

    /// The keys the report bucket holds under `prefix`, in key order — the listing a client
    /// locating its reports does.
    async fn report_keys(&self, prefix: &str) -> Vec<String> {
        let listed = self
            .s3()
            .list_objects_v2()
            .bucket(REPORT_BUCKET)
            .prefix(prefix)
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

    /// Create the bucket access role, with an inline policy over all three buckets.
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
            .policy_name("bucket-access")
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

    /// The three buckets, the role and a task between the two Amazon S3 locations, with
    /// `includes` as the task's include filters. Returns the task ARN, the role ARN and the
    /// two location ARNs.
    async fn task(&self, includes: Option<Value>, case: &str) -> (String, String, Vec<String>) {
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
        let mut request = json!({
            "SourceLocationArn": locations[0],
            "DestinationLocationArn": locations[1],
            "Name": "task-reports",
        });
        if let Some(includes) = includes {
            request["Includes"] = includes;
        }
        let created = self.ok("CreateTask", request, case).await;
        (
            string(&created, "TaskArn", case),
            role_arn,
            locations,
        )
    }

    /// Start a run of `task_arn` with `report_config` as its `TaskReportConfig`.
    async fn start_run(&self, task_arn: &str, report_config: Value, case: &str) -> String {
        let started = self
            .ok(
                "StartTaskExecution",
                json!({ "TaskArn": task_arn, "TaskReportConfig": report_config }),
                case,
            )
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
}

/// A required string member of a response body.
fn string(body: &Value, member: &str, case: &str) -> String {
    body[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string {member}, got {body}"))
        .to_string()
}

/// The bare resource id of an ARN: the segment after its last `/`.
fn id_of(arn: &str) -> &str {
    arn.rsplit('/').next().unwrap_or(arn)
}

/// The task id a `TaskExecutionArn` nests under.
fn task_id_of(execution_arn: &str) -> &str {
    execution_arn
        .split('/')
        .nth(1)
        .unwrap_or_else(|| panic!("a task execution ARN nests under its task: {execution_arn}"))
}

/// The report destination a case configures, over the report bucket and `subdirectory`.
fn destination(role_arn: &str, subdirectory: Option<&str>) -> Value {
    let mut s3 = json!({
        "S3BucketArn": format!("arn:aws:s3:::{REPORT_BUCKET}"),
        "BucketAccessRoleArn": role_arn,
    });
    if let Some(subdirectory) = subdirectory {
        s3["Subdirectory"] = json!(subdirectory);
    }
    json!({ "S3": s3 })
}

/// One row of the layout table: a report destination, and the prefix a client lists to find
/// the report it published.
struct LayoutRow {
    case: &'static str,
    /// The `Subdirectory` the destination names, if it names one.
    subdirectory: Option<&'static str>,
    /// The `OutputType` the configuration asks for, one of the modelled `ReportOutputType`
    /// values (`smithy_query shape=ReportOutputType`).
    output_type: &'static str,
    /// The subdirectory the key is expected below, with the slashes a client would write.
    expected_prefix: &'static str,
}

/// The rows differ along the subdirectory form (none, one segment, one written with
/// slashes around it, a nested path) and along the report type asked for.
const LAYOUT_ROWS: [LayoutRow; 5] = [
    LayoutRow {
        case: "a summary report under one subdirectory",
        subdirectory: Some("audit"),
        output_type: "SUMMARY_ONLY",
        expected_prefix: "audit/",
    },
    LayoutRow {
        case: "a subdirectory written with slashes around it",
        subdirectory: Some("/audit/"),
        output_type: "SUMMARY_ONLY",
        expected_prefix: "audit/",
    },
    LayoutRow {
        case: "a nested subdirectory",
        subdirectory: Some("logs/datasync/audit"),
        output_type: "SUMMARY_ONLY",
        expected_prefix: "logs/datasync/audit/",
    },
    LayoutRow {
        case: "no subdirectory at all",
        subdirectory: None,
        output_type: "SUMMARY_ONLY",
        expected_prefix: "",
    },
    LayoutRow {
        case: "the standard report type",
        subdirectory: Some("audit"),
        output_type: "STANDARD",
        expected_prefix: "audit/",
    },
];

/// A run's summary report is published under the report-type segment of the subdirectory the
/// destination named, keyed by the task and the run, and a client that lists that
/// subdirectory finds exactly it.
#[tokio::test]
async fn a_run_publishes_its_summary_report_under_the_report_type_segment() {
    for row in &LAYOUT_ROWS {
        let case = row.case;
        let aws = Aws::new();
        let (task_arn, role_arn, _) = aws.task(None, case).await;
        let run = aws
            .start_run(
                &task_arn,
                json!({
                    "Destination": destination(&role_arn, row.subdirectory),
                    "OutputType": row.output_type,
                }),
                case,
            )
            .await;
        for _ in 0..PHASE_SPANS {
            aws.move_the_clock(1);
        }
        let ended = aws.describe_run(&run, case).await;
        assert_eq!(
            string(&ended, "Status", case),
            "SUCCESS",
            "case {case:?}: the run must have finished its work, got {ended}"
        );
        assert_eq!(
            ended["ReportResult"]["Status"].as_str(),
            Some("SUCCESS"),
            "case {case:?}: the report of a run that finished is complete, got {ended}"
        );

        // What a client that locates its reports the documented way finds: the listing of
        // the subdirectory it asked for, which holds exactly this run's summary report.
        let listed = aws.report_keys(row.expected_prefix).await;
        let expected = format!(
            "{prefix}{SUMMARY_SEGMENT}/{task}/{id}/{id}.summary.json",
            prefix = row.expected_prefix,
            task = task_id_of(&run),
            id = id_of(&run),
        );
        assert_eq!(
            listed,
            vec![expected.clone()],
            "case {case:?}: expected exactly {expected} under {prefix:?}, got {listed:?}",
            prefix = row.expected_prefix
        );
        let key = &listed[0];
        assert!(
            key.starts_with(&format!("{}{SUMMARY_SEGMENT}/", row.expected_prefix)),
            "case {case:?}: the key sits under the summary segment, got {key}"
        );
        assert!(
            key.contains(id_of(&run)) && key.ends_with(".json"),
            "case {case:?}: the key names the run and is a JSON object, got {key}"
        );
    }
}

/// The summary document states what the run did: the account and the run it describes, the
/// status it ended in, the two locations it copied between, the counters its phases filled
/// and the filters it applied.
#[tokio::test]
async fn the_summary_document_states_what_the_run_did() {
    let case = "a run that copied the source in full";
    let aws = Aws::new();
    let includes = json!([{ "FilterType": "SIMPLE_PATTERN", "Value": "/nested" }]);
    let (task_arn, role_arn, locations) = aws.task(Some(includes), case).await;
    let run = aws
        .start_run(
            &task_arn,
            json!({
                "Destination": destination(&role_arn, Some("audit")),
                "OutputType": "SUMMARY_ONLY",
            }),
            case,
        )
        .await;
    for _ in 0..PHASE_SPANS {
        aws.move_the_clock(1);
    }
    let ended = aws.describe_run(&run, case).await;
    let keys = aws.report_keys("audit/").await;
    assert_eq!(
        keys.len(),
        1,
        "case {case:?}: the run publishes one summary report, got {keys:?}"
    );
    let report = aws.report_body(&keys[0], case).await;

    assert_eq!(
        report["AccountId"].as_str(),
        Some(ACCOUNT),
        "case {case:?}: the report names the account that holds the run, got {report}"
    );
    assert_eq!(
        report["TaskExecutionId"].as_str(),
        Some(id_of(&run)),
        "case {case:?}: the report names the run it describes, got {report}"
    );
    assert_eq!(
        report["TaskId"].as_str(),
        Some(task_id_of(&run)),
        "case {case:?}: the report names the task the run belongs to, got {report}"
    );
    assert_eq!(
        report["OverallStatus"].as_str(),
        ended["Status"].as_str(),
        "case {case:?}: the report states the status the run ended in, got {report}"
    );
    assert_eq!(
        report["SourceLocation"]["LocationId"].as_str(),
        Some(id_of(&locations[0])),
        "case {case:?}: the report names the location copied from, got {report}"
    );
    assert_eq!(
        report["DestinationLocation"]["LocationId"].as_str(),
        Some(id_of(&locations[1])),
        "case {case:?}: the report names the location copied into, got {report}"
    );
    assert_eq!(
        report["Result"]["FilesTransferred"].as_i64(),
        ended["FilesTransferred"].as_i64(),
        "case {case:?}: the report states what the run transferred, got {report}"
    );
    assert_eq!(
        report["Result"]["BytesTransferred"].as_i64(),
        ended["BytesTransferred"].as_i64(),
        "case {case:?}: the report states the bytes the run moved, got {report}"
    );
    assert_eq!(
        report["Filters"]["Includes"],
        json!([{ "FilterType": "SIMPLE_PATTERN", "Value": "/nested" }]),
        "case {case:?}: the report states the filters the run applied, got {report}"
    );
    assert!(
        report["StartTime"].as_i64().is_some_and(|at| at > 0)
            && report["EndTime"].as_i64().is_some_and(|at| at > 0),
        "case {case:?}: the report states when the run ran, got {report}"
    );
}

/// One row of the no-report table: a run that ends with no complete transfer to describe.
struct NoReportRow {
    case: &'static str,
    /// How many of the run's spans are crossed before it is stopped.
    spans: u32,
}

/// A run can be stopped at any step before it ends, and none of those runs has a transfer to
/// report on.
const NO_REPORT_ROWS: [NoReportRow; 3] = [
    NoReportRow {
        case: "stopped before any phase of it had run",
        spans: 0,
    },
    NoReportRow {
        case: "stopped while moving the objects",
        spans: 2,
    },
    NoReportRow {
        case: "stopped while comparing the two sides",
        spans: 3,
    },
];

/// A run with no complete transfer to describe publishes nothing and reports that no report
/// was generated, naming the error that outcome carries.
#[tokio::test]
async fn a_run_with_no_transfer_to_describe_reports_that_none_was_generated() {
    for row in &NO_REPORT_ROWS {
        let case = row.case;
        let aws = Aws::new();
        let (task_arn, role_arn, _) = aws.task(None, case).await;
        let run = aws
            .start_run(
                &task_arn,
                json!({
                    "Destination": destination(&role_arn, Some("audit")),
                    "OutputType": "SUMMARY_ONLY",
                }),
                case,
            )
            .await;
        for _ in 0..row.spans {
            aws.move_the_clock(1);
        }
        aws.ok(
            "CancelTaskExecution",
            json!({ "TaskExecutionArn": run }),
            case,
        )
        .await;
        // One span carries the stop of a run under way through, and the clock is then moved
        // well past where the run's own phases would have ended.
        aws.move_the_clock(PHASE_SPANS + 1);

        let ended = aws.describe_run(&run, case).await;
        assert_eq!(
            string(&ended, "Status", case),
            "ERROR",
            "case {case:?}: a stopped run ends in the failure status, got {ended}"
        );
        assert_eq!(
            ended["ReportResult"]["Status"].as_str(),
            Some("ERROR"),
            "case {case:?}: no report is generated for a run with no transfer, got {ended}"
        );
        assert_eq!(
            ended["ReportResult"]["ErrorCode"].as_str(),
            Some(NO_REPORTS_CODE),
            "case {case:?}: the report result states that none was generated, got {ended}"
        );
        assert_eq!(
            ended["ReportResult"]["ErrorDetail"].as_str(),
            Some(NO_REPORTS_DETAIL),
            "case {case:?}: the report result describes why none was generated, got {ended}"
        );
        let listed = aws.report_keys("").await;
        assert!(
            listed.is_empty(),
            "case {case:?}: a run with no transfer publishes no report, got {listed:?}"
        );
    }
}
