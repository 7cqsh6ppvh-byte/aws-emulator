// SPDX-License-Identifier: CC0-1.0

//! A Glue job run that comes to rest in a FAILED state publishes its `Glue Job State Change`
//! onto the account's default bus, and an EventBridge rule narrowed to THAT state delivers it
//! to the SQS target whose own queue policy admits `events.amazonaws.com` — on a router that
//! VERIFIES request signatures, which is the configuration the emulator serves traffic in.
//!
//! The RULE under test: **a job run is published once, when it comes to rest, under `source`
//! `aws.glue` / `detail-type` `Glue Job State Change`, with a `detail` reporting that run's own
//! `jobName`, `jobRunId`, the `state` it came to rest in, how severe that state is and — where
//! the run carries one — its `JobRun$ErrorMessage` verbatim; a rule whose `EventPattern`
//! narrows on `detail.jobName` and `detail.state` delivers the envelope to each target whose
//! queue policy allows that principal `sqs:SendMessage` for the invoking rule and to no other,
//! and the whole chain is driven by the service's own clock, with no Glue call made after
//! `StartJobRun`.**
//!
//! The rows differ along what the rule generalises over: HOW the run comes to rest — a script
//! that ends the program with a non-zero exit status, one that raises, one that ends the
//! program with a zero status and one that simply runs to its end — which is what decides the
//! `state` and the `severity` the event carries, and therefore whether a rule narrowed to the
//! failure state admits it at all. Every row carries the recorded pair of targets: one queue
//! with no resource policy, named first exactly as the recorded `PutTargets` names it, and one
//! whose policy grants the events principal the send conditioned on `aws:SourceArn` being the
//! rule. So each row judges both halves of the differential — the delivery that happens and
//! the delivery that is silently withheld — over one run.
//!
//! What only this suite reaches: the FAILURE path of that chain over the WHOLE assembled
//! emulator with request authentication ON, where the job's role is one IAM holds, the script
//! is fetched from Amazon S3 as a session of that role, the publication travels the emulator's
//! own callback into EventBridge and each delivery is a signature-verified `SendMessage` on a
//! real queue. `glue_job_state_change_delivery_per_queue_policy.rs` drives the same assembly
//! over the POLICY FORMS of one succeeding run, and the Glue crate's
//! `job_run_event_target_permission.rs` drives the states with authentication off.
//!
//! Nothing here waits on the clock: every run is polled until it has come to rest, every
//! delivery until it has arrived, each against a generous deadline, and no assertion reads
//! elapsed time. The four runs are STARTED together, so the lifecycles overlap rather than
//! queueing behind one another.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on an explicitly sized thread.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aws_credential_types::Credentials;
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// Keep this at or above the size `boot_serve.rs` uses: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every call is signed for and addressed in.
const REGION: &str = "us-west-2";

/// The XML namespace Amazon S3's own model declares, which a client's payload carries.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The `source` and `detail-type` a Glue job run's terminal state is published under, and the
/// two severities such an event carries — spelled out here rather than imported, so a wrong
/// constant in the implementation cannot make this suite pass.
const SOURCE: &str = "aws.glue";
const DETAIL_TYPE: &str = "Glue Job State Change";
const SEVERITY_INFO: &str = "INFO";
const SEVERITY_ERROR: &str = "ERROR";

/// The service principal EventBridge delivers to an SQS target as, and the action such a
/// delivery performs on the queue.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The terminal `JobRunState` values, and the two a `pythonshell` run of this suite reaches
/// (`smithy_query(query="shape",shape="JobRunState",model_path="services/service-com-amazonaws-glue-awsglue/smithy-model/com-amazonaws-glue-awsglue.json")`).
const SUCCEEDED: &str = "SUCCEEDED";
const FAILED: &str = "FAILED";
const TERMINAL_RUN_STATES: [&str; 6] = [
    "STOPPED",
    "SUCCEEDED",
    "FAILED",
    "TIMEOUT",
    "ERROR",
    "EXPIRED",
];

/// The bucket the scripts live in, and the role the runs are performed as.
const BUCKET: &str = "xsvc-glue-failed-job-run-events";
const ROLE_NAME: &str = "xsvc-glue-failed-job-run-role";

