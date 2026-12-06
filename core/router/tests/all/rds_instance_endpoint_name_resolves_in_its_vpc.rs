// SPDX-License-Identifier: CC0-1.0

//! The endpoint NAME Amazon RDS publishes for a DB instance, RESOLVED by the only client that
//! can resolve it: a Lambda function attached to the instance's own VPC, asking that VPC's own
//! DNS server.
//!
//! RULE under test: `Endpoint$Address` is "the DNS address of the DB instance", so the value a
//! client is handed RESOLVES — inside the VPC the instance's DB subnet group sits in, the DNS
//! of that VPC answers it with an `A` record carrying the address the instance holds on the
//! interface Amazon EC2 created for it in one of that group's own subnets. A name under the
//! same zone that NO instance published is answered `NXDOMAIN`, which is the difference a
//! client reads between a live endpoint and one nothing stands behind.
//!
//! Four crates have to agree for that to hold — EC2 owns the VPC, the subnets and the network
//! interfaces, Amazon RDS places the instance's interface and publishes its name, Lambda runs
//! the handler and answers DNS for the VPC it is attached to, and CloudFormation with IAM
//! deploys that handler — so the suite lives here. The service crate's own suite
//! (`services/service-com-amazonaws-rds-amazonrdsv19/tests/all/vpc_instance_endpoint_names.rs`)
//! pins the same rule at the register the DNS of a VPC answers out of; this one pins it from
//! the vantage point a client inside the VPC has.
//!
//! The rows differ along what the rule generalises over: the name asked about — the instance's
//! own published endpoint name, the same name fully qualified, a name under the same zone for
//! an instance identifier nothing published, and a deeper name under it — each asked over a
//! real UDP exchange with the VPC's resolver, carrying a real DNS query the handler frames
//! itself.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element};

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// The account this emulator serves.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The EC2 API version an ec2Query form body names.
const EC2_API_VERSION: &str = "2016-11-15";

/// The API version the Amazon RDS front door declares.
const RDS_API_VERSION: &str = "2014-10-31";

/// The network the instance and the function share. A DB subnet group must cover at least two
/// Availability Zones, so the network carries a subnet in each.
const VPC_CIDR: &str = "10.63.0.0/16";
const SUBNET_CIDRS: [(&str, &str); 2] = [
    ("10.63.1.0/24", "us-west-2a"),
    ("10.63.2.0/24", "us-west-2b"),
];

/// The address the VPC's own DNS server answers at: "the Amazon DNS server … is located at the
/// base of your VPC network range plus two" (Amazon VPC User Guide), derived from the block
/// above so the two cannot drift.
const RESOLVER: &str = "10.63.0.2";

/// The LINK-LOCAL address every VPC's Amazon-provided DNS server also answers at: it is reached
/// either at "the 169.254.169.253 IP address, or the reserved IP address at the base of the VPC
/// network range plus two" (`ModifyVpcAttributeRequest$EnableDnsSupport`).
const LINK_LOCAL_RESOLVER: &str = "169.254.169.253";

/// The security group the instance and the function's interfaces both carry.
const SECURITY_GROUP: &str = "xsvc-rds-dns-group";

/// The DB subnet group the instance is placed in, over this network's own subnets.
const SUBNET_GROUP: &str = "xsvc-rds-dns-subnets";

/// The DB instance whose published endpoint name is resolved, and what it runs.
const INSTANCE: &str = "xsvc-rds-dns-instance";
const ENGINE: &str = "oracle-se2";
const INSTANCE_CLASS: &str = "db.t3.micro";

/// The `DBInstanceStatus` an instance that publishes an endpoint is in.
const AVAILABLE: &str = "available";

/// The role, the stack and the function that carry the probe.
const ROLE: &str = "xsvc-rds-dns-exec";
const STACK: &str = "xsvc-rds-dns-probe";
const FUNCTION: &str = "xsvc-rds-dns-probe-fn";

