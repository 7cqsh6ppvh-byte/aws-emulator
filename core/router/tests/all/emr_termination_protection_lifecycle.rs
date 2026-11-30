// SPDX-License-Identifier: CC0-1.0

//! The whole termination-protection lifecycle of an Amazon EMR cluster, over one emulator.
//!
//! THE RULE this suite asserts: termination protection is a cluster SETTING that, while it
//! holds, refuses every shutdown asked of that cluster — HTTP 400 on a cluster-validation
//! channel carrying one fixed, id-free sentence — and shuts nothing down: the cluster keeps
//! the state it was in, keeps reporting the setting, and records no state-change reason.
//! Clearing the setting is what lets the IDENTICAL shutdown through, and that shutdown is the
//! one the caller asked for: the cluster reaches `TERMINATED` reporting `USER_REQUEST` /
//! "Terminated by user request".
//!
//! The rows differ along what the rule generalises over: how the cluster came to be locked —
//! the launch asked for it, or a `SetTerminationProtection` call wrote it once the cluster was
//! up — which is the whole of what a client can vary here; the sentence, the refusal's
//! channel and the terminal reason are fixed text the rule states.
//!
//! The OTHER shutdown the same lock holds off — the one an attached auto-termination policy's
//! idle timer owes — is not what this suite proves: it comes due one whole idle timeout after
//! the cluster falls idle, which is far past the window observed here. That clause is pinned,
//! across two full idle timeouts, by the EMR crate's own
//! `tests/all/protected_idle_cluster_shutdown.rs`.
//!
//! The suite needs three services on one engine — EMR resolves a launch's subnet against
//! Amazon EC2 and its roles against IAM through the in-process callback, so a single-service
//! router has nothing to ask — which is why it lives here rather than in the EMR crate. It is
//! the lifecycle a client drives with the prerequisites a real one has: a VPC subnet Amazon
//! EC2 minted, a service role and an instance profile IAM holds. Every wait polls for the
//! CONDITION under a generous deadline; nothing asserts on elapsed time.
//!
//! What is here ONLY because of that cross-service path, and is asserted nowhere else: that a
//! cluster whose launch resolved its subnet against Amazon EC2 and its two roles against IAM —
//! the launch a real client makes, which the EMR crate's own suites cannot make, having no
//! Amazon EC2 and no IAM to resolve against — comes up to `WAITING` at all, and then carries
//! the lock through the whole sequence rather than being settled by one of the resolutions its
//! launch is still subject to. The halves that need no second service stay pinned in the EMR
//! crate, which is where they are judged over their own tables: the refusal's channel, batch
//! and cluster-state semantics in `tests/all/terminate_job_flows_protection.rs`, the lock's
//! round trip and the unlock-then-terminate repair in `tests/all/termination_protection.rs`.
//! They are re-asserted here only as the steps this sequence has to pass through to reach the
//! next one.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on a sized thread.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_emulator_router::{build_router, InMemoryEngine};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The region every request below is signed for.
const REGION: &str = "us-west-2";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The IAM API version an awsQuery IAM request carries.
const IAM_API_VERSION: &str = "2010-05-08";

/// The role Amazon EMR itself acts under.
const SERVICE_ROLE: &str = "EMR_DefaultRole";

/// The instance profile the cluster's Amazon EC2 instances assume.
const JOB_FLOW_ROLE: &str = "EMR_EC2_DefaultRole";

/// The sentence Amazon EMR refuses a shutdown of a locked cluster with. Recorded behaviour:
/// entirely fixed text — plural and id-free, because the whole batch is judged before
/// anything is shut down — so no id, name, count or timestamp appears in it.
const PROTECTED_SENTENCE: &str =
    "Could not shut down one or more job flows since they are termination protected.";

/// The cluster-validation code this surface refuses a locked shutdown on. The rule admits
/// either of Amazon EMR's two (`ValidationException`, `InvalidRequestException`); this
/// operation models no client error at all, so the refusal travels on the validation channel.
const REFUSAL_CODE: &str = "ValidationException";

/// The modelled `ClusterStateChangeReasonCode` a shutdown that was ASKED FOR carries.
const USER_REQUEST_CODE: &str = "USER_REQUEST";

/// `ClusterStateChangeReason$Message` of that same shutdown: fixed text, with nothing of the
/// request in it.
const USER_REQUEST_MESSAGE: &str = "Terminated by user request";

