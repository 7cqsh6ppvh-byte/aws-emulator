// SPDX-License-Identifier: CC0-1.0

//! An INBOUND Route 53 Resolver endpoint's data plane as a PROGRAM INSIDE THE VPC observes it over
//! a SOCKET, delivered to that program's machine by Systems Manager Run Command — end to end
//! across Amazon EC2, IAM, Systems Manager, Route 53 and Route 53 Resolver on the assembled
//! emulator.
//!
//! RULE under test: an inbound Resolver endpoint settles OPERATIONAL and publishes the addresses it
//! answers DNS at; a query a client inside the VPC sends to one of those addresses is DELIVERED only
//! while a security group on that endpoint admits the query's own protocol and port from the
//! querying address, and a delivered query is answered out of the private hosted zones associated
//! with the VPC; a query no rule admits is DROPPED, so nothing at all comes back to the client
//! rather than a refusal. Revoking the rule of ONE protocol therefore denies the queries carried on
//! that protocol and leaves the other protocol's answering, authorizing it again restores them, and
//! the VPC's own resolver — which sits behind no interface of the account — keeps answering
//! throughout.
//!
//! Only the assembled emulator can pin it, and only from inside the VPC: the addresses that answer
//! are Route 53 Resolver's records, what admits a query to one of them is Amazon EC2's
//! security-group rules, what the answer holds is Route 53's record sets, the machine that asks is
//! an Amazon EC2 instance running as an IAM role, and what delivers the asking program to that
//! machine is Systems Manager Run Command. The program frames and reads real DNS messages on its
//! own datagram and connection sockets — over UDP, and over TCP with the two-byte length prefix RFC
//! 1035 §4.2.2 fixes — so what is asserted here is an exchange on the wire and not a shape this
//! emulator agreed with itself. The suite beside it,
//! `services/service-com-amazonaws-ssm-amazonssm/tests/all/polled_node_resolver_endpoint_dns.rs`,
//! pins the same gate as the guest's own `dig` reads it; this one pins it for a program that opens
//! the sockets itself.
//!
//! The rows differ along what the rule generalises over: WHICH address the query goes to (each of
//! the endpoint's two published addresses, the VPC's own range plus two, and the link-local resolver
//! every VPC answers at), WHICH transport carries it (a datagram and a connection), WHICH name and
//! type is asked for (a name the zone holds an address at, an `AAAA`, a `TXT`, and a name under the
//! zone it holds nothing at), and WHAT the endpoint's security group admits as its DNS rules are
//! revoked and authorized again, one protocol at a time.
//!
//! Nothing here waits a fixed time: every span crossed — the endpoint settling, the instance
//! reaching `running`, the node registering, an invocation leaving `Pending` — is a stored due
//! instant, so each wait LOOKS AGAIN until its condition holds or [`DEADLINE`] passes, and no
//! assertion is made about elapsed time.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{block_of, elements, form_encode, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The API versions a client sends in an ec2Query and an awsQuery body.
const EC2_API_VERSION: &str = "2016-11-15";
const IAM_API_VERSION: &str = "2010-05-08";

/// The VPC this suite runs in, and the two subnets an inbound Resolver endpoint needs: "you must
/// specify at least two IP addresses, in two different Availability Zones"
/// (`CreateResolverEndpointRequest$IpAddresses`).
const VPC_CIDR: &str = "10.95.0.0/16";
const SUBNET_CIDRS: [&str; 2] = ["10.95.1.0/24", "10.95.2.0/24"];

/// The addresses the endpoint is created on, one per subnet.
const ENDPOINT_IPS: [&str; 2] = ["10.95.1.10", "10.95.2.10"];

/// The VPC's own resolver, at the base of its range plus two and at the link-local address every
/// VPC's resolver also answers at.
const VPC_RANGE_RESOLVER: &str = "10.95.0.2";
const LINK_LOCAL_RESOLVER: &str = "169.254.169.253";

/// The private hosted zone the records live in.
const ZONE: &str = "node.internal";

/// The addresses and the text its record sets hold, from the ranges RFC 5737 and RFC 3849 reserve
/// for documentation and a text value of the form a zone holds one in.
const RECORD_ADDRESS: &str = "192.0.2.10";
const RECORD_ADDRESS_V6: &str = "2001:db8::10";
/// The same address as the PROBE writes it: it reads the sixteen bytes of the record as eight
/// groups and writes each one, without the `::` shorthand for the run of zero groups.
const RECORD_ADDRESS_V6_AS_READ: &str = "2001:db8:0:0:0:0:0:10";
const RECORD_TEXT: &str = "owner=platform";

/// The DNS record types a probe asks for, as RFC 1035 numbers them, and the response codes a
/// resolver answers with.
const TYPE_A: u64 = 1;
const TYPE_AAAA: u64 = 28;
const TYPE_TXT: u64 = 16;
const RCODE_NOERROR: u64 = 0;
const RCODE_NXDOMAIN: u64 = 3;