/// The `StackStatus` the probe stack must reach.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// How long one invocation is given, as the function's own `Timeout`: well past what a run
/// needs on any host, because what is under test is what the resolver answers and not how fast
/// an interpreter gets through one exchange.
const FUNCTION_TIMEOUT: u64 = 120;

/// How often a read looks again for work another component's CLOCK owes — the instance reaching
/// [`AVAILABLE`], the stack reaching [`CREATE_COMPLETE`] — and how many looks it takes.
/// Generous: every wait is for the CONDITION, and nothing here asserts how long it took.
const LOOK: Duration = Duration::from_millis(100);
const LOOKS: usize = 600;

/// The response code a name that does not exist is answered with (RFC 1035 `NXDOMAIN`), and the
/// one an answered name carries.
const NAME_ERROR: u64 = 3;
const NO_ERROR: u64 = 0;

/// The handler every row runs: it frames a real DNS query for the name the event names, sends
/// it to the VPC's own resolver over UDP, and reports the response code and every `A` record of
/// the answer. Pure standard library — `socket` carries the datagram and `struct` frames the
/// message — so what a row asserts is what the resolver really answered on the wire.
const PROBE_HANDLER: &str = r#"
import socket
import struct

# How long the handler waits for one answer. Generous: what is under test is WHAT the resolver
# answers, never how fast it does, and the invocation's own Timeout bounds the run besides.
WAIT = 20


def _framed(name, query_id):
    """One standard DNS query for the A records of `name`."""
    labels = b""
    for label in name.rstrip(".").split("."):
        labels += bytes([len(label)]) + label.encode("ascii")
    labels += b"\x00"
    header = struct.pack(">HHHHHH", query_id, 0x0100, 1, 0, 0, 0)
    return header + labels + struct.pack(">HH", 1, 1)


def _skip_name(data, at):
    """The offset past the name that starts at `at`."""
    while True:
        length = data[at]
        if length == 0:
            return at + 1
        if length & 0xC0:
            return at + 2
        at += 1 + length


def _answered(resolver, name, query_id):
    opened = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    opened.settimeout(WAIT)
    try:
        opened.sendto(_framed(name, query_id), (resolver, 53))
        reply, _from = opened.recvfrom(4096)
    finally:
        opened.close()
    code = reply[3] & 0x0F
    answers = struct.unpack_from(">H", reply, 6)[0]
    at = _skip_name(reply, 12) + 4
    addresses = []
    for _answer in range(answers):
        at = _skip_name(reply, at)
        kind, _klass, _ttl, length = struct.unpack_from(">HHIH", reply, at)
        at += 10
        if kind == 1 and length == 4:
            addresses.append(socket.inet_ntoa(reply[at : at + length]))
        at += length
    return {"rcode": code, "addresses": addresses}


def handler(event, context):
    answered = {}
    for index, name in enumerate(event["names"]):
        try:
            answered[name] = _answered(event["resolver"], name, index + 1)
        except BaseException as error:
            answered[name] = {"error": "%s: %s" % (type(error).__name__, error)}
    return answered
"#;

/// The emulator as it is ASSEMBLED, on one engine.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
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
        "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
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

/// One call that must be served, answered with its XML body.
async fn served(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = form_call(router, service, version, action, members).await;
    assert_eq!(
        status, 200,
        "setup: {service} {action} must succeed, got {status} with {body}"
    );
    body
}

/// One EC2 action that must succeed.
async fn ec2(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    served(router, "ec2", EC2_API_VERSION, action, members).await
}

