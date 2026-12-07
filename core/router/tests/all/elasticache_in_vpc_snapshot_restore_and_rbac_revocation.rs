// SPDX-License-Identifier: CC0-1.0

//! The two recorded ElastiCache durability and RBAC flows, driven from the ONLY vantage point
//! their data plane is observable from: a Lambda function attached to the cache's own VPC,
//! admitted to the cache by an inbound rule that names the function's OWN security group.
//!
//! RULE: a cache's keyspace and a cache's RBAC membership are both state the control plane
//! owns and the served engine answers from, so a control-plane call that changes either is
//! observable on the next RESP session an in-VPC client opens at the address the control plane
//! publishes — a snapshot carries the bytes the source cache held, so a cluster seeded from it
//! serves those keys at the endpoint IT publishes even after the source is gone, and the
//! membership of the user group attached to a replication group decides which users that
//! group's primary authenticates, so a user withdrawn from it is refused the credential it
//! holds until the group holds it again. The refusal is the engine's own `WRONGPASS` reply,
//! which says nothing about which half was wrong and leaves the session the identity it already
//! had — so what the withdrawal takes away is this member's authentication, read back here as
//! the refusal itself and as the OTHER member of the group still being accepted.
//!
//! Three crates have to agree for either flow to hold — EC2 owns the VPC, the subnets and the
//! two security groups, ElastiCache owns the caches, the snapshot, the users and the sockets,
//! and Lambda runs the handler that dials them — so the suite lives here.
//!
//! What it adds to its neighbours:
//! [`crate::elasticache_data_plane_reached_from_an_in_vpc_function`] dials the endpoints of a
//! cache that stays put, from a function sharing the cache's own security group; here the
//! endpoints are dialled ACROSS a snapshot, a teardown and a restore (so a client reaches the
//! restored cluster's own socket and nothing at the address the deleted one published), and
//! across two membership changes of an attached user group, from a function whose group is a
//! DIFFERENT group the cache's inbound rule names as its source — which is how a client admits
//! its own workloads to its cache.
//!
//! The rows differ along what each rule generalises over: for the snapshot flow, the SHAPE and
//! SIZE of the bytes a client stored (a plain value, an empty one, a multi-byte one, digits,
//! one far longer than a single RESP frame) plus a key the source never held; for the
//! revocation flow, the form of credential the withdrawn member authenticates with (a password
//! it holds, and a user that requires none), because what decides the session is the
//! membership rather than the secret.
//!
//! Nothing here sleeps for a span: every wait is for the CONDITION under a generous deadline,
//! so a loaded host cannot decide the outcome.

use std::collections::BTreeMap;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{block_of, element, elements, form_encode, opt_element, physical_ids_of};

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// The EC2 API version an ec2Query form body names.
const EC2_API_VERSION: &str = "2016-11-15";

/// The ElastiCache API version an awsQuery form body names.
const ELASTICACHE_API_VERSION: &str = "2015-02-02";

/// The network both flows place their resources in.
const VPC_CIDR: &str = "10.43.0.0/16";
const SUBNET_CIDRS: [(&str, &str); 2] = [("10.43.1.0/24", "us-west-2a"), ("10.43.2.0/24", "us-west-2b")];

/// The port the caches of this suite accept connections on — the Valkey / Redis OSS client
/// port, which no create here names, so it is the engine's own default and the port the
/// inbound rule admitting the cache's clients names.
const CACHE_PORT: &str = "6379";

/// The node type every cache here runs on.
const NODE_TYPE: &str = "cache.t3.micro";

/// The `StackStatus` the probe stack must reach.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The status a cache that serves connections is in.
const AVAILABLE: &str = "available";

/// The status a settled user group is in.
const ACTIVE: &str = "active";

/// How long one invocation is given, as the function's own `Timeout`: well past what a run
/// needs on any host, because what is under test is what the handler reaches and not how fast
/// an interpreter gets through one.
const FUNCTION_TIMEOUT: u64 = 120;

/// The memory the probe function is configured for. No row here tests a memory limit, so the
/// limit is generous: an interpreter standing up on a loaded host must not decide the outcome.
const FUNCTION_MEMORY: u64 = 3_008;