/// The transports a probe carries its query over, which is what the security groups on the
/// endpoint's interfaces are asked about.
const OVER_UDP: &str = "udp";
const OVER_TCP: &str = "tcp";

/// The public Systems Manager parameter a client resolves the Amazon Linux 2023 image id through,
/// which is the image this suite's instance is launched from.
const AL2023_PARAMETER: &str =
    "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64";

/// The AWS-managed policy a client attaches to an instance profile's role so the agent in the guest
/// registers the node and takes the commands sent to it.
const SSM_CORE_POLICY: &str = "arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore";

/// The service principal a role has to admit for Amazon EC2 to act as it on an instance's behalf.
const EC2_PRINCIPAL: &str = "ec2.amazonaws.com";

/// The role and the instance profile the node runs as.
const ROLE: &str = "socket-probe-node-role";
const PROFILE: &str = "socket-probe-node";

/// The document Run Command runs a shell script on a Linux node with.
const SHELL_DOCUMENT: &str = "AWS-RunShellScript";

/// The instance state a client's `instance_running` waiter waits for.
const RUNNING: &str = "running";

/// The `PingStatus` of a node whose agent is reaching the service
/// (`smithy_query(query="shape",shape="PingStatus")`: `Online | ConnectionLost | Inactive`).
const ONLINE: &str = "Online";

/// The status a Resolver endpoint answers DNS in, and the status one of its addresses is answering
/// at (`smithy_query(query="shape",shape="IpAddressStatus")`).
const OPERATIONAL: &str = "OPERATIONAL";
const ATTACHED: &str = "ATTACHED";

/// The invocation status a script that ran to success reports, and the statuses an invocation has
/// reached its end in (`smithy_query(query="shape",shape="CommandInvocationStatus")`).
const SUCCESS_STATUS: &str = "Success";
const TERMINAL_STATUSES: &[&str] = &["Success", "Cancelled", "TimedOut", "Failed"];

/// Where the script writes the probe, and the word that closes the here-document it writes it with.
const PROBE_PATH: &str = "/tmp/socket-dns-probe.py";
const HEREDOC_TAG: &str = "PROBE_EOF";

/// The line each probe's outcome is written on, which is what this suite parses.
const RESULT_PREFIX: &str = "RESULT ";

/// What a socket reports for a wait that was never answered, and for an answer of the other kind
/// — a refusal — which a DROPPED query must never be.
const TIMED_OUT: &str = "timed out";
const REFUSED: &str = "refused";

/// How long this suite looks for a clock-owed move, and how often it looks again.
///
/// Generous on purpose: every span is a stored due instant and nothing sleeps for one, so a case
/// looks again until its condition holds. All this bound is for is that a move that never comes
/// fails instead of hanging; nothing asserts on elapsed time.
const DEADLINE: Duration = Duration::from_secs(180);
const LOOK: Duration = Duration::from_millis(50);

/// The program the script delivers to the guest: for each probe its arguments name, it sends ONE
/// DNS query on a socket it opens itself — a datagram, or a connection carrying the two-byte length
/// prefix "which gives the message length" (RFC 1035 §4.2.2) — and prints one line carrying what
/// came back: the response code and the records of the answer section, or the error the socket
/// raised when nothing came back at all.
const PROBE_SOURCE: &str = r#"
import json
import socket
import sys

PORT = 53
WAIT = 5


def _name_bytes(name):
    labels = [label for label in name.rstrip(".").split(".") if label]
    return b"".join(bytes([len(label)]) + label.encode("ascii") for label in labels) + b"\x00"


def _query(name, kind, qid):
    header = qid.to_bytes(2, "big") + b"\x01\x00" + b"\x00\x01" + b"\x00\x00" * 3
    return header + _name_bytes(name) + kind.to_bytes(2, "big") + b"\x00\x01"


def _skip_name(data, pos):
    while True:
        length = data[pos]
        if length == 0:
            return pos + 1
        if length & 0xC0:
            return pos + 2
        pos += 1 + length


def _read_name(data, pos):
    labels = []
    while True:
        length = data[pos]
        if length == 0:
            return ".".join(labels) + "."
        if length & 0xC0:
            pos = ((length & 0x3F) << 8) | data[pos + 1]
            continue
        labels.append(data[pos + 1 : pos + 1 + length].decode("ascii"))
        pos += 1 + length