/// One Amazon RDS action that must succeed.
async fn rds(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    served(router, "rds", RDS_API_VERSION, action, members).await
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

/// The network the instance and the function share, minted by EC2 itself.
struct Network {
    subnets: Vec<String>,
    group: String,
}

/// Create that network through EC2's own operations.
async fn ec2_network(router: &MultiServiceRouter) -> Network {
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
    let group = element(
        &ec2(
            router,
            "CreateSecurityGroup",
            &[
                ("VpcId", vpc.as_str()),
                ("GroupName", SECURITY_GROUP),
                ("GroupDescription", "the group of the database and its clients"),
            ],
        )
        .await,
        "groupId",
    );
    Network { subnets, group }
}

/// Create the DB subnet group and the private DB instance in that network, and answer the
/// endpoint name the control plane publishes for it once Amazon RDS reports it `available`.
async fn published_endpoint_name(router: &MultiServiceRouter, network: &Network) -> String {
    let mut members: Vec<(&str, &str)> = vec![
        ("DBSubnetGroupName", SUBNET_GROUP),
        ("DBSubnetGroupDescription", "the database's own subnets"),
    ];
    let subnet_members: Vec<(String, String)> = network
        .subnets
        .iter()
        .enumerate()
        .map(|(at, subnet)| {
            (
                format!("SubnetIds.SubnetIdentifier.{}", at + 1),
                subnet.clone(),
            )
        })
        .collect();
    for (key, value) in &subnet_members {
        members.push((key.as_str(), value.as_str()));
    }
    rds(router, "CreateDBSubnetGroup", &members).await;
    rds(
        router,
        "CreateDBInstance",
        &[
            ("DBInstanceIdentifier", INSTANCE),
            ("Engine", ENGINE),
            ("DBInstanceClass", INSTANCE_CLASS),
            ("DBSubnetGroupName", SUBNET_GROUP),
            ("VpcSecurityGroupIds.VpcSecurityGroupId.1", &network.group),
            // A private instance: such an endpoint is reachable from inside its VPC alone,
            // which is where this name is resolved.
            ("PubliclyAccessible", "false"),
        ],
    )
    .await;
    let mut described = String::new();
    for _ in 0..LOOKS {
        described = rds(
            router,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", INSTANCE)],
        )
        .await;
        if opt_element(&described, "DBInstanceStatus").as_deref() == Some(AVAILABLE) {
            let name = opt_element(&described, "Address").unwrap_or_default();
            assert!(
                !name.is_empty(),
                "setup: the available instance must publish an Endpoint.Address, got {described}"
            );
            return name;
        }
        tokio::time::sleep(LOOK).await;
    }
    panic!("setup: the DB instance must reach {AVAILABLE}, last reported {described}")
}

/// The trust policy the probe's execution role carries.
fn trust_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "lambda.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// The policy a function attached to a VPC needs: Lambda "creates an elastic network interface
/// for each subnet in your function's VPC configuration" AS the function's execution role, so
/// that role has to be allowed to create, read and delete one.
fn vpc_access_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": [
                "ec2:CreateNetworkInterface",
                "ec2:DescribeNetworkInterfaces",
                "ec2:DeleteNetworkInterface",
                "ec2:DescribeSubnets",
                "ec2:DescribeSecurityGroups",
            ],
            "Resource": "*",
        }],
    })
    .to_string()
}

/// Deploy the probe function into the instance's own VPC.
async fn deploy_the_probe(router: &MultiServiceRouter, network: &Network) {
    served(
        router,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", ROLE),
            ("AssumeRolePolicyDocument", &trust_policy()),
        ],
    )
    .await;
    served(
        router,
        "iam",
        "2010-05-08",
        "PutRolePolicy",
        &[
            ("RoleName", ROLE),
            ("PolicyName", "vpc-access"),
            ("PolicyDocument", &vpc_access_policy()),
        ],
    )
    .await;
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "Probe": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": FUNCTION,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": format!("arn:aws:iam::{ACCOUNT}:role/{ROLE}"),
                    "Timeout": FUNCTION_TIMEOUT,
                    "VpcConfig": {
                        "SubnetIds": network.subnets,
                        "SecurityGroupIds": [network.group],
                    },
                    "Code": {"ZipFile": PROBE_HANDLER},
                },
            },
        },
    })
    .to_string();
    served(
        router,
        "cloudformation",
        "2010-05-15",
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &template),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    let mut described = String::new();
    for _ in 0..LOOKS {
        described = served(
            router,
            "cloudformation",
            "2010-05-15",
            "DescribeStacks",
            &[("StackName", STACK)],
        )
        .await;
        if opt_element(&described, "StackStatus").as_deref() == Some(CREATE_COMPLETE) {
            return;
        }
        tokio::time::sleep(LOOK).await;
    }
    panic!(
        "setup: the probe stack must reach {CREATE_COMPLETE}, last reported {described} with \
         resource failures {:?}",
        elements(
            &served(
                router,
                "cloudformation",
                "2010-05-15",
                "DescribeStackEvents",
                &[("StackName", STACK)],
            )
            .await,
            "ResourceStatusReason",
        )
    )
}