/// How often to look while waiting for work a service's own clock owes, and how many looks to
/// take. Nothing sleeps for a fixed span: every wait is for the CONDITION, under a deadline
/// generous enough that a loaded host cannot decide the outcome.
const LOOK: Duration = Duration::from_millis(50);
/// See [`LOOK`].
const LOOKS: usize = 2_400;

/// The handler both flows run: pure standard library, speaking RESP itself over a plain or a
/// TLS connection to the address the event names, and reporting every reply as it read it off
/// the wire.
const PROBE_HANDLER: &str = r#"
import socket
import ssl

# How long the handler waits on its own connection. Generous: what is under test is which
# address it reaches, never how fast a host answers.
WAIT = 60


def _encode(arguments):
    # The length prefix of a bulk string counts BYTES, not characters, so each argument is
    # encoded first and measured as it goes on the wire.
    frame = b"*" + str(len(arguments)).encode("utf-8") + b"\r\n"
    for argument in arguments:
        raw = argument.encode("utf-8")
        frame += b"$" + str(len(raw)).encode("utf-8") + b"\r\n" + raw + b"\r\n"
    return frame


def _reply(reader):
    line = reader.readline()
    if not line:
        return {"kind": "eof", "value": None}
    text = line.decode("utf-8")
    marker, body = text[0], text[1:].rstrip("\r\n")
    if marker == "+":
        return {"kind": "status", "value": body}
    if marker == "-":
        return {"kind": "error", "value": body}
    if marker == ":":
        return {"kind": "integer", "value": int(body)}
    if marker == "$":
        if int(body) < 0:
            return {"kind": "nil", "value": None}
        return {"kind": "bulk", "value": reader.readline().decode("utf-8").rstrip("\r\n")}
    if marker == "*":
        count = int(body)
        if count < 0:
            return {"kind": "nil", "value": None}
        return {"kind": "array", "value": [_reply(reader) for _ in range(count)]}
    return {"kind": "unknown", "value": body}


def handler(event, context):
    try:
        opened = socket.create_connection((event["host"], event["port"]), WAIT)
    except OSError as refusal:
        return {"ok": False, "refused": str(refusal)}
    try:
        opened.settimeout(WAIT)
        version = None
        if event.get("tls"):
            secure = ssl.create_default_context()
            stream = secure.wrap_socket(opened, server_hostname=event["host"])
            version = stream.version()
        else:
            stream = opened
        reader = stream.makefile("rb")
        replies = []
        for command in event["commands"]:
            stream.sendall(_encode(list(command)))
            replies.append(_reply(reader))
        return {"ok": True, "version": version, "replies": replies}
    finally:
        opened.close()
"#;

/// The emulator as it is ASSEMBLED, on one engine: the caches the handler dials are the ones
/// the suite created, and the sockets it opens are connections to their own RESP servers.
fn build_router() -> MultiServiceRouter {
    let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the
    // credential scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One form-encoded call of `service`, answered with the HTTP status and the XML body.
async fn form_call(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One EC2 action that must succeed, answered with its XML body.
async fn ec2(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, body) = form_call(router, "ec2", EC2_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with {body}"
    );
    body
}

/// One Amazon ElastiCache action, as its status and its body.
async fn elasticache(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    form_call(router, "elasticache", ELASTICACHE_API_VERSION, action, members).await
}

/// One Amazon ElastiCache action that must be accepted, answered with its body.
async fn served(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = elasticache(router, action, members).await;
    assert_eq!(
        status, 200,
        "setup: ElastiCache {action} must succeed, got {status} with {body}"
    );
    body
}

/// One CloudFormation action.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    form_call(router, "cloudformation", "2010-05-15", action, members).await
}

/// One Lambda `restJson1` call, as its status, its headers and its parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: &[u8],
) -> (u16, http::HeaderMap, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("lambda"))
        .body(Bytes::from(body.to_vec()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    let parsed = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).to_string()))
    };
    (parts.status.as_u16(), parts.headers, parsed)
}

/// The network the caches and the probe share, minted by EC2 itself: the cache's own security
/// group, and the probe's own — a DIFFERENT group, named as the source of the only inbound rule
/// the cache's group holds.
struct Network {
    vpc: String,
    subnets: Vec<String>,
    cache_group: String,
    probe_group: String,
}

