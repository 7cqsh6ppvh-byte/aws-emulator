// SPDX-License-Identifier: CC0-1.0

//! The DIFFERENTIAL a client reads to prove that a Fargate pod's log delivery is enforced
//! over its Pod execution role: the denied half and the granted half of one and the same
//! role, read the way a client reads them — `FilterLogEvents` over the configured log group,
//! term by term.
//!
//! The RULE under test: **a pod a cluster's ACTIVE Fargate profile selects is started on the
//! capacity that profile provides, so it leaves the phase a pod nothing has started is in and
//! reaches the phase its containers and its `restartPolicy` decide; and what its containers
//! wrote is delivered to the destination the `aws-logging` ConfigMap of the
//! `aws-observability` namespace names — the `log_group_name` group, in a stream named from
//! `log_stream_prefix` — AS the profile's Pod execution role ("the Amazon Resource Name (ARN)
//! of the Pod execution role to use for any Pod that matches the selectors in the Fargate
//! profile", `FargateProfile$podExecutionRoleArn`). The delivery is decided for each pod
//! SEPARATELY, at the instant that pod's containers run, over the documents then in force on
//! that role: while no document grants the router's CloudWatch Logs calls, nothing a pod wrote
//! reaches that group — the group holds no stream and no event carrying that pod's line — and
//! once those actions are granted to the SAME role, with nothing recreated, the next pod the
//! same profile admits has every line it wrote delivered into that group under that prefix,
//! while the earlier pod's lines stay undelivered, because the grant is not retroactive.**
//!
//! The rows differ along what the rule generalises over: the `restartPolicy` the pod is
//! admitted under and so the phase it reaches (`Succeeded` for a program that completes under
//! the policy that starts nothing again, `Running` under the two policies that start a
//! terminated container again), the status the program exits with, and how many containers of
//! one pod write — each with a line and a stream of its own. Every row is run TWICE on one
//! cluster, one profile and one Pod execution role: once while that role carries only the
//! AWS-managed policy AWS publishes for a Fargate Pod execution role, which grants no
//! CloudWatch Logs call, and once after the router's actions were put on that same role. The
//! two legs differ in nothing but that document, which is what makes the table a differential
//! rather than two unrelated runs.
//!
//! The subnets the profile runs in are PRIVATE subnets of a VPC built here — "the subnets
//! must be private subnets" (`CreateFargateProfileRequest$subnets`) — so the profile is
//! accepted over the network EC2 actually holds rather than over the account's defaults.
//!
//! Four crates have to agree for it to hold — EC2 holds the network, Amazon EKS serves the
//! Kubernetes API and runs the pod's containers on its profile's capacity, IAM holds the
//! documents in force on the Pod execution role, and CloudWatch Logs holds the group, the
//! streams and the events a client filters — so the suite lives here rather than in any one
//! of them.
//!
//! Every wait is for a CONDITION, looked at again until it holds or a generous deadline
//! passes; nothing here measures elapsed time.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::eks_wire::{cluster_body, ec2, eks, iam, role_arn, Answer, REGION};
use crate::query_wire::element;

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// How often a clock-owed condition is looked at again, and how many times in all: nothing
/// inside the emulator sleeps for a due instant, so a condition is polled rather than waited
/// for, with a deadline far above every span this emulator owes.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(50);
/// See [`POLL_INTERVAL`]: 600 looks at 50ms is a 30-second deadline.
const POLLS: usize = 600;

/// The `X-Amz-Target` prefix CloudWatch Logs names an operation under: its service shape's
/// name.
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// The cluster whose only capacity is the profile below.
const CLUSTER: &str = "fargate-logging-differential";
/// The profile that provides it, and the namespace it selects.
const PROFILE: &str = "logged-pods";
/// See [`PROFILE`]: the namespace every pod of the table is created in, which every cluster
/// holds from the start.
const NAMESPACE: &str = "default";