/// Ask the probe about every name of `names` at the resolver address `resolver`, and answer
/// what that resolver told it.
async fn resolved(router: &MultiServiceRouter, resolver: &str, names: &[String]) -> Value {
    let event = json!({"resolver": resolver, "names": names});
    let (status, headers, payload) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/invocations"),
        event.to_string().as_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "the probe's invocation must be served, got {status} with {payload}"
    );
    let raised = headers
        .get("x-amz-function-error")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    assert_eq!(
        raised, None,
        "the probe must run to completion, got {raised:?} with {payload}"
    );
    payload
}

/// RULE: see the module docs.
#[tokio::test]
async fn an_in_vpc_function_resolves_the_endpoint_name_rds_published() {
    let router = build_router();
    let network = ec2_network(&router).await;
    let published = published_endpoint_name(&router, &network).await;
    deploy_the_probe(&router, &network).await;

    // The names one invocation asks about: the published name, the same name fully qualified,
    // and two names under the same zone that no instance published.
    let zone = published
        .splitn(3, '.')
        .nth(2)
        .unwrap_or_else(|| panic!("the published name {published:?} carries a zone"))
        .to_string();
    let qualified = format!("{published}.");
    let absent = format!("xsvc-rds-dns-absent.abcdefghijkl.{zone}");
    let deeper = format!("writer.{published}");
    let names = vec![
        published.clone(),
        qualified.clone(),
        absent.clone(),
        deeper.clone(),
    ];
    // Asked at BOTH addresses the Amazon-provided DNS server of a VPC answers at: the base of
    // the VPC's range plus two, and the link-local address every VPC's resolver also answers
    // at — a client of the VPC reaches it at either, so both must answer the same.
    for (where_at, resolver) in [
        ("the base of the VPC's range plus two", RESOLVER),
        ("the link-local address", LINK_LOCAL_RESOLVER),
    ] {
        let answered = resolved(&router, resolver, &names).await;

        // The published name is answered with ONE address, and it is an address of the
        // instance's own subnets — the range EC2 assigns an interface placed in one of them
        // from.
        for (case, name) in [
            ("the published endpoint name", &published),
            ("the same name fully qualified", &qualified),
        ] {
            let case = format!("{case}, at {where_at}");
            let reply = &answered[name.as_str()];
            assert_eq!(
                reply["rcode"].as_u64(),
                Some(NO_ERROR),
                "case {case:?}: {name:?} must be answered, got {reply}"
            );
            let addresses: Vec<String> = reply["addresses"]
                .as_array()
                .map(|held| {
                    held.iter()
                        .filter_map(|address| address.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                addresses.len(),
                1,
                "case {case:?}: {name:?} must be answered with the instance's own address, got \
                 {reply}"
            );
            let within = SUBNET_CIDRS.iter().any(|(cidr, _)| {
                let prefix = cidr.trim_end_matches("0/24");
                addresses[0].starts_with(prefix)
            });
            assert!(
                within,
                "case {case:?}: {name:?} must be answered with an address in the instance's own \
                 subnets {SUBNET_CIDRS:?}, got {addresses:?}"
            );
        }

        // And a name under that zone no instance published does not exist.
        for (case, name) in [
            ("an instance identifier nothing published", &absent),
            ("a deeper name under the same zone", &deeper),
        ] {
            let case = format!("{case}, at {where_at}");
            let reply = &answered[name.as_str()];
            assert_eq!(
                reply["rcode"].as_u64(),
                Some(NAME_ERROR),
                "case {case:?}: {name:?} must be answered NXDOMAIN, got {reply}"
            );
        }
    }
}