/// The trust document a Glue job's role carries: Glue assumes it to perform the run. It
/// carries none of the characters that are significant in a form body, so it travels as
/// written once encoded.
const GLUE_TRUST: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"Service":"glue.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// The grants the run's role needs to read its script: the object read, and the bucket listing
/// that decides WHICH refusal a missing object would earn.
const SCRIPT_ACCESS: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Action":["s3:GetObject","s3:ListBucket"],"Resource":["#,
    r#""arn:aws:s3:::xsvc-glue-failed-job-run-events","#,
    r#""arn:aws:s3:::xsvc-glue-failed-job-run-events/*"]}]}"#
);

/// The policy AWS publishes for a Glue job's role, which the recorded case attaches beside the
/// inline grants above.
const GLUE_SERVICE_ROLE_POLICY: &str = "arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole";

/// How long a run is waited for, how long a delivery is waited for, and how often each is
/// looked at. Generous: what is asserted is that each one happens at all, never how fast the
/// host runs — and this suite RUNS four job scripts, which is the work a loaded host slows
/// down.
const SETTLE_DEADLINE: Duration = Duration::from_secs(180);
const DELIVERY_DEADLINE: Duration = Duration::from_secs(180);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How long the queues the delivery was WITHHELD from keep being looked at after every
/// admitted delivery has arrived, before concluding nothing is coming. A bound on an ABSENCE,
/// so it is the one span a slow host may spend without changing the verdict.
const WITHHELD_WINDOW: Duration = Duration::from_secs(5);

/// The key pair this process publishes once request authentication is on, which every call
/// below is signed with.
struct Signer {
    key_id: String,
    secret: String,
}

impl Signer {
    /// Sign `request` for `signing_name` in [`REGION`], in the `Authorization` header an SDK
    /// request carries.
    fn sign(
        &self,
        mut request: http::Request<Vec<u8>>,
        signing_name: &str,
    ) -> http::Request<Vec<u8>> {
        let identity = Credentials::new(&self.key_id, &self.secret, None, None, "test").into();
        let params = SigningParams::builder()
            .identity(&identity)
            .region(REGION)
            .name(signing_name)
            .time(SystemTime::now())
            .settings(SigningSettings::default())
            .build()
            .expect("the signing parameters are complete")
            .into();
        let (method, uri) = (request.method().to_string(), request.uri().to_string());
        let headers: Vec<(String, String)> = request
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().expect("a text header").to_string(),
                )
            })
            .collect();
        let signable = SignableRequest::new(
            &method,
            &uri,
            headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
            SignableBody::Bytes(request.body()),
        )
        .expect("the request is signable");
        let (instructions, _) = sign(signable, &params)
            .expect("the request signs")
            .into_parts();
        instructions.apply_to_request_http1x(&mut request);
        request
    }
}

/// What one call answered.
struct Answer {
    status: u16,
    body: String,
}

impl Answer {
    /// The body as JSON, or `Value::Null` for one that is not.
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

/// The emulator this suite drives: the whole router over one engine, serving as it serves
/// traffic — with request authentication ON.
struct Emulator {
    router: MultiServiceRouter,
    signer: Signer,
}

impl Emulator {
    fn start() -> Self {
        let engine = aws_emulator_router::new_engine();
        let mut router = aws_emulator_router::build_router(Arc::clone(&engine));
        router.set_request_authentication(true);
        let published = ::emulator_server::SigV4Authenticator::minted_credentials()
            .expect("turning authentication on publishes this process's keys");
        Self {
            signer: Signer {
                key_id: published.access_key_id.clone(),
                secret: published.secret_access_key.clone(),
            },
            router,
        }
    }