/// The namespace Amazon EKS reads the Fargate log router's configuration from, and the name
/// of the ConfigMap in it that carries that configuration.
const OBSERVABILITY_NAMESPACE: &str = "aws-observability";
/// See [`OBSERVABILITY_NAMESPACE`].
const LOGGING_CONFIG_MAP: &str = "aws-logging";

/// The image every pod here runs: a reference no registry this emulator holds answers for, so
/// nothing is decided about the pull and what is under test is the phase the pod reached and
/// where its output went.
const IMAGE: &str = "registry.example.com/probe:1";

/// The ONE destination the router's configuration names, which the account creates itself
/// before any pod runs — so the only thing that can stand between a pod's output and this
/// group is the Pod execution role's own grant.
const GROUP: &str = "/fargate/pod-execution-role-differential";
/// The stream prefix that output configures, as the Fargate logging documentation's own
/// example spells it.
const STREAM_PREFIX: &str = "from-fluent-bit-";

/// The Pod execution role every pod of the table runs under: ONE role, whose documents change
/// between the two legs.
const ROLE: &str = "eksFargateDifferentialRole";

/// The AWS-managed policy AWS publishes for a Fargate Pod execution role, which that role
/// carries throughout — and which grants the Amazon ECR pull and no CloudWatch Logs call, so
/// it is not what lets the log router write.
const POD_EXECUTION_POLICY: &str = "arn:aws:iam::aws:policy/AmazonEKSFargatePodExecutionRolePolicy";

/// The actions the log router performs under that role, as IAM publishes them for CloudWatch
/// Logs — the grant AWS documents an operator adds to the role for a Fargate pod's logging.
const ROUTER_ACTIONS: [&str; 4] = [
    "logs:CreateLogGroup",
    "logs:CreateLogStream",
    "logs:DescribeLogStreams",
    "logs:PutLogEvents",
];

/// The phases a started pod reports, as Kubernetes words them.
const PHASE_PENDING: &str = "Pending";
/// See [`PHASE_PENDING`].
const PHASE_RUNNING: &str = "Running";
/// See [`PHASE_PENDING`].
const PHASE_SUCCEEDED: &str = "Succeeded";

/// Which leg of the differential a pod belongs to, which is also what its name and its
/// markers carry.
const DENIED: &str = "denied";
/// See [`DENIED`].
const GRANTED: &str = "granted";

/// One answer from a cluster's own Kubernetes API.
#[derive(Debug)]
struct ApiAnswer {
    status: u16,
    body: Value,
}

/// One row: a pod shape, the policy it is admitted under, what its containers' programs do
/// beyond writing their line, and the phase it has to reach.
struct Row {
    /// The case name every assertion of the row names.
    case: &'static str,
    /// The pod name stem; each leg's pod is this followed by that leg's name.
    pod: &'static str,
    /// One entry per container of the pod, by name.
    containers: &'static [&'static str],
    /// `spec.restartPolicy`.
    restart_policy: &'static str,
    /// What each container's program does AFTER writing its own line, written as the shell
    /// spells it — empty for one that simply completes.
    then: &'static str,
    /// The `status.phase` the pod has to reach on the capacity the profile provides.
    phase: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "one container that writes its line and completes",
        pod: "echo-pod",
        containers: &["app"],
        restart_policy: "Never",
        then: "",
        phase: PHASE_SUCCEEDED,
    },
    Row {
        case: "two containers of one pod, each writing a line of its own",
        pod: "pair-pod",
        containers: &["app", "sidecar"],
        restart_policy: "Never",
        then: "",
        phase: PHASE_SUCCEEDED,
    },
    Row {
        case: "a container the pod's policy always starts again, so the pod keeps running",
        pod: "restarted-pod",
        containers: &["app"],
        restart_policy: "Always",
        then: "",
        phase: PHASE_RUNNING,
    },
    Row {
        case: "a container that exits in failure under the policy that starts a failure again",
        pod: "failing-pod",
        containers: &["app"],
        restart_policy: "OnFailure",
        then: "; exit 3",
        phase: PHASE_RUNNING,
    },
];