/// Create that network through EC2's own operations. `prefix` names the groups, so two flows
/// built on one engine never collide.
async fn ec2_network(router: &MultiServiceRouter, prefix: &str) -> Network {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", VPC_CIDR)]).await,
        "vpcId",
    );
    let mut subnets = Vec::new();
    for (cidr, zone) in SUBNET_CIDRS {
        subnets.push(element(
            &ec2(
                router,
                "CreateSubnet",
                &[
                    ("VpcId", vpc.as_str()),
                    ("CidrBlock", cidr),
                    ("AvailabilityZone", zone),
                ],
            )
            .await,
            "subnetId",
        ));
    }
    let cache_group = security_group(router, &vpc, prefix, "cache").await;
    let probe_group = security_group(router, &vpc, prefix, "probe").await;
    // The ONE inbound rule the cache's group holds: the cache's engine port, from the PROBE's
    // group and from nowhere else. A connection no rule of the groups guarding the cache names
    // is dropped, so this rule is what admits the probe and nothing else.
    ec2(
        router,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", cache_group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", CACHE_PORT),
            ("IpPermissions.1.ToPort", CACHE_PORT),
            ("IpPermissions.1.Groups.1.GroupId", probe_group.as_str()),
        ],
    )
    .await;
    Network {
        vpc,
        subnets,
        cache_group,
        probe_group,
    }
}

/// One security group of `vpc`, minted by the service that owns security groups.
async fn security_group(
    router: &MultiServiceRouter,
    vpc: &str,
    prefix: &str,
    role: &str,
) -> String {
    let name = format!("{prefix}-{role}");
    let description = format!("the {role} group of {prefix}");
    element(
        &ec2(
            router,
            "CreateSecurityGroup",
            &[
                ("VpcId", vpc),
                ("GroupName", name.as_str()),
                ("GroupDescription", description.as_str()),
            ],
        )
        .await,
        "groupId",
    )
}

/// Create the cache subnet group the caches of a flow are placed in, which is what puts them in
/// the account's VPC and gives each node an address of its own there.
async fn cache_subnet_group(router: &MultiServiceRouter, name: &str, network: &Network) {
    let mut members: Vec<(&str, &str)> = vec![
        ("CacheSubnetGroupName", name),
        ("CacheSubnetGroupDescription", "the subnets of this flow"),
    ];
    let keys = ["SubnetIds.SubnetIdentifier.1", "SubnetIds.SubnetIdentifier.2"];
    for (key, subnet) in keys.iter().zip(&network.subnets) {
        members.push((key, subnet.as_str()));
    }
    served(router, "CreateCacheSubnetGroup", &members).await;
}

/// An `(address, port)` pair read out of the block `scope` of an answer.
fn endpoint_of(body: &str, scope: &str, what: &str) -> (String, u64) {
    let block = block_of(body, scope)
        .unwrap_or_else(|| panic!("setup: {what} must publish {scope}, got {body}"));
    let address = element(block, "Address");
    let port = element(block, "Port")
        .parse::<u64>()
        .unwrap_or_else(|_| panic!("setup: {what} must publish a numeric port, got {block}"));
    (address, port)
}

/// The template a flow deploys: the execution role, and the probe function ATTACHED to the
/// cache's own VPC under the PROBE's own security group. The inline source is archived into the
/// deployment package by CloudFormation, which is how a function whose handler is written here
/// comes to exist.
fn stack_template(network: &Network, role: &str, function: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "ExecRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": role,
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    "Policies": [{
                        "PolicyName": "probe-grants",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": [
                                    "logs:CreateLogGroup",
                                    "logs:CreateLogStream",
                                    "logs:PutLogEvents",
                                    "ec2:CreateNetworkInterface",
                                    "ec2:DescribeNetworkInterfaces",
                                    "ec2:DeleteNetworkInterface",
                                ],
                                "Resource": "*",
                            }],
                        },
                    }],
                },
            },
            "Probe": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": function,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["ExecRole", "Arn"]},
                    "Timeout": FUNCTION_TIMEOUT,
                    "MemorySize": FUNCTION_MEMORY,
                    "VpcConfig": {
                        "SubnetIds": [network.subnets[0]],
                        "SecurityGroupIds": [network.probe_group],
                    },
                    "Code": {"ZipFile": PROBE_HANDLER},
                },
            },
        },
    })
    .to_string()
}

