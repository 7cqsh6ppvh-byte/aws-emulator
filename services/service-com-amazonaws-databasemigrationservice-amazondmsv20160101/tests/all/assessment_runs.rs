// SPDX-License-Identifier: CC0-1.0

//! `StartReplicationTaskAssessmentRun` and `DescribeReplicationTaskAssessmentRuns`: a
//! premigration assessment run only starts where DMS can STORE its results, and a run that
//! starts is persisted and read back.
//!
//! The rule under test: a premigration assessment run is accepted only if the result
//! location the request points DMS at can take the write of the run's results — the bucket
//! has to be one Amazon S3 holds, and the key the results would be encrypted under one KMS
//! holds — and a location that cannot take that write is refused with the modelled
//! `S3AccessDeniedFault` (HTTP 400), in a sentence naming the service access role the write
//! would be made as and the bucket it could not be made on, with nothing persisted. A run
//! that IS accepted is held under its own ARN, answered in its `starting` status, and
//! arrives at the status it completes in on the clock alone.
//!
//! The rows span what the rule generalises over: WHICH half of the location fails (the
//! bucket, the encryption key, both), whether the request asks for encryption at all and
//! under which mode, whether it names a folder within the bucket, and — for the accepted
//! rows — whether it names the key itself or leaves DMS to use the account's default one.
//!
//! Amazon S3, KMS and IAM are mounted beside this service on ONE engine and every resource
//! the rows resolve against is created through the owning service's own operations, so a
//! bucket exists only because S3 answered for it, a key only because KMS did and a role only
//! because IAM did.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_databasemigrationservice_amazondmsv20160101::state::{
    ASSESSMENT_RUN_STARTING, ASSESSMENT_RUN_WARNING, TASK_READY, TASK_RUNNING,
};
use service_com_amazonaws_databasemigrationservice_amazondmsv20160101::EmulatedService;
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::migration_task_slice::{error_code, table_mappings, text, ACCOUNT, REGION};

/// The error code DMS answers a result location that cannot take the run's results with.
const S3_ACCESS_DENIED: &str = "S3AccessDeniedFault";

/// How long a case waits for a clock-owed transition before giving up. Generous: what is
/// waited for is the CONDITION, so a loaded host takes as long as it needs.
const POLL_BUDGET: Duration = Duration::from_secs(60);

/// How long a case sleeps between two readings while polling.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// This service mounted beside the owners of everything an assessment run resolves — Amazon
/// S3 (the result bucket), KMS (the result encryption key) and IAM (the service access
/// role) — on ONE shared engine.
struct Harness {
    router: MultiServiceRouter,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        router.register_service(
            service_com_amazonaws_kms_trentservice::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        Self { router }
    }