/// The pod of `row` in the leg `leg`.
fn pod_name(row: &Row, leg: &str) -> String {
    format!("{}-{leg}", row.pod)
}

/// The line the container `container` of that pod writes: a term of its own, carrying the leg
/// it belongs to, so one `FilterLogEvents` term selects exactly that container's record.
fn marker(row: &Row, leg: &str, container: &str) -> String {
    format!("{leg}-{}-{container}", row.pod)
}

/// How many containers the whole table declares, which is how many streams one leg's
/// deliveries open.
fn containers_in_the_table() -> usize {
    ROWS.iter().map(|row| row.containers.len()).sum()
}

/// One request to a cluster's own Kubernetes API, over the address that cluster published,
/// carrying the bearer token a kubeconfig's credential plugin builds.
fn k8s(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    what: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> ApiAnswer {
    let authority = endpoint
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("{what}: expected an https endpoint, got {endpoint:?}"))
        .to_string();
    let (_, port) = authority
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("{what}: the endpoint must carry a port, got {authority:?}"));
    let port: u16 = port
        .parse()
        .unwrap_or_else(|error| panic!("{what}: {port:?} must be a port: {error}"));
    let payload = body.map(Value::to_string).unwrap_or_default();
    let path = path.to_string();
    let method = method.to_string();
    let what = what.to_string();
    runtime.block_on(async move {
        let mut stream = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap_or_else(|error| panic!("{what}: the published address must accept: {error}"));
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n\
             {payload}",
            crate::eks_wire::account_kubernetes_bearer_token(),
            payload.len()
        );
        stream
            .write_all(request.as_bytes())
            .await
            .unwrap_or_else(|error| panic!("{what}: the request must be written: {error}"));
        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .await
            .unwrap_or_else(|error| panic!("{what}: the answer must be read: {error}"));
        let text = String::from_utf8_lossy(&raw).to_string();
        let (head, answered) = text
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("{what}: expected an HTTP answer, got {text:?}"));
        let status = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or_else(|| panic!("{what}: expected a status line, got {head:?}"));
        ApiAnswer {
            status,
            body: serde_json::from_str(answered).unwrap_or(Value::Null),
        }
    })
}

/// One CloudWatch Logs call (`awsJson1_1`, `Logs_20140328.<Op>`), with the status it answered
/// — a client's own read of what that service holds.
fn logs(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    operation: &str,
    body: &Value,
) -> Answer {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://logs.{REGION}.amazonaws.com/"))
        .header("host", format!("logs.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/logs/aws4_request, \
                 SignedHeaders=host, Signature=deadbeef"
            ),
        )
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{LOGS_TARGET_PREFIX}.{operation}"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    Answer {
        status,
        error_type: None,
        text,
        body,
    }
}

