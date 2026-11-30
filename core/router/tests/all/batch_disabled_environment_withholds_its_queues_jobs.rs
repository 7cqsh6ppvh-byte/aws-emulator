// SPDX-License-Identifier: CC0-1.0

//! A compute environment's `state` decides whether AWS Batch places the jobs of its queues,
//! and the SCHEDULER — not the next caller — is what applies the change, driven end to end on
//! the ASSEMBLED, AUTHENTICATING emulator.
//!
//! The RULE under test: **a MANAGED compute environment's `CEState` gates placement; the call
//! that changes that state withholds or releases the jobs already submitted; and the
//! transitions that call makes due happen with NO further Batch call from the client.**
//! `UpdateComputeEnvironmentRequest$state`: "If the state is ENABLED, then the Batch scheduler
//! can attempt to place jobs from an associated job queue on the compute resources within the
//! environment … If the state is DISABLED, then the Batch scheduler doesn't attempt to place
//! jobs within the environment. Jobs in a STARTING or RUNNING state continue to progress
//! normally." So a job whose only compute environment is `DISABLED` waits in `RUNNABLE` with
//! `attempts` empty and no `startedAt` for as long as it stays there, however much work the
//! identical twin environment has finished meanwhile; `UpdateComputeEnvironment(state=ENABLED)`
//! releases that job with NO resubmission, which then records exactly one attempt carrying the
//! `taskArn` of the Amazon ECS task it ran as and settles `SUCCEEDED`; and a job already placed
//! when its environment is disabled keeps going to its own terminal status. `state` and
//! `status` are independent members: a `DISABLED` environment still comes to rest in
//! `CEStatus$VALID`.
//!
//! The release is observed the way AWS documents a client may observe a job without polling:
//! "AWS Batch sends job state change events to EventBridge", so after the re-enable this suite
//! makes NO further Batch call at all and reads the job's moves off the Amazon SQS queue an
//! EventBridge rule targets. That is what pins the second half of the rule — a client that
//! re-enables an environment and then waits is not what applies the update — and the control
//! job's own events, read off the same queue before the re-enable, are what show the wiring was
//! live either way.
//!
//! Sources: `smithy_query(query="doc",shape="UpdateComputeEnvironmentRequest",member="state")`
//! for the gate and for what a `STARTING`/`RUNNING` job does; `smithy_query(query="shape",
//! shape="CEState,CEStatus,JobStatus")` for the members read below;
//! `smithy_query(query="shape",shape="AttemptDetail,AttemptContainerDetail")` for the attempt's
//! `startedAt`, `stoppedAt` and `taskArn`; the EventBridge reference page "AWS Batch events"
//! for the `source` and `detail-type` a job's state changes arrive under.
//!
//! WHAT ONLY THIS SUITE REACHES. The owning crate's
//! `tests/all/compute_environment_state_and_job_dependencies.rs` pins the placement gate over a
//! wider table of how an environment came to be `DISABLED`, on a hand-picked set of five
//! services with request authentication OFF and a client polling Batch throughout. This suite
//! drives the rule on the WHOLE router with authentication ON — the configuration the emulator
//! serves traffic in, in which every call the placement itself makes (the Amazon ECS cluster
//! behind the environment, the task the job runs as, the stream its container writes to, the
//! event each move publishes) is a signed in-process call that has to be accepted — against a
//! network Amazon EC2 minted, an execution role IAM holds and the Batch service-linked role, as
//! a client stands the estate up; and it is the only suite in which the release is observed with
//! no Batch call behind it.
//!
//! The observations of the withheld job are ordered by OTHER jobs' progress rather than by the
//! clock: it is read again at each milestone another job of the same estate reaches, so what is
//! asserted is the differential between the two environments and never how fast the host ran.
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the same
//! reason `boot_serve.rs` does.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aws_credential_types::Credentials;
use aws_emulator_router::{build_router, InMemoryEngine};
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every call below is signed for, and so the Region of every ARN minted for them.
const REGION: &str = "us-east-1";