    /// Dispatch one signed request as it arrives on the wire.
    async fn send(
        &self,
        method: &str,
        host: &str,
        signing: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Answer {
        let mut builder = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let built = builder
            .body(body.as_bytes().to_vec())
            .expect("a well-formed request");
        let (parts, payload) = self.signer.sign(built, signing).into_parts();
        let response = self
            .router
            .dispatch(http::Request::from_parts(
                parts,
                bytes::Bytes::from(payload),
            ))
            .await;
        Answer {
            status: response.status().as_u16(),
            body: String::from_utf8_lossy(response.body()).into_owned(),
        }
    }

    /// One Amazon S3 REST call, path-style as the emulator serves it, which must answer 200.
    async fn s3(&self, what: &str, method: &str, path: &str, body: &str) -> Answer {
        let host = format!("s3.{REGION}.amazonaws.com");
        let answered = self.send(method, &host, "s3", path, &[], body).await;
        assert_eq!(
            answered.status, 200,
            "setup: {what} must answer 200, got {} with {}",
            answered.status, answered.body
        );
        answered
    }

    /// One IAM `awsQuery` call, which must answer 200.
    async fn iam(&self, what: &str, action: &str, params: &[(&str, &str)]) -> Answer {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in params {
            body.push('&');
            body.push_str(&form_encode(name));
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let answered = self
            .send(
                "POST",
                "iam.amazonaws.com",
                "iam",
                "/",
                &[("content-type", "application/x-www-form-urlencoded")],
                &body,
            )
            .await;
        assert_eq!(
            answered.status, 200,
            "setup: {what} must answer 200, got {} with {}",
            answered.status, answered.body
        );
        answered
    }

    /// One `X-Amz-Target` RPC call, which must answer 200.
    async fn rpc(
        &self,
        what: &str,
        signing: &str,
        content_type: &str,
        target: &str,
        body: &Value,
    ) -> Value {
        let host = format!("{signing}.{REGION}.amazonaws.com");
        let answered = self
            .send(
                "POST",
                &host,
                signing,
                "/",
                &[("content-type", content_type), ("x-amz-target", target)],
                &body.to_string(),
            )
            .await;
        assert_eq!(
            answered.status, 200,
            "{what}: {target} must answer 200, got {} with {}",
            answered.status, answered.body
        );
        answered.json()
    }

    /// One AWS Glue `awsJson1_1` call.
    async fn glue(&self, what: &str, operation: &str, body: &Value) -> Value {
        self.rpc(
            what,
            "glue",
            "application/x-amz-json-1.1",
            &format!("AWSGlue.{operation}"),
            body,
        )
        .await
    }

    /// One EventBridge `awsJson1_1` call.
    async fn events(&self, what: &str, operation: &str, body: &Value) -> Value {
        self.rpc(
            what,
            "events",
            "application/x-amz-json-1.1",
            &format!("AWSEvents.{operation}"),
            body,
        )
        .await
    }

    /// One Amazon SQS `awsJson1_0` call.
    async fn sqs(&self, what: &str, operation: &str, body: &Value) -> Value {
        self.rpc(
            what,
            "sqs",
            "application/x-amz-json-1.0",
            &format!("AmazonSQS.{operation}"),
            body,
        )
        .await
    }

    /// A queue called `name`: its url and the ARN a rule names it by.
    async fn given_queue(&self, case: &str, name: &str) -> (String, String) {
        let created = self
            .sqs(case, "CreateQueue", &json!({ "QueueName": name }))
            .await;
        let url = created["QueueUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl in {created}"))
            .to_string();
        let attributes = self
            .sqs(
                case,
                "GetQueueAttributes",
                &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
            )
            .await;
        let arn = attributes["Attributes"]["QueueArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn in {attributes}"))
            .to_string();
        (url, arn)
    }