/// The events of [`GROUP`] that carry the term `term`, as the stream each one is in and the
/// message it holds — the read a client proving a delivery makes: `FilterLogEvents` over the
/// whole group, narrowed by one unstructured filter pattern.
fn filtered(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    term: &str,
) -> Vec<(String, String)> {
    let answered = logs(
        router,
        runtime,
        "FilterLogEvents",
        &json!({ "logGroupName": GROUP, "filterPattern": term }),
    );
    assert_eq!(
        answered.status, 200,
        "FilterLogEvents over {GROUP:?} for {term:?} must be served, got {answered:?}"
    );
    answered.body["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|event| {
            (
                event["logStreamName"].as_str().unwrap_or_default().to_string(),
                event["message"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// [`filtered`] once it reports at least `count` events, or whatever it reports when the
/// deadline passes — a delivery is owed at a stored instant, so the condition is looked at
/// again rather than waited for.
///
/// The pause between looks is awaited ON THE EMULATOR'S OWN RUNTIME, which is what lets the
/// work the cluster's clock owes its pods run while this suite is looking: in this harness
/// that runtime is driven only while a call is in flight.
fn filtered_until(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    term: &str,
    count: usize,
) -> Vec<(String, String)> {
    let mut held = filtered(router, runtime, term);
    for _ in 0..POLLS {
        if held.len() >= count {
            return held;
        }
        runtime.block_on(async { tokio::time::sleep(POLL_INTERVAL).await });
        held = filtered(router, runtime, term);
    }
    held
}

/// The streams [`GROUP`] holds, by name.
fn streams_of(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) -> Vec<String> {
    let answered = logs(
        router,
        runtime,
        "DescribeLogStreams",
        &json!({ "logGroupName": GROUP }),
    );
    assert_eq!(
        answered.status, 200,
        "DescribeLogStreams on {GROUP:?} must be served, got {answered:?}"
    );
    answered.body["logStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
        .collect()
}

/// Poll `read` until `holds` answers true, and answer the last read; panic naming `what` when
/// the deadline passes first.
fn read_until(
    what: &str,
    mut read: impl FnMut() -> Answer,
    holds: impl Fn(&Answer) -> bool,
) -> Answer {
    let mut last = read();
    for _ in 0..POLLS {
        if holds(&last) {
            return last;
        }
        std::thread::sleep(POLL_INTERVAL);
        last = read();
    }
    panic!("expected {what}; the last read answered {last:?}");
}

/// The PRIVATE subnets a Fargate profile may run in: two subnets of a VPC built here, in two
/// Availability Zones, whose only route is the VPC's own — no route to an internet gateway, so
/// EC2 answers that neither is a public subnet.
fn private_subnets(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
) -> Vec<String> {
    let created = ec2(router, runtime, "CreateVpc", &[("CidrBlock", "10.84.0.0/16")]);
    assert_eq!(
        created.status, 200,
        "setup: CreateVpc must succeed, got {created:?}"
    );
    let vpc_id = element(&created.text, "vpcId");
    let mut subnets = Vec::new();
    for (cidr, zone) in [("10.84.1.0/24", "a"), ("10.84.2.0/24", "b")] {
        let zone = format!("{REGION}{zone}");
        let answered = ec2(
            router,
            runtime,
            "CreateSubnet",
            &[
                ("VpcId", vpc_id.as_str()),
                ("CidrBlock", cidr),
                ("AvailabilityZone", zone.as_str()),
            ],
        );
        assert_eq!(
            answered.status, 200,
            "setup: CreateSubnet {cidr} in {zone} must succeed, got {answered:?}"
        );
        subnets.push(element(&answered.text, "subnetId"));
    }
    subnets
}

/// Create the Pod execution role: the trust policy such a role carries — the Fargate Pod
/// plane's own service principal — and the AWS-managed policy AWS publishes for one, which is
/// the role AWS's own Fargate documentation prescribes and which grants no CloudWatch Logs
/// call at all. Answers its ARN.
fn pod_execution_role(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "eks-fargate-pods.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }]
    })
    .to_string();
    let created = iam(
        router,
        runtime,
        "CreateRole",
        &[("RoleName", ROLE), ("AssumeRolePolicyDocument", &trust)],
    );
    assert_eq!(
        created.status, 200,
        "setup: the Pod execution role {ROLE:?} must be created, got {created:?}"
    );
    let attached = iam(
        router,
        runtime,
        "AttachRolePolicy",
        &[("RoleName", ROLE), ("PolicyArn", POD_EXECUTION_POLICY)],
    );
    assert_eq!(
        attached.status, 200,
        "setup: {POD_EXECUTION_POLICY} must attach to {ROLE:?}, got {attached:?}"
    );
    role_arn(ROLE)
}

/// Put the inline policy allowing [`ROUTER_ACTIONS`] on every resource onto that SAME role,
/// which is how an operator grants the calls a log router makes under it.
fn grant_the_router_its_calls(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": ROUTER_ACTIONS, "Resource": "*" }],
    })
    .to_string();
    let put = iam(
        router,
        runtime,
        "PutRolePolicy",
        &[
            ("RoleName", ROLE),
            ("PolicyName", "podExecutionLogsGrant"),
            ("PolicyDocument", &document),
        ],
    );
    assert_eq!(
        put.status, 200,
        "the inline policy of {ROLE:?} must be stored, got {put:?}"
    );
}

/// Create the cluster whose only capacity is one Fargate profile selecting [`NAMESPACE`] in
/// `subnets` and running under `role`, wait for both to be reported ACTIVE, and answer the
/// address the cluster published.
fn cluster_with_fargate_capacity(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    role: &str,
    subnets: &[String],
) -> String {
    let created = eks(
        router,
        runtime,
        "POST",
        "/clusters",
        Some(cluster_body(CLUSTER, subnets)),
    );
    assert_eq!(
        created.status, 200,
        "setup: the cluster must be created, got {created:?} ({})",
        created.message()
    );
    let active = read_until(
        "the cluster to reach ACTIVE with its API server address published",
        || eks(router, runtime, "GET", &format!("/clusters/{CLUSTER}"), None),
        |answer| {
            answer.body["cluster"]["status"] == json!("ACTIVE")
                && answer.body["cluster"]["endpoint"].is_string()
        },
    );
    let endpoint = active.body["cluster"]["endpoint"]
        .as_str()
        .expect("the published API server address")
        .to_string();
    let profile = eks(
        router,
        runtime,
        "POST",
        &format!("/clusters/{CLUSTER}/fargate-profiles"),
        Some(json!({
            "fargateProfileName": PROFILE,
            "podExecutionRoleArn": role,
            "subnets": subnets,
            "selectors": [{ "namespace": NAMESPACE }],
        })),
    );
    // The subnets are private ones, which is what a Fargate profile requires, so the profile
    // is accepted over the network EC2 holds.
    assert_eq!(
        profile.status, 200,
        "setup: the Fargate profile must be created in the private subnets, got {profile:?} ({})",
        profile.message()
    );
    read_until(
        "the Fargate profile to reach ACTIVE",
        || {
            eks(
                router,
                runtime,
                "GET",
                &format!("/clusters/{CLUSTER}/fargate-profiles/{PROFILE}"),
                None,
            )
        },
        |answer| answer.body["fargateProfile"]["status"] == json!("ACTIVE"),
    );
    endpoint
}

/// The router's configuration: ONE CloudWatch Logs output, taking every container's records,
/// into [`GROUP`] under [`STREAM_PREFIX`] — the shape the Amazon EKS Fargate logging
/// documentation's own example states.
fn output_conf() -> String {
    format!(
        "[OUTPUT]\n\
         \x20   Name cloudwatch_logs\n\
         \x20   Match kube.*\n\
         \x20   region {REGION}\n\
         \x20   log_group_name {GROUP}\n\
         \x20   log_stream_prefix {STREAM_PREFIX}\n\
         \x20   auto_create_group true\n"
    )
}

/// Create the `aws-observability` namespace of the cluster at `endpoint` and store
/// [`output_conf`] as the `output.conf` of its `aws-logging` ConfigMap — the configuration
/// surface Amazon EKS publishes for the Fargate log router.
fn configure_the_router(runtime: &tokio::runtime::Runtime, endpoint: &str) {
    let what = "the router's configuration";
    let namespace = k8s(
        runtime,
        endpoint,
        what,
        "POST",
        "/api/v1/namespaces",
        Some(&json!({
            "apiVersion": "v1",
            "kind": "Namespace",
            "metadata": { "name": OBSERVABILITY_NAMESPACE },
        })),
    );
    assert_eq!(
        namespace.status, 201,
        "{what}: the {OBSERVABILITY_NAMESPACE} namespace must be created, got {namespace:?}"
    );
    let configured = k8s(
        runtime,
        endpoint,
        what,
        "POST",
        &format!("/api/v1/namespaces/{OBSERVABILITY_NAMESPACE}/configmaps"),
        Some(&json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": { "name": LOGGING_CONFIG_MAP },
            "data": { "output.conf": output_conf() },
        })),
    );
    assert_eq!(
        configured.status, 201,
        "{what}: the {LOGGING_CONFIG_MAP} ConfigMap must be created, got {configured:?}"
    );
}

