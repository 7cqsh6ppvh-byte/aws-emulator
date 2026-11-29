// SPDX-License-Identifier: CC0-1.0

//! What a SEQUENTIAL array job does when one of its children FAILS, driven end to end across
//! the services that own the facts: Batch, Amazon ECS, Amazon VPC and CloudWatch Logs on one
//! engine.
//!
//! The RULE under test: **a `dependsOn` entry of type `SEQUENTIAL` orders an array's own
//! children, so each child waits for the index before it — "you can specify a SEQUENTIAL type
//! dependency without specifying a job ID for array jobs so that each child array job completes
//! sequentially, starting at index 0" (`SubmitJob$dependsOn`) — and a child whose container
//! exits non-zero ends `FAILED` carrying that container's own status in
//! `ContainerDetail$exitCode` ("the exit code returned upon completion"), which leaves every
//! child after it UNRUN: a job whose dependency failed is never placed, so it ends `FAILED`
//! with no attempt, no container exit code and no log stream, while the children ahead of it
//! ran and wrote their own lines, and the parent — whose status is what its children add up to
//! — ends `FAILED`.** A job submitted on the same definition with no `arrayProperties` is no
//! child of anything, so it runs the same program with no array index set and ends on the
//! status that program exits with.
//!
//! The rows differ along what the rule generalises over: WHICH index of the array fails — the
//! first, which leaves every successor unrun, and the last, which leaves none — so the table
//! spans both sides of the gate, with the children ahead of the failure running to `SUCCEEDED`.
//!
//! Sources: `smithy_query(query="shape",shape="ArrayJobDependency")` for the dependency types,
//! `smithy_query(query="doc",shape="SubmitJobRequest",member="dependsOn")` for the sequential
//! array form, `smithy_query(query="shape",shape="ArrayPropertiesDetail")` for a child's `index`
//! and a parent's `statusSummary`, `smithy_query(query="shape",shape="ContainerDetail")` for
//! `exitCode`/`logStreamName`, `smithy_query(query="shape",shape="AttemptDetail")` for the
//! attempts a placement records, and `smithy_query(query="shape",shape="JobStatus")` for the
//! statuses.
//!
//! Only the assembled router reaches this end of it: a placed Fargate job's container runs as an
//! Amazon ECS task of the compute environment's cluster, on a subnet Amazon VPC holds, and the
//! lines it writes are delivered to CloudWatch Logs — so the exit code a child carries back and
//! the stream it owns are the task's own. The owning crate's suites pin the pieces either side
//! (`array_child_index_drives_its_own_run.rs`, `dependency_hold_at_submit.rs`,
//! `list_jobs_by_array_parent.rs`); what this suite adds is the whole chain for a FAILING child.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every request below is signed for, and so the Region of every ARN minted for them.
const REGION: &str = "us-east-1";

/// The account this emulator mints its ARNs under, which the execution role below is named in.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The statuses this suite waits for, spelled out rather than imported so a wrong constant in
/// the implementation cannot make it pass. Source:
/// `smithy_query(query="shape",shape="JobStatus,CEStatus,JQStatus")`.
const SUCCEEDED: &str = "SUCCEEDED";
const FAILED: &str = "FAILED";
const VALID: &str = "VALID";

/// The dependency type that orders an array's own children. Source:
/// `smithy_query(query="shape",shape="ArrayJobDependency")` — [N_TO_N, SEQUENTIAL].
const SEQUENTIAL: &str = "SEQUENTIAL";

/// The status the failing child's container exits with: a non-zero status with no meaning of its
/// own, which is what the child has to carry back unchanged.
const FAILING_EXIT_CODE: i64 = 7;

/// The log group the containers' `awslogs` configuration delivers to, created through CloudWatch
/// Logs' own API before anything is submitted, and the stream prefix it names.
const LOG_GROUP: &str = "/emulator/batch/sequential-array";
const STREAM_PREFIX: &str = "stage";

/// The image every job below runs: a repository the one public gallery this emulator serves
/// publishes, under a tag it publishes a release of.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The network this suite's compute environment places its tasks in: one `/16` whose subnet has
/// a way off the VPC, which is what lets a task fetch its image.
const VPC_CIDR: &str = "10.74.0.0/16";
const SUBNET_CIDR: &str = "10.74.1.0/24";
const DEFAULT_ROUTE: &str = "0.0.0.0/0";