/// Deploy the probe stack, wait for `CREATE_COMPLETE` and answer the physical id of each
/// resource.
async fn deploy(
    router: &MultiServiceRouter,
    network: &Network,
    stack: &str,
    role: &str,
    function: &str,
) -> BTreeMap<String, String> {
    let template = stack_template(network, role, function);
    let (status, answered) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", &template),
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateStack({stack:?}) must be accepted, got {status} with {answered}"
    );
    let mut reported = String::new();
    let mut described = String::new();
    for _ in 0..LOOKS {
        let (status, body) = cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "setup: DescribeStacks({stack:?}) must succeed, got {status} with {body}"
        );
        reported = opt_element(&body, "StackStatus").unwrap_or_default();
        described = body;
        if !reported.ends_with("_IN_PROGRESS") {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    let failures = if reported == CREATE_COMPLETE {
        Vec::new()
    } else {
        let (_, events) =
            cloudformation(router, "DescribeStackEvents", &[("StackName", stack)]).await;
        elements(&events, "ResourceStatusReason")
    };
    assert_eq!(
        reported, CREATE_COMPLETE,
        "setup: the stack must reach {CREATE_COMPLETE}, got {described} with resource failures \
         {failures:?}"
    );
    let (status, resources) =
        cloudformation(router, "DescribeStackResources", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "setup: DescribeStackResources({stack:?}) must succeed, got {status} with {resources}"
    );
    physical_ids_of(&resources)
}

/// Wait until Lambda reports the probe function `Active`, and answer its configuration.
async fn wait_until_active(router: &MultiServiceRouter, function: &str) -> Value {
    let mut last = Value::Null;
    for _ in 0..LOOKS {
        let (_, _, configuration) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{function}/configuration"),
            &[],
        )
        .await;
        if configuration["State"].as_str() == Some("Active") {
            return configuration;
        }
        last = configuration;
        tokio::time::sleep(LOOK).await;
    }
    panic!("setup: Lambda must report {function:?} Active, last reported {last}")
}

/// Invoke the probe with one row's event, and answer the report the handler returned.
async fn probe(
    router: &MultiServiceRouter,
    function: &str,
    case: &str,
    event: &Value,
) -> Value {
    let (status, headers, payload) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{function}/invocations"),
        event.to_string().as_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the invocation must be served, got {status} with {payload}"
    );
    let raised = headers
        .get("x-amz-function-error")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    assert_eq!(
        raised, None,
        "case {case:?}: the handler module must import and run to completion, got {raised:?} \
         with {payload}"
    );
    payload
}

/// One reply of a row, as the assertions name it: the RESP kind and its value.
fn reply(report: &Value, at: usize) -> (String, Value) {
    let held = report
        .pointer(&format!("/replies/{at}"))
        .cloned()
        .unwrap_or(Value::Null);
    (
        held.get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        held.get("value").cloned().unwrap_or(Value::Null),
    )
}