    /// Grant `events.amazonaws.com` the send a rule's target needs on the queue at `url`,
    /// conditioned on the delivery coming FROM `rule_arn` — the queue policy a client writes
    /// for an EventBridge target.
    async fn grant_delivery(&self, case: &str, url: &str, queue_arn: &str, rule_arn: &str) {
        let policy = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "Service": EVENTS_PRINCIPAL },
                "Action": SEND_MESSAGE,
                "Resource": queue_arn,
                "Condition": { "ArnEquals": { "aws:SourceArn": rule_arn } },
            }],
        });
        self.sqs(
            case,
            "SetQueueAttributes",
            &json!({ "QueueUrl": url, "Attributes": { "Policy": policy.to_string() } }),
        )
        .await;
    }

    /// Receive everything waiting on the queue at `url` and delete it; answers the parsed
    /// envelopes its message bodies carried.
    ///
    /// Each message received is DELETED, so a message this answered with cannot come back when
    /// its visibility timeout lapses and be read as a second delivery of the same event.
    async fn drain(&self, case: &str, url: &str) -> Vec<Value> {
        let received = self
            .sqs(
                case,
                "ReceiveMessage",
                &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
            )
            .await;
        let messages = received["Messages"].as_array().cloned().unwrap_or_default();
        let mut envelopes = Vec::with_capacity(messages.len());
        for message in &messages {
            if let Some(handle) = message["ReceiptHandle"].as_str() {
                self.sqs(
                    case,
                    "DeleteMessage",
                    &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
                )
                .await;
            }
            envelopes.push(
                serde_json::from_str::<Value>(message["Body"].as_str().unwrap_or_default())
                    .unwrap_or(Value::Null),
            );
        }
        envelopes
    }

    /// Poll `GetJobRun` until the run comes to rest, exactly as a client waits for one, and
    /// answer the `JobRun` it then reports.
    async fn run_at_rest(&self, case: &str, job: &str, run_id: &str) -> Value {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let reported = self
                .glue(
                    case,
                    "GetJobRun",
                    &json!({ "JobName": job, "RunId": run_id }),
                )
                .await;
            let run = reported["JobRun"].clone();
            let state = run["JobRunState"].as_str().unwrap_or_default().to_string();
            if TERMINAL_RUN_STATES.contains(&state.as_str()) {
                return run;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the run never came to rest; it reports {run}"
            );
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
    }
}

/// One row: how the run comes to rest, and what the event the rule narrowed to the failure
/// state therefore does.
struct Row {
    /// The case name every assertion of the row reports.
    case: &'static str,
    /// The script the row's job runs.
    script: &'static str,
    /// The `JobRunState` that script's run comes to rest in.
    rests_in: &'static str,
    /// The `detail.severity` the published event carries for that state.
    severity: &'static str,
    /// Whether the run carries a `JobRun$ErrorMessage`, which the event reports verbatim.
    carries_a_reason: bool,
}

impl Row {
    /// Whether a rule narrowed to the FAILURE state admits this row's run.
    fn delivered(&self) -> bool {
        self.rests_in == FAILED
    }
}

/// The rows: the ways a `pythonshell` script ENDS, which is what decides the state a run comes
/// to rest in — a program's exit status, an exception it did not catch, and a script that
/// simply runs out.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a script that ends the program with a non-zero exit status",
            script: "import sys\nsys.exit(1)\n",
            rests_in: FAILED,
            severity: SEVERITY_ERROR,
            carries_a_reason: true,
        },
        Row {
            case: "a script that raises",
            script: "raise ValueError(\"the input partition is malformed\")\n",
            rests_in: FAILED,
            severity: SEVERITY_ERROR,
            carries_a_reason: true,
        },
        Row {
            case: "a script that ends the program with a zero exit status",
            script: "import sys\nsys.exit(0)\n",
            rests_in: SUCCEEDED,
            severity: SEVERITY_INFO,
            carries_a_reason: false,
        },
        Row {
            case: "a script that runs to its end",
            script: "rows = [row for row in range(4)]\nassert sum(rows) == 6, rows\n",
            rests_in: SUCCEEDED,
            severity: SEVERITY_INFO,
            carries_a_reason: false,
        },
    ]
}

/// What one row's run was started as, and where its event is delivered.
struct Started {
    /// The job the row runs, and the run it started.
    job: String,
    run_id: String,
    /// The target queue whose policy admits the delivery, and the sibling that has granted
    /// EventBridge nothing.
    admitted_url: String,
    withheld_url: String,
}