/// How long a wait for a condition may take before the case fails. Generous for a clock this
/// emulator advances in seconds, while still naming a stalled lifecycle quickly rather than
/// sitting on it; it times nothing.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How often a wait looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How many reads the locked cluster is observed over, and how far apart: together a window
/// spanning many times over the span a shutdown of this emulator's clusters takes, so a
/// cluster the refused call had in fact started shutting down is read while it is `TERMINATING`
/// and again once it would have ended.
const OBSERVATION_READS: usize = 20;

/// See [`OBSERVATION_READS`].
const OBSERVATION_INTERVAL: Duration = Duration::from_millis(250);

/// The idle timeout every launch below carries, because the lifecycle a client drives carries
/// one: the published minimum of `AutoTerminationPolicy$IdleTimeout` ("a minimum of 60
/// seconds"). Nothing here waits it out — see this module's header.
const IDLE_TIMEOUT_SECONDS: i64 = 60;

/// Send one request to the service `signing_name` addresses, and answer `(status, body)`.
fn send(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing_name: &str,
    target: Option<&str>,
    content_type: &str,
    body: String,
) -> (u16, String) {
    let mut request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing_name}.{REGION}.amazonaws.com/"))
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
                 /aws4_request, SignedHeaders=host, Signature=deadbeef"
            ),
        )
        .header("content-type", content_type);
    if let Some(target) = target {
        request = request.header("x-amz-target", target);
    }
    let request = request
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One form body: the action, the version and the parameters.
fn form(action: &str, version: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    body
}

/// Drive one ec2Query action that must succeed, and answer its body.
fn ec2_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, body) = send(
        router,
        runtime,
        "ec2",
        None,
        "application/x-www-form-urlencoded",
        form(action, EC2_API_VERSION, params),
    );
    assert_eq!(status, 200, "setup: EC2 {action} must succeed, got {body}");
    body
}

/// Drive one IAM action that must succeed.
fn iam_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    action: &str,
    params: &[(&str, &str)],
) {
    let (status, body) = send(
        router,
        runtime,
        "iam",
        None,
        "application/x-www-form-urlencoded",
        form(action, IAM_API_VERSION, params),
    );
    assert_eq!(status, 200, "setup: IAM {action} must succeed, got {body}");
}

/// Drive one EMR operation: `POST /` with `X-Amz-Target` and an awsJson1_1 body.
fn emr(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    operation: &str,
    body: &serde_json::Value,
) -> (u16, serde_json::Value) {
    let (status, text) = send(
        router,
        runtime,
        "elasticmapreduce",
        Some(&format!("ElasticMapReduce.{operation}")),
        "application/x-amz-json-1.1",
        body.to_string(),
    );
    let parsed = if text.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or_else(|error| {
            panic!("{operation} answered {status} with a body that is not JSON ({error}): {text}")
        })
    };
    (status, parsed)
}

/// Drive one EMR operation that must answer 200.
fn emr_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    operation: &str,
    body: &serde_json::Value,
) -> serde_json::Value {
    let (status, payload) = emr(router, runtime, operation, body);
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must answer 200, got {status} {payload}"
    );
    payload
}