def _answers(reply):
    pos = 12
    for _ in range(int.from_bytes(reply[4:6], "big")):
        pos = _skip_name(reply, pos) + 4
    answered = []
    for _ in range(int.from_bytes(reply[6:8], "big")):
        pos = _skip_name(reply, pos)
        kind = int.from_bytes(reply[pos : pos + 2], "big")
        length = int.from_bytes(reply[pos + 8 : pos + 10], "big")
        start = pos + 10
        pos = start + length
        data = reply[start:pos]
        if kind == 1 and length == 4:
            answered.append(".".join(str(octet) for octet in data))
        elif kind == 28 and length == 16:
            groups = [data[index : index + 2].hex() for index in range(0, 16, 2)]
            answered.append(":".join(group.lstrip("0") or "0" for group in groups))
        elif kind == 5:
            answered.append(_read_name(reply, start))
        elif kind == 16:
            answered.append(data[1 : 1 + data[0]].decode("ascii"))
    return answered


def _exactly(opened, count):
    held = b""
    while len(held) < count:
        piece = opened.recv(count - len(held))
        if not piece:
            raise OSError("the connection ended before the whole message was read")
        held += piece
    return held


def _over_udp(server, message):
    opened = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    opened.settimeout(WAIT)
    try:
        opened.sendto(message, (server, PORT))
        reply, _peer = opened.recvfrom(512)
    finally:
        opened.close()
    return reply


def _over_tcp(server, message):
    opened = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    opened.settimeout(WAIT)
    try:
        opened.connect((server, PORT))
        opened.sendall(len(message).to_bytes(2, "big") + message)
        prefix = _exactly(opened, 2)
        reply = _exactly(opened, int.from_bytes(prefix, "big"))
    finally:
        opened.close()
    return reply


def _resolved(protocol, server, name, kind, qid):
    message = _query(name, kind, qid)
    try:
        if protocol == "tcp":
            reply = _over_tcp(server, message)
        else:
            reply = _over_udp(server, message)
    except OSError as failed:
        return {"rcode": None, "answers": [], "error": str(failed) or "nothing came back"}
    return {"rcode": reply[3] & 0x0F, "answers": _answers(reply)}


def main():
    for index, spec in enumerate(sys.argv[1:]):
        protocol, server, name, kind = spec.split(",")
        answered = _resolved(protocol, server, name, int(kind), 0x600 + index)
        print("RESULT " + spec + " " + json.dumps(answered))


main()
"#;

/// The assembled emulator, on ONE engine, exactly as the router mounts it: the services that own
/// the VPC, the role, the node, the zone and the endpoint all read and write the same records.
fn build_router() -> MultiServiceRouter {
    let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // The signature is never checked here, as in every other suite of this crate; the credential
    // scope is what routes a request.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in [`REGION`], which is
/// what routes the request.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/\
         aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One form-encoded call over an `awsQuery`/`ec2Query` wire, as its status and its XML body.
async fn form_call(
    router: &MultiServiceRouter,
    signing_name: &str,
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
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header(http::header::HOST, host)
        .header(http::header::AUTHORIZATION, authorization(signing_name))
        .header(
            http::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).into_owned())
}

/// One Amazon EC2 action that must be served, as its XML body.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, text) = form_call(router, "ec2", EC2_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Amazon EC2 {action} must be served, got {status} with {text}"
    );
    text
}

/// One IAM action that must be served.
async fn iam(router: &MultiServiceRouter, case: &str, action: &str, members: &[(&str, &str)]) {
    let (status, text) = form_call(router, "iam", IAM_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: IAM {action} must be served, got {status} with {text}"
    );
}