/// Create the pod of `row` for the leg `leg` — one container per entry of its table, each
/// writing its own line and then doing what the row states — and poll it until it reports the
/// phase the row states.
///
/// Answers that phase. Waited for in BOTH legs: a delivery that has not been attempted yet is
/// not one that was withheld, and the phase is the first thing the rule states. The phase a
/// pod settles at is the one its containers' exit statuses and its own `restartPolicy` decide,
/// which a pod whose containers are still running reaches later than the `Running` it reports
/// meanwhile — so the condition is that phase rather than merely having left `Pending`.
fn pod_that_wrote(
    runtime: &tokio::runtime::Runtime,
    endpoint: &str,
    row: &Row,
    leg: &str,
) -> String {
    let pod = pod_name(row, leg);
    let case = format!("{} / {leg}", row.case);
    let declared: Vec<Value> = row
        .containers
        .iter()
        .map(|container| {
            json!({
                "name": container,
                "image": IMAGE,
                "command": [
                    "sh",
                    "-c",
                    format!("echo {}{}", marker(row, leg, container), row.then),
                ],
            })
        })
        .collect();
    let created = k8s(
        runtime,
        endpoint,
        &case,
        "POST",
        &format!("/api/v1/namespaces/{NAMESPACE}/pods"),
        Some(&json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "name": pod },
            "spec": { "restartPolicy": row.restart_policy, "containers": declared },
        })),
    );
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected HTTP 201 from the pod create, got {created:?}"
    );
    // The capacity has not taken it yet, so it is the pod a client that reads straight after
    // creating one sees: nothing of it has been started.
    assert_eq!(
        created.body["status"]["phase"],
        json!(PHASE_PENDING),
        "case {case:?}: a pod the capacity has not taken yet reports {PHASE_PENDING}, got \
         {created:?}"
    );
    let mut last = String::new();
    for _ in 0..POLLS {
        let read = k8s(
            runtime,
            endpoint,
            &case,
            "GET",
            &format!("/api/v1/namespaces/{NAMESPACE}/pods/{pod}"),
            None,
        );
        last = read.body["status"]["phase"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if last == row.phase {
            return last;
        }
        runtime.block_on(async { tokio::time::sleep(POLL_INTERVAL).await });
    }
    panic!(
        "case {case:?}: the pod {pod:?} never reached the phase {}; it last reported {last:?}",
        row.phase
    );
}