/// The awsJson1_1 error code, without the namespace the envelope may prefix.
fn error_code(payload: &serde_json::Value) -> String {
    payload
        .get("__type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The error message, whichever casing the envelope carries it under.
fn error_message(payload: &serde_json::Value) -> String {
    payload
        .get("Message")
        .or_else(|| payload.get("message"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A trust policy admitting `principal` and nothing else, written compactly and with no
/// `&`, `=`, `+` or `%` so it travels in a form body as written.
fn trust_policy(principal: &str) -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Principal\":{{\"Service\":\"{principal}\"}},\"Action\":\"sts:AssumeRole\"}}]}}"
    )
}

/// The cluster `DescribeCluster` reports for `cluster_id`.
fn describe(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster_id: &str,
) -> serde_json::Value {
    let payload = emr_ok(
        router,
        runtime,
        case,
        "DescribeCluster",
        &serde_json::json!({ "ClusterId": cluster_id }),
    );
    payload["Cluster"].clone()
}

/// The `Status.State` of a described cluster.
fn state(cluster: &serde_json::Value) -> String {
    cluster["Status"]["State"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The `Status.StateChangeReason` member `member` of a described cluster, if it carries one.
fn reason(cluster: &serde_json::Value, member: &str) -> Option<String> {
    cluster["Status"]["StateChangeReason"][member]
        .as_str()
        .map(str::to_string)
}

/// Poll `DescribeCluster` until the cluster satisfies `settled`, answering the cluster it
/// settled as. Fails the case — quoting the last cluster read — when the deadline passes: the
/// wait is on the CONDITION, and the deadline only keeps a stalled lifecycle from hanging the
/// suite rather than timing anything.
fn poll_until(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster_id: &str,
    expected: &str,
    settled: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let started = Instant::now();
    let mut last = serde_json::Value::Null;
    while started.elapsed() < POLL_DEADLINE {
        last = describe(router, runtime, case, cluster_id);
        if settled(&last) {
            return last;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    panic!("case {case:?}: expected {expected}, got {last}");
}

/// The `RunJobFlow` each row launches: a single-node primary-only cluster that stays up after
/// its (empty) step queue and carries an auto-termination policy, locked at launch or not.
fn run_job_flow_body(name: &str, subnet_id: &str, protected_at_launch: bool) -> serde_json::Value {
    serde_json::json!({
        "Name": name,
        "ReleaseLabel": "emr-6.15.0",
        "ServiceRole": SERVICE_ROLE,
        "JobFlowRole": JOB_FLOW_ROLE,
        "Applications": [{ "Name": "Hadoop" }],
        "VisibleToAllUsers": true,
        "Instances": {
            "Ec2SubnetId": subnet_id,
            "KeepJobFlowAliveWhenNoSteps": true,
            "TerminationProtected": protected_at_launch,
            "InstanceGroups": [{
                "Name": "Primary",
                "InstanceRole": "MASTER",
                "InstanceType": "m5.xlarge",
                "InstanceCount": 1,
            }],
        },
        "AutoTerminationPolicy": { "IdleTimeout": IDLE_TIMEOUT_SECONDS },
    })
}

/// Seed the network and the roles the launches name, and answer the subnet Amazon EC2 minted.
fn seed(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) -> String {
    let vpc = element(
        &ec2_ok(router, runtime, "CreateVpc", &[("CidrBlock", "10.90.0.0/16")]),
        "vpcId",
    );
    let subnet = element(
        &ec2_ok(
            router,
            runtime,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", "10.90.1.0/24"),
                ("AvailabilityZone", "us-west-2a"),
            ],
        ),
        "subnetId",
    );

    // The service role Amazon EMR acts under, and the Amazon EC2 role its instances assume,
    // each built the way AWS builds one.
    iam_ok(
        router,
        runtime,
        "CreateRole",
        &[
            ("RoleName", SERVICE_ROLE),
            (
                "AssumeRolePolicyDocument",
                &trust_policy("elasticmapreduce.amazonaws.com"),
            ),
        ],
    );
    iam_ok(
        router,
        runtime,
        "CreateRole",
        &[
            ("RoleName", JOB_FLOW_ROLE),
            ("AssumeRolePolicyDocument", &trust_policy("ec2.amazonaws.com")),
        ],
    );
    iam_ok(
        router,
        runtime,
        "CreateInstanceProfile",
        &[("InstanceProfileName", JOB_FLOW_ROLE), ("Path", "/")],
    );
    iam_ok(
        router,
        runtime,
        "AddRoleToInstanceProfile",
        &[
            ("InstanceProfileName", JOB_FLOW_ROLE),
            ("RoleName", JOB_FLOW_ROLE),
        ],
    );

    subnet
}

/// One row: how the cluster came to be locked.
struct Row {
    case: &'static str,
    /// The cluster's name, so each row launches its own cluster.
    cluster: &'static str,
    /// Whether the LAUNCH asked for the lock; a row that did not writes it afterwards.
    protected_at_launch: bool,
}

fn rows() -> [Row; 2] {
    [
        Row {
            case: "locked by SetTerminationProtection once the cluster was up",
            cluster: "protection-by-api",
            protected_at_launch: false,
        },
        Row {
            case: "locked by the launch itself",
            cluster: "protection-at-launch",
            protected_at_launch: true,
        },
    ]
}

#[test]
fn a_protected_cluster_refuses_every_shutdown_until_the_lock_is_cleared() {
    std::thread::Builder::new()
        .name("emr-termination-protection".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("a current-thread runtime");
            let subnet = seed(&router, &runtime);

            // Both rows are launched before either waits, so one span of coming up is waited
            // out for both rather than one per row.
            let rows = rows();
            let mut cluster_ids = Vec::new();
            for row in &rows {
                let launched = emr_ok(
                    &router,
                    &runtime,
                    row.case,
                    "RunJobFlow",
                    &run_job_flow_body(row.cluster, &subnet, row.protected_at_launch),
                );
                let cluster_id = launched["JobFlowId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                assert!(
                    !cluster_id.is_empty(),
                    "case {:?}: the launch must answer a JobFlowId, got {launched}",
                    row.case
                );
                cluster_ids.push(cluster_id);
            }

            // Each cluster comes up and rests: it stays up after its (empty) step queue.
            for (row, cluster_id) in rows.iter().zip(&cluster_ids) {
                poll_until(
                    &router,
                    &runtime,
                    row.case,
                    cluster_id,
                    "the cluster to reach WAITING",
                    |cluster| state(cluster) == "WAITING",
                );
            }

            for (row, cluster_id) in rows.iter().zip(&cluster_ids) {
                let case = row.case;

                // The lock is the value a read reports, however it was set: the row that did
                // not ask for it at launch writes it now.
                if !row.protected_at_launch {
                    emr_ok(
                        &router,
                        &runtime,
                        case,
                        "SetTerminationProtection",
                        &serde_json::json!({
                            "JobFlowIds": [cluster_id],
                            "TerminationProtected": true,
                        }),
                    );
                }
                let locked = poll_until(
                    &router,
                    &runtime,
                    case,
                    cluster_id,
                    "TerminationProtected to read true",
                    |cluster| cluster["TerminationProtected"].as_bool() == Some(true),
                );
                assert_eq!(
                    state(&locked),
                    "WAITING",
                    "case {case:?}: locking must leave the cluster resting, got {locked}"
                );

                // The shutdown is refused in whole, on a cluster-validation channel, with the
                // one fixed sentence.
                let (status, payload) = emr(
                    &router,
                    &runtime,
                    "TerminateJobFlows",
                    &serde_json::json!({ "JobFlowIds": [cluster_id] }),
                );
                assert_eq!(
                    status, 400,
                    "case {case:?}: the locked shutdown must be refused, got {status} {payload}"
                );
                // The rule admits either of this surface's cluster-validation codes; the
                // channel a given service answers on is definite, so the one this emulator
                // answers is pinned exactly rather than as a choice — a change of channel is a
                // change a client sees.
                assert_eq!(
                    error_code(&payload),
                    REFUSAL_CODE,
                    "case {case:?}: expected the {REFUSAL_CODE} channel, got {payload}"
                );
                assert_eq!(
                    error_message(&payload),
                    PROTECTED_SENTENCE,
                    "case {case:?}: expected {PROTECTED_SENTENCE:?}, got {payload}"
                );

                // And it shut nothing down: over a window of reads the cluster holds the state
                // it was in, keeps reporting the lock, records no state-change reason at all —
                // so in particular none naming the shutdown a caller asked for — and has not
                // ended.
                for read in 0..OBSERVATION_READS {
                    let held = describe(&router, &runtime, case, cluster_id);
                    assert_eq!(
                        state(&held),
                        "WAITING",
                        "case {case:?}: read {read} must still be WAITING, got {held}"
                    );
                    assert_eq!(
                        held["TerminationProtected"].as_bool(),
                        Some(true),
                        "case {case:?}: read {read} must still report the lock, got {held}"
                    );
                    assert_eq!(
                        reason(&held, "Code"),
                        None,
                        "case {case:?}: read {read} must record no state-change reason, got \
                         {held}"
                    );
                    assert!(
                        held["Status"]["Timeline"]["EndDateTime"].is_null(),
                        "case {case:?}: read {read} must not have ended, got {held}"
                    );
                    std::thread::sleep(OBSERVATION_INTERVAL);
                }

                // Clearing the lock lets the identical call through, and the cluster reaches
                // TERMINATED for the reason the caller asked for.
                emr_ok(
                    &router,
                    &runtime,
                    case,
                    "SetTerminationProtection",
                    &serde_json::json!({
                        "JobFlowIds": [cluster_id],
                        "TerminationProtected": false,
                    }),
                );
                emr_ok(
                    &router,
                    &runtime,
                    case,
                    "TerminateJobFlows",
                    &serde_json::json!({ "JobFlowIds": [cluster_id] }),
                );
                let gone = poll_until(
                    &router,
                    &runtime,
                    case,
                    cluster_id,
                    "the cluster to reach TERMINATED",
                    |cluster| state(cluster) == "TERMINATED",
                );
                for (member, expected) in [
                    ("Code", USER_REQUEST_CODE),
                    ("Message", USER_REQUEST_MESSAGE),
                ] {
                    assert_eq!(
                        reason(&gone, member).as_deref(),
                        Some(expected),
                        "case {case:?}: the terminal reason's {member} must be {expected:?}, \
                         got {gone}"
                    );
                }
                assert!(
                    !gone["Status"]["Timeline"]["EndDateTime"].is_null(),
                    "case {case:?}: the terminated cluster carries an EndDateTime, got {gone}"
                );
            }
        })
        .expect("spawn the termination-protection thread")
        .join()
        .expect("the termination-protection lifecycle must settle");
}