/// One Systems Manager operation over its `awsJson1_1` wire that must be served.
async fn ssm(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let host = format!("ssm.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header(http::header::HOST, host)
        .header(http::header::AUTHORIZATION, authorization("ssm"))
        .header(http::header::CONTENT_TYPE, "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AmazonSSM.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).into_owned();
    assert_eq!(
        status, 200,
        "case {case:?}: Systems Manager {operation} must be served, got {status} with {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One Route 53 call over its `restXml` wire, which must answer `expected`.
async fn route53(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: &str,
    expected: u16,
) -> String {
    let host = "route53.amazonaws.com";
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header(http::header::HOST, host)
        .header(http::header::AUTHORIZATION, authorization("route53"))
        .header(http::header::CONTENT_TYPE, "application/xml")
        .body(Bytes::from(body.to_owned()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).into_owned();
    assert_eq!(
        status, expected,
        "case {case:?}: Route 53 {method} {path} must answer {expected}, got {status} with {text}"
    );
    text
}

/// One Route 53 Resolver operation over its `awsJson1_1` wire that must be served.
async fn resolver(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let host = format!("route53resolver.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header(http::header::HOST, host)
        .header(
            http::header::AUTHORIZATION,
            authorization("route53resolver"),
        )
        .header(http::header::CONTENT_TYPE, "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Route53Resolver.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).into_owned();
    assert_eq!(
        status, 200,
        "case {case:?}: Route 53 Resolver {operation} must be served, got {status} with {text}"
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// The estate every phase of this suite queries from.
struct Estate {
    router: MultiServiceRouter,
    /// The security group the endpoint's interfaces are behind, whose DNS rules the phases revoke
    /// and authorize again.
    endpoint_group: String,
    /// The node the probe is delivered to.
    instance: String,
}

/// Build it: the role and instance profile, the VPC and its two subnets, the security group
/// admitting DNS on both transports, the private hosted zone and its record sets, the inbound
/// Resolver endpoint on [`ENDPOINT_IPS`], and the instance that becomes the managed node the probe
/// runs on.
async fn estate(case: &str) -> Estate {
    let router = build_router();

    // The identity the machine runs as: the agent in its guest registers the node and takes the
    // commands sent to it as the role the instance profile carries.
    let trust = format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Principal\":{{\"Service\":\"{EC2_PRINCIPAL}\"}},\"Action\":\"sts:AssumeRole\"}}]}}"
    );
    iam(
        &router,
        case,
        "CreateRole",
        &[("RoleName", ROLE), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    iam(
        &router,
        case,
        "AttachRolePolicy",
        &[("RoleName", ROLE), ("PolicyArn", SSM_CORE_POLICY)],
    )
    .await;
    iam(
        &router,
        case,
        "CreateInstanceProfile",
        &[("InstanceProfileName", PROFILE)],
    )
    .await;
    iam(
        &router,
        case,
        "AddRoleToInstanceProfile",
        &[("InstanceProfileName", PROFILE), ("RoleName", ROLE)],
    )
    .await;

    // The network: a VPC of its own and one subnet per Availability Zone the endpoint sits in.
    let created = ec2(&router, case, "CreateVpc", &[("CidrBlock", VPC_CIDR)]).await;
    let vpc = opt_element(&created, "vpcId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc must mint a VPC: {created}"));
    let mut subnets = Vec::new();
    for (index, cidr) in SUBNET_CIDRS.iter().enumerate() {
        let zone = format!("{REGION}{}", ["a", "b"][index]);
        let answered = ec2(
            &router,
            case,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", cidr),
                ("AvailabilityZone", zone.as_str()),
            ],
        )
        .await;
        subnets.push(
            opt_element(&answered, "subnetId")
                .unwrap_or_else(|| panic!("case {case:?}: CreateSubnet must mint a subnet")),
        );
    }
    let answered = ec2(
        &router,
        case,
        "CreateSecurityGroup",
        &[
            ("GroupName", "socket-probe-resolver-endpoint"),
            ("GroupDescription", "DNS to the inbound Resolver endpoint"),
            ("VpcId", vpc.as_str()),
        ],
    )
    .await;
    let endpoint_group = opt_element(&answered, "groupId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateSecurityGroup must mint a group"));
    // The endpoint's own groups "must include one or more inbound rules … For inbound access, open
    // port 53" (`CreateResolverEndpointRequest$SecurityGroupIds`), on both transports DNS is
    // carried over.
    for protocol in [OVER_UDP, OVER_TCP] {
        authorize(&router, case, &endpoint_group, protocol).await;
    }

    // The private hosted zone associated with the VPC, and the record sets the queries below are
    // answered out of.
    let created = route53(
        &router,
        case,
        "POST",
        "/2013-04-01/hostedzone",
        &format!(
            "<CreateHostedZoneRequest xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <Name>{ZONE}</Name><CallerReference>socket-probe-suite</CallerReference>\
             <HostedZoneConfig><PrivateZone>true</PrivateZone></HostedZoneConfig>\
             <VPC><VPCRegion>{REGION}</VPCRegion><VPCId>{vpc}</VPCId></VPC>\
             </CreateHostedZoneRequest>"
        ),
        201,
    )
    .await;
    let zone_id = opt_element(&created, "Id")
        .unwrap_or_else(|| panic!("case {case:?}: the create must answer the zone's Id"))
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string();
    let changes = [
        ("app", "A", RECORD_ADDRESS.to_string()),
        ("ipv6", "AAAA", RECORD_ADDRESS_V6.to_string()),
        ("txt", "TXT", format!("\"{RECORD_TEXT}\"")),
    ]
    .iter()
    .map(|(label, record_type, value)| {
        format!(
            "<Change><Action>CREATE</Action><ResourceRecordSet>\
             <Name>{label}.{ZONE}</Name><Type>{record_type}</Type><TTL>300</TTL>\
             <ResourceRecords><ResourceRecord><Value>{value}</Value></ResourceRecord>\
             </ResourceRecords></ResourceRecordSet></Change>"
        )
    })
    .collect::<String>();
    route53(
        &router,
        case,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &format!(
            "<ChangeResourceRecordSetsRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <ChangeBatch><Comment>the zone's own records</Comment><Changes>{changes}</Changes>\
             </ChangeBatch></ChangeResourceRecordSetsRequest>"
        ),
        200,
    )
    .await;

    // The inbound endpoint, on an address in each subnet, behind the group authorized above.
    let answered = resolver(
        &router,
        case,
        "CreateResolverEndpoint",
        &json!({
            "CreatorRequestId": "socket-probe-suite",
            "Name": "inbound",
            "Direction": "INBOUND",
            "SecurityGroupIds": [endpoint_group],
            "IpAddresses": [
                {"SubnetId": subnets[0], "Ip": ENDPOINT_IPS[0]},
                {"SubnetId": subnets[1], "Ip": ENDPOINT_IPS[1]},
            ],
        }),
    )
    .await;
    let endpoint_id = answered["ResolverEndpoint"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create must mint an endpoint: {answered}"))
        .to_string();
    settled_endpoint(&router, case, &endpoint_id).await;

    // The node: an instance in the first subnet, running as the profile above.
    let image = image_id(&router, case).await;
    let launched = ec2(
        &router,
        case,
        "RunInstances",
        &[
            ("ImageId", image.as_str()),
            ("InstanceType", "t3.micro"),
            ("MinCount", "1"),
            ("MaxCount", "1"),
            ("SubnetId", subnets[0].as_str()),
            ("SecurityGroupId.1", endpoint_group.as_str()),
            ("IamInstanceProfile.Name", PROFILE),
        ],
    )
    .await;
    let instance = opt_element(&launched, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances must mint an instance"));
    when_managed(&router, case, &instance).await;

    Estate {
        router,
        endpoint_group,
        instance,
    }
}

/// Look again until the endpoint `endpoint_id` names reports [`OPERATIONAL`] and every address it
/// answers at is published [`ATTACHED`] — the two facts a client waiting for an inbound endpoint to
/// become usable waits for, and the addresses the probes below are sent to.
async fn settled_endpoint(router: &MultiServiceRouter, case: &str, endpoint_id: &str) {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let read = resolver(
            router,
            case,
            "GetResolverEndpoint",
            &json!({"ResolverEndpointId": endpoint_id}),
        )
        .await;
        let listed = resolver(
            router,
            case,
            "ListResolverEndpointIpAddresses",
            &json!({"ResolverEndpointId": endpoint_id}),
        )
        .await;
        let published: Vec<String> = listed["IpAddresses"]
            .as_array()
            .map(|addresses| {
                addresses
                    .iter()
                    .filter(|address| address["Status"].as_str() == Some(ATTACHED))
                    .filter_map(|address| address["Ip"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if read["ResolverEndpoint"]["Status"].as_str() == Some(OPERATIONAL)
            && published.len() == ENDPOINT_IPS.len()
        {
            for expected in ENDPOINT_IPS {
                assert!(
                    published.iter().any(|address| address == expected),
                    "case {case:?}: the endpoint must publish the address {expected} it was \
                     created on, got {published:?}"
                );
            }
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the endpoint must reach {OPERATIONAL} with every address \
             {ATTACHED}, last read {read} and {listed}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The image id the public Systems Manager parameter resolves to.
async fn image_id(router: &MultiServiceRouter, case: &str) -> String {
    let answered = ssm(
        router,
        case,
        "GetParameter",
        &json!({ "Name": AL2023_PARAMETER }),
    )
    .await;
    answered["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: GetParameter must answer an image id"))
        .to_string()
}

/// Look again until Amazon EC2 reports `instance` running — the condition a client's
/// `instance_running` waiter waits for — and then until Systems Manager reports it as a managed
/// node whose agent is responding, which is the wait a client performs before it sends a command.
async fn when_managed(router: &MultiServiceRouter, case: &str, instance: &str) {
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let described = ec2(
            router,
            case,
            "DescribeInstances",
            &[("InstanceId.1", instance)],
        )
        .await;
        let state = block_of(&described, "instanceState").unwrap_or_default();
        if elements(state, "name").iter().any(|name| name == RUNNING) {
            break;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: Amazon EC2 must report {instance} {RUNNING}, last read {described}"
        );
        tokio::time::sleep(LOOK).await;
    }
    loop {
        let reported = ssm(
            router,
            case,
            "DescribeInstanceInformation",
            &json!({ "Filters": [{ "Key": "InstanceIds", "Values": [instance] }] }),
        )
        .await;
        let online = reported["InstanceInformationList"]
            .as_array()
            .is_some_and(|listed| {
                listed
                    .iter()
                    .any(|node| node["PingStatus"].as_str() == Some(ONLINE))
            });
        if online {
            return;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: Systems Manager must report {instance} {ONLINE}, last read {reported}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Authorize DNS on `protocol` from the whole VPC into `group`.
async fn authorize(router: &MultiServiceRouter, case: &str, group: &str, protocol: &str) {
    ec2(
        router,
        case,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", group),
            ("IpPermissions.1.IpProtocol", protocol),
            ("IpPermissions.1.FromPort", "53"),
            ("IpPermissions.1.ToPort", "53"),
            ("IpPermissions.1.IpRanges.1.CidrIp", VPC_CIDR),
        ],
    )
    .await;
}

/// Revoke that same rule, which is the one change a denial phase makes.
async fn revoke(router: &MultiServiceRouter, case: &str, group: &str, protocol: &str) {
    ec2(
        router,
        case,
        "RevokeSecurityGroupIngress",
        &[
            ("GroupId", group),
            ("IpPermissions.1.IpProtocol", protocol),
            ("IpPermissions.1.FromPort", "53"),
            ("IpPermissions.1.ToPort", "53"),
            ("IpPermissions.1.IpRanges.1.CidrIp", VPC_CIDR),
        ],
    )
    .await;
}

/// One probe: the transport it is carried over, the address it is sent to, and the name and type it
/// asks for.
#[derive(Debug, Clone)]
struct Probe {
    case: &'static str,
    protocol: &'static str,
    server: String,
    name: String,
    record_type: u64,
}

/// A probe for `name` of `record_type` sent to `server` over `protocol`.
fn probe(
    case: &'static str,
    protocol: &'static str,
    server: &str,
    name: &str,
    record_type: u64,
) -> Probe {
    Probe {
        case,
        protocol,
        server: server.to_string(),
        name: name.to_string(),
        record_type,
    }
}

impl Probe {
    /// The one word the program reads this probe as.
    fn spec(&self) -> String {
        format!(
            "{},{},{},{}",
            self.protocol, self.server, self.name, self.record_type
        )
    }
}

/// What the program reported for one query: no response code at all for a query nothing answered,
/// beside the error its socket raised for that one.
#[derive(Debug)]
struct Reported {
    rcode: Option<u64>,
    answers: Vec<String>,
    /// What the socket raised where nothing came back, and empty for a query that was answered.
    error: String,
}

/// Send `commands` to the guest of `instance` as one shell script, and look again until the
/// invocation has reached a terminal status — answering the whole `GetCommandInvocation` report,
/// which is what a client reads the program's streams and its exit code out of.
async fn ran_in_guest(
    router: &MultiServiceRouter,
    case: &str,
    instance: &str,
    commands: &[String],
) -> Value {
    let sent = ssm(
        router,
        case,
        "SendCommand",
        &json!({
            "DocumentName": SHELL_DOCUMENT,
            "InstanceIds": [instance],
            "Parameters": { "commands": commands },
        }),
    )
    .await;
    let command_id = sent["Command"]["CommandId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: SendCommand must mint a command id: {sent}"))
        .to_string();
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let reported = ssm(
            router,
            case,
            "GetCommandInvocation",
            &json!({ "CommandId": command_id, "InstanceId": instance }),
        )
        .await;
        if reported["Status"]
            .as_str()
            .is_some_and(|status| TERMINAL_STATUSES.contains(&status))
        {
            return reported;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the invocation of {command_id} must reach a terminal status, last \
             read {reported}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Send `probes` from inside the VPC — as the program the script writes and runs in the node's
/// guest — and answer what it reported for each.
async fn probed(estate: &Estate, case: &str, probes: &[Probe]) -> Vec<Reported> {
    let mut commands = vec![format!("cat > {PROBE_PATH} <<'{HEREDOC_TAG}'")];
    commands.extend(PROBE_SOURCE.lines().map(str::to_string));
    commands.push(HEREDOC_TAG.to_string());
    let specs: Vec<String> = probes.iter().map(Probe::spec).collect();
    commands.push(format!("python3 {PROBE_PATH} {}", specs.join(" ")));

    let report = ran_in_guest(&estate.router, case, &estate.instance, &commands).await;
    assert_eq!(
        report["Status"].as_str(),
        Some(SUCCESS_STATUS),
        "case {case:?}: the probe must run to completion in the guest, got {report}"
    );
    let written = report["StandardOutputContent"].as_str().unwrap_or_default();
    specs
        .iter()
        .map(|spec| {
            let prefix = format!("{RESULT_PREFIX}{spec} ");
            let line = written
                .lines()
                .find_map(|line| line.strip_prefix(prefix.as_str()))
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected the program to report {spec:?}, got \
                         {written:?} with {report}"
                    )
                });
            let answered: Value = serde_json::from_str(line).unwrap_or_else(|error| {
                panic!("case {case:?}: expected a document for {spec:?}, got {line:?}: {error}")
            });
            Reported {
                rcode: answered["rcode"].as_u64(),
                answers: answered["answers"]
                    .as_array()
                    .map(|values| {
                        values
                            .iter()
                            .map(|value| value.as_str().unwrap_or_default().to_string())
                            .collect()
                    })
                    .unwrap_or_default(),
                error: answered["error"].as_str().unwrap_or_default().to_string(),
            }
        })
        .collect()
}

/// Assert that every probe of `rows` was answered with the response code and the answer section the
/// row states.
fn answered_as(reported: &[Reported], rows: &[(Probe, u64, Vec<String>)]) {
    assert_eq!(
        reported.len(),
        rows.len(),
        "expected one outcome per row, got {reported:?} for {} rows",
        rows.len()
    );
    for ((probe, code, values), answered) in rows.iter().zip(reported) {
        assert_eq!(
            answered.rcode,
            Some(*code),
            "case {:?}: expected response code {code}, got {answered:?}",
            probe.case
        );
        assert_eq!(
            &answered.answers, values,
            "case {:?}: expected the answer section {values:?}, got {answered:?}",
            probe.case
        );
    }
}

/// Assert that every probe of `denied` was DROPPED: nothing came back at all, which is the wait
/// its socket ran out — and not a refusal, which is what a client would read as an answer of
/// sorts.
fn dropped(reported: &[Reported], denied: &[Probe]) {
    assert_eq!(
        reported.len(),
        denied.len(),
        "expected one outcome per denied probe, got {reported:?} for {} probes",
        denied.len()
    );
    for (probe, answered) in denied.iter().zip(reported) {
        assert_eq!(
            answered.rcode, None,
            "case {:?}: a denied query is answered with nothing at all, got {answered:?}",
            probe.case
        );
        assert!(
            answered.answers.is_empty(),
            "case {:?}: a denied query carries no answer, got {answered:?}",
            probe.case
        );
        assert!(
            answered.error.contains(TIMED_OUT) && !answered.error.contains(REFUSED),
            "case {:?}: a dropped query is the wait running out and never a refusal, got \
             {answered:?}",
            probe.case
        );
    }
}

/// The probes of `rows`, in order.
fn probes_of(rows: &[(Probe, u64, Vec<String>)]) -> Vec<Probe> {
    rows.iter().map(|(probe, _, _)| probe.clone()).collect()
}

/// RULE: an inbound Resolver endpoint that settled OPERATIONAL answers, at each address it
/// published, the private hosted zones associated with its VPC — for a program inside that VPC
/// which opens the socket itself, over a datagram and over a connection alike — and so does the
/// VPC's own resolver.
#[tokio::test]
async fn an_inbound_endpoints_published_addresses_answer_a_node_guests_socket_queries() {
    let case = "the node guest's socket queries";
    let estate = estate(case).await;

    // (the probe, the response code it must answer, the values its answer section must carry)
    let rows: Vec<(Probe, u64, Vec<String>)> = vec![
        (
            probe(
                "the endpoint's first published address, over a datagram",
                OVER_UDP,
                ENDPOINT_IPS[0],
                &format!("app.{ZONE}"),
                TYPE_A,
            ),
            RCODE_NOERROR,
            vec![RECORD_ADDRESS.to_string()],
        ),
        (
            probe(
                "the endpoint's second published address, over a datagram",
                OVER_UDP,
                ENDPOINT_IPS[1],
                &format!("app.{ZONE}"),
                TYPE_A,
            ),
            RCODE_NOERROR,
            vec![RECORD_ADDRESS.to_string()],
        ),
        (
            probe(
                "the endpoint's first published address, over a connection",
                OVER_TCP,
                ENDPOINT_IPS[0],
                &format!("app.{ZONE}"),
                TYPE_A,
            ),
            RCODE_NOERROR,
            vec![RECORD_ADDRESS.to_string()],
        ),
        (
            probe(
                "the endpoint's second published address, over a connection",
                OVER_TCP,
                ENDPOINT_IPS[1],
                &format!("app.{ZONE}"),
                TYPE_A,
            ),
            RCODE_NOERROR,
            vec![RECORD_ADDRESS.to_string()],
        ),
        (
            probe(
                "the zone's own AAAA record",
                OVER_UDP,
                ENDPOINT_IPS[0],
                &format!("ipv6.{ZONE}"),
                TYPE_AAAA,
            ),
            RCODE_NOERROR,
            vec![RECORD_ADDRESS_V6_AS_READ.to_string()],
        ),
        (
            probe(
                "the zone's own TXT record",
                OVER_UDP,
                ENDPOINT_IPS[0],
                &format!("txt.{ZONE}"),
                TYPE_TXT,
            ),
            RCODE_NOERROR,
            vec![RECORD_TEXT.to_string()],
        ),
        (
            probe(
                "a name under the zone it holds nothing at",
                OVER_UDP,
                ENDPOINT_IPS[0],
                &format!("absent.{ZONE}"),
                TYPE_A,
            ),
            RCODE_NXDOMAIN,
            Vec::new(),
        ),
        (
            probe(
                "the VPC's own range plus two",
                OVER_UDP,
                VPC_RANGE_RESOLVER,
                &format!("app.{ZONE}"),
                TYPE_A,
            ),
            RCODE_NOERROR,
            vec![RECORD_ADDRESS.to_string()],
        ),
        (
            probe(
                "the link-local resolver of the VPC",
                OVER_UDP,
                LINK_LOCAL_RESOLVER,
                &format!("app.{ZONE}"),
                TYPE_A,
            ),
            RCODE_NOERROR,
            vec![RECORD_ADDRESS.to_string()],
        ),
    ];
    let reported = probed(&estate, case, &probes_of(&rows)).await;
    answered_as(&reported, &rows);
}

/// RULE: the gate on the way in is per PROTOCOL: a query to an endpoint address is delivered only
/// while a security group on that endpoint admits the query's own protocol and port, so revoking
/// the DNS rule of one transport drops every query carried by it — nothing comes back at all —
/// while the other transport's queries, and the VPC's own resolver which no security group gates,
/// go on answering; authorizing the rule again admits them.
#[tokio::test]
async fn the_endpoint_groups_rules_decide_each_transports_query_from_the_guest() {
    let case = "the gated socket queries of a managed node";
    let estate = estate(case).await;

    // The datagram rule alone is revoked: the datagram queries to both of the endpoint's addresses
    // are dropped, and the connection's and the VPC's own resolver's are untouched.
    revoke(&estate.router, case, &estate.endpoint_group, OVER_UDP).await;
    let denied = [
        probe(
            "the datagram query whose rule was revoked",
            OVER_UDP,
            ENDPOINT_IPS[0],
            &format!("app.{ZONE}"),
            TYPE_A,
        ),
        probe(
            "the second address of the same endpoint, behind the same group",
            OVER_UDP,
            ENDPOINT_IPS[1],
            &format!("app.{ZONE}"),
            TYPE_A,
        ),
    ];
    let served: Vec<(Probe, u64, Vec<String>)> = vec![
        (
            probe(
                "the query on the transport whose rule is still there",
                OVER_TCP,
                ENDPOINT_IPS[0],
                &format!("app.{ZONE}"),
                TYPE_A,
            ),
            RCODE_NOERROR,
            vec![RECORD_ADDRESS.to_string()],
        ),
        (
            probe(
                "the VPC's own resolver, which no security group gates",
                OVER_UDP,
                LINK_LOCAL_RESOLVER,
                &format!("app.{ZONE}"),
                TYPE_A,
            ),
            RCODE_NOERROR,
            vec![RECORD_ADDRESS.to_string()],
        ),
    ];
    let mut asked: Vec<Probe> = denied.to_vec();
    asked.extend(probes_of(&served));
    let reported = probed(&estate, case, &asked).await;
    dropped(&reported[..denied.len()], &denied);
    answered_as(&reported[denied.len()..], &served);

    // The connection rule revoked as well: now neither transport reaches the endpoint, and the
    // VPC's own resolver still answers.
    revoke(&estate.router, case, &estate.endpoint_group, OVER_TCP).await;
    let both = [
        probe(
            "the connection query once its rule is revoked too",
            OVER_TCP,
            ENDPOINT_IPS[0],
            &format!("app.{ZONE}"),
            TYPE_A,
        ),
        probe(
            "the datagram query, still revoked",
            OVER_UDP,
            ENDPOINT_IPS[0],
            &format!("app.{ZONE}"),
            TYPE_A,
        ),
    ];
    let reported = probed(&estate, case, &both).await;
    dropped(&reported, &both);

    // The datagram rule authorized again admits the datagram query and nothing else: the
    // connection's rule is still revoked, so its query is still dropped.
    authorize(&estate.router, case, &estate.endpoint_group, OVER_UDP).await;
    let restored: Vec<(Probe, u64, Vec<String>)> = vec![(
        probe(
            "the datagram rule authorized again",
            OVER_UDP,
            ENDPOINT_IPS[0],
            &format!("app.{ZONE}"),
            TYPE_A,
        ),
        RCODE_NOERROR,
        vec![RECORD_ADDRESS.to_string()],
    )];
    let still_denied = probe(
        "the connection query whose rule was not authorized again",
        OVER_TCP,
        ENDPOINT_IPS[0],
        &format!("app.{ZONE}"),
        TYPE_A,
    );
    let mut asked = probes_of(&restored);
    asked.push(still_denied.clone());
    let reported = probed(&estate, case, &asked).await;
    answered_as(&reported[..restored.len()], &restored);
    dropped(
        &reported[restored.len()..],
        ::std::slice::from_ref(&still_denied),
    );

    // ... and authorizing it too admits the connection's query again.
    authorize(&estate.router, case, &estate.endpoint_group, OVER_TCP).await;
    let again: Vec<(Probe, u64, Vec<String>)> = vec![(
        probe(
            "the connection rule authorized again",
            OVER_TCP,
            ENDPOINT_IPS[0],
            &format!("app.{ZONE}"),
            TYPE_A,
        ),
        RCODE_NOERROR,
        vec![RECORD_ADDRESS.to_string()],
    )];
    let reported = probed(&estate, case, &probes_of(&again)).await;
    answered_as(&reported, &again);
}