/// Poll `DescribeCacheClusters` until the cluster `id` reports itself available with its node,
/// and answer that node's published endpoint.
async fn cluster_node_endpoint(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
) -> (String, u64) {
    let mut last = String::new();
    for _ in 0..LOOKS {
        let (status, body) = elasticache(
            router,
            "DescribeCacheClusters",
            &[("CacheClusterId", id), ("ShowCacheNodeInfo", "true")],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeCacheClusters({id:?}) must succeed, got {status} with {body}"
        );
        last = body;
        if opt_element(&last, "CacheClusterStatus").as_deref() == Some(AVAILABLE)
            && block_of(&last, "CacheNodes").is_some()
        {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    assert_eq!(
        opt_element(&last, "CacheClusterStatus").as_deref(),
        Some(AVAILABLE),
        "case {case:?}: the cluster {id:?} must reach {AVAILABLE}, last reported {last}"
    );
    let nodes = block_of(&last, "CacheNodes")
        .unwrap_or_else(|| panic!("case {case:?}: {id:?} must report its node, got {last}"));
    endpoint_of(nodes, "Endpoint", "the cache cluster's node")
}

/// What the client writes to the source cache: the rows differ along the SHAPE and SIZE of the
/// value, because what a snapshot has to carry is the bytes a client stored.
fn stored() -> Vec<(String, String)> {
    vec![
        ("plain".to_string(), "a value the client wrote".to_string()),
        // An empty value is a value: a key the source held with no bytes must come back held
        // rather than missing.
        ("empty".to_string(), String::new()),
        ("multi-byte".to_string(), "zürich-αβγ".to_string()),
        ("digits".to_string(), "40900".to_string()),
        // Far longer than one RESP frame's worth of the rows above.
        ("long".to_string(), "payload-".repeat(256)),
    ]
}

/// A key the source cache never held, so the restored cache's answer for it is the engine's own
/// miss rather than anything the restore invented.
const NEVER_WRITTEN: &str = "never-written-at-all";

#[tokio::test]
async fn an_in_vpc_client_reads_back_what_a_snapshot_carried_into_a_restored_cluster() {
    let router = build_router();
    let network = ec2_network(&router, "xsvc-ec-restore").await;
    let subnet_group = "xsvc-ec-restore-subnets";
    cache_subnet_group(&router, subnet_group, &network).await;

    let source = "xsvc-ec-restore-source";
    let restored = "xsvc-ec-restore-target";
    let snapshot = "xsvc-ec-restore-snap";
    let function = "xsvc-ec-restore-probe-fn";

    served(
        &router,
        "CreateCacheCluster",
        &[
            ("CacheClusterId", source),
            ("Engine", "redis"),
            ("CacheNodeType", NODE_TYPE),
            ("NumCacheNodes", "1"),
            ("CacheSubnetGroupName", subnet_group),
            ("SecurityGroupIds.SecurityGroupId.1", &network.cache_group),
        ],
    )
    .await;
    let (source_host, source_port) =
        cluster_node_endpoint(&router, "the source cluster", source).await;

    // The probe: a function of this account attached to the cache's own VPC, carrying the group
    // the cache's inbound rule names as its source.
    let physical = deploy(
        &router,
        &network,
        "xsvc-ec-restore-probe",
        "xsvc-ec-restore-exec",
        function,
    )
    .await;
    assert_eq!(
        physical.get("Probe").map(String::as_str),
        Some(function),
        "setup: the stack must report the probe function as {function:?}, got {physical:?}"
    );
    let configuration = wait_until_active(&router, function).await;
    assert_eq!(
        configuration.pointer("/VpcConfig/VpcId").cloned(),
        Some(json!(network.vpc)),
        "setup: the probe must be attached to {:?}, got {configuration}",
        network.vpc
    );

    // ---- The client's writes, over the address the source cluster published.
    let values = stored();
    let writes: Vec<Value> = values
        .iter()
        .map(|(key, value)| json!(["SET", key, value]))
        .collect();
    let case = "the source cluster, written to from inside the VPC";
    let report = probe(
        &router,
        function,
        case,
        &json!({
            "host": source_host,
            "port": source_port,
            "tls": false,
            "commands": writes,
        }),
    )
    .await;
    assert_eq!(
        report["ok"],
        json!(true),
        "case {case:?}: expected the handler to reach the published endpoint, got {report}"
    );
    for (at, (key, _)) in values.iter().enumerate() {
        let (kind, value) = reply(&report, at);
        assert_eq!(
            (kind.as_str(), value.clone()),
            ("status", json!("OK")),
            "case {case:?}: the write of {key:?} must be taken, got {kind} {value} in {report}"
        );
    }

    // ---- The snapshot of it, waited out the way a client waits for one.
    served(
        &router,
        "CreateSnapshot",
        &[("CacheClusterId", source), ("SnapshotName", snapshot)],
    )
    .await;
    let mut last = String::new();
    for _ in 0..LOOKS {
        last = served(&router, "DescribeSnapshots", &[("SnapshotName", snapshot)]).await;
        if opt_element(&last, "SnapshotStatus").as_deref() == Some(AVAILABLE) {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    assert_eq!(
        opt_element(&last, "SnapshotStatus").as_deref(),
        Some(AVAILABLE),
        "case the snapshot of the source cluster: it must reach {AVAILABLE}, last reported {last}"
    );

    // ---- The source is torn down and stops resolving, which is what a client tearing a cache
    // down reads.
    served(&router, "DeleteCacheCluster", &[("CacheClusterId", source)]).await;
    let mut gone = (0u16, String::new());
    for _ in 0..LOOKS {
        gone = elasticache(
            &router,
            "DescribeCacheClusters",
            &[("CacheClusterId", source)],
        )
        .await;
        if gone.0 == 404 {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    assert_eq!(
        (gone.0, opt_element(&gone.1, "Code")),
        (404, Some("CacheClusterNotFound".to_string())),
        "case the torn-down source cluster: DescribeCacheClusters must answer 404 \
         CacheClusterNotFound, got {} with {}",
        gone.0,
        gone.1
    );

    // And nothing answers at the address it published any more: the socket went with the
    // cluster, so a client dialling it is answered the way a host with nothing listening there
    // answers one.
    let case = "the address the torn-down cluster published";
    let report = probe(
        &router,
        function,
        case,
        &json!({
            "host": source_host,
            "port": source_port,
            "tls": false,
            "commands": [["PING"]],
        }),
    )
    .await;
    assert_eq!(
        report["ok"],
        json!(false),
        "case {case:?}: expected no plane to answer once the cluster is gone, got {report}"
    );

    // ---- The cluster seeded from that snapshot, and what it serves at the endpoint IT
    // publishes.
    served(
        &router,
        "CreateCacheCluster",
        &[
            ("CacheClusterId", restored),
            ("Engine", "redis"),
            ("CacheNodeType", NODE_TYPE),
            ("NumCacheNodes", "1"),
            ("SnapshotName", snapshot),
            ("CacheSubnetGroupName", subnet_group),
            ("SecurityGroupIds.SecurityGroupId.1", &network.cache_group),
        ],
    )
    .await;
    let (restored_host, restored_port) =
        cluster_node_endpoint(&router, "the restored cluster", restored).await;

    let mut reads: Vec<Value> = values.iter().map(|(key, _)| json!(["GET", key])).collect();
    reads.push(json!(["GET", NEVER_WRITTEN]));
    let case = "the restored cluster, read from inside the VPC";
    let report = probe(
        &router,
        function,
        case,
        &json!({
            "host": restored_host,
            "port": restored_port,
            "tls": false,
            "commands": reads,
        }),
    )
    .await;
    assert_eq!(
        report["ok"],
        json!(true),
        "case {case:?}: expected the handler to reach the restored cluster's endpoint, got \
         {report}"
    );
    for (at, (key, expected)) in values.iter().enumerate() {
        let (kind, value) = reply(&report, at);
        assert_eq!(
            (kind.as_str(), value.clone()),
            ("bulk", json!(expected)),
            "case {case:?}: {key:?} must read back the value the snapshot carried, got {kind} \
             {value} in {report}"
        );
    }
    let (kind, value) = reply(&report, values.len());
    assert_eq!(
        kind.as_str(),
        "nil",
        "case {case:?}: {NEVER_WRITTEN:?} must be absent from the restored cluster, got {kind} \
         {value} in {report}"
    );
}

/// One member of the user group the revocation flow drives: the case it names, the `UserId` it
/// is created with, and the credential its `AUTH` carries — the SAME string before the
/// withdrawal and after the restore, so what decides the session is the membership and not the
/// secret.
type Member = (&'static str, &'static str, &'static str);

/// The members the revocation flow spans. The second needs no password, so the credential it
/// sends is not what lets it in: its membership is.
const MEMBERS: [Member; 2] = [
    (
        "a member with a password",
        "xsvc-ec-rbac-member",
        // The SHAPE of credential the recorded flow generates: a URL-safe string longer than
        // the minimum length the service states for a password. A fixture of this suite.
        "a-url-safe_fixture-for-this-member",
    ),
    (
        "a member that needs no password",
        "xsvc-ec-rbac-open-member",
        "any-credential-at-all",
    ),
];

/// Poll `DescribeUserGroups` until the group reports itself `active` with `member` present or
/// absent as `holds` asks, and answer the body it reported.
async fn user_group_settles(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    member: &str,
    holds: bool,
) -> String {
    let mut last = String::new();
    for _ in 0..LOOKS {
        last = served(router, "DescribeUserGroups", &[("UserGroupId", group)]).await;
        let members = block_of(&last, "UserIds")
            .map(|block| elements(block, "member"))
            .unwrap_or_default();
        if opt_element(&last, "Status").as_deref() == Some(ACTIVE)
            && members.iter().any(|held| held == member) == holds
        {
            return last;
        }
        tokio::time::sleep(LOOK).await;
    }
    panic!(
        "case {case:?}: the group {group:?} must settle {ACTIVE} with {member:?} {}, last \
         reported {last}",
        if holds { "present" } else { "absent" }
    )
}

/// Poll `DescribeReplicationGroups` until the group reports itself available, and answer the
/// body it reported.
async fn replication_group_available(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
) -> String {
    let mut last = String::new();
    for _ in 0..LOOKS {
        last = served(
            router,
            "DescribeReplicationGroups",
            &[("ReplicationGroupId", group)],
        )
        .await;
        if opt_element(&last, "Status").as_deref() == Some(AVAILABLE) {
            return last;
        }
        tokio::time::sleep(LOOK).await;
    }
    panic!("case {case:?}: {group:?} must reach {AVAILABLE}, last reported {last}")
}

#[tokio::test]
async fn an_in_vpc_clients_auth_follows_the_membership_of_the_attached_user_group() {
    let router = build_router();
    let network = ec2_network(&router, "xsvc-ec-rbac").await;
    let subnet_group = "xsvc-ec-rbac-subnets";
    cache_subnet_group(&router, subnet_group, &network).await;

    let group = "xsvc-ec-rbac-group";
    let replication_group = "xsvc-ec-rbac-rg";
    let function = "xsvc-ec-rbac-probe-fn";

    // The users the group holds, each with the credential form its row is about.
    for (case, id, secret) in MEMBERS {
        let mut members: Vec<(&str, &str)> = vec![
            ("UserId", id),
            ("UserName", id),
            ("Engine", "redis"),
            ("AccessString", "on ~* +@all"),
        ];
        if case == MEMBERS[0].0 {
            members.push(("Passwords.member.1", secret));
        } else {
            members.push(("NoPasswordRequired", "true"));
        }
        let (status, body) = elasticache(&router, "CreateUser", &members).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateUser({id:?}) must succeed, got {status} with {body}"
        );
    }
    // The group holds the built-in `default` user throughout: a user group "needs to contain a
    // user with the user name default".
    let mut group_members: Vec<(&str, &str)> = vec![
        ("UserGroupId", group),
        ("Engine", "redis"),
        ("UserIds.member.1", "default"),
    ];
    for (index, (_, id, _)) in MEMBERS.iter().enumerate() {
        group_members.push((
            ["UserIds.member.2", "UserIds.member.3"][index],
            id,
        ));
    }
    served(&router, "CreateUserGroup", &group_members).await;

    served(
        &router,
        "CreateReplicationGroup",
        &[
            ("ReplicationGroupId", replication_group),
            ("ReplicationGroupDescription", "the revocation flow's group"),
            ("Engine", "redis"),
            ("CacheNodeType", NODE_TYPE),
            ("NumCacheClusters", "1"),
            ("TransitEncryptionEnabled", "true"),
            ("CacheSubnetGroupName", subnet_group),
            ("SecurityGroupIds.SecurityGroupId.1", &network.cache_group),
        ],
    )
    .await;
    replication_group_available(&router, "the replication group being created", replication_group)
        .await;

    served(
        &router,
        "ModifyReplicationGroup",
        &[
            ("ReplicationGroupId", replication_group),
            ("UserGroupIdsToAdd.member.1", group),
            ("ApplyImmediately", "true"),
        ],
    )
    .await;
    let mut attached = String::new();
    for _ in 0..LOOKS {
        attached = replication_group_available(
            &router,
            "the user group being attached",
            replication_group,
        )
        .await;
        let held = block_of(&attached, "UserGroupIds")
            .map(|block| elements(block, "member"))
            .unwrap_or_default();
        if held.iter().any(|id| id == group) {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    let held = block_of(&attached, "UserGroupIds")
        .map(|block| elements(block, "member"))
        .unwrap_or_default();
    assert!(
        held.iter().any(|id| id == group),
        "case the user group being attached: {replication_group:?} must report {group:?} in \
         UserGroupIds, got {held:?} in {attached}"
    );
    let (primary_host, primary_port) = endpoint_of(
        &attached,
        "PrimaryEndpoint",
        "the attached replication group's primary",
    );

    let physical = deploy(
        &router,
        &network,
        "xsvc-ec-rbac-probe",
        "xsvc-ec-rbac-exec",
        function,
    )
    .await;
    assert_eq!(
        physical.get("Probe").map(String::as_str),
        Some(function),
        "setup: the stack must report the probe function as {function:?}, got {physical:?}"
    );
    wait_until_active(&router, function).await;

    for (case, id, secret) in MEMBERS {
        // The positive control: the member authenticates on the TLS session a cache with
        // in-transit encryption is served on, and the session answers it.
        let session = json!({
            "host": primary_host,
            "port": primary_port,
            "tls": true,
            "commands": [["AUTH", id, secret], ["PING"]],
        });
        let report = probe(&router, function, case, &session).await;
        assert_eq!(
            report["ok"],
            json!(true),
            "case {case:?}: expected the handler to reach the primary endpoint, got {report}"
        );
        let version = report["version"].as_str().unwrap_or_default();
        assert!(
            version.starts_with("TLSv1"),
            "case {case:?}: expected a negotiated TLS session, got {version:?} in {report}"
        );
        for (at, expected) in [(0usize, "OK"), (1, "PONG")] {
            let (kind, value) = reply(&report, at);
            assert_eq!(
                (kind.as_str(), value.clone()),
                ("status", json!(expected)),
                "case {case:?}: reply {at} must be the status {expected:?}, got {kind} {value} \
                 in {report}"
            );
        }

        // The withdrawal, waited out the way the flow waits for it.
        served(
            &router,
            "ModifyUserGroup",
            &[("UserGroupId", group), ("UserIdsToRemove.member.1", id)],
        )
        .await;
        user_group_settles(&router, case, group, id, false).await;
        // A membership change of the user group is not a change to the replication group it is
        // attached to, so the group a client polls beside it is available throughout.
        replication_group_available(&router, case, replication_group).await;

        // The IDENTICAL session, now that the group no longer holds the member: the AUTH is
        // refused with the engine's own error reply for a credential that authenticates
        // nobody.
        let report = probe(&router, function, case, &session).await;
        assert_eq!(
            report["ok"],
            json!(true),
            "case {case:?}: expected the handler to reach the primary endpoint, got {report}"
        );
        let (kind, value) = reply(&report, 0);
        let code = value
            .as_str()
            .unwrap_or_default()
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            (kind.as_str(), code.as_str()),
            ("error", "WRONGPASS"),
            "case {case:?}: a user the attached group no longer holds must be refused with a \
             RESP error reply, got {kind} {value} in {report}"
        );

        // The refusal is this member's own: the OTHER member of the group reaches the cache
        // with its own credential while this one is withdrawn, so what changed is the
        // membership and not the endpoint.
        let (other_case, other_id, other_secret) = MEMBERS
            .iter()
            .find(|(_, other, _)| *other != id)
            .copied()
            .expect("the table holds a second member");
        let report = probe(
            &router,
            function,
            other_case,
            &json!({
                "host": primary_host,
                "port": primary_port,
                "tls": true,
                "commands": [["AUTH", other_id, other_secret], ["PING"]],
            }),
        )
        .await;
        for (at, expected) in [(0usize, "OK"), (1, "PONG")] {
            let (kind, value) = reply(&report, at);
            assert_eq!(
                (kind.as_str(), value.clone()),
                ("status", json!(expected)),
                "case {case:?}: withdrawing one member must leave {other_id:?} its access, so \
                 reply {at} must be the status {expected:?}, got {kind} {value} in {report}"
            );
        }

        // And the restore: the identical credential is accepted again once the group holds the
        // member once more.
        served(
            &router,
            "ModifyUserGroup",
            &[("UserGroupId", group), ("UserIdsToAdd.member.1", id)],
        )
        .await;
        user_group_settles(&router, case, group, id, true).await;
        let report = probe(&router, function, case, &session).await;
        for (at, expected) in [(0usize, "OK"), (1, "PONG")] {
            let (kind, value) = reply(&report, at);
            assert_eq!(
                (kind.as_str(), value.clone()),
                ("status", json!(expected)),
                "case {case:?}: reply {at} must be the status {expected:?} once the group holds \
                 the member again, got {kind} {value} in {report}"
            );
        }
    }
}