/// How long a wait gives the clocks: far above the spans Batch and Amazon ECS give the moves a
/// placed job's task makes, times the children of one array that run one after another. Every
/// wait looks again for the CONDITION rather than sleeping a fixed stretch, so a loaded machine
/// delays this suite instead of breaking it.
const DEADLINE: Duration = Duration::from_secs(240);

/// How long one look waits before the next.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// AWS Batch, Amazon ECS, Amazon EC2 and CloudWatch Logs over ONE shared engine, the way
/// `core/router/src/lib.rs` mounts every service.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_batch_awsbatchv20160810::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 credential scope naming `service`, which is what routes the request. The key id and
/// signature are not credentials: the router above runs with request authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// The status and the parsed body of one response.
fn answered(response: http::Response<Bytes>) -> (u16, Value) {
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&payload).into_owned()))
    };
    (status, parsed)
}

/// One AWS Batch call: a `restJson1` service, so `POST <uri>` with a JSON body, which must
/// answer 200.
async fn batch(router: &MultiServiceRouter, case: &str, uri: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://batch.{REGION}.amazonaws.com{uri}"))
        .header("host", format!("batch.{REGION}.amazonaws.com"))
        .header("authorization", authorization("batch"))
        .header("content-type", "application/json")
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let (status, parsed) = answered(router.dispatch(request).await);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Batch {uri}, got {status} with {parsed}"
    );
    parsed
}

/// One CloudWatch Logs call, which must answer 200.
async fn logs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("logs.{REGION}.amazonaws.com"))
        .header("authorization", authorization("logs"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Logs_20140328.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let (status, parsed) = answered(router.dispatch(request).await);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CloudWatch Logs {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One Amazon EC2 call: an `ec2Query` service, so a form body naming the action, answered as XML.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={}&Version=2016-11-15", form_encode(action));
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("authorization", authorization("ec2"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with {text}"
    );
    text
}

/// The subnet and security group the placement names, built through Amazon EC2's own API with a
/// way off the VPC — so every id the placement carries is one that service minted and holds, and
/// a task placed there can fetch its image.
async fn network_of(router: &MultiServiceRouter) -> (String, String) {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", VPC_CIDR)]).await,
        "vpcId",
    );
    let gateway = element(
        &ec2(router, "CreateInternetGateway", &[]).await,
        "internetGatewayId",
    );
    ec2(
        router,
        "AttachInternetGateway",
        &[
            ("InternetGatewayId", gateway.as_str()),
            ("VpcId", vpc.as_str()),
        ],
    )
    .await;
    let subnet = element(
        &ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", SUBNET_CIDR),
                ("AvailabilityZone", &format!("{REGION}a")),
            ],
        )
        .await,
        "subnetId",
    );
    let table = element(
        &ec2(router, "CreateRouteTable", &[("VpcId", vpc.as_str())]).await,
        "routeTableId",
    );
    ec2(
        router,
        "AssociateRouteTable",
        &[
            ("RouteTableId", table.as_str()),
            ("SubnetId", subnet.as_str()),
        ],
    )
    .await;
    ec2(
        router,
        "CreateRoute",
        &[
            ("RouteTableId", table.as_str()),
            ("DestinationCidrBlock", DEFAULT_ROUTE),
            ("GatewayId", gateway.as_str()),
        ],
    )
    .await;
    let security_group = element(
        &ec2(
            router,
            "CreateSecurityGroup",
            &[
                ("GroupName", "batch-sequential-array"),
                (
                    "GroupDescription",
                    "the group the tasks of this suite run under",
                ),
                ("VpcId", vpc.as_str()),
            ],
        )
        .await,
        "groupId",
    );
    (subnet, security_group)
}