/// RULE: a job run's terminal state is published once and delivered to exactly those targets
/// whose own queue policy admits the invoking rule, for whichever state the run's own script
/// brought it to.
#[test]
fn a_failed_job_runs_state_change_reaches_only_the_target_its_queue_policy_admits() {
    std::thread::Builder::new()
        .name("glue-failed-job-run-events".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .worker_threads(2)
                .build()
                .expect("a multi-thread runtime");
            runtime.block_on(drive());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread runs to completion");
}

/// Every row, end to end over the assembled router.
async fn drive() {
    let emulator = Emulator::start();
    let rows = rows();

    // The bucket the scripts are staged in, through Amazon S3's own operations.
    emulator
        .s3(
            "the bucket",
            "PUT",
            &format!("/{BUCKET}"),
            &format!(
                "<CreateBucketConfiguration xmlns=\"{S3_XMLNS}\">\
                 <LocationConstraint>{REGION}</LocationConstraint>\
                 </CreateBucketConfiguration>"
            ),
        )
        .await;

    // The role every run is performed as, created and granted through IAM's own operations:
    // the grants in force on a role are its inline ones AND its attachments.
    let created = emulator
        .iam(
            "the role",
            "CreateRole",
            &[
                ("RoleName", ROLE_NAME),
                ("AssumeRolePolicyDocument", GLUE_TRUST),
            ],
        )
        .await;
    let role_arn = element(&created.body, "Arn");
    assert!(
        !role_arn.is_empty(),
        "setup: CreateRole must answer the role's ARN, got {}",
        created.body
    );
    emulator
        .iam(
            "the role's grants",
            "PutRolePolicy",
            &[
                ("RoleName", ROLE_NAME),
                ("PolicyName", "read-the-script"),
                ("PolicyDocument", SCRIPT_ACCESS),
            ],
        )
        .await;
    emulator
        .iam(
            "the role's attachment",
            "AttachRolePolicy",
            &[
                ("RoleName", ROLE_NAME),
                ("PolicyArn", GLUE_SERVICE_ROLE_POLICY),
            ],
        )
        .await;

    // Every row's run is STARTED before any of them is waited for, so the lifecycles overlap.
    let mut started: Vec<Started> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let job = format!("glue_failed_job_run_{index}");
        let key = format!("scripts/{job}.py");
        emulator
            .s3(case, "PUT", &format!("/{BUCKET}/{key}"), row.script)
            .await;

        let (withheld_url, withheld_arn) = emulator
            .given_queue(case, &format!("xsvc-glue-event-denied-{index}"))
            .await;
        let (admitted_url, admitted_arn) = emulator
            .given_queue(case, &format!("xsvc-glue-event-allowed-{index}"))
            .await;

        // The rule the recorded case writes: narrowed to this job and to the FAILURE state, so
        // a row whose run comes to rest in any other state satisfies no part of it.
        let rule_name = format!("xsvc-glue-failed-job-run-{index}");
        let put = emulator
            .events(
                case,
                "PutRule",
                &json!({
                    "Name": &rule_name,
                    "State": "ENABLED",
                    "EventPattern": json!({
                        "source": [SOURCE],
                        "detail-type": [DETAIL_TYPE],
                        "detail": { "jobName": [&job], "state": [FAILED] },
                    })
                    .to_string(),
                }),
            )
            .await;
        let rule_arn = put["RuleArn"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: PutRule must answer the rule's ARN, got {put}")
            })
            .to_string();

        // Only the admitted queue is given a policy; the sibling keeps none at all. The grant
        // goes in BEFORE the run is started, so the delivery it decides is judged against it.
        emulator
            .grant_delivery(case, &admitted_url, &admitted_arn, &rule_arn)
            .await;
        // The targets go in as the recorded call names them: the unpermitted one first, so a
        // delivery the first target's refusal stopped would show as the second one missing.
        let targeted = emulator
            .events(
                case,
                "PutTargets",
                &json!({
                    "Rule": &rule_name,
                    "Targets": [
                        { "Id": "denied", "Arn": &withheld_arn },
                        { "Id": "allowed", "Arn": &admitted_arn },
                    ],
                }),
            )
            .await;
        assert_eq!(
            targeted["FailedEntryCount"],
            json!(0),
            "case {case:?}: every queue target must be accepted, got {targeted}"
        );

        emulator
            .glue(
                case,
                "CreateJob",
                &json!({
                    "Name": &job,
                    "Role": &role_arn,
                    "Command": {
                        "Name": "pythonshell",
                        "PythonVersion": "3.9",
                        "ScriptLocation": format!("s3://{BUCKET}/{key}"),
                    },
                    "MaxCapacity": 0.0625,
                    "Timeout": 5,
                }),
            )
            .await;
        let run = emulator
            .glue(case, "StartJobRun", &json!({ "JobName": &job }))
            .await;
        let run_id = run["JobRunId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: StartJobRun must answer a JobRunId, got {run}")
            })
            .to_string();
        started.push(Started {
            job,
            run_id,
            admitted_url,
            withheld_url,
        });
    }

    // What each run came to rest in, read back through `GetJobRun`.
    let mut at_rest: Vec<Value> = Vec::with_capacity(rows.len());
    for (row, run) in rows.iter().zip(started.iter()) {
        at_rest.push(emulator.run_at_rest(row.case, &run.job, &run.run_id).await);
    }
    for (row, run) in rows.iter().zip(at_rest.iter()) {
        let case = row.case;
        assert_eq!(
            run["JobRunState"].as_str(),
            Some(row.rests_in),
            "case {case:?}: expected the run to come to rest in {:?}, got {run}",
            row.rests_in
        );
        let reason = run["ErrorMessage"].as_str().unwrap_or_default();
        assert_eq!(
            !reason.is_empty(),
            row.carries_a_reason,
            "case {case:?}: expected a reason on the run: {}, got {reason:?}",
            row.carries_a_reason
        );
    }

    // Each admitted delivery is waited for until it is there; the withheld queues are looked
    // at throughout and for a further window afterwards.
    let mut admitted: Vec<Vec<Value>> = vec![Vec::new(); rows.len()];
    let mut withheld: Vec<Vec<Value>> = vec![Vec::new(); rows.len()];
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        for (index, run) in started.iter().enumerate() {
            let case = rows[index].case;
            let held = emulator.drain(case, &run.admitted_url).await;
            admitted[index].extend(held);
            let refused = emulator.drain(case, &run.withheld_url).await;
            withheld[index].extend(refused);
        }
        let outstanding: Vec<&str> = rows
            .iter()
            .enumerate()
            .filter(|(index, row)| row.delivered() && admitted[*index].is_empty())
            .map(|(_, row)| row.case)
            .collect();
        if outstanding.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no event reached the admitted queue of {outstanding:?} before the deadline, while \
             the queues hold {admitted:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    let watching = Instant::now();
    while watching.elapsed() < WITHHELD_WINDOW {
        for (index, run) in started.iter().enumerate() {
            let case = rows[index].case;
            let held = emulator.drain(case, &run.admitted_url).await;
            admitted[index].extend(held);
            let refused = emulator.drain(case, &run.withheld_url).await;
            withheld[index].extend(refused);
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        // The sibling target granted EventBridge nothing, so its delivery is withheld whether
        // or not the rule matched the run at all.
        assert!(
            withheld[index].is_empty(),
            "case {case:?}: a target queue with no resource policy receives nothing, got {:?}",
            withheld[index]
        );
        if !row.delivered() {
            assert!(
                admitted[index].is_empty(),
                "case {case:?}: a rule narrowed to {FAILED} delivers nothing for a run that came \
                 to rest in {:?}, got {:?}",
                row.rests_in,
                admitted[index]
            );
            continue;
        }
        assert_eq!(
            admitted[index].len(),
            1,
            "case {case:?}: expected exactly one delivered event, got {:?}",
            admitted[index]
        );
        let envelope = &admitted[index][0];
        let run = &at_rest[index];
        // The event reports the run a `GetJobRun` of the same instant reports: the job, the
        // run's own id, the state it came to rest in, how severe that state is, and the run's
        // own reason verbatim.
        for (pointer, expected) in [
            ("/source", json!(SOURCE)),
            ("/detail-type", json!(DETAIL_TYPE)),
            ("/region", json!(REGION)),
            ("/account", json!(engine::EMULATOR_ACCOUNT_ID)),
            ("/detail/jobName", json!(&started[index].job)),
            ("/detail/jobRunId", json!(&started[index].run_id)),
            ("/detail/state", json!(row.rests_in)),
            ("/detail/severity", json!(row.severity)),
            ("/detail/message", run["ErrorMessage"].clone()),
        ] {
            let actual = envelope.pointer(pointer).cloned().unwrap_or(Value::Null);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {pointer} to be {expected}, got {actual} in {envelope}"
            );
        }
    }
}
