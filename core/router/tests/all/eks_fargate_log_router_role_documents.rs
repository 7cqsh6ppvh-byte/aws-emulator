// SPDX-License-Identifier: CC0-1.0

//! What a pod on AWS FARGATE capacity REPORTS once its containers were started, and which
//! documents in force on the profile's POD EXECUTION ROLE let the log router beside it
//! deliver what those containers wrote.
//!
//! The RULE under test: **a pod a Fargate profile selects is placed on the capacity that
//! profile provides and its containers are created and started there, so the pod leaves the
//! phase a pod nothing has started is in and reports `Running` while a container of it is
//! running — each `status.containerStatuses[].state` carrying `running` with a `startedAt`,
//! and `Ready`/`ContainersReady` True — whatever becomes of its output. The log router of
//! that capacity delivers the lines those containers wrote to the destination the cluster's
//! `aws-logging` ConfigMap names, AS THE POD EXECUTION ROLE of the profile that selected the
//! pod ("the Amazon Resource Name (ARN) of the Pod execution role to use for any Pod that
//! matches the selectors in the Fargate profile", `FargateProfile$podExecutionRoleArn`) — so
//! each CloudWatch Logs call the router makes is decided over the documents IN FORCE on that
//! role, however they came to be in force and whichever resource they name, and a delivery
//! no document permits leaves no group, no stream and no event behind.**
//!
//! The rows differ along what the rule generalises over: HOW a grant is in force on the role
//! (an inline policy of the role, a customer-managed policy attached to it), WHICH resource
//! that grant names (every resource, the destination log group itself, another log group),
//! and whether a document DENIES one of the router's calls outright. Every row has a Pod
//! execution role of its own, and every one of those roles carries the AWS-managed policy AWS
//! publishes for such a role — which grants the Amazon ECR pull and no CloudWatch Logs call —
//! so what differs between two rows is only the document beside it.
//!
//! ONE cluster carries the whole table: a Fargate profile per row, each selecting a namespace
//! of its own and running under that row's role, and one `aws-logging` ConfigMap whose
//! `[OUTPUT]` sections name one destination per row, each taking the records of the pods of
//! that row's namespace. A row's destination can therefore only have been delivered to under
//! that row's own role, which is what makes the table a differential rather than five
//! unrelated runs.
//!
//! Three crates have to agree for it to hold — Amazon EKS serves the Kubernetes API, places
//! each pod on its profile's capacity and runs its containers, CloudWatch Logs holds the
//! groups, the streams and the events, and IAM holds the documents in force on each Pod
//! execution role — so the suite lives here rather than in any one of them.
//!
//! Every wait is for a CONDITION, looked at again until it holds or a generous deadline
//! passes; nothing here measures elapsed time. Each pod's program writes its two lines and
//! then states a time it takes, so every pod of the table is still running while this suite
//! reads it back.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::eks_wire::{cluster_body, ec2, eks, iam, role_arn, Answer, REGION};
use crate::query_wire::{element, elements};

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

/// The cluster whose capacity is the table's Fargate profiles.
const CLUSTER: &str = "fargate-router-documents";

/// The namespace Amazon EKS reads the Fargate log router's configuration from.
const OBSERVABILITY_NAMESPACE: &str = "aws-observability";
/// The name of the ConfigMap in it that carries that configuration.
const LOGGING_CONFIG_MAP: &str = "aws-logging";

/// The image every pod here runs: a reference no registry this emulator holds answers for, so
/// nothing is decided about the pull and what is under test is what the pod reported and where
/// its output went.
const IMAGE: &str = "registry.example.com/probe:1";

/// The one container every pod of the table declares.
const CONTAINER: &str = "app";

/// The stream prefix every output of the table configures, as the Fargate logging
/// documentation's own example spells it.
const STREAM_PREFIX: &str = "from-fluent-bit-";

/// The actions the log router performs under the Pod execution role, as IAM publishes them for
/// CloudWatch Logs — the grant AWS documents an operator adds to that role for a Fargate pod's
/// logging.
const ROUTER_ACTIONS: [&str; 4] = [
    "logs:CreateLogGroup",
    "logs:CreateLogStream",
    "logs:DescribeLogStreams",
    "logs:PutLogEvents",
];

/// The one action a row DENIES outright, which is the last call of the router's own order.
const PUT_ACTION: &str = "logs:PutLogEvents";