/// The API version an Amazon EC2 and an IAM `query` body carries.
const EC2_VERSION: &str = "2016-11-15";
const IAM_VERSION: &str = "2010-05-08";

/// The `CEState` members, which are also the `JQState` every queue below is created in and the
/// `assignPublicIp` its tasks are given. Source: `smithy_query(query="shape",shape="CEState")`.
const ENABLED: &str = "ENABLED";
const DISABLED: &str = "DISABLED";

/// The `CEStatus`/`JQStatus` a compute environment and a job queue come to rest in, and the
/// `JobStatus` members read below — spelled out here rather than imported from the service
/// crate, so a wrong constant in the implementation cannot make this suite pass. Source:
/// `smithy_query(query="shape",shape="CEStatus,JQStatus,JobStatus")`.
const VALID: &str = "VALID";
const RUNNABLE: &str = "RUNNABLE";
const STARTING: &str = "STARTING";
const RUNNING: &str = "RUNNING";
const SUCCEEDED: &str = "SUCCEEDED";
const FAILED: &str = "FAILED";

/// The `source` and `detail-type` AWS Batch publishes a job's state changes under, and the bus
/// an Amazon Web Services service's own events go to. Source: "AWS Batch events".
const BATCH_SOURCE: &str = "aws.batch";
const JOB_STATE_CHANGE: &str = "Batch Job State Change";
const DEFAULT_BUS: &str = "default";

/// The service principal EventBridge delivers to an Amazon SQS target as, which is what the
/// queue's resource policy admits ("for Amazon SQS queues, EventBridge relies on resource-based
/// policies").
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The policy AWS publishes for an Amazon ECS task execution role, which is what the role every
/// job definition below names carries. Source: the IAM crate's catalogue of AWS managed
/// policies, under the `/service-role/` path AWS files it in.
const EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy";

/// The service AWS Batch's own service-linked role is created for.
const BATCH_PRINCIPAL: &str = "batch.amazonaws.com";

/// The image every job definition below runs: a repository of the Amazon ECR Public gallery, so
/// the fetch is answered by the registry that holds it rather than left undecided.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The `/16` this suite's VPC is carved out of, the `/24` its one public subnet takes, and the
/// destination of the default route that makes it public.
const VPC_CIDR: &str = "10.74.0.0/16";
const SUBNET_CIDR: &str = "10.74.1.0/24";
const DEFAULT_ROUTE: &str = "0.0.0.0/0";

/// How long a wait below gives the clocks: far above the spans Batch and Amazon ECS give the
/// moves a placed job's task makes, and every wait looks again for the CONDITION rather than
/// sleeping a fixed stretch, so a loaded machine delays this suite instead of breaking it.
const DEADLINE: Duration = Duration::from_secs(240);

/// How long one look waits before the next.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The whole emulator over one engine, and the credential every call it serves is signed with.
struct Emulator {
    router: MultiServiceRouter,
    key_id: String,
    secret: String,
}

impl Emulator {
    /// The assembled router, serving as it serves traffic — with request authentication ON, so
    /// every call below, and every call a placement makes over the in-process callback, is
    /// verified.
    fn start() -> Self {
        let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
        let mut router = build_router(engine);
        router.set_request_authentication(true);
        let published = ::emulator_server::SigV4Authenticator::minted_credentials()
            .expect("turning authentication on publishes this process's keys");
        Self {
            router,
            key_id: published.access_key_id.clone(),
            secret: published.secret_access_key.clone(),
        }
    }

