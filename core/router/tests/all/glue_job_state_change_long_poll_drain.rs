// SPDX-License-Identifier: CC0-1.0

//! What a CONSUMER of an EventBridge target queue observes of a Glue job run, through the
//! long-poll `ReceiveMessage` a client watches a queue with, on the whole assembled emulator
//! with request authentication ON.
//!
//! The RULE under test: **a job run comes to rest in a terminal `JobRunState` and is reported
//! there by `GetJobRun` with its own completion stamps and no `ErrorMessage` when its script
//! exited cleanly; the state change it published is then handed over ONCE to each SQS target
//! of the matching rule whose own policy admits `events.amazonaws.com` the send, and never to
//! one whose policy does not — so a consumer that drains those queues with a long poll reads
//! exactly one matching event from each admitted queue and nothing at all from a withheld
//! one, at every wait span and on every further round of its window.** Sources:
//! `JobRunState` (terminal: `STOPPED`, `SUCCEEDED`, `FAILED`, `TIMEOUT`, `ERROR`),
//! `JobRun$ErrorMessage` ("an error message associated with this job run"),
//! `JobRun$StartedOn`/`$CompletedOn`/`$ExecutionTime`, `PutTargets` ("for Lambda functions,
//! Amazon SNS topics and Amazon SQS queues, EventBridge relies on resource-based policies")
//! and `ReceiveMessage$WaitTimeSeconds` ("the duration (in seconds) for which the call waits
//! for a message to arrive in the queue before returning. If a message is available, the call
//! returns sooner than `WaitTimeSeconds`").
//!
//! The rows are the policy FORM each target queue carries — the one thing the delivery half of
//! the rule turns on — and each round of the window reads them at a different wait span. The
//! recorded case is two of these rows (a grant scoped by `aws:SourceArn` to the invoking rule,
//! and a sibling queue with no resource policy at all); the unconditioned grant widens the
//! class. All three are targets of one rule, judged over ONE job run, so a delivery that
//! reached the wrong queue is visible as such.
//!
//! What only this suite reaches: the CONSUMER's own access pattern. The sibling
//! `glue_job_state_change_delivery_per_queue_policy.rs` spans a wider table of policy forms
//! but reads every queue with a no-wait receive; nothing else pins that a LONG POLL answers
//! the delivery, that a second round of polls answers nothing more (no second copy of one
//! run's state change), or that the run reports `StartedOn`, `CompletedOn` and
//! `ExecutionTime` beside its terminal state — which is the whole of what a client waiting on
//! a job run through a queue reads.
//!
//! Nothing here waits on the clock: the run is polled until it has come to rest and the
//! deliveries until they have arrived, each against a generous deadline, the absence window is
//! counted in ROUNDS of polls rather than in seconds, and no assertion reads elapsed time or
//! depends on how fast a read lands beside a transition the clock owes.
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

/// The `source` and `detail-type` a Glue job run's terminal state is published under, spelled
/// out here rather than imported, so a wrong constant in the implementation cannot make this
/// suite pass.
const SOURCE: &str = "aws.glue";
const DETAIL_TYPE: &str = "Glue Job State Change";

/// The state a run whose script exited cleanly comes to rest in.
const SUCCEEDED: &str = "SUCCEEDED";

/// The service principal EventBridge delivers to an SQS target as, which the queue's own
/// policy has to allow the send for, and the action such a delivery performs.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The bucket the job's script lives in, and the key it is staged under.
const BUCKET: &str = "xsvc-glue-state-change-long-poll";
const SCRIPT_KEY: &str = "scripts/job.py";

/// The script the job runs: it prints and exits cleanly, which is what a succeeding
/// pythonshell job does.
const SCRIPT: &str = "print(\"ok\")\n";

/// The trust document a Glue job's role carries: Glue assumes it to perform the run. It
/// carries none of the characters that are significant in a form body, so it travels as
/// written once encoded.
const GLUE_TRUST: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"Service":"glue.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#
);

/// The grants the run's role needs to read its script: the object read, and the bucket listing
/// that decides WHICH refusal a missing object earns.
const SCRIPT_ACCESS: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Action":["s3:GetObject","s3:ListBucket"],"Resource":["#,
    r#""arn:aws:s3:::xsvc-glue-state-change-long-poll","#,
    r#""arn:aws:s3:::xsvc-glue-state-change-long-poll/*"]}]}"#
);

/// The policy AWS publishes for a Glue job's role, which the recorded case attaches beside the
/// inline grants above.
const GLUE_SERVICE_ROLE_POLICY: &str = "arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole";