    /// One awsJson1_1 call in `signing_name`'s scope, reached by `X-Amz-Target: <target>`.
    async fn awsjson(&self, signing_name: &str, target: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", target)
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
                     aws4_request, SignedHeaders=host;x-amz-date, Signature=deadbeef"
                ),
            )
            .body(Bytes::from(body.to_string()))
            .expect("the request builds");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    /// One DMS call.
    async fn dms(&self, operation: &str, body: &Value) -> (u16, Value) {
        self.awsjson("dms", &format!("AmazonDMSv20160101.{operation}"), body)
            .await
    }

    /// One DMS call that must answer 200.
    async fn dms_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, response) = self.dms(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {operation} to answer 200, got {status} {response}"
        );
        response
    }

    /// A customer managed KMS key, as KMS answered for it: its ARN.
    async fn kms_key(&self, case: &str) -> String {
        let (status, response) = self
            .awsjson("kms", "TrentService.CreateKey", &json!({}))
            .await;
        assert_eq!(
            status, 200,
            "setup {case:?}: KMS must create a key, got {status} {response}"
        );
        text(&response, "/KeyMetadata/Arn")
    }

    /// A bucket in Amazon S3, created through S3's own `CreateBucket` (`PUT /<bucket>` on
    /// the emulator's path-style front door).
    async fn bucket(&self, case: &str, name: &str) -> String {
        let request = http::Request::builder()
            .method("PUT")
            .uri(format!("https://s3.{REGION}.amazonaws.com/{name}"))
            .header("host", format!("s3.{REGION}.amazonaws.com"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/s3/aws4_request, \
                     SignedHeaders=host, Signature=deadbeef"
                ),
            )
            .body(Bytes::new())
            .expect("the request builds");
        let response = self.router.dispatch(request).await;
        assert!(
            response.status().is_success(),
            "setup {case:?}: Amazon S3 must create the bucket {name}, got {}",
            response.status()
        );
        name.to_string()
    }

    /// An IAM role of this account whose trust policy admits DMS, as IAM answered for it.
    async fn role(&self, name: &str) -> String {
        let iam = ::aws_sdk_iam::Client::from_conf(
            ::aws_sdk_iam::Config::builder()
                .behavior_version(::aws_sdk_iam::config::BehaviorVersion::latest())
                .region(::aws_sdk_iam::config::Region::new(REGION.to_string()))
                .endpoint_url(format!("https://iam.{REGION}.amazonaws.com"))
                .credentials_provider(
                    EmbeddedEmulator::from_router(self.router.clone()).aws_credentials_provider(),
                )
                .http_client(EmbeddedEmulator::from_router(self.router.clone()).http_client())
                .retry_config(::aws_sdk_iam::config::retry::RetryConfig::disabled())
                .timeout_config(::aws_sdk_iam::config::timeout::TimeoutConfig::disabled())
                .identity_cache(::aws_sdk_iam::config::IdentityCache::no_cache())
                .stalled_stream_protection(
                    ::aws_sdk_iam::config::StalledStreamProtectionConfig::disabled(),
                )
                .build(),
        );
        iam.create_role()
            .role_name(name)
            .path("/")
            .assume_role_policy_document(
                json!({
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": { "Service": "dms.amazonaws.com" },
                        "Action": "sts:AssumeRole",
                    }],
                })
                .to_string(),
            )
            .send()
            .await
            .unwrap_or_else(|error| panic!("setup: IAM must create the role {name}: {error:?}"))
            .role()
            .map(|role| role.arn().to_string())
            .unwrap_or_else(|| panic!("setup: IAM must report an ARN for {name}"))
    }

    /// A replication task of `migration_type` that is ready to be assessed, and its ARN.
    async fn task(&self, case: &str, identifier: &str, migration_type: &str) -> String {
        let instance = self
            .dms_ok(
                case,
                "CreateReplicationInstance",
                &json!({
                    "ReplicationInstanceIdentifier": format!("{identifier}-instance"),
                    "ReplicationInstanceClass": "dms.t3.medium",
                }),
            )
            .await;
        let instance_arn = text(&instance, "/ReplicationInstance/ReplicationInstanceArn");
        self.poll_until(
            case,
            "the replication instance never finished provisioning",
            || async {
                let described = self
                    .dms_ok(
                        case,
                        "DescribeReplicationInstances",
                        &json!({
                            "Filters": [{
                                "Name": "replication-instance-arn",
                                "Values": [instance_arn],
                            }],
                        }),
                    )
                    .await;
                text(
                    &described,
                    "/ReplicationInstances/0/ReplicationInstanceStatus",
                ) == "available"
            },
        )
        .await;

        let mut endpoints = Vec::new();
        for endpoint_type in ["source", "target"] {
            let created = self
                .dms_ok(
                    case,
                    "CreateEndpoint",
                    &json!({
                        "EndpointIdentifier": format!("{identifier}-{endpoint_type}"),
                        "EndpointType": endpoint_type,
                        "EngineName": "mysql",
                        "ServerName": "db.example.internal",
                        "Port": 3306,
                    }),
                )
                .await;
            endpoints.push(text(&created, "/Endpoint/EndpointArn"));
        }

        let created = self
            .dms_ok(
                case,
                "CreateReplicationTask",
                &json!({
                    "ReplicationTaskIdentifier": identifier,
                    "MigrationType": migration_type,
                    "ReplicationInstanceArn": instance_arn,
                    "SourceEndpointArn": endpoints[0],
                    "TargetEndpointArn": endpoints[1],
                    "TableMappings": table_mappings(),
                }),
            )
            .await;
        let task_arn = text(&created, "/ReplicationTask/ReplicationTaskArn");
        self.poll_until(case, "the replication task never became ready", || async {
            self.task_status(case, &task_arn).await == TASK_READY
        })
        .await;
        task_arn
    }

    /// The status the account reports for the task `arn` names.
    async fn task_status(&self, case: &str, arn: &str) -> String {
        let described = self
            .dms_ok(
                case,
                "DescribeReplicationTasks",
                &json!({ "Filters": [{ "Name": "replication-task-arn", "Values": [arn] }] }),
            )
            .await;
        text(&described, "/ReplicationTasks/0/Status")
    }

    /// The assessment runs the account holds for the task `arn` names, oldest first.
    async fn runs_of_task(&self, case: &str, arn: &str) -> Vec<Value> {
        let described = self
            .dms_ok(
                case,
                "DescribeReplicationTaskAssessmentRuns",
                &json!({ "Filters": [{ "Name": "replication-task-arn", "Values": [arn] }] }),
            )
            .await;
        described
            .pointer("/ReplicationTaskAssessmentRuns")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// Look again until `condition` holds, or the budget passes.
    async fn poll_until<F, Fut>(&self, case: &str, what: &str, condition: F)
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        let deadline = Instant::now() + POLL_BUDGET;
        loop {
            if condition().await {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: {what}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// One result location a row points the run at, and whether the run must start.
struct Row {
    /// What this row varies.
    case: &'static str,
    /// Whether the bucket named is one Amazon S3 holds.
    bucket_is_held: bool,
    /// The folder within the bucket, when the row names one.
    folder: Option<&'static str>,
    /// The `ResultEncryptionMode`, when the row names one.
    mode: Option<&'static str>,
    /// Which key the row names: none, the one KMS holds, or one it does not.
    key: Key,
    /// Whether the run must start.
    accepted: bool,
}

/// Which `ResultKmsKeyArn` a row carries.
#[derive(PartialEq, Eq)]
enum Key {
    /// The member is left unset.
    Unset,
    /// A key KMS answered for.
    Held,
    /// A well-formed key ARN of this account that KMS holds nothing under.
    Absent,
}

/// Every result location the rule is asserted over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a held bucket with no result encryption",
            bucket_is_held: true,
            folder: None,
            mode: None,
            key: Key::Unset,
            accepted: true,
        },
        Row {
            case: "a held bucket and folder with SSE_S3",
            bucket_is_held: true,
            folder: Some("assessments"),
            mode: Some("SSE_S3"),
            key: Key::Unset,
            accepted: true,
        },
        Row {
            case: "a held bucket with SSE_KMS naming a key KMS holds",
            bucket_is_held: true,
            folder: None,
            mode: Some("SSE_KMS"),
            key: Key::Held,
            accepted: true,
        },
        Row {
            case: "a held bucket with SSE_KMS naming no key, which is the default key",
            bucket_is_held: true,
            folder: Some("assessments/nested"),
            mode: Some("SSE_KMS"),
            key: Key::Unset,
            accepted: true,
        },
        Row {
            case: "a held bucket with SSE_KMS naming a key KMS does not hold",
            bucket_is_held: true,
            folder: None,
            mode: Some("SSE_KMS"),
            key: Key::Absent,
            accepted: false,
        },
        Row {
            case: "a held bucket and folder with SSE_KMS naming a key KMS does not hold",
            bucket_is_held: true,
            folder: Some("assessments"),
            mode: Some("SSE_KMS"),
            key: Key::Absent,
            accepted: false,
        },
        Row {
            case: "a bucket Amazon S3 does not hold",
            bucket_is_held: false,
            folder: None,
            mode: None,
            key: Key::Unset,
            accepted: false,
        },
        Row {
            case: "a bucket Amazon S3 does not hold with a key KMS does hold",
            bucket_is_held: false,
            folder: Some("assessments"),
            mode: Some("SSE_KMS"),
            key: Key::Held,
            accepted: false,
        },
    ]
}