    /// Sign `request` for `signing_name` in [`REGION`], in the `Authorization` header an SDK
    /// request carries.
    fn signed(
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

    /// Dispatch one signed `POST` as it arrives on the wire, and answer its status and body.
    async fn post(
        &self,
        host: &str,
        signing: &str,
        path: &str,
        content_type: &str,
        target: Option<&str>,
        body: &str,
    ) -> (u16, String) {
        let mut builder = http::Request::builder()
            .method("POST")
            .uri(format!("https://{host}{path}"))
            .header("host", host)
            .header("content-type", content_type);
        if let Some(target) = target {
            builder = builder.header("x-amz-target", target);
        }
        let built = builder
            .body(body.as_bytes().to_vec())
            .expect("a well-formed request");
        let (parts, payload) = self.signed(built, signing).into_parts();
        let response = self
            .router
            .dispatch(http::Request::from_parts(
                parts,
                bytes::Bytes::from(payload),
            ))
            .await;
        (
            response.status().as_u16(),
            String::from_utf8_lossy(response.body()).into_owned(),
        )
    }

    /// One AWS Batch call — `restJson1`, `POST <uri>` with a JSON body — which must answer 200.
    async fn batch(&self, case: &str, path: &str, body: &Value) -> Value {
        let host = format!("batch.{REGION}.amazonaws.com");
        let (status, answered) = self
            .post(
                &host,
                "batch",
                path,
                "application/json",
                None,
                &body.to_string(),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from Batch {path}, got {status} with {answered}"
        );
        serde_json::from_str(&answered).unwrap_or(Value::Null)
    }

    /// One call of an RPC-protocol service, routed on its `X-Amz-Target`, which must answer 200.
    async fn rpc(
        &self,
        case: &str,
        signing: &str,
        content_type: &str,
        target: &str,
        body: &Value,
    ) -> Value {
        let host = format!("{signing}.{REGION}.amazonaws.com");
        let (status, answered) = self
            .post(
                &host,
                signing,
                "/",
                content_type,
                Some(target),
                &body.to_string(),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from {target}, got {status} with {answered}"
        );
        serde_json::from_str(&answered).unwrap_or(Value::Null)
    }

    /// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`).
    async fn events(&self, case: &str, operation: &str, body: &Value) -> Value {
        self.rpc(
            case,
            "events",
            "application/x-amz-json-1.1",
            &format!("AWSEvents.{operation}"),
            body,
        )
        .await
    }

    /// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`).
    async fn sqs(&self, case: &str, operation: &str, body: &Value) -> Value {
        self.rpc(
            case,
            "sqs",
            "application/x-amz-json-1.0",
            &format!("AmazonSQS.{operation}"),
            body,
        )
        .await
    }

    /// One `query`-protocol call: a form body naming the action, answered as XML, which must
    /// answer 200.
    async fn query(
        &self,
        case: &str,
        host: &str,
        signing: &str,
        version: &str,
        action: &str,
        params: &[(&str, &str)],
    ) -> String {
        let mut body = format!("Action={action}&Version={version}");
        for (name, value) in params {
            body.push_str(&format!("&{name}={}", form_encode(value)));
        }
        let (status, answered) = self
            .post(
                host,
                signing,
                "/",
                "application/x-www-form-urlencoded",
                None,
                &body,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from {signing} {action}, got {status} with {answered}"
        );
        answered
    }

    /// One Amazon EC2 call.
    async fn ec2(&self, case: &str, action: &str, params: &[(&str, &str)]) -> String {
        let host = format!("ec2.{REGION}.amazonaws.com");
        self.query(case, &host, "ec2", EC2_VERSION, action, params)
            .await
    }

    /// One IAM call, at that service's global endpoint.
    async fn iam(&self, case: &str, action: &str, params: &[(&str, &str)]) -> String {
        self.query(case, "iam.amazonaws.com", "iam", IAM_VERSION, action, params)
            .await
    }
}

/// The network a Fargate placement names: one public subnet of a VPC Amazon EC2 minted, and that
/// VPC's own default security group.
struct Network {
    subnet: String,
    security_group: String,
}

/// Stand that network up through Amazon EC2's own API — with a way off the VPC, because the
/// fetch of the image the containers run has to reach the registry that serves it.
async fn network(emulator: &Emulator) -> Network {
    let case = "setup: the network";
    let vpc = element(
        &emulator
            .ec2(case, "CreateVpc", &[("CidrBlock", VPC_CIDR)])
            .await,
        "vpcId",
    );
    let subnet = element(
        &emulator
            .ec2(
                case,
                "CreateSubnet",
                &[
                    ("VpcId", &vpc),
                    ("CidrBlock", SUBNET_CIDR),
                    ("AvailabilityZone", &format!("{REGION}a")),
                ],
            )
            .await,
        "subnetId",
    );
    let gateway = element(
        &emulator.ec2(case, "CreateInternetGateway", &[]).await,
        "internetGatewayId",
    );
    emulator
        .ec2(
            case,
            "AttachInternetGateway",
            &[("InternetGatewayId", &gateway), ("VpcId", &vpc)],
        )
        .await;
    let table = element(
        &emulator
            .ec2(case, "CreateRouteTable", &[("VpcId", &vpc)])
            .await,
        "routeTableId",
    );
    emulator
        .ec2(
            case,
            "AssociateRouteTable",
            &[("RouteTableId", &table), ("SubnetId", &subnet)],
        )
        .await;
    emulator
        .ec2(
            case,
            "CreateRoute",
            &[
                ("RouteTableId", &table),
                ("DestinationCidrBlock", DEFAULT_ROUTE),
                ("GatewayId", &gateway),
            ],
        )
        .await;
    // "Your VPC automatically comes with a default security group", which is the group a client
    // standing this estate up hands the compute environment.
    let groups = emulator
        .ec2(
            case,
            "DescribeSecurityGroups",
            &[
                ("Filter.1.Name", "vpc-id"),
                ("Filter.1.Value.1", &vpc),
                ("Filter.2.Name", "group-name"),
                ("Filter.2.Value.1", "default"),
            ],
        )
        .await;
    Network {
        subnet,
        security_group: element(&groups, "groupId"),
    }
}

/// The IAM role the tasks are created with: an execution role trusted by the Amazon ECS task
/// runtime, carrying the policy AWS publishes for one. Answers its ARN.
async fn execution_role(emulator: &Emulator, name: &str) -> String {
    let case = "setup: the execution role";
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "ecs-tasks.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = emulator
        .iam(
            case,
            "CreateRole",
            &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
        )
        .await;
    emulator
        .iam(
            case,
            "AttachRolePolicy",
            &[("RoleName", name), ("PolicyArn", EXECUTION_POLICY)],
        )
        .await;
    element(&created, "Arn")
}

/// An Amazon SQS queue admitting EventBridge, and an ENABLED rule on the default bus that
/// targets it with every `aws.batch` event: the polling-free way a client watches a job.
/// Answers the queue's url.
async fn event_queue(emulator: &Emulator, name: &str) -> String {
    let case = "setup: the event queue";
    let created = emulator
        .sqs(case, "CreateQueue", &json!({"QueueName": name}))
        .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl in {created}"))
        .to_string();
    let attributes = emulator
        .sqs(
            case,
            "GetQueueAttributes",
            &json!({"QueueUrl": &url, "AttributeNames": ["QueueArn"]}),
        )
        .await;
    let arn = attributes
        .pointer("/Attributes/QueueArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected the queue's ARN in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowEventBridge",
            "Effect": "Allow",
            "Principal": {"Service": EVENTS_PRINCIPAL},
            "Action": "sqs:SendMessage",
            "Resource": &arn,
        }],
    })
    .to_string();
    emulator
        .sqs(
            case,
            "SetQueueAttributes",
            &json!({"QueueUrl": &url, "Attributes": {"Policy": policy}}),
        )
        .await;
    emulator
        .events(
            case,
            "PutRule",
            &json!({
                "Name": name,
                "EventBusName": DEFAULT_BUS,
                "EventPattern": json!({"source": [BATCH_SOURCE]}).to_string(),
                "State": ENABLED,
            }),
        )
        .await;
    let targeted = emulator
        .events(
            case,
            "PutTargets",
            &json!({
                "Rule": name,
                "EventBusName": DEFAULT_BUS,
                "Targets": [{"Id": "t1", "Arn": &arn}],
            }),
        )
        .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {case:?}: the queue must be accepted as the rule's target, got {targeted}"
    );
    url
}