/// The AWS-managed policy AWS publishes for a Fargate Pod execution role, which every role of
/// the table carries — and which grants the Amazon ECR pull and nothing else, so it is not
/// what lets the log router write.
const POD_EXECUTION_POLICY: &str = "arn:aws:iam::aws:policy/AmazonEKSFargatePodExecutionRolePolicy";

/// The log group a row's grant names INSTEAD of that row's own destination: a group of the
/// account that no output of this configuration delivers to, so nothing may appear in it
/// either.
const ELSEWHERE_GROUP: &str = "/fargate/elsewhere";

/// How the grant for the router's calls is in force on one row's Pod execution role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grant {
    /// An INLINE policy of the role, allowing the router's calls on every resource.
    InlineOnEverything,
    /// A customer-managed policy created in the account and ATTACHED to the role, allowing
    /// them on every resource.
    AttachedOnEverything,
    /// An inline policy allowing them only on the row's OWN destination group, in the two ARN
    /// forms one log group is named by.
    InlineOnTheDestination,
    /// An inline policy allowing them only on [`ELSEWHERE_GROUP`].
    InlineOnAnotherGroup,
    /// An inline policy allowing them on every resource, beside a second one that DENIES the
    /// put.
    InlineWithThePutDenied,
}

/// One row: a Pod execution role carrying one kind of document, a Fargate profile running
/// under it, the namespace that profile selects, the destination the ConfigMap names for that
/// namespace's pods, and whether the delivery is expected.
#[derive(Debug, Clone, Copy)]
struct Row {
    /// The case name every assertion of the row names.
    case: &'static str,
    /// The namespace this row's profile selects, which is also its profile's name.
    namespace: &'static str,
    /// The IAM role name of this row's Pod execution role.
    role: &'static str,
    /// The log group this row's `[OUTPUT]` section names.
    group: &'static str,
    /// The text this row's container writes, which tells its events from another row's.
    marker: &'static str,
    /// The documents in force on its role.
    grant: Grant,
    /// Whether the router's delivery is expected to have been made.
    delivered: bool,
}

/// The table: five Pod execution roles on one cluster, differing only in the document beside
/// the AWS-managed policy every one of them carries.
const ROWS: [Row; 5] = [
    Row {
        case: "an inline grant on every resource",
        namespace: "fargate-inline",
        role: "eksFargateInlineGrantRole",
        group: "/fargate/inline",
        marker: "inline-marker",
        grant: Grant::InlineOnEverything,
        delivered: true,
    },
    Row {
        case: "a customer-managed policy attached to the role",
        namespace: "fargate-attached",
        role: "eksFargateAttachedGrantRole",
        group: "/fargate/attached",
        marker: "attached-marker",
        grant: Grant::AttachedOnEverything,
        delivered: true,
    },
    Row {
        case: "an inline grant naming the destination group",
        namespace: "fargate-scoped",
        role: "eksFargateScopedGrantRole",
        group: "/fargate/scoped",
        marker: "scoped-marker",
        grant: Grant::InlineOnTheDestination,
        delivered: true,
    },
    Row {
        case: "an inline grant naming another group",
        namespace: "fargate-elsewhere",
        role: "eksFargateElsewhereGrantRole",
        group: "/fargate/not-named",
        marker: "elsewhere-marker",
        grant: Grant::InlineOnAnotherGroup,
        delivered: false,
    },
    Row {
        case: "an inline grant whose put is denied",
        namespace: "fargate-denied",
        role: "eksFargateDeniedPutRole",
        group: "/fargate/denied",
        marker: "denied-marker",
        grant: Grant::InlineWithThePutDenied,
        delivered: false,
    },
];

impl Row {
    /// The pod this row creates in its own namespace.
    fn pod(&self) -> String {
        format!("{}-logger", self.namespace)
    }

    /// The lines this row's container writes, in the order it writes them.
    fn lines(&self) -> Vec<String> {
        vec![
            format!("{}-first", self.marker),
            format!("{}-second", self.marker),
        ]
    }
}

/// One answer from the cluster's published Kubernetes API address.
#[derive(Debug)]
struct ApiAnswer {
    status: u16,
    body: Value,
}

/// One request to that address, the way a kubeconfig-built client makes it: one HTTP/1.1
/// exchange on the port the cluster published, presenting the ACCOUNT's own credential — the
/// principal that created the cluster.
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