/// The `JobRunState` values a run never leaves again: of the modelled enum
/// (`smithy_query(query="shape",shape="JobRunState",model_path="services/service-com-amazonaws-glue-awsglue/smithy-model/com-amazonaws-glue-awsglue.json")`
/// — `STARTING | RUNNING | STOPPING | STOPPED | SUCCEEDED | FAILED | TIMEOUT | ERROR | WAITING
/// | EXPIRED`), the ones that name a finished run; the other four each still owe a further
/// state. The same six the sibling suite waits on, spelled out rather than imported so a wrong
/// constant in the implementation cannot make this suite pass.
const TERMINAL_RUN_STATES: [&str; 6] = [
    "STOPPED",
    SUCCEEDED,
    "FAILED",
    "TIMEOUT",
    "ERROR",
    "EXPIRED",
];

/// How long the run is waited for, how long the deliveries are waited for, and how often the
/// run is looked at. Generous: what is asserted is that each one happens at all, never how
/// fast the host runs.
const SETTLE_DEADLINE: Duration = Duration::from_secs(180);
const DELIVERY_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How many messages one receive asks for, as the recorded consumer asks for them.
const MAX_MESSAGES: i64 = 5;

/// The wait spans the rounds of the ABSENCE window read each queue at, in seconds: a receive
/// that waits for nothing, and the long poll the recorded consumer uses. Both are inside the
/// range `ReceiveMessage$WaitTimeSeconds` admits (0..20, the range of the queue attribute
/// `ReceiveMessageWaitTimeSeconds` that carries the same meaning).
const ABSENCE_WAIT_SPANS: [i64; 2] = [0, 2];

/// The wait span the ARRIVAL rounds use: the recorded consumer's long poll, so a round waits
/// for the delivery rather than spinning on the store.
const ARRIVAL_WAIT_SPAN: i64 = 2;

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

    /// Install `document` on the queue at `url` as its `Policy` attribute.
    async fn set_policy(&self, case: &str, url: &str, document: &Value) {
        self.sqs(
            case,
            "SetQueueAttributes",
            &json!({ "QueueUrl": url, "Attributes": { "Policy": document.to_string() } }),
        )
        .await;
    }

    /// ONE long-poll receive of the queue at `url`, waiting `wait` seconds for a message, and
    /// the parsed body of everything it handed over.
    ///
    /// Each message received is DELETED, so a message this answered with cannot come back when
    /// its visibility timeout lapses and be read as a second delivery of the same event.
    async fn long_poll(&self, case: &str, url: &str, wait: i64) -> Vec<Value> {
        let received = self
            .sqs(
                case,
                "ReceiveMessage",
                &json!({
                    "QueueUrl": url,
                    "MaxNumberOfMessages": MAX_MESSAGES,
                    "WaitTimeSeconds": wait,
                }),
            )
            .await;
        let messages = received["Messages"].as_array().cloned().unwrap_or_default();
        let mut bodies = Vec::with_capacity(messages.len());
        for message in &messages {
            if let Some(handle) = message["ReceiptHandle"].as_str() {
                self.sqs(
                    case,
                    "DeleteMessage",
                    &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
                )
                .await;
            }
            bodies.push(
                serde_json::from_str::<Value>(message["Body"].as_str().unwrap_or_default())
                    .unwrap_or(Value::Null),
            );
        }
        bodies
    }

    /// `GetJobRun` as a client polling it reads it.
    async fn job_run(&self, case: &str, job: &str, run_id: &str) -> Value {
        self.glue(
            case,
            "GetJobRun",
            &json!({ "JobName": job, "RunId": run_id }),
        )
        .await["JobRun"]
            .clone()
    }

    /// Poll `GetJobRun` until the run comes to rest, exactly as a client waits for one, and
    /// answer the `JobRun` it then reports.
    async fn run_at_rest(&self, case: &str, job: &str, run_id: &str) -> Value {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let run = self.job_run(case, job, run_id).await;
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

/// One statement granting the events principal the send on `resource`.
fn statement(resource: &str, condition: Option<Value>) -> Value {
    let mut built = json!({
        "Effect": "Allow",
        "Principal": { "Service": EVENTS_PRINCIPAL },
        "Action": SEND_MESSAGE,
        "Resource": resource,
    });
    if let Some(condition) = condition {
        built["Condition"] = condition;
    }
    built
}

/// A whole policy document over `statements`.
fn policy(statements: Vec<Value>) -> Value {
    json!({ "Version": "2012-10-17", "Statement": statements })
}

/// One row: the policy form one target queue carries, and whether the delivery happens.
struct Row {
    /// What every assertion of the row reports, and the name of its queue.
    case: &'static str,
    /// The queue's own `Policy`, built from the ARN of the queue and the ARN of the invoking
    /// rule — or `None` for a queue that carries no resource policy at all.
    policy: fn(&str, &str) -> Option<Value>,
    /// Whether the event must reach this queue.
    delivered: bool,
}

/// The rows: the policy form each target queue carries. The first and the last are the
/// recorded pair; the middle one widens the class to a grant that names no condition at all.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "arn-equals-the-invoking-rule",
            policy: |queue_arn, rule_arn| {
                Some(policy(vec![statement(
                    queue_arn,
                    Some(json!({ "ArnEquals": { "aws:SourceArn": rule_arn } })),
                )]))
            },
            delivered: true,
        },
        Row {
            case: "an-unconditioned-grant",
            policy: |queue_arn, _| Some(policy(vec![statement(queue_arn, None)])),
            delivered: true,
        },
        Row {
            case: "no-policy-at-all",
            policy: |_, _| None,
            delivered: false,
        },
    ]
}