/// Receive everything waiting on the queue at `url` and DELETE it; answers the envelopes its
/// message bodies carried.
async fn drain(emulator: &Emulator, case: &str, url: &str) -> Vec<Value> {
    let received = emulator
        .sqs(
            case,
            "ReceiveMessage",
            &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
        )
        .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut envelopes = Vec::new();
    for message in &messages {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            emulator
                .sqs(
                    case,
                    "DeleteMessage",
                    &json!({"QueueUrl": url, "ReceiptHandle": handle}),
                )
                .await;
        }
        let raw = message["Body"].as_str().unwrap_or_default();
        envelopes.push(serde_json::from_str::<Value>(raw).unwrap_or(Value::Null));
    }
    envelopes
}

/// Look again on the queue at `url` until a `Batch Job State Change` envelope reports `job_arn`
/// in `status`, and answer it — making NO call to Batch while it waits.
async fn until_event(
    emulator: &Emulator,
    case: &str,
    url: &str,
    job_arn: &str,
    status: &str,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    let mut seen: Vec<String> = Vec::new();
    loop {
        for envelope in drain(emulator, case, url).await {
            let about = envelope["resources"]
                .as_array()
                .is_some_and(|resources| resources.iter().any(|arn| arn == job_arn));
            let reported = envelope["detail"]["status"].as_str().unwrap_or_default();
            if envelope["detail-type"].as_str() == Some(JOB_STATE_CHANGE) && about {
                seen.push(reported.to_string());
                if reported == status {
                    return envelope;
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: no {JOB_STATE_CHANGE} reporting {job_arn} in {status} arrived with no \
             further Batch call; the statuses that did arrive for it were {seen:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A MANAGED Fargate compute environment named `name`, created `ENABLED` as AWS requires, and an
/// `ENABLED` queue over it — both polled to `VALID`.
async fn environment_and_queue(emulator: &Emulator, name: &str, network: &Network) -> String {
    let case = "setup: the environment and its queue";
    let queue = format!("{name}-queue");
    emulator
        .batch(
            case,
            "/v1/createcomputeenvironment",
            &json!({
                "computeEnvironmentName": name,
                "type": "MANAGED",
                "state": ENABLED,
                "computeResources": {
                    "type": "FARGATE",
                    "maxvCpus": 4,
                    "subnets": [&network.subnet],
                    "securityGroupIds": [&network.security_group],
                },
            }),
        )
        .await;
    emulator
        .batch(
            case,
            "/v1/createjobqueue",
            &json!({
                "jobQueueName": &queue,
                "state": ENABLED,
                "priority": 10,
                "computeEnvironmentOrder": [{"order": 1, "computeEnvironment": name}],
            }),
        )
        .await;
    until_environment(emulator, case, name, ENABLED).await;
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = emulator
            .batch(
                case,
                "/v1/describejobqueues",
                &json!({"jobQueues": [&queue]}),
            )
            .await;
        if described["jobQueues"][0]["status"].as_str() == Some(VALID) {
            return queue;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job queue never reached {VALID}, last {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until `name` reports `VALID` with the `state` the caller expects, and answer its
/// detail: `state` and `status` are independent members, so a `DISABLED` environment is waited
/// for in exactly the `VALID` status an `ENABLED` one comes to rest in.
async fn until_environment(emulator: &Emulator, case: &str, name: &str, state: &str) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = emulator
            .batch(
                case,
                "/v1/describecomputeenvironments",
                &json!({"computeEnvironments": [name]}),
            )
            .await;
        let detail = described["computeEnvironments"][0].clone();
        if detail["status"].as_str() == Some(VALID) && detail["state"].as_str() == Some(state) {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the environment {VALID} and {state}, got {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Register the one Fargate container job definition every job below runs.
async fn job_definition(emulator: &Emulator, name: &str, role: &str) {
    emulator
        .batch(
            "setup: the job definition",
            "/v1/registerjobdefinition",
            &json!({
                "jobDefinitionName": name,
                "type": "container",
                "platformCapabilities": ["FARGATE"],
                "containerProperties": {
                    "image": IMAGE,
                    "command": ["/bin/sh", "-c", "exit 0"],
                    // "For jobs that run on Fargate resources, you must provide an execution
                    // role" (`ContainerProperties$executionRoleArn`).
                    "executionRoleArn": role,
                    // The public address an internet gateway carries traffic for, which is what
                    // lets the task's interface reach the registry the image names.
                    "networkConfiguration": {"assignPublicIp": ENABLED},
                    // One supported Fargate pair (`ResourceRequirement$value`).
                    "resourceRequirements": [
                        {"type": "VCPU", "value": "0.25"},
                        {"type": "MEMORY", "value": "512"},
                    ],
                },
            }),
        )
        .await;
}

/// One submitted job: the id a client reads it back by and the ARN its events name it by.
struct Submitted {
    job_id: String,
    job_arn: String,
}

/// Submit one job and answer the id and ARN the service minted for it.
async fn submit(
    emulator: &Emulator,
    case: &str,
    name: &str,
    queue: &str,
    definition: &str,
) -> Submitted {
    let answered = emulator
        .batch(
            case,
            "/v1/submitjob",
            &json!({"jobName": name, "jobQueue": queue, "jobDefinition": definition}),
        )
        .await;
    Submitted {
        job_id: answered["jobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a jobId in {answered}"))
            .to_string(),
        job_arn: answered["jobArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a jobArn in {answered}"))
            .to_string(),
    }
}

/// The `JobDetail` of one job.
async fn describe(emulator: &Emulator, case: &str, job_id: &str) -> Value {
    let described = emulator
        .batch(case, "/v1/describejobs", &json!({"jobs": [job_id]}))
        .await;
    described["jobs"][0].clone()
}

/// Look again until `job_id`'s detail satisfies `settled`, and answer that detail.
async fn until_job<F>(emulator: &Emulator, case: &str, job_id: &str, settled: F) -> Value
where
    F: Fn(&Value) -> bool,
{
    let deadline = Instant::now() + DEADLINE;
    loop {
        let detail = describe(emulator, case, job_id).await;
        if settled(&detail) {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job never reported what was waited for, last {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Whether `detail` reports a terminal `JobStatus`.
fn is_terminal(detail: &Value) -> bool {
    matches!(detail["status"].as_str(), Some(SUCCEEDED) | Some(FAILED))
}

/// Assert that nothing has RUN for the withheld job: it waits where a job waits to be placed,
/// `attempts` is the empty list a job nothing has placed reports, and no `startedAt` is there.
fn assert_withheld(case: &str, detail: &Value) {
    assert_eq!(
        detail["status"].as_str(),
        Some(RUNNABLE),
        "case {case:?}: a job whose only compute environment is {DISABLED} stays {RUNNABLE}, got \
         {detail}"
    );
    let attempts = detail["attempts"].as_array().map(Vec::len).unwrap_or(0);
    assert_eq!(
        attempts, 0,
        "case {case:?}: a job nothing has placed has made no attempt, got {attempts} in {detail}"
    );
    assert!(
        detail["startedAt"].is_null(),
        "case {case:?}: a job nothing has placed reports no startedAt, got {detail}"
    );
}

/// Assert that `detail` reports exactly the ONE attempt a placement starts, carrying the Amazon
/// ECS task the job ran as, and answer that task's ARN.
fn assert_one_attempt_with_a_task(case: &str, detail: &Value) -> String {
    let attempts = detail["attempts"].as_array().unwrap_or_else(|| {
        panic!("case {case:?}: expected the attempts of a placed job in {detail}")
    });
    assert_eq!(
        attempts.len(),
        1,
        "case {case:?}: one placement records one attempt, got {} in {detail}",
        attempts.len()
    );
    let task_arn = attempts[0]["container"]["taskArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected the attempt's taskArn in {detail}"));
    assert!(
        task_arn.starts_with("arn:aws:ecs:"),
        "case {case:?}: the attempt names the Amazon ECS task it ran as, got {task_arn:?}"
    );
    task_arn.to_string()
}

/// An integer member of a job's detail, or a panic naming the case and what came back.
fn instant_of(case: &str, detail: &Value, member: &str) -> i64 {
    detail[member]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: expected an integer {member} in {detail}"))
}

/// RULE: a MANAGED compute environment's `state` decides whether the scheduler places the jobs
/// of its queues on it — the job of a `DISABLED` one waits in `RUNNABLE` with no attempt and no
/// `startedAt` while the identical job of its `ENABLED` twin runs as an Amazon ECS task and
/// settles, a job already placed keeps going when its environment is disabled, and
/// `UpdateComputeEnvironment(state=ENABLED)` releases the already-submitted job with no
/// resubmission AND with no further Batch call: the job runs and reaches `SUCCEEDED` observed
/// through the events alone.
#[test]
fn a_disabled_compute_environments_jobs_wait_until_it_is_reenabled() {
    std::thread::Builder::new()
        .name("batch-ce-state-gate".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let emulator = Emulator::start();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .worker_threads(2)
                .build()
                .expect("a multi-thread runtime");
            runtime.block_on(async move {
                let emulator = &emulator;
                // The estate: the queue a client watches its jobs on without polling, a network,
                // the role the tasks are created with, the Batch service-linked role a client
                // creates for a managed environment, two identical environments each behind its
                // own queue, and one job definition.
                let events = event_queue(emulator, "cegate-events").await;
                let network = network(emulator).await;
                let role = execution_role(emulator, "BatchCeStateExec").await;
                emulator
                    .iam(
                        "setup: the service-linked role",
                        "CreateServiceLinkedRole",
                        &[("AWSServiceName", BATCH_PRINCIPAL)],
                    )
                    .await;
                let control_queue = environment_and_queue(emulator, "cegate-on", &network).await;
                let withheld_queue = environment_and_queue(emulator, "cegate-off", &network).await;
                job_definition(emulator, "cegate-jd", &role).await;

                // AWS refuses `state=DISABLED` at create, so the withholding environment is
                // created ENABLED and then updated — and `status` settles back to VALID while
                // `state` stays DISABLED.
                let withheld_case = "the withheld job";
                emulator
                    .batch(
                        withheld_case,
                        "/v1/updatecomputeenvironment",
                        &json!({"computeEnvironment": "cegate-off", "state": DISABLED}),
                    )
                    .await;
                let disabled =
                    until_environment(emulator, withheld_case, "cegate-off", DISABLED).await;
                assert_eq!(
                    disabled["status"].as_str(),
                    Some(VALID),
                    "case {withheld_case:?}: a {DISABLED} environment still reports {VALID}, got \
                     {disabled}"
                );

                // Both jobs are submitted BEFORE anything is waited on: the release the rule is
                // about is of a job that was already submitted.
                let withheld =
                    submit(emulator, withheld_case, "cegate-withheld", &withheld_queue, "cegate-jd")
                        .await;
                let control_case = "the ENABLED control";
                let control =
                    submit(emulator, control_case, "cegate-control", &control_queue, "cegate-jd")
                        .await;

                // The POSITIVE CONTROL: the ENABLED twin places its job, which is observable as
                // the task the attempt was made for. Without it a withheld job cannot be told
                // from a job this emulator simply never places.
                let placed = until_job(emulator, control_case, &control.job_id, |detail| {
                    matches!(
                        detail["status"].as_str(),
                        Some(STARTING) | Some(RUNNING) | Some(SUCCEEDED) | Some(FAILED)
                    )
                })
                .await;
                assert_one_attempt_with_a_task(control_case, &placed);
                let settled = until_job(emulator, control_case, &control.job_id, is_terminal).await;
                assert_eq!(
                    settled["status"].as_str(),
                    Some(SUCCEEDED),
                    "case {control_case:?}: a placed job whose container exits 0 ends {SUCCEEDED}, \
                     got {settled}"
                );
                let control_task = assert_one_attempt_with_a_task(control_case, &settled);
                let control_stopped = instant_of(control_case, &settled, "stoppedAt");

                // The control's own moves arrive on the queue the rule targets, which is what
                // shows that path is live — so a release observed on it later is a release that
                // happened, and a release NOT observed on it is a release that did not.
                until_event(emulator, control_case, &events, &control.job_arn, SUCCEEDED).await;

                // The FIRST observation of the withheld job: the control has run to completion on
                // the identical estate, and this one has not moved.
                assert_withheld(
                    withheld_case,
                    &describe(emulator, withheld_case, &withheld.job_id).await,
                );

                // "Jobs in a STARTING or RUNNING state continue to progress normally": a job
                // already placed is not withheld by a later disable of its environment.
                let in_flight_case = "a job already placed";
                let in_flight = submit(
                    emulator,
                    in_flight_case,
                    "cegate-inflight",
                    &control_queue,
                    "cegate-jd",
                )
                .await;
                until_job(emulator, in_flight_case, &in_flight.job_id, |detail| {
                    matches!(detail["status"].as_str(), Some(STARTING) | Some(RUNNING))
                        || is_terminal(detail)
                })
                .await;
                emulator
                    .batch(
                        in_flight_case,
                        "/v1/updatecomputeenvironment",
                        &json!({"computeEnvironment": "cegate-on", "state": DISABLED}),
                    )
                    .await;
                let in_flight_settled =
                    until_job(emulator, in_flight_case, &in_flight.job_id, is_terminal).await;
                assert_eq!(
                    in_flight_settled["status"].as_str(),
                    Some(SUCCEEDED),
                    "case {in_flight_case:?}: a job already placed when its environment was \
                     disabled still ends {SUCCEEDED}, got {in_flight_settled}"
                );

                // The SECOND observation: a second job of the estate has run to completion since,
                // and the withheld one has still not moved.
                assert_withheld(
                    withheld_case,
                    &describe(emulator, withheld_case, &withheld.job_id).await,
                );

                // Re-ENABLING is what releases it, with no resubmission — and applying that is
                // the SCHEDULER's work, so from here to the event that reports the job SUCCEEDED
                // this suite makes no Batch call at all.
                let released_case = "the released job";
                emulator
                    .batch(
                        released_case,
                        "/v1/updatecomputeenvironment",
                        &json!({"computeEnvironment": "cegate-off", "state": ENABLED}),
                    )
                    .await;
                until_event(emulator, released_case, &events, &withheld.job_arn, SUCCEEDED).await;

                // What that release left on the job: the environment back at ENABLED/VALID, the
                // one attempt it ran as, and a start no earlier than the control had stopped.
                let reenabled =
                    until_environment(emulator, released_case, "cegate-off", ENABLED).await;
                assert_eq!(
                    reenabled["state"].as_str(),
                    Some(ENABLED),
                    "case {released_case:?}: the re-enabled environment reports {ENABLED}, got \
                     {reenabled}"
                );
                let released = describe(emulator, released_case, &withheld.job_id).await;
                assert_eq!(
                    released["status"].as_str(),
                    Some(SUCCEEDED),
                    "case {released_case:?}: the released job runs and ends {SUCCEEDED}, got \
                     {released}"
                );
                let released_task = assert_one_attempt_with_a_task(released_case, &released);
                assert_ne!(
                    released_task, control_task,
                    "case {released_case:?}: the released job ran as its own task, got \
                     {released_task:?}"
                );
                let started = instant_of(released_case, &released, "startedAt");
                assert!(
                    started >= control_stopped,
                    "case {released_case:?}: the release happened after the control had stopped, \
                     so the released job started no earlier than that instant, got {started} \
                     against {control_stopped}"
                );
                assert_eq!(
                    released["attempts"][0]["startedAt"].as_i64(),
                    Some(started),
                    "case {released_case:?}: the attempt reports the same start as the job, got \
                     {released}"
                );
            });
        })
        .expect("spawn the compute-environment state thread")
        .join()
        .expect("a disabled compute environment's jobs wait until it is reenabled");
}