/// Whether CloudWatch Logs holds the group `group`, as a client finds out: `DescribeLogGroups`
/// narrowed to that name.
fn holds_group(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, group: &str) -> bool {
    let answered = logs(
        router,
        runtime,
        "DescribeLogGroups",
        &json!({ "logGroupNamePrefix": group }),
    );
    assert_eq!(
        answered.status, 200,
        "DescribeLogGroups must be served, got {answered:?}"
    );
    answered.body["logGroups"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .any(|held| held["logGroupName"] == json!(group))
}

/// The streams `group` holds, by name — empty for a group CloudWatch Logs does not hold at
/// all, which is a destination nothing was delivered to.
fn streams_of(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    group: &str,
) -> Vec<String> {
    if !holds_group(router, runtime, group) {
        return Vec::new();
    }
    let answered = logs(
        router,
        runtime,
        "DescribeLogStreams",
        &json!({ "logGroupName": group }),
    );
    assert_eq!(
        answered.status, 200,
        "DescribeLogStreams on {group:?} must be served, got {answered:?}"
    );
    answered.body["logStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_string))
        .collect()
}

/// The messages one stream of `group` holds, in the order that service reports them.
fn events_of(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    group: &str,
    stream: &str,
) -> Vec<String> {
    let answered = logs(
        router,
        runtime,
        "GetLogEvents",
        &json!({ "logGroupName": group, "logStreamName": stream }),
    );
    assert_eq!(
        answered.status, 200,
        "GetLogEvents on {group:?}/{stream:?} must be served, got {answered:?}"
    );
    answered.body["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .collect()
}

/// The streams of `group` once at least one of them is there, or whatever is there when the
/// deadline passes — the delivery is owed at a stored instant, so the condition is looked at
/// again rather than waited for.
///
/// The pause between looks is awaited ON THE EMULATOR'S OWN RUNTIME, which is what lets the
/// work the cluster's clock owes its pods run while this suite is looking: in this harness
/// that runtime is driven only while a call is in flight.
fn streams_until_one(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    group: &str,
) -> Vec<String> {
    let mut held = streams_of(router, runtime, group);
    for _ in 0..POLLS {
        if !held.is_empty() {
            return held;
        }
        runtime.block_on(async { tokio::time::sleep(POLL_INTERVAL).await });
        held = streams_of(router, runtime, group);
    }
    held
}

/// The messages one stream of `group` holds once at least `count` of them are there, or
/// whatever it holds when the deadline passes — a stream the router has just opened is one it
/// has not finished putting into yet.
fn events_until(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    group: &str,
    stream: &str,
    count: usize,
) -> Vec<String> {
    let mut held = events_of(router, runtime, group, stream);
    for _ in 0..POLLS {
        if held.len() >= count {
            return held;
        }
        runtime.block_on(async { tokio::time::sleep(POLL_INTERVAL).await });
        held = events_of(router, runtime, group, stream);
    }
    held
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

/// The account's own default subnets, read from EC2 rather than invented.
fn default_subnets(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) -> Vec<String> {
    let defaults = ec2(
        router,
        runtime,
        "DescribeSubnets",
        &[
            ("Filter.1.Name", "default-for-az"),
            ("Filter.1.Value.1", "true"),
        ],
    );
    assert_eq!(
        defaults.status, 200,
        "setup: DescribeSubnets must succeed, got {defaults:?}"
    );
    let available = elements(&defaults.text, "subnetId");
    assert!(
        available.len() >= 2,
        "setup: the account must have default subnets, got {available:?}"
    );
    vec![available[0].clone(), available[1].clone()]
}

/// The two ARN forms one log group is named by: the bare one `CreateLogGroup` addresses and
/// the one ending in the `:*` that covers the streams under it — the pair a grant written
/// against a log group names it with.
fn group_arns(group: &str) -> Vec<String> {
    let bare = format!(
        "arn:aws:logs:{REGION}:{}:log-group:{group}",
        engine::emulator_account_id()
    );
    vec![format!("{bare}:*"), bare]
}

/// The policy document one row's grant is written as.
fn grant_document(row: &Row) -> Value {
    let allowed_everywhere = json!({
        "Effect": "Allow",
        "Action": ROUTER_ACTIONS,
        "Resource": "*",
    });
    let statements = match row.grant {
        Grant::InlineOnEverything | Grant::AttachedOnEverything => vec![allowed_everywhere],
        Grant::InlineOnTheDestination => vec![json!({
            "Effect": "Allow",
            "Action": ROUTER_ACTIONS,
            "Resource": group_arns(row.group),
        })],
        Grant::InlineOnAnotherGroup => vec![json!({
            "Effect": "Allow",
            "Action": ROUTER_ACTIONS,
            "Resource": group_arns(ELSEWHERE_GROUP),
        })],
        Grant::InlineWithThePutDenied => vec![
            allowed_everywhere,
            json!({
                "Effect": "Deny",
                "Action": PUT_ACTION,
                "Resource": "*",
            }),
        ],
    };
    json!({ "Version": "2012-10-17", "Statement": statements })
}

/// Create the Pod execution role of `row`: the trust policy such a role carries — the Fargate
/// Pod plane's own service principal — the AWS-managed policy AWS publishes for one, and the
/// row's own document, in force the way that row states. Answers the role's ARN.
fn pod_execution_role(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    row: &Row,
) -> String {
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
        &[
            ("RoleName", row.role),
            ("AssumeRolePolicyDocument", &trust),
        ],
    );
    assert_eq!(
        created.status, 200,
        "setup: the Pod execution role of case {:?} must be created, got {created:?}",
        row.case
    );
    let attached = iam(
        router,
        runtime,
        "AttachRolePolicy",
        &[("RoleName", row.role), ("PolicyArn", POD_EXECUTION_POLICY)],
    );
    assert_eq!(
        attached.status, 200,
        "setup: {POD_EXECUTION_POLICY} must attach to the role of case {:?}, got {attached:?}",
        row.case
    );
    let document = grant_document(row).to_string();
    if row.grant == Grant::AttachedOnEverything {
        // The grant reaches the role as a policy of the ACCOUNT, attached to it — the other
        // half of how a document comes to be in force on a principal.
        let policy = iam(
            router,
            runtime,
            "CreatePolicy",
            &[
                ("PolicyName", "fargateRouterDelivery"),
                ("PolicyDocument", &document),
            ],
        );
        assert_eq!(
            policy.status, 200,
            "setup: the customer-managed policy of case {:?} must be created, got {policy:?}",
            row.case
        );
        let arn = element(&policy.text, "Arn");
        let attached = iam(
            router,
            runtime,
            "AttachRolePolicy",
            &[("RoleName", row.role), ("PolicyArn", &arn)],
        );
        assert_eq!(
            attached.status, 200,
            "setup: {arn} must attach to the role of case {:?}, got {attached:?}",
            row.case
        );
    } else {
        let put = iam(
            router,
            runtime,
            "PutRolePolicy",
            &[
                ("RoleName", row.role),
                ("PolicyName", "fargateRouterDelivery"),
                ("PolicyDocument", &document),
            ],
        );
        assert_eq!(
            put.status, 200,
            "setup: the inline policy of case {:?} must be stored, got {put:?}",
            row.case
        );
    }
    role_arn(row.role)
}

/// Create the cluster the whole table runs on, wait for it to publish its API server address,
/// and answer that address.
fn published_cluster(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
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
    active.body["cluster"]["endpoint"]
        .as_str()
        .expect("the published API server address")
        .to_string()
}

/// Create the Fargate profile of `row` — selecting that row's namespace and running under that
/// row's Pod execution role — and wait for it to be reported ready.
fn active_profile(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    row: &Row,
    role: &str,
) {
    let created = eks(
        router,
        runtime,
        "POST",
        &format!("/clusters/{CLUSTER}/fargate-profiles"),
        Some(json!({
            "fargateProfileName": row.namespace,
            "podExecutionRoleArn": role,
            "selectors": [{ "namespace": row.namespace }],
        })),
    );
    assert_eq!(
        created.status, 200,
        "setup: the Fargate profile of case {:?} must be created, got {created:?} ({})",
        row.case,
        created.message()
    );
    read_until(
        "the Fargate profile to reach ACTIVE",
        || {
            eks(
                router,
                runtime,
                "GET",
                &format!(
                    "/clusters/{CLUSTER}/fargate-profiles/{}",
                    row.namespace
                ),
                None,
            )
        },
        |answer| answer.body["fargateProfile"]["status"] == json!("ACTIVE"),
    );
}

/// Create the namespace `namespace` through the cluster's own Kubernetes API.
fn create_namespace(runtime: &tokio::runtime::Runtime, endpoint: &str, namespace: &str) {
    let created = k8s(
        runtime,
        endpoint,
        "setup",
        "POST",
        "/api/v1/namespaces",
        Some(&json!({
            "apiVersion": "v1",
            "kind": "Namespace",
            "metadata": { "name": namespace },
        })),
    );
    assert_eq!(
        created.status, 201,
        "setup: the namespace {namespace:?} must be created, got {created:?}"
    );
}

/// The router configuration of this cluster: one `[OUTPUT]` section per row, each taking the
/// records of the containers of that row's namespace — the tag a container's records carry
/// names the pod, its namespace and the container — and naming that row's destination.
fn output_conf() -> String {
    let mut written = String::from("# the log router of the cluster under test\n");
    for row in ROWS {
        written.push_str(&format!(
            "[OUTPUT]\n\
             \x20   Name cloudwatch_logs\n\
             \x20   Match kube.*_{namespace}_*\n\
             \x20   region {REGION}\n\
             \x20   log_group_name {group}\n\
             \x20   log_stream_prefix {STREAM_PREFIX}\n\
             \x20   auto_create_group true\n\
             \n",
            namespace = row.namespace,
            group = row.group,
        ));
    }
    written
}

/// Store [`output_conf`] as the `output.conf` of the `aws-logging` ConfigMap of the
/// `aws-observability` namespace — the configuration surface Amazon EKS publishes for the
/// Fargate log router.
fn configure_router(runtime: &tokio::runtime::Runtime, endpoint: &str) {
    create_namespace(runtime, endpoint, OBSERVABILITY_NAMESPACE);
    let configured = k8s(
        runtime,
        endpoint,
        "setup",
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
        "setup: the {LOGGING_CONFIG_MAP} ConfigMap must be created, got {configured:?}"
    );
}

/// Create the pod of `row` in that row's namespace: one container writing the row's two lines
/// and then stating a time it takes, so the pod is still running when this suite reads it.
fn create_pod(runtime: &tokio::runtime::Runtime, endpoint: &str, row: &Row) {
    let lines = row.lines();
    let program = format!(
        "echo {first}; echo {second}; sleep 120",
        first = lines[0],
        second = lines[1],
    );
    let created = k8s(
        runtime,
        endpoint,
        row.case,
        "POST",
        &format!("/api/v1/namespaces/{}/pods", row.namespace),
        Some(&json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": { "name": row.pod() },
            "spec": {
                "restartPolicy": "Never",
                "containers": [{
                    "name": CONTAINER,
                    "image": IMAGE,
                    "command": ["sh", "-c", program],
                }],
            },
        })),
    );
    assert_eq!(
        created.status, 201,
        "case {:?}: the pod must be created, got {created:?}",
        row.case
    );
    assert!(
        created.body["spec"]["nodeName"].is_string(),
        "case {:?}: the pod must be placed on the profile's Fargate capacity, got {created:?}",
        row.case
    );
}

/// The `status` of the pod of `row`, read again until it reports a phase a pod whose
/// containers were started reports.
fn started_pod_status(runtime: &tokio::runtime::Runtime, endpoint: &str, row: &Row) -> Value {
    let path = format!("/api/v1/namespaces/{}/pods/{}", row.namespace, row.pod());
    for _ in 0..POLLS {
        let read = k8s(runtime, endpoint, row.case, "GET", &path, None);
        assert_eq!(
            read.status, 200,
            "case {:?}: the pod must be served, got {read:?}",
            row.case
        );
        if read.body["status"]["phase"] != json!("Pending") {
            return read.body["status"].clone();
        }
        runtime.block_on(async { tokio::time::sleep(POLL_INTERVAL).await });
    }
    panic!(
        "case {:?}: the pod never left the phase a pod nothing has started is in",
        row.case
    );
}

/// The condition `kind` of a pod's `status`, as the pod reports it.
fn condition(status: &Value, kind: &str) -> Value {
    status["conditions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|held| held["type"] == json!(kind))
        .unwrap_or(Value::Null)
}

/// The stream of `streams` carrying the records of this row's container: the prefix the output
/// configured, followed by the tag the router gives that container's records — which names the
/// pod, its namespace and the container.
fn stream_of_container(streams: &[String], row: &Row) -> Option<String> {
    let within = format!("{}_{}_{CONTAINER}-", row.pod(), row.namespace);
    streams
        .iter()
        .find(|stream| stream.starts_with(STREAM_PREFIX) && stream.contains(&within))
        .cloned()
}

#[test]
fn a_fargate_pods_delivery_is_decided_over_the_documents_on_its_pod_execution_role() {
    std::thread::Builder::new()
        .name("eks-fargate-router-documents".to_string())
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

            let subnets = default_subnets(&router, &runtime);
            let endpoint = published_cluster(&router, &runtime, &subnets);
            for row in ROWS {
                let role = pod_execution_role(&router, &runtime, &row);
                active_profile(&router, &runtime, &row, &role);
                create_namespace(&runtime, &endpoint, row.namespace);
            }
            configure_router(&runtime, &endpoint);
            for row in ROWS {
                create_pod(&runtime, &endpoint, &row);
            }

            // RULE, first half: every pod of the table was placed and its container started,
            // whatever became of its output — so each one reports the phase a pod with a
            // running container is in, that container's own `running` state, and the two
            // readiness conditions a pod every container of which is ready reports.
            for row in ROWS {
                let status = started_pod_status(&runtime, &endpoint, &row);
                let case = row.case;
                assert_eq!(
                    status["phase"],
                    json!("Running"),
                    "case {case:?}: expected the phase a pod whose containers are running \
                     reports, got {status:?}"
                );
                let container = status["containerStatuses"][0].clone();
                assert!(
                    container["state"]["running"]["startedAt"].is_string(),
                    "case {case:?}: expected the container to report running with the instant \
                     it was started, got {container:?}"
                );
                assert_eq!(
                    (
                        container["ready"].clone(),
                        container["started"].clone(),
                    ),
                    (json!(true), json!(true)),
                    "case {case:?}: expected the running container to report ready and \
                     started, got {container:?}"
                );
                for kind in ["ContainersReady", "Ready"] {
                    let held = condition(&status, kind);
                    assert_eq!(
                        held["status"],
                        json!("True"),
                        "case {case:?}: expected {kind} to be True for a pod whose containers \
                         are running, got {held:?}"
                    );
                }
            }

            // RULE, second half: a row whose Pod execution role carries a document permitting
            // the router's calls on the destination it was configured with holds the pod's
            // output — one stream per container that wrote, carrying its lines in order.
            for row in ROWS.iter().filter(|row| row.delivered) {
                let case = row.case;
                let streams = streams_until_one(&router, &runtime, row.group);
                let stream = stream_of_container(&streams, row).unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected a stream named from the configured prefix and \
                         the container's own tag in {:?}, got {streams:?}",
                        row.group
                    )
                });
                let held = events_until(&router, &runtime, row.group, &stream, row.lines().len());
                assert_eq!(
                    held,
                    row.lines(),
                    "case {case:?}: expected every line the container wrote as one event of \
                     its own stream, in order, got {held:?}"
                );
                assert_eq!(
                    streams.len(),
                    1,
                    "case {case:?}: expected the one stream of the one container that wrote, \
                     got {streams:?}"
                );
            }

            // And a row whose role carries no document permitting them has no destination at
            // all: the whole delivery is decided before any part of it is performed, so
            // neither the group, nor a stream in it, nor an event was left behind — and the
            // group a scoped grant named instead was not delivered to either.
            //
            // These rows assert an ABSENCE, so they come LAST on purpose, after two barriers
            // each row has already passed: its own pod reported its container running above,
            // which the cluster records only once that container's run — and the delivery
            // that follows it — was settled, and the granted rows' own events have since been
            // read back, so the router has demonstrably decided deliveries made after these.
            // Keep them here: moved before either barrier they would pass against a router
            // that had not run yet.
            for row in ROWS.iter().filter(|row| !row.delivered) {
                let case = row.case;
                assert!(
                    !holds_group(&router, &runtime, row.group),
                    "case {case:?}: expected no group {:?} at all for a delivery no document \
                     permits, got the streams {:?}",
                    row.group,
                    streams_of(&router, &runtime, row.group)
                );
            }
            assert!(
                !holds_group(&router, &runtime, ELSEWHERE_GROUP),
                "expected nothing in {ELSEWHERE_GROUP:?}: a grant naming a group is not a \
                 destination the configuration delivers to, got the streams {:?}",
                streams_of(&router, &runtime, ELSEWHERE_GROUP)
            );
        })
        .expect("the suite thread starts")
        .join()
        .expect("the suite thread finishes");
}