/// RULE: a job run that exits cleanly is reported at rest in `SUCCEEDED` with its completion
/// stamps and no `ErrorMessage`, and a consumer draining the rule's target queues with a long
/// poll reads exactly one copy of that run's state change from every queue whose own policy
/// admits the delivery and nothing at all from one whose policy does not.
#[test]
fn a_long_poll_consumer_reads_one_state_change_from_each_admitted_queue() {
    std::thread::Builder::new()
        .name("glue-state-change-long-poll".to_string())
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

/// The whole observation: one job run, one rule, one queue per row.
async fn drive() {
    let emulator = Emulator::start();
    let rows = rows();

    // The script the run executes, staged through Amazon S3's own operations.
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
    emulator
        .s3("the script", "PUT", &format!("/{BUCKET}/{SCRIPT_KEY}"), SCRIPT)
        .await;

    // The role the run is performed as, created and granted through IAM's own operations.
    let role_name = "glue-state-change-long-poll-role";
    let created = emulator
        .iam(
            "the role",
            "CreateRole",
            &[
                ("RoleName", role_name),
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
                ("RoleName", role_name),
                ("PolicyName", "read-the-script"),
                ("PolicyDocument", SCRIPT_ACCESS),
            ],
        )
        .await;
    emulator
        .iam(
            "the role's attachment",
            "AttachRolePolicy",
            &[("RoleName", role_name), ("PolicyArn", GLUE_SERVICE_ROLE_POLICY)],
        )
        .await;

    // One queue per row, and the rule whose targets they are.
    let mut queues: Vec<(String, String)> = Vec::with_capacity(rows.len());
    for row in &rows {
        queues.push(emulator.given_queue(row.case, row.case).await);
    }

    let job_name = "glue_state_change_long_poll";
    let rule_name = "glue-state-change-long-poll-rule";
    let put = emulator
        .events(
            "the rule",
            "PutRule",
            &json!({
                "Name": rule_name,
                "State": "ENABLED",
                "EventPattern": json!({
                    "source": [SOURCE],
                    "detail-type": [DETAIL_TYPE],
                    "detail": { "jobName": [job_name], "state": [SUCCEEDED] },
                })
                .to_string(),
            }),
        )
        .await;
    let rule_arn = put["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: PutRule must answer the rule's ARN, got {put}"))
        .to_string();

    for (index, row) in rows.iter().enumerate() {
        let (url, queue_arn) = &queues[index];
        if let Some(document) = (row.policy)(queue_arn, &rule_arn) {
            emulator.set_policy(row.case, url, &document).await;
        }
    }
    // The targets go in with the withheld one FIRST, as the recorded case names them: the
    // verdict for one target is that target's own, so a delivery a preceding refusal stopped
    // would show here.
    let mut ordered: Vec<usize> = (0..rows.len()).collect();
    ordered.sort_by_key(|index| rows[*index].delivered);
    let targets: Vec<Value> = ordered
        .iter()
        .map(|index| json!({ "Id": rows[*index].case, "Arn": &queues[*index].1 }))
        .collect();
    let targeted = emulator
        .events(
            "the targets",
            "PutTargets",
            &json!({ "Rule": rule_name, "Targets": targets }),
        )
        .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "setup: every queue target must be accepted, got {targeted}"
    );

    // The job the run belongs to: a pythonshell job of the smallest capacity, as the recorded
    // case creates it.
    emulator
        .glue(
            "the job",
            "CreateJob",
            &json!({
                "Name": job_name,
                "Role": role_arn,
                "Command": {
                    "Name": "pythonshell",
                    "PythonVersion": "3.9",
                    "ScriptLocation": format!("s3://{BUCKET}/{SCRIPT_KEY}"),
                },
                "MaxCapacity": 0.0625,
                "Timeout": 5,
            }),
        )
        .await;
    let started = emulator
        .glue("the run", "StartJobRun", &json!({ "JobName": job_name }))
        .await;
    let run_id = started["JobRunId"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: StartJobRun must answer a JobRunId, got {started}"))
        .to_string();

    // A run the start has only just recorded is readable, whatever state it is in: which
    // state that is belongs to the clock, so it is the lifecycle the sibling suites pin and
    // nothing this one asserts a verdict on.
    let reported = emulator.job_run("in flight", job_name, &run_id).await;
    assert!(
        reported["JobRunState"].is_string(),
        "case \"in flight\": a read straight after the start reports the run's own state, \
         got {reported}"
    );

    let run = emulator.run_at_rest("at rest", job_name, &run_id).await;
    assert_eq!(
        run["JobRunState"].as_str(),
        Some(SUCCEEDED),
        "case \"at rest\": the run of a script that exits cleanly comes to rest in \
         {SUCCEEDED}, got {run}"
    );
    assert_eq!(
        run["ErrorMessage"], Value::Null,
        "case \"at rest\": a run that failed at nothing carries no ErrorMessage, got {run}"
    );
    for member in ["StartedOn", "CompletedOn"] {
        assert!(
            run[member].is_number(),
            "case \"at rest\": the run reports {member}, got {run}"
        );
    }
    // `ExecutionTime` is "the amount of time (in seconds) that the job run consumed resources",
    // so it is the run's OWN span and not a stamp: it has to agree with the two stamps beside
    // it, in whole seconds and so one short of their difference at most. A run is owed a span
    // per transition, which is why that difference is a second or more.
    let started_on = run["StartedOn"].as_f64().unwrap_or_default();
    let completed_on = run["CompletedOn"].as_f64().unwrap_or_default();
    let spanned = completed_on - started_on;
    let execution_time = run["ExecutionTime"]
        .as_f64()
        .unwrap_or_else(|| panic!("case \"at rest\": the run reports an ExecutionTime, got {run}"));
    assert!(
        execution_time >= 1.0 && execution_time <= spanned && execution_time > spanned - 2.0,
        "case \"at rest\": the ExecutionTime must be the span between the run's own stamps \
         ({spanned} s), got {execution_time} in {run}"
    );

    // The ARRIVAL rounds: every queue is drained with the consumer's own long poll until each
    // admitted one has answered the delivery, against a generous deadline.
    let mut held: Vec<Vec<Value>> = vec![Vec::new(); rows.len()];
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        for (index, (url, _)) in queues.iter().enumerate() {
            let read = emulator
                .long_poll(rows[index].case, url, ARRIVAL_WAIT_SPAN)
                .await;
            held[index].extend(read);
        }
        let outstanding: Vec<&str> = rows
            .iter()
            .enumerate()
            .filter(|(index, row)| row.delivered && held[*index].is_empty())
            .map(|(_, row)| row.case)
            .collect();
        if outstanding.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no event reached the queue of {outstanding:?} before the deadline, while the \
             queues hold {held:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }

    // The ABSENCE window, counted in ROUNDS rather than in seconds: every queue is read again
    // at each wait span, and nothing more may be handed over to any of them — the withheld
    // queues were never sent the event, and one run's state change is delivered once.
    for wait in ABSENCE_WAIT_SPANS {
        for (index, (url, _)) in queues.iter().enumerate() {
            let case = rows[index].case;
            let read = emulator.long_poll(case, url, wait).await;
            assert!(
                read.is_empty(),
                "case {case:?}: a further receive waiting {wait}s must hand nothing over, \
                 got {read:?}"
            );
        }
    }

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let received = &held[index];
        if !row.delivered {
            assert!(
                received.is_empty(),
                "case {case:?}: a queue whose policy does not admit the delivery receives \
                 nothing, got {received:?}"
            );
            continue;
        }
        assert_eq!(
            received.len(),
            1,
            "case {case:?}: expected exactly one delivered event, got {received:?}"
        );
        let envelope = &received[0];
        for (pointer, expected) in [
            ("/source", json!(SOURCE)),
            ("/detail-type", json!(DETAIL_TYPE)),
            ("/region", json!(REGION)),
            ("/account", json!(engine::EMULATOR_ACCOUNT_ID)),
            ("/detail/jobName", json!(job_name)),
            ("/detail/jobRunId", json!(&run_id)),
            ("/detail/state", json!(SUCCEEDED)),
        ] {
            let actual = envelope.pointer(pointer).cloned().unwrap_or(Value::Null);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {pointer} to be {expected}, got {actual} in {envelope}"
            );
        }
    }
}