/// Look again until the compute environment `name` reports `VALID`.
async fn until_environment_valid(router: &MultiServiceRouter, case: &str, name: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = batch(
            router,
            case,
            "/v1/describecomputeenvironments",
            &json!({"computeEnvironments": [name]}),
        )
        .await;
        if body["computeEnvironments"][0]["status"].as_str() == Some(VALID) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the compute environment never reached {VALID}, last {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until the job queue `name` reports `VALID`.
async fn until_queue_valid(router: &MultiServiceRouter, case: &str, name: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = batch(
            router,
            case,
            "/v1/describejobqueues",
            &json!({"jobQueues": [name]}),
        )
        .await;
        if body["jobQueues"][0]["status"].as_str() == Some(VALID) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job queue never reached {VALID}, last {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until `job_id` reports a TERMINAL status, and answer its detail.
async fn until_terminal(router: &MultiServiceRouter, case: &str, job_id: &str) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = batch(router, case, "/v1/describejobs", &json!({"jobs": [job_id]})).await;
        let detail = body["jobs"][0].clone();
        if matches!(detail["status"].as_str(), Some(SUCCEEDED | FAILED)) {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job never reached a terminal status, last {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The messages CloudWatch Logs holds in `stream`, oldest first.
async fn delivered(router: &MultiServiceRouter, case: &str, stream: &str) -> Vec<String> {
    let body = logs(
        router,
        case,
        "GetLogEvents",
        &json!({
            "logGroupName": LOG_GROUP,
            "logStreamName": stream,
            "startFromHead": true,
        }),
    )
    .await;
    body["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["message"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Look again until `stream` holds exactly `wanted`.
async fn until_delivered(router: &MultiServiceRouter, case: &str, stream: &str, wanted: &[String]) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = delivered(router, case, stream).await;
        if held == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {stream} to hold {wanted:?}, got {held:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The names of every log stream the group holds whose name starts with `prefix`.
async fn streams_under(router: &MultiServiceRouter, case: &str, prefix: &str) -> Vec<String> {
    let body = logs(
        router,
        case,
        "DescribeLogStreams",
        &json!({"logGroupName": LOG_GROUP, "logStreamNamePrefix": prefix}),
    )
    .await;
    body["logStreams"]
        .as_array()
        .map(|streams| {
            streams
                .iter()
                .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The one program every job of this suite runs: it labels the index its container reads and
/// exits non-zero for the one index the row singles out. The index comes from the variable AWS
/// Batch sets for an array child and is EMPTY for a job that is not one, so the control job takes
/// the success branch whatever `failing` names.
fn program(failing: i64) -> String {
    format!(
        "echo BEGIN=$AWS_BATCH_JOB_ARRAY_INDEX; \
         if [ \"$AWS_BATCH_JOB_ARRAY_INDEX\" = \"{failing}\" ]; then exit {FAILING_EXIT_CODE}; \
         fi; echo END=$AWS_BATCH_JOB_ARRAY_INDEX"
    )
}

/// Register the job definition `name` running `program` as a Fargate container job: the smallest
/// Fargate reservation, an execution role, and the `awslogs` driver delivering into
/// [`LOG_GROUP`].
async fn register(router: &MultiServiceRouter, case: &str, name: &str, program: &str) {
    batch(
        router,
        case,
        "/v1/registerjobdefinition",
        &json!({
            "jobDefinitionName": name,
            "type": "container",
            "platformCapabilities": ["FARGATE"],
            "containerProperties": {
                "image": IMAGE,
                "command": ["sh", "-c", program],
                // "For jobs that run on Fargate resources, you must provide an execution role"
                // (`ContainerProperties$executionRoleArn`).
                "executionRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/batchExecutionRole"),
                "resourceRequirements": [
                    {"type": "VCPU", "value": "0.25"},
                    {"type": "MEMORY", "value": "512"},
                ],
                "networkConfiguration": {"assignPublicIp": "ENABLED"},
                "logConfiguration": {
                    "logDriver": "awslogs",
                    "options": {
                        "awslogs-group": LOG_GROUP,
                        "awslogs-stream-prefix": STREAM_PREFIX,
                    },
                },
            },
        }),
    )
    .await;
}

/// One row of the table: the array's size and WHICH of its children exits non-zero.
struct Row {
    case: &'static str,
    size: i64,
    /// The index whose container exits [`FAILING_EXIT_CODE`]; every other child exits zero.
    failing: i64,
}

/// The rows differ along which index fails, which is what decides how many children are left
/// unrun behind it: the first index leaves every successor unrun, the last leaves none and has
/// every index before it run to `SUCCEEDED`.
const ROWS: &[Row] = &[
    Row {
        case: "an array of three whose first child fails",
        size: 3,
        failing: 0,
    },
    Row {
        case: "an array of three whose last child fails",
        size: 3,
        failing: 2,
    },
];

/// RULE: a `SEQUENTIAL` array runs its children one after another in index order and STOPS at
/// the first one that fails — that child ends `FAILED` carrying its container's own exit code,
/// every child after it ends `FAILED` unrun (no attempt, no exit code, no log stream), the
/// children before it ran and wrote their lines, and the parent ends `FAILED`; a job that is no
/// array child runs the same program with no index and ends on the status it exits with.
#[tokio::test]
async fn a_sequential_array_stops_at_the_first_child_that_fails() {
    let router = router();
    let (subnet, security_group) = network_of(&router).await;
    // How many containers have RUN over every row so far: one log stream each.
    let mut streams_so_far = 0_usize;
    logs(
        &router,
        "setup",
        "CreateLogGroup",
        &json!({"logGroupName": LOG_GROUP}),
    )
    .await;
    batch(
        &router,
        "setup",
        "/v1/createcomputeenvironment",
        &json!({
            "computeEnvironmentName": "sequential-array-ce",
            "type": "MANAGED",
            "state": "ENABLED",
            "computeResources": {
                "type": "FARGATE",
                // Four vCPUs against jobs reserving a quarter of one each: capacity is never
                // what serialises the children, the dependency is.
                "maxvCpus": 4,
                "subnets": [&subnet],
                "securityGroupIds": [&security_group],
            },
        }),
    )
    .await;
    let queue = batch(
        &router,
        "setup",
        "/v1/createjobqueue",
        &json!({
            "jobQueueName": "sequential-array-queue",
            "state": "ENABLED",
            "priority": 1,
            "computeEnvironmentOrder": [
                {"order": 1, "computeEnvironment": "sequential-array-ce"},
            ],
        }),
    )
    .await["jobQueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: expected the queue's ARN"))
        .to_string();
    until_environment_valid(&router, "setup", "sequential-array-ce").await;
    until_queue_valid(&router, "setup", "sequential-array-queue").await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let definition = format!("sequential-array-jd-{index}");
        register(&router, case, &definition, &program(row.failing)).await;

        // The CONTROL job: the same definition, queue and image, submitted with no
        // `arrayProperties`, so its container reads no array index and takes the success branch.
        let control_case = format!("{case}: the control job");
        let control_id = batch(
            &router,
            &control_case,
            "/v1/submitjob",
            &json!({
                "jobName": format!("sequential-array-control-{index}"),
                "jobQueue": &queue,
                "jobDefinition": &definition,
            }),
        )
        .await["jobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {control_case}: expected a job id"))
            .to_string();
        let control = until_terminal(&router, &control_case, &control_id).await;
        assert_eq!(
            control["status"].as_str(),
            Some(SUCCEEDED),
            "case {control_case}: a job that is no array child takes the success branch, got \
             {control}"
        );
        assert_eq!(
            control["container"]["exitCode"].as_i64(),
            Some(0),
            "case {control_case}: expected the exit code its program ended with, got {control}"
        );
        let control_stream = control["container"]["logStreamName"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {control_case}: expected the container to name its log stream, got \
                     {control}"
                )
            })
            .to_string();
        // With no index set, the variable expands to nothing on both lines.
        until_delivered(
            &router,
            &control_case,
            &control_stream,
            &["BEGIN=".to_string(), "END=".to_string()],
        )
        .await;

        // The ARRAY: one `SEQUENTIAL` entry carrying no job id, which is the documented form
        // that orders this submission's own children.
        let parent_id = batch(
            &router,
            case,
            "/v1/submitjob",
            &json!({
                "jobName": format!("sequential-array-{index}"),
                "jobQueue": &queue,
                "jobDefinition": &definition,
                "arrayProperties": {"size": row.size},
                "dependsOn": [{"type": SEQUENTIAL}],
            }),
        )
        .await["jobId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected the array parent's job id"))
            .to_string();

        for child_index in 0..row.size {
            let child_case = format!("{case}: child {child_index}");
            let child_id = format!("{parent_id}:{child_index}");
            let detail = until_terminal(&router, &child_case, &child_id).await;
            assert_eq!(
                detail["arrayProperties"]["index"].as_i64(),
                Some(child_index),
                "case {child_case}: expected the child to report its own index, got {detail}"
            );

            if child_index < row.failing {
                // Ahead of the failure: this child ran, exited zero and wrote both its lines.
                assert_eq!(
                    detail["status"].as_str(),
                    Some(SUCCEEDED),
                    "case {child_case}: a child ahead of the failing index runs and succeeds, \
                     got {detail}"
                );
                assert_eq!(
                    detail["container"]["exitCode"].as_i64(),
                    Some(0),
                    "case {child_case}: expected the exit code its program ended with, got \
                     {detail}"
                );
                let stream = detail["container"]["logStreamName"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {child_case}: expected a log stream, got {detail}")
                    })
                    .to_string();
                until_delivered(
                    &router,
                    &child_case,
                    &stream,
                    &[
                        format!("BEGIN={child_index}"),
                        format!("END={child_index}"),
                    ],
                )
                .await;
            } else if child_index == row.failing {
                // The failure itself: the container's OWN status, carried back unchanged, and
                // only the line it printed before exiting.
                assert_eq!(
                    detail["status"].as_str(),
                    Some(FAILED),
                    "case {child_case}: a child whose container exits non-zero ends {FAILED}, \
                     got {detail}"
                );
                assert_eq!(
                    detail["container"]["exitCode"].as_i64(),
                    Some(FAILING_EXIT_CODE),
                    "case {child_case}: expected the container's own exit code \
                     {FAILING_EXIT_CODE}, got {detail}"
                );
                let stream = detail["container"]["logStreamName"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {child_case}: expected a log stream, got {detail}")
                    })
                    .to_string();
                until_delivered(
                    &router,
                    &child_case,
                    &stream,
                    &[format!("BEGIN={child_index}")],
                )
                .await;
            } else {
                // BEHIND the failure: never run at all.
                assert_eq!(
                    detail["status"].as_str(),
                    Some(FAILED),
                    "case {child_case}: a child whose dependency failed ends {FAILED}, got \
                     {detail}"
                );
                assert!(
                    detail["attempts"].as_array().is_none_or(Vec::is_empty),
                    "case {child_case}: nothing placed this child, so it has no attempt, got \
                     {detail}"
                );
                assert!(
                    detail["container"]["exitCode"].is_null(),
                    "case {child_case}: no container ran, so no exit code is reported, got \
                     {detail}"
                );
                assert!(
                    detail["container"]["logStreamName"].is_null(),
                    "case {child_case}: no container ran, so no log stream is named, got \
                     {detail}"
                );
                assert!(
                    detail["startedAt"].is_null(),
                    "case {child_case}: nothing started, so no start instant is reported, got \
                     {detail}"
                );
            }
        }

        // The parent is what its children add up to: one of them failed, so it ends FAILED, and
        // its summary accounts for every child.
        let parent_case = format!("{case}: the parent");
        let parent = until_terminal(&router, &parent_case, &parent_id).await;
        assert_eq!(
            parent["status"].as_str(),
            Some(FAILED),
            "case {parent_case}: an array with a failed child ends {FAILED}, got {parent}"
        );
        let summary = &parent["arrayProperties"]["statusSummary"];
        assert_eq!(
            summary[SUCCEEDED].as_i64(),
            Some(row.failing),
            "case {parent_case}: expected the {} children ahead of the failure counted as \
             {SUCCEEDED}, got {parent}",
            row.failing
        );
        assert_eq!(
            summary[FAILED].as_i64(),
            Some(row.size - row.failing),
            "case {parent_case}: expected the failing child and every one behind it counted as \
             {FAILED}, got {parent}"
        );

        // And the group holds a stream for exactly the containers that RAN: this row's control
        // job and its children up to and including the failing index.
        streams_so_far += usize::try_from(row.failing + 1).unwrap_or_default() + 1;
        let held = streams_under(&router, &parent_case, STREAM_PREFIX).await;
        assert_eq!(
            held.len(),
            streams_so_far,
            "case {parent_case}: expected one stream per container that ran, got {held:?}"
        );
    }
}