#[test]
fn a_fargate_pods_log_delivery_follows_the_grant_in_force_on_its_pod_execution_role() {
    std::thread::Builder::new()
        .name("eks-fargate-logging-differential".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            let subnets = private_subnets(&router, &runtime);
            let role = pod_execution_role(&router, &runtime);
            let endpoint = cluster_with_fargate_capacity(&router, &runtime, &role, &subnets);
            // The destination the account provisions itself, before any pod runs — the group
            // the router is configured to deliver into.
            let group = logs(
                &router,
                &runtime,
                "CreateLogGroup",
                &json!({ "logGroupName": GROUP }),
            );
            assert_eq!(
                group.status, 200,
                "setup: the account's own log group {GROUP:?} must be created, got {group:?}"
            );
            configure_the_router(&runtime, &endpoint);

            // THE DENIED HALF: every row's pod runs while the role carries only the published
            // policy. Each one reaches the phase its containers and its policy decide — the
            // pod ran, whatever became of its output.
            for row in ROWS {
                let case = format!("{} / {DENIED}", row.case);
                let phase = pod_that_wrote(&runtime, &endpoint, row, DENIED);
                assert_eq!(
                    phase, row.phase,
                    "case {case:?}: expected the phase {}, got {phase:?}",
                    row.phase
                );
                assert!(
                    [PHASE_RUNNING, PHASE_SUCCEEDED].contains(&phase.as_str()),
                    "case {case:?}: a pod the profile's capacity started reports \
                     {PHASE_RUNNING} or {PHASE_SUCCEEDED}, got {phase:?}"
                );
            }
            // RULE, the denied half: nothing any of those pods wrote reached the group — no
            // stream was opened in it and no event in it carries any of their lines.
            let withheld = streams_of(&router, &runtime);
            assert!(
                withheld.is_empty(),
                "a Pod execution role no document grants the router's calls to opens no \
                 stream in {GROUP:?}, got {withheld:?}"
            );
            for row in ROWS {
                for container in row.containers {
                    let term = marker(row, DENIED, container);
                    let found = filtered(&router, &runtime, &term);
                    assert!(
                        found.is_empty(),
                        "case {:?}: the line {term:?} must not be delivered to {GROUP:?} while \
                         the Pod execution role has no logs:CreateLogStream/PutLogEvents \
                         permission, got {found:?}",
                        row.case
                    );
                }
            }

            // THE GRANT, on that SAME role: nothing is recreated — not the role, not the
            // cluster, not the profile and not the group.
            grant_the_router_its_calls(&router, &runtime);

            // RULE, the granted half: the next pod the same profile admits has every line its
            // containers wrote delivered into that group, each in a stream named from the
            // configured prefix and the record's own tag.
            for row in ROWS {
                let case = format!("{} / {GRANTED}", row.case);
                let phase = pod_that_wrote(&runtime, &endpoint, row, GRANTED);
                assert_eq!(
                    phase, row.phase,
                    "case {case:?}: expected the phase {}, got {phase:?}",
                    row.phase
                );
                for container in row.containers {
                    let term = marker(row, GRANTED, container);
                    let delivered = filtered_until(&router, &runtime, &term, 1);
                    assert_eq!(
                        delivered.len(),
                        1,
                        "case {case:?}: the line {term:?} must appear in {GROUP:?} once the \
                         Pod execution role is granted the router's calls, got {delivered:?}"
                    );
                    let (stream, message) = &delivered[0];
                    assert_eq!(
                        message, &term,
                        "case {case:?}: the delivered event carries the line the container \
                         wrote, got {delivered:?}"
                    );
                    let expected_tag = format!(
                        "{}_{NAMESPACE}_{container}-",
                        pod_name(row, GRANTED)
                    );
                    assert!(
                        stream.starts_with(STREAM_PREFIX) && stream.contains(&expected_tag),
                        "case {case:?}: expected a stream named from {STREAM_PREFIX:?} and the \
                         tag of {expected_tag:?}, got {stream:?}"
                    );
                }
            }

            // The grant is not RETROACTIVE: the pods that ran under the ungranted role are
            // still delivered nowhere, so the group holds one stream per container of the
            // granted leg and nothing of the denied one.
            for row in ROWS {
                for container in row.containers {
                    let term = marker(row, DENIED, container);
                    let found = filtered(&router, &runtime, &term);
                    assert!(
                        found.is_empty(),
                        "case {:?}: granting the role later delivers nothing of the pod that \
                         ran before it, got {found:?} for {term:?}",
                        row.case
                    );
                }
            }
            let held = streams_of(&router, &runtime);
            assert_eq!(
                held.len(),
                containers_in_the_table(),
                "{GROUP:?} holds one stream per container that delivered, got {held:?}"
            );
        })
        .expect("the suite's own thread")
        .join()
        .expect("the suite's own thread must not panic");
}