#[tokio::test]
async fn the_result_location_decides_whether_an_assessment_run_starts() {
    let harness = Harness::new();
    let role = harness.role("dms-premigration-assessment").await;
    let held_bucket = harness.bucket("setup", "dms-assessment-results").await;
    let held_key = harness.kms_key("setup").await;
    // A well-formed key ARN of this account and Region that KMS holds nothing under.
    let absent_key = format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/{}", "0".repeat(32));
    let task = harness.task("setup", "assessed-task", "full-load").await;

    for (index, row) in rows().into_iter().enumerate() {
        let name = format!("run-{index}");
        let bucket = if row.bucket_is_held {
            held_bucket.clone()
        } else {
            format!("dms-assessment-absent-{index}")
        };
        let mut request = json!({
            "ReplicationTaskArn": task,
            "ServiceAccessRoleArn": role,
            "ResultLocationBucket": bucket,
            "AssessmentRunName": name,
        });
        if let Some(folder) = row.folder {
            request["ResultLocationFolder"] = json!(folder);
        }
        if let Some(mode) = row.mode {
            request["ResultEncryptionMode"] = json!(mode);
        }
        match row.key {
            Key::Unset => {}
            Key::Held => request["ResultKmsKeyArn"] = json!(held_key),
            Key::Absent => request["ResultKmsKeyArn"] = json!(absent_key),
        }

        let (status, response) = harness
            .dms("StartReplicationTaskAssessmentRun", &request)
            .await;
        let held: Vec<String> = harness
            .runs_of_task(row.case, &task)
            .await
            .iter()
            .map(|run| text(run, "/AssessmentRunName"))
            .collect();

        if row.accepted {
            assert_eq!(
                status, 200,
                "case {:?}: expected the run to start, got {status} {response}",
                row.case
            );
            assert_eq!(
                text(&response, "/ReplicationTaskAssessmentRun/Status"),
                ASSESSMENT_RUN_STARTING,
                "case {:?}: a started run is answered in its starting status, got {response}",
                row.case
            );
            assert_eq!(
                text(&response, "/ReplicationTaskAssessmentRun/ResultLocationBucket"),
                bucket,
                "case {:?}: the run reports the bucket the request named, got {response}",
                row.case
            );
            // "SSE_KMS" encryption uses "either a custom KMS encryption key that you
            // specify or the default KMS encryption key that DMS provides", so a run under
            // that mode always reports the key its results are encrypted with.
            if row.mode == Some("SSE_KMS") {
                let reported = text(&response, "/ReplicationTaskAssessmentRun/ResultKmsKeyArn");
                assert!(
                    reported.starts_with(&format!("arn:aws:kms:{REGION}:{ACCOUNT}:key/")),
                    "case {:?}: expected the run to report the key its results are \
                     encrypted with, got {reported:?}",
                    row.case
                );
                if row.key == Key::Held {
                    assert_eq!(
                        reported, held_key,
                        "case {:?}: expected the run to report the key the request named",
                        row.case
                    );
                }
            }
            assert!(
                held.contains(&name),
                "case {:?}: an accepted run must be persisted, the account holds {held:?}",
                row.case
            );
        } else {
            let code = error_code(&response);
            assert_eq!(
                (status, code.as_str()),
                (400, S3_ACCESS_DENIED),
                "case {:?}: expected the start to be refused with {S3_ACCESS_DENIED}, got \
                 {status} {response}",
                row.case
            );
            let message = text(&response, "/message");
            assert!(
                message.starts_with("Role '") && message.contains(&role),
                "case {:?}: expected the refusal to open with the role the write would be \
                 made as, got {message:?}",
                row.case
            );
            assert!(
                message.contains(&bucket),
                "case {:?}: expected the refusal to name the bucket {bucket}, got {message:?}",
                row.case
            );
            assert!(
                !held.contains(&name),
                "case {:?}: a refused start must persist nothing, the account holds {held:?}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn a_started_assessment_run_is_read_back_and_completes_on_the_clock() {
    let harness = Harness::new();
    let case = "an accepted run";
    let role = harness.role("dms-premigration-assessment").await;
    let bucket = harness.bucket(case, "dms-assessment-results").await;
    let task = harness.task(case, "assessed-task", "full-load").await;
    // The names of the individual assessments to run. DMS takes them from the default list
    // it supports for the task, which this emulator does not hold, so they are the caller's
    // own names here: what the run reports is how many it was given.
    let selected = ["validate-source-schema", "validate-target-storage"];

    let started = harness
        .dms_ok(
            case,
            "StartReplicationTaskAssessmentRun",
            &json!({
                "ReplicationTaskArn": task,
                "ServiceAccessRoleArn": role,
                "ResultLocationBucket": bucket,
                "ResultLocationFolder": "assessments",
                "AssessmentRunName": "first-run",
                "IncludeOnly": selected,
                "Tags": [{ "Key": "owner", "Value": "migration-team" }],
            }),
        )
        .await;
    let run_arn = text(&started, "/ReplicationTaskAssessmentRun/ReplicationTaskAssessmentRunArn");
    assert!(
        run_arn.starts_with(&format!("arn:aws:dms:{REGION}:{ACCOUNT}:assessment-run:")),
        "case {case:?}: expected the run to be held under a DMS assessment-run ARN, got \
         {run_arn:?}"
    );
    assert_eq!(
        started.pointer("/ReplicationTaskAssessmentRun/AssessmentProgress/IndividualAssessmentCount"),
        Some(&json!(selected.len())),
        "case {case:?}: expected the run to report the individual assessments it was given, \
         got {started}"
    );
    assert_eq!(
        started.pointer("/ReplicationTaskAssessmentRun/ResultStatistic"),
        None,
        "case {case:?}: a run that has not completed has no result statistics, got {started}"
    );
    assert_eq!(
        started.pointer("/ReplicationTaskAssessmentRun/IsLatestTaskAssessmentRun"),
        Some(&json!(true)),
        "case {case:?}: a run just started is the latest of its task, got {started}"
    );

    // Read back through the report, by the run's own ARN.
    let described = harness
        .dms_ok(
            case,
            "DescribeReplicationTaskAssessmentRuns",
            &json!({
                "Filters": [{
                    "Name": "replication-task-assessment-run-arn",
                    "Values": [run_arn],
                }],
            }),
        )
        .await;
    let read_back = described
        .pointer("/ReplicationTaskAssessmentRuns/0")
        .cloned()
        .unwrap_or(Value::Null);
    for member in [
        "ReplicationTaskArn",
        "ServiceAccessRoleArn",
        "ResultLocationBucket",
        "ResultLocationFolder",
        "AssessmentRunName",
        "ReplicationTaskAssessmentRunCreationDate",
    ] {
        assert_eq!(
            read_back.get(member),
            started.pointer(&format!("/ReplicationTaskAssessmentRun/{member}")),
            "case {case:?}: expected {member} to be read back as the start answered it, got \
             {read_back}"
        );
    }

    // The run arrives at the status it completes in on the clock alone: every individual
    // assessment it selected completes, and the run reports them as skipped — nothing ran
    // them.
    harness
        .poll_until(case, "the run never left its starting status", || async {
            let runs = harness.runs_of_task(case, &task).await;
            runs.first()
                .is_some_and(|run| text(run, "/Status") != ASSESSMENT_RUN_STARTING)
        })
        .await;
    let completed = harness.runs_of_task(case, &task).await;
    let run = completed.first().cloned().unwrap_or(Value::Null);
    assert_eq!(
        text(&run, "/Status"),
        ASSESSMENT_RUN_WARNING,
        "case {case:?}: expected the completed run's status, got {run}"
    );
    assert_eq!(
        run.pointer("/AssessmentProgress/IndividualAssessmentCompletedCount"),
        Some(&json!(selected.len())),
        "case {case:?}: a completed run has completed every individual assessment it was \
         given, got {run}"
    );
    assert_eq!(
        run.pointer("/ResultStatistic/Skipped"),
        Some(&json!(selected.len())),
        "case {case:?}: expected the completed run to report its individual assessments as \
         skipped, got {run}"
    );

    // A second run of the same task takes the "latest" flag over from the first.
    harness
        .dms_ok(
            case,
            "StartReplicationTaskAssessmentRun",
            &json!({
                "ReplicationTaskArn": task,
                "ServiceAccessRoleArn": role,
                "ResultLocationBucket": bucket,
                "AssessmentRunName": "second-run",
            }),
        )
        .await;
    let runs = harness.runs_of_task(case, &task).await;
    let latest: Vec<(String, Option<bool>)> = runs
        .iter()
        .map(|run| {
            (
                text(run, "/AssessmentRunName"),
                run.pointer("/IsLatestTaskAssessmentRun").and_then(Value::as_bool),
            )
        })
        .collect();
    assert_eq!(
        latest,
        vec![
            ("first-run".to_string(), Some(false)),
            ("second-run".to_string(), Some(true)),
        ],
        "case {case:?}: expected only the newest run of the task to be the latest one"
    );
}

#[tokio::test]
async fn a_start_that_cannot_be_served_is_refused_and_persists_nothing() {
    let harness = Harness::new();
    let role = harness.role("dms-premigration-assessment").await;
    let bucket = harness.bucket("setup", "dms-assessment-results").await;
    let task = harness.task("setup", "assessed-task", "full-load").await;
    let running_task = harness.task("setup", "migrating-task", "full-load-and-cdc").await;

    // One run that exists, so the duplicate-name row has a name to collide with.
    harness
        .dms_ok(
            "a run that exists",
            "StartReplicationTaskAssessmentRun",
            &json!({
                "ReplicationTaskArn": task,
                "ServiceAccessRoleArn": role,
                "ResultLocationBucket": bucket,
                "AssessmentRunName": "taken-name",
            }),
        )
        .await;

    // A task on a run cannot be assessed, so one is put on a run — and polled for, rather
    // than assumed to have got there.
    harness
        .dms_ok(
            "a task on a run",
            "StartReplicationTask",
            &json!({
                "ReplicationTaskArn": running_task,
                "StartReplicationTaskType": "start-replication",
            }),
        )
        .await;
    harness
        .poll_until("a task on a run", "the task never started running", || async {
            harness.task_status("a task on a run", &running_task).await == TASK_RUNNING
        })
        .await;

    let absent_task = format!("arn:aws:dms:{REGION}:{ACCOUNT}:task:AAAAAAAAAAAAAAAAAAAAAAAAAAA");
    let cases: Vec<(&str, Value, &str)> = vec![
        (
            "a ReplicationTaskArn that is not an ARN of this service",
            json!({
                "ReplicationTaskArn": "assessed-task",
                "ServiceAccessRoleArn": role,
                "ResultLocationBucket": bucket,
                "AssessmentRunName": "not-an-arn",
            }),
            "InvalidParameterValueException",
        ),
        (
            "an ARN naming no replication task of the account",
            json!({
                "ReplicationTaskArn": absent_task,
                "ServiceAccessRoleArn": role,
                "ResultLocationBucket": bucket,
                "AssessmentRunName": "absent-task",
            }),
            "ResourceNotFoundFault",
        ),
        (
            "both IncludeOnly and Exclude",
            json!({
                "ReplicationTaskArn": task,
                "ServiceAccessRoleArn": role,
                "ResultLocationBucket": bucket,
                "AssessmentRunName": "both-lists",
                "IncludeOnly": ["validate-source-schema"],
                "Exclude": ["validate-target-storage"],
            }),
            "ValidationException",
        ),
        (
            "a ResultEncryptionMode outside the published set",
            json!({
                "ReplicationTaskArn": task,
                "ServiceAccessRoleArn": role,
                "ResultLocationBucket": bucket,
                "AssessmentRunName": "bad-mode",
                "ResultEncryptionMode": "SSE_C",
            }),
            "InvalidParameterValueException",
        ),
        (
            "an AssessmentRunName the task already holds a run under",
            json!({
                "ReplicationTaskArn": task,
                "ServiceAccessRoleArn": role,
                "ResultLocationBucket": bucket,
                "AssessmentRunName": "taken-name",
            }),
            "ResourceAlreadyExistsFault",
        ),
        (
            "a service access role the account does not hold",
            json!({
                "ReplicationTaskArn": task,
                "ServiceAccessRoleArn": format!("{role}-absent"),
                "ResultLocationBucket": bucket,
                "AssessmentRunName": "absent-role",
            }),
            "AccessDeniedFault",
        ),
        (
            "a replication task that is on a run",
            json!({
                "ReplicationTaskArn": running_task,
                "ServiceAccessRoleArn": role,
                "ResultLocationBucket": bucket,
                "AssessmentRunName": "running-task",
            }),
            "InvalidResourceStateFault",
        ),
    ];

    for (case, request, expected) in cases {
        let (status, response) = harness
            .dms("StartReplicationTaskAssessmentRun", &request)
            .await;
        let code = error_code(&response);
        assert_eq!(
            (status, code.as_str()),
            (400, expected),
            "case {case:?}: expected the start to be refused with {expected}, got {status} \
             {response}"
        );
        let name = text(&request, "/AssessmentRunName");
        for task_arn in [&task, &running_task] {
            let held: Vec<String> = harness
                .runs_of_task(case, task_arn)
                .await
                .iter()
                .map(|run| text(run, "/AssessmentRunName"))
                .collect();
            assert!(
                held.iter().filter(|held_name| **held_name == name).count()
                    <= usize::from(name == "taken-name"),
                "case {case:?}: a refused start must persist nothing, the account holds \
                 {held:?} for {task_arn}"
            );
        }
    }
}
