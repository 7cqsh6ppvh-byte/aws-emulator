// SPDX-License-Identifier: CC0-1.0

//! A PRIVATE hosted zone shared through a Route 53 Profile, observed the only way such a share
//! can be: a DNS query asked from INSIDE the VPC the Profile is associated with.
//!
//! RULE: the Resolver of a VPC answers a query out of every private hosted zone that REACHES
//! that VPC — the zones associated with the VPC, and the zones a Route 53 Profile associated
//! with it carries ("with Amazon Route 53 Profiles you can share Route 53 configurations with
//! VPCs", `Route53Profiles`, and a private hosted zone is one of the configurations a Profile
//! carries, `ProfileResourceAssociation$ResourceType`) — and out of no other zone of the
//! account. A zone reaches the VPC through a Profile once both halves of the path are in force:
//! the resource association that added the zone to the Profile reports `COMPLETE`, and the
//! Profile is associated with the VPC. From then on the zone's names are answered inside that
//! VPC exactly as a directly associated zone's are — the record sets the zone publishes, each
//! with a TTL no greater than the record set's own — while a private zone the Profile was never
//! given stays a name no zone of the VPC holds; removing the Profile association takes the
//! share away again.
//!
//! That is the only OBSERVABLE proof the share took effect: no API reports what a VPC's
//! Resolver answers. Five crates have to agree for it to hold — Amazon EC2 owns the two VPCs,
//! the subnet and the interface the function is attached through, Route 53 owns the private
//! hosted zones, their VPC associations and their record sets, Route 53 Profiles owns the
//! Profile and its two kinds of association, Route 53 Resolver owns the in-VPC DNS data plane
//! the query reaches, and Lambda runs the handler whose query reaches it — so the suite lives
//! here.
//!
//! The rows differ along what the rule generalises over: how many records the answered record
//! set holds (one, two), the record set's own TTL (two different ones), the record type asked
//! for (`A`, `AAAA`) and the type the zone holds at the name (an `A` record set, a `CNAME` that
//! chains onto one), a name the shared zone holds nothing at, a name of a private zone of the
//! same account that the Profile was NOT given, and a public name no zone holds at all. Each
//! row is asked in THREE phases — before the Profile shares the zone, while it does, and after
//! the Profile is disassociated from the VPC — so what is asserted is the DIFFERENCE the share
//! makes and never one static answer. While the share is in force every row is asked over both
//! transports the Resolver answers on (a datagram, and a connection to the DNS port, which is
//! where a reply too large for a datagram is read) and at both addresses it answers at.
//!
//! Every VPC, subnet, security group, hosted zone, record set, Profile and association below
//! was minted by the service that owns it and read back out of that service's own answer; the
//! only values written by hand are the ones a request carries.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{elements, form_encode, opt_element};

/// The Region every request here is signed for.
const REGION: &str = "us-west-2";

/// The EC2 API version an `ec2Query` form body names.
const EC2_API_VERSION: &str = "2016-11-15";

/// The network the zones are HOMED on: the VPC both private hosted zones are associated with,
/// and the only VPC either of them is associated with. No query is asked from here — it exists
/// so the zones' own associations cannot account for any answer the VPC under test gives.
const HOME_VPC_CIDR: &str = "10.64.0.0/16";

/// The network under test: the VPC the Profile is associated with, the subnet the probe
/// function's interface is placed in, and the two addresses that VPC's Resolver answers at —
/// "the 169.254.169.253 IP address, or the reserved IP address at the base of the VPC network
/// range plus two" (`ModifyVpcAttributeRequest$EnableDnsSupport`).
const VPC_CIDR: &str = "10.65.0.0/16";
/// See [`VPC_CIDR`].
const SUBNET_CIDR: &str = "10.65.1.0/24";
/// See [`VPC_CIDR`].
const AVAILABILITY_ZONE: &str = "us-west-2a";
/// See [`VPC_CIDR`].
const LINK_LOCAL_RESOLVER: &str = "169.254.169.253";
/// See [`VPC_CIDR`].
const RANGE_RESOLVER: &str = "10.65.0.2";

/// The two private hosted zones of the account, both homed on the home VPC: the one added to
/// the Profile, and the one deliberately left out of it.
///
/// Both sit under a top-level domain the root zone never delegates (RFC 6761 §6 reserves
/// `test`), which is what a private zone's name usually is: a name nothing outside the VPCs
/// reaching the zone could answer, so a name of either zone asked where the zone does not reach
/// is one the recursion establishes does not exist.
const SHARED_ZONE: &str = "shared.profiles.test";
/// See [`SHARED_ZONE`].
const WITHHELD_ZONE: &str = "withheld.profiles.test";

/// The names the shared zone publishes, the addresses they stand for and the TTLs their record
/// sets carry — each inside `ResourceRecordSet$TTL`'s modelled `0..=172800`.
///
/// `APP_NAME` holds TWO records, `API_NAME` one and a different TTL, and `ALIAS_NAME` is a
/// `CNAME` onto `APP_NAME`, so the answers differ in count, in TTL and in the type the zone
/// holds at the name asked for.
const APP_NAME: &str = "app.shared.profiles.test";
/// See [`APP_NAME`].
const APP_ADDRESSES: [&str; 2] = ["10.64.1.11", "10.64.1.12"];
/// See [`APP_NAME`].
const APP_TTL: u64 = 60;
/// See [`APP_NAME`].
const API_NAME: &str = "api.shared.profiles.test";
/// See [`APP_NAME`].
const API_ADDRESS: &str = "10.64.1.21";
/// See [`APP_NAME`].
const API_TTL: u64 = 300;
/// See [`APP_NAME`].
const ALIAS_NAME: &str = "www.shared.profiles.test";
/// See [`APP_NAME`].
const ALIAS_TTL: u64 = 120;
/// A name under the shared zone the zone holds no record set at.
const ABSENT_NAME: &str = "nothing.shared.profiles.test";

/// The name the WITHHELD zone publishes: a name of a private hosted zone of the same account,
/// homed on the same home VPC, that the Profile was never given.
const WITHHELD_NAME: &str = "app.withheld.profiles.test";
/// See [`WITHHELD_NAME`].
const WITHHELD_ADDRESS: &str = "10.64.2.31";
/// See [`WITHHELD_NAME`].
const WITHHELD_TTL: u64 = 60;

/// A name under a domain somebody owns and the root zone does delegate: a name no zone of the
/// account holds, which the Resolver recurses for and this emulator can establish nothing
/// about. It is the control that a share pushes no name but the zone's own.
const DELEGATED_NAME: &str = "broker.example.com";

/// The DNS record types a probe asks for, as RFC 1035 numbers them.
const TYPE_A: u64 = 1;
/// See [`TYPE_A`].
const TYPE_AAAA: u64 = 28;
/// See [`TYPE_A`].
const TYPE_CNAME: u64 = 5;

/// The response codes a reply carries, as RFC 1035 §4.1.1 numbers them.
const RCODE_NOERROR: u64 = 0;
/// See [`RCODE_NOERROR`].
const RCODE_SERVFAIL: u64 = 2;
/// See [`RCODE_NOERROR`].
const RCODE_NXDOMAIN: u64 = 3;

/// The transports the Resolver answers a query on: a datagram, and a connection to the DNS
/// port, where each message is prefixed by its own two-byte length.
const OVER_UDP: &str = "udp";
/// See [`OVER_UDP`].
const OVER_TCP: &str = "tcp";

/// The stack, the execution role and the function that carry the probe.
const STACK: &str = "xsvc-r53p-shared-zone";
/// See [`STACK`].
const EXEC_ROLE: &str = "xsvc-r53p-shared-zone-exec";
/// See [`STACK`].
const FUNCTION: &str = "xsvc-r53p-shared-zone-probe";

/// The `StackStatus` the probe stack must reach, and the suffix of every status that is an
/// operation still in flight.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
/// See [`CREATE_COMPLETE`].
const IN_PROGRESS: &str = "_IN_PROGRESS";

/// The terminal status both kinds of Profile association report once the work their call
/// started is done.
const COMPLETE: &str = "COMPLETE";

/// The status a Route 53 change reports once it has propagated: "INSYNC indicates that the
/// changes have replicated to all Amazon Route 53 DNS servers" (`ChangeInfo$Status`).
const INSYNC: &str = "INSYNC";

/// How long one invocation is given, as the function's own `Timeout`, and how much memory it is
/// configured with. Both generous: what is under test is what the Resolver answers, never how
/// fast an interpreter gets through a handler.
const FUNCTION_TIMEOUT: u64 = 120;
/// See [`FUNCTION_TIMEOUT`].
const FUNCTION_MEMORY: u64 = 3_008;

/// How often to look while waiting for work a service's own clock owes — a stack completing, a
/// function reaching `Active`, a change replicating, an association settling — and how long to
/// keep looking. Nothing here sleeps for a fixed span: every wait is for the CONDITION, and the
/// deadline is generous so a loaded host cannot decide the outcome.
const LOOK: Duration = Duration::from_millis(25);
/// See [`LOOK`].
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// The handler every phase runs: for each probe the event names it frames one DNS query, sends
/// it to the Resolver address the probe names over the transport the probe names, and reports
/// the reply it read back — its response code, its answer count and one entry per record of the
/// answer section.
///
/// The DNS messages are framed and read by the handler itself, so what is asserted is a real
/// exchange on a socket inside the VPC rather than a shape this emulator agreed with itself.
const PROBE_HANDLER: &str = r#"
import socket
import struct

# How long one exchange waits for its reply. Generous for an answer served in this same
# process, and no row measures a span: the invocation's own Timeout bounds every wait besides.
WAIT = 10


def _name_bytes(name):
    labels = [label for label in name.rstrip(".").split(".") if label]
    return b"".join(bytes([len(label)]) + label.encode("ascii") for label in labels) + b"\x00"


def _query(name, kind, qid):
    header = struct.pack(">HHHHHH", qid, 0x0100, 1, 0, 0, 0)
    return header + _name_bytes(name) + struct.pack(">HH", kind, 1)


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


def _records(reply):
    pos = 12
    for _ in range(int.from_bytes(reply[4:6], "big")):
        pos = _skip_name(reply, pos) + 4
    answered = []
    for _ in range(int.from_bytes(reply[6:8], "big")):
        pos = _skip_name(reply, pos)
        kind = int.from_bytes(reply[pos : pos + 2], "big")
        ttl = int.from_bytes(reply[pos + 4 : pos + 8], "big")
        length = int.from_bytes(reply[pos + 8 : pos + 10], "big")
        start = pos + 10
        pos = start + length
        if kind == 1 and length == 4:
            value = ".".join(str(octet) for octet in reply[start:pos])
        else:
            value = _read_name(reply, start)
        answered.append({"type": kind, "ttl": ttl, "value": value})
    return answered


def _read(reply, peer):
    return {
        "id": int.from_bytes(reply[0:2], "big"),
        "rcode": reply[3] & 0x0F,
        "ancount": int.from_bytes(reply[6:8], "big"),
        "records": _records(reply),
        "peer": list(peer),
    }


def _over_udp(resolver, name, kind, qid):
    """One query carried as a DATAGRAM, which is how a resolver is asked by default."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.settimeout(WAIT)
    try:
        sock.sendto(_query(name, kind, qid), (resolver, 53))
        reply, peer = sock.recvfrom(1024)
    except OSError as failed:
        return {"rcode": None, "errno": failed.errno, "error": str(failed)}
    finally:
        sock.close()
    return _read(reply, peer)


def _over_tcp(resolver, name, kind, qid):
    """The same query carried on a CONNECTION to the DNS port, where each message is prefixed
    by its own two-byte length (RFC 1035 section 4.2.2)."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.settimeout(WAIT)
    try:
        sock.connect((resolver, 53))
        asked = _query(name, kind, qid)
        sock.sendall(struct.pack(">H", len(asked)) + asked)
        prefix = b""
        while len(prefix) < 2:
            more = sock.recv(2 - len(prefix))
            if not more:
                raise OSError("the resolver closed the connection before its reply")
            prefix += more
        expected = struct.unpack(">H", prefix)[0]
        reply = b""
        while len(reply) < expected:
            more = sock.recv(expected - len(reply))
            if not more:
                raise OSError("the resolver closed the connection inside its reply")
            reply += more
        peer = sock.getpeername()
    except OSError as failed:
        return {"rcode": None, "errno": failed.errno, "error": str(failed)}
    finally:
        sock.close()
    return _read(reply, peer)


def probe(event, context):
    results = []
    for index, asked in enumerate(event["probes"]):
        qid = 0x700 + index
        if asked["transport"] == "tcp":
            results.append(_over_tcp(asked["resolver"], asked["name"], int(asked["type"]), qid))
        else:
            results.append(_over_udp(asked["resolver"], asked["name"], int(asked["type"]), qid))
    return {"results": results}
"#;

/// The module and attribute the deployment package carries that handler as.
const HANDLER: &str = "index.probe";

/// The emulator as it is ASSEMBLED, on one engine: every service this suite drives is the one
/// the router mounts, so the zones the Resolver answers out of are the ones Route 53 holds and
/// the Profiles it reads are the ones Route 53 Profiles holds.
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

/// One form-encoded (`ec2Query` / `awsQuery`) call, as its status and its XML body.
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
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One Amazon EC2 call that must be served, as its XML body.
async fn ec2(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, text) = form_call(router, "ec2", EC2_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "setup: Amazon EC2 {action} must be served, got {status} with {text}"
    );
    text
}

/// One CloudFormation call, as its status and its XML body.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    form_call(router, "cloudformation", "2010-05-15", action, members).await
}

/// One Route 53 call over its `restXml` wire, as its status and its body.
async fn route53(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: &str,
) -> (u16, String) {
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
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One Route 53 Profiles call over its `restJson1` wire, as its status and its parsed body.
async fn profiles(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let host = format!("route53profiles.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header(http::header::HOST, host)
        .header(http::header::AUTHORIZATION, authorization("route53profiles"));
    if body.is_some() {
        builder = builder.header(http::header::CONTENT_TYPE, "application/json");
    }
    let request = builder
        .body(Bytes::from(
            body.map_or_else(Vec::new, |document| document.to_string().into_bytes()),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Route 53 Profiles call that must be served, as its parsed body.
async fn profiles_ok(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Value {
    let (status, parsed) = profiles(router, method, path, body).await;
    assert!(
        (200..300).contains(&status),
        "setup: Route 53 Profiles {method} {path} must be served, got {status} with {parsed}"
    );
    parsed
}

/// One AWS Lambda `restJson1` call, as its status, its headers and its parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, http::HeaderMap, Value) {
    let host = format!("lambda.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header(http::header::HOST, host)
        .header(http::header::AUTHORIZATION, authorization("lambda"))
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(Bytes::from(
            body.map_or_else(Vec::new, |document| document.to_string().into_bytes()),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    let parsed: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned()))
    };
    (parts.status.as_u16(), parts.headers, parsed)
}

/// The string member `member` of the object `document` reports under `wrapper`.
fn member_of(document: &Value, wrapper: &str, member: &str) -> String {
    let held = document
        .pointer(&format!("/{wrapper}/{member}"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup: the answer must report {wrapper}.{member}: {document}"));
    assert!(
        !held.is_empty(),
        "setup: {wrapper}.{member} must not be empty: {document}"
    );
    held.to_string()
}

/// One record set of a zone, as the `ChangeResourceRecordSets` body below writes it.
struct Published {
    /// The owner name the record set stands at.
    name: &'static str,
    /// Its type (`A`, `CNAME`).
    kind: &'static str,
    /// The TTL it carries.
    ttl: u64,
    /// Its values, in the order the record set holds them.
    values: Vec<&'static str>,
}

/// The record sets the SHARED zone publishes.
fn shared_zone_records() -> Vec<Published> {
    vec![
        Published {
            name: APP_NAME,
            kind: "A",
            ttl: APP_TTL,
            values: APP_ADDRESSES.to_vec(),
        },
        Published {
            name: API_NAME,
            kind: "A",
            ttl: API_TTL,
            values: vec![API_ADDRESS],
        },
        Published {
            name: ALIAS_NAME,
            kind: "CNAME",
            ttl: ALIAS_TTL,
            values: vec![APP_NAME],
        },
    ]
}

/// The record set the WITHHELD zone publishes.
fn withheld_zone_records() -> Vec<Published> {
    vec![Published {
        name: WITHHELD_NAME,
        kind: "A",
        ttl: WITHHELD_TTL,
        values: vec![WITHHELD_ADDRESS],
    }]
}

/// Create one private hosted zone homed on `home_vpc` alone, publish `records` in it, wait until
/// the change has replicated, and answer the BARE zone id Route 53 minted.
async fn private_zone(
    router: &MultiServiceRouter,
    apex: &str,
    home_vpc: &str,
    records: &[Published],
) -> String {
    let (status, created) = route53(
        router,
        "POST",
        "/2013-04-01/hostedzone",
        &format!(
            "<CreateHostedZoneRequest xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <Name>{apex}</Name><CallerReference>{STACK}-{apex}</CallerReference>\
             <HostedZoneConfig><PrivateZone>true</PrivateZone></HostedZoneConfig>\
             <VPC><VPCRegion>{REGION}</VPCRegion><VPCId>{home_vpc}</VPCId></VPC>\
             </CreateHostedZoneRequest>"
        ),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup: CreateHostedZone({apex}) must answer 201, got {status} with {created}"
    );
    let zone_id = opt_element(&created, "Id")
        .unwrap_or_else(|| panic!("setup: the create of {apex} must answer the zone's Id"))
        .trim_start_matches("/hostedzone/")
        .to_string();
    let changes = records
        .iter()
        .map(|record| {
            let values = record
                .values
                .iter()
                .map(|value| format!("<ResourceRecord><Value>{value}</Value></ResourceRecord>"))
                .collect::<Vec<String>>()
                .join("");
            format!(
                "<Change><Action>UPSERT</Action><ResourceRecordSet><Name>{}</Name>\
                 <Type>{}</Type><TTL>{}</TTL><ResourceRecords>{values}</ResourceRecords>\
                 </ResourceRecordSet></Change>",
                record.name, record.kind, record.ttl
            )
        })
        .collect::<Vec<String>>()
        .join("");
    let (status, submitted) = route53(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &format!(
            "<ChangeResourceRecordSetsRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <ChangeBatch><Comment>the zone's own records</Comment><Changes>{changes}</Changes>\
             </ChangeBatch></ChangeResourceRecordSetsRequest>"
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: ChangeResourceRecordSets({apex}) must be served, got {status} with {submitted}"
    );
    let change_id = opt_element(&submitted, "Id")
        .unwrap_or_else(|| panic!("setup: the change in {apex} must report its Id"))
        .trim_start_matches("/change/")
        .to_string();
    // The documented way to know a change is published: "GetChange … INSYNC indicates that the
    // changes have replicated to all Amazon Route 53 DNS servers".
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, read) =
            route53(router, "GET", &format!("/2013-04-01/change/{change_id}"), "").await;
        assert_eq!(
            status, 200,
            "setup: GetChange({change_id}) must be served, got {status} with {read}"
        );
        if opt_element(&read, "Status").as_deref() == Some(INSYNC) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the change in {apex} must replicate, it still reports {read}"
        );
        tokio::time::sleep(LOOK).await;
    }
    // The zone is homed on the home VPC and on nothing else, so NO association of the zone's
    // own can account for an answer the VPC under test gives below.
    let (status, held) = route53(
        router,
        "GET",
        &format!("/2013-04-01/hostedzone/{zone_id}"),
        "",
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: GetHostedZone({zone_id}) must be served, got {status} with {held}"
    );
    assert_eq!(
        elements(&held, "VPCId"),
        vec![home_vpc.to_string()],
        "setup: {apex} must be associated with the home VPC alone, got {held}"
    );
    zone_id
}

/// The ARN of the hosted zone `zone_id`, as a Profile's `ResourceArn` carries one: Route 53 is a
/// global service, so neither the region nor the account field of one of its resource ARNs is
/// populated — "`aws:SourceArn: arn:aws:route53:::hostedzone/hosted zone ID`"
/// (`CreateQueryLoggingConfig`).
fn hosted_zone_arn(zone_id: &str) -> String {
    format!("arn:aws:route53:::hostedzone/{zone_id}")
}

/// The network under test, as Amazon EC2 minted it.
struct Network {
    /// `Vpc$VpcId` — the VPC the Profile is associated with.
    vpc: String,
    /// `Subnet$SubnetId` the probe function's interface is placed in.
    subnet: String,
    /// `SecurityGroup$GroupId` the probe function carries.
    group: String,
}

/// Create the home VPC and the network under test through Amazon EC2's own operations.
async fn ec2_networks(router: &MultiServiceRouter) -> (String, Network) {
    let home = opt_element(
        &ec2(router, "CreateVpc", &[("CidrBlock", HOME_VPC_CIDR)]).await,
        "vpcId",
    )
    .expect("setup: CreateVpc must mint the home VPC");
    let vpc = opt_element(
        &ec2(router, "CreateVpc", &[("CidrBlock", VPC_CIDR)]).await,
        "vpcId",
    )
    .expect("setup: CreateVpc must mint the VPC under test");
    let subnet = opt_element(
        &ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", SUBNET_CIDR),
                ("AvailabilityZone", AVAILABILITY_ZONE),
            ],
        )
        .await,
        "subnetId",
    )
    .expect("setup: CreateSubnet must mint the subnet");
    let group = opt_element(
        &ec2(
            router,
            "CreateSecurityGroup",
            &[
                ("VpcId", vpc.as_str()),
                ("GroupName", &format!("{STACK}-group")),
                ("GroupDescription", "the group the probe function carries"),
            ],
        )
        .await,
        "groupId",
    )
    .expect("setup: CreateSecurityGroup must mint the group");
    assert_ne!(
        home, vpc,
        "setup: the zones' home VPC and the VPC under test must be two VPCs, got {home} twice"
    );
    (
        home,
        Network {
            vpc,
            subnet,
            group,
        },
    )
}

/// The template the suite deploys: the execution role, and the probe function ATTACHED to the
/// VPC under test. The inline source is archived into the deployment package by CloudFormation,
/// which is how a function whose handler is written here comes to exist.
fn stack_template(network: &Network) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            "ExecRole": {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": EXEC_ROLE,
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                    // The interface calls attaching a function to a VPC takes, which is what
                    // the managed `AWSLambdaVPCAccessExecutionRole` policy grants.
                    "Policies": [{
                        "PolicyName": "vpc-access",
                        "PolicyDocument": {
                            "Version": "2012-10-17",
                            "Statement": [{
                                "Effect": "Allow",
                                "Action": [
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
                    "FunctionName": FUNCTION,
                    "Runtime": "python3.12",
                    "Handler": HANDLER,
                    "Role": {"Fn::GetAtt": ["ExecRole", "Arn"]},
                    "Timeout": FUNCTION_TIMEOUT,
                    "MemorySize": FUNCTION_MEMORY,
                    "VpcConfig": {
                        "SubnetIds": [network.subnet],
                        "SecurityGroupIds": [network.group],
                    },
                    "Code": {"ZipFile": PROBE_HANDLER},
                },
            },
        },
    })
    .to_string()
}

/// Deploy that stack, wait for `CREATE_COMPLETE`, and wait until Lambda reports the probe
/// `Active` and attached to the VPC under test.
async fn deploy(router: &MultiServiceRouter, network: &Network) {
    let template = stack_template(network);
    let (status, answered) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", STACK),
            ("TemplateBody", &template),
            ("Capabilities.member.1", "CAPABILITY_NAMED_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateStack({STACK}) must be accepted, got {status} with {answered}"
    );
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", STACK)]).await;
        assert_eq!(
            status, 200,
            "setup: DescribeStacks({STACK}) must be served, got {status} with {described}"
        );
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if reported == CREATE_COMPLETE {
            break;
        }
        assert!(
            reported.ends_with(IN_PROGRESS) && Instant::now() < deadline,
            "setup: the stack must reach {CREATE_COMPLETE}, it reports {reported:?} with \
             {described}"
        );
        tokio::time::sleep(LOOK).await;
    }
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (_, _, configuration) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{FUNCTION}/configuration"),
            None,
        )
        .await;
        if configuration["State"].as_str() == Some("Active") {
            assert_eq!(
                configuration["VpcConfig"]["VpcId"].as_str(),
                Some(network.vpc.as_str()),
                "setup: the probe must be attached to the VPC under test, got {configuration}"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: Lambda must report {FUNCTION} Active, it still reports {configuration}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// One record the answer section must carry: its type, its value, and the TTL ceiling it must
/// stand under — the record set's OWN TTL, which is the most a resolver may hand a client.
#[derive(Clone, Debug)]
struct ExpectedRecord {
    qtype: u64,
    value: String,
    ttl_ceiling: u64,
}

/// What one query must be answered with: the response code, and the records of the answer
/// section in the order a resolver puts them.
#[derive(Clone, Debug)]
struct Expected {
    rcode: u64,
    records: Vec<ExpectedRecord>,
}

/// One row of the table: the query, and what it must be answered with while the Profile does
/// not share the zone and while it does.
struct Row {
    case: &'static str,
    /// The name the query asks about.
    name: &'static str,
    /// The record type it asks for.
    qtype: u64,
    /// The answer while NO Profile shares the zone with the VPC — which is also what the query
    /// must be answered with again once the Profile is disassociated from it.
    unshared: Expected,
    /// The answer while the Profile shares the zone with the VPC.
    shared: Expected,
}

/// A record of an expected answer.
fn record(qtype: u64, value: &str, ttl_ceiling: u64) -> ExpectedRecord {
    ExpectedRecord {
        qtype,
        value: value.to_string(),
        ttl_ceiling,
    }
}

/// An answer carrying no record at all.
fn empty(rcode: u64) -> Expected {
    Expected {
        rcode,
        records: Vec::new(),
    }
}

/// The rows, one per form the rule generalises over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a name the shared zone publishes two A records at",
            name: APP_NAME,
            qtype: TYPE_A,
            // Under a top-level domain the root zone never delegates, so a name of a zone that
            // does not reach this VPC is one the recursion establishes does not exist.
            unshared: empty(RCODE_NXDOMAIN),
            shared: Expected {
                rcode: RCODE_NOERROR,
                records: APP_ADDRESSES
                    .iter()
                    .map(|address| record(TYPE_A, address, APP_TTL))
                    .collect(),
            },
        },
        Row {
            case: "a name it publishes ONE A record at, under a different TTL",
            name: API_NAME,
            qtype: TYPE_A,
            unshared: empty(RCODE_NXDOMAIN),
            shared: Expected {
                rcode: RCODE_NOERROR,
                records: vec![record(TYPE_A, API_ADDRESS, API_TTL)],
            },
        },
        Row {
            case: "a name it publishes a CNAME at, answered with the alias and what it chains to",
            name: ALIAS_NAME,
            qtype: TYPE_A,
            unshared: empty(RCODE_NXDOMAIN),
            shared: Expected {
                rcode: RCODE_NOERROR,
                records: {
                    let mut chained = vec![record(TYPE_CNAME, &format!("{APP_NAME}."), ALIAS_TTL)];
                    chained.extend(
                        APP_ADDRESSES
                            .iter()
                            .map(|address| record(TYPE_A, address, APP_TTL)),
                    );
                    chained
                },
            },
        },
        Row {
            case: "the two-record name asked for a type the zone holds none of",
            name: APP_NAME,
            qtype: TYPE_AAAA,
            unshared: empty(RCODE_NXDOMAIN),
            // The name exists in the zone, so a question about a type it carries no record of
            // is answered with no record and no error.
            shared: empty(RCODE_NOERROR),
        },
        Row {
            case: "a name under the shared zone the zone publishes nothing at",
            name: ABSENT_NAME,
            qtype: TYPE_A,
            unshared: empty(RCODE_NXDOMAIN),
            shared: empty(RCODE_NXDOMAIN),
        },
        Row {
            case: "a name of the private zone the Profile was never given",
            name: WITHHELD_NAME,
            qtype: TYPE_A,
            unshared: empty(RCODE_NXDOMAIN),
            shared: empty(RCODE_NXDOMAIN),
        },
        Row {
            case: "a public name no zone of the account holds",
            name: DELEGATED_NAME,
            qtype: TYPE_A,
            unshared: empty(RCODE_SERVFAIL),
            shared: empty(RCODE_SERVFAIL),
        },
    ]
}

/// One probe of the event: the query, the Resolver address it is sent to and the transport that
/// carries it.
fn probe(row: &Row, resolver: &str, transport: &str) -> Value {
    json!({
        "name": row.name,
        "type": row.qtype,
        "resolver": resolver,
        "transport": transport,
    })
}

/// Invoke the probe once with `probes` and answer the replies it reported, one per probe.
async fn probed(router: &MultiServiceRouter, phase: &str, probes: &[Value]) -> Vec<Value> {
    let (status, headers, payload) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/invocations"),
        Some(&json!({ "probes": probes })),
    )
    .await;
    assert_eq!(
        status, 200,
        "phase {phase:?}: the invocation must be served, got {status} with {payload}"
    );
    assert_eq!(
        headers
            .get("x-amz-function-error")
            .and_then(|value| value.to_str().ok()),
        None,
        "phase {phase:?}: the in-VPC querier must run to completion, got {payload}"
    );
    let results = payload
        .get("results")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| {
            panic!("phase {phase:?}: the handler must report one result per probe, got {payload}")
        });
    assert_eq!(
        results.len(),
        probes.len(),
        "phase {phase:?}: expected one result per probe, got {results:?}"
    );
    results
}

/// Hold one reply to `expected`: its response code, the records of its answer section, the TTL
/// each record stands under, and the answer count the header states.
fn assert_answer(phase: &str, case: &str, asked: &Value, result: &Value, expected: &Expected) {
    let rcode = result.get("rcode").and_then(Value::as_u64);
    assert_eq!(
        rcode,
        Some(expected.rcode),
        "phase {phase:?}, case {case:?}: expected response code {} for {asked}, got {result}",
        expected.rcode
    );
    let held = result
        .get("records")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let reported: Vec<(u64, String)> = held
        .iter()
        .map(|record| {
            (
                record
                    .get("type")
                    .and_then(Value::as_u64)
                    .unwrap_or_default(),
                record
                    .get("value")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect();
    let wanted: Vec<(u64, String)> = expected
        .records
        .iter()
        .map(|record| (record.qtype, record.value.clone()))
        .collect();
    assert_eq!(
        reported, wanted,
        "phase {phase:?}, case {case:?}: expected the records {wanted:?} for {asked}, got \
         {result}"
    );
    assert_eq!(
        result.get("ancount").and_then(Value::as_u64),
        Some(expected.records.len() as u64),
        "phase {phase:?}, case {case:?}: expected the answer count to agree with the records \
         for {asked}, got {result}"
    );
    // A resolver may hand a client no more than the record set's own TTL, and a record a client
    // may not hold at all is no answer: the TTL has to fall in `0 < ttl <= the record set's`.
    for (record, wanted_record) in held.iter().zip(&expected.records) {
        let ttl = record.get("ttl").and_then(Value::as_u64);
        let ceiling = wanted_record.ttl_ceiling;
        assert!(
            ttl.is_some_and(|ttl| ttl > 0 && ttl <= ceiling),
            "phase {phase:?}, case {case:?}: expected a TTL in 1..={ceiling} for {asked}, got \
             {record}"
        );
    }
}

/// Ask every row at `resolver` over `transport` and hold each answer to `expected`.
async fn assert_phase(
    router: &MultiServiceRouter,
    phase: &str,
    resolver: &str,
    transport: &str,
    table: &[Row],
    expected: impl Fn(&Row) -> Expected,
) {
    let probes: Vec<Value> = table
        .iter()
        .map(|row| probe(row, resolver, transport))
        .collect();
    let results = probed(router, phase, &probes).await;
    for ((row, asked), result) in table.iter().zip(&probes).zip(&results) {
        assert_answer(phase, row.case, asked, result, &expected(row));
    }
}

/// Look at the resource association `association_id` again until it reports `COMPLETE`, which is
/// when the resource it carries has been applied to the Profile.
async fn settled_resource_association(
    router: &MultiServiceRouter,
    association_id: &str,
    expected_arn: &str,
) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let read = profiles_ok(
            router,
            "GET",
            &format!("/profileresourceassociation/{association_id}"),
            None,
        )
        .await;
        let status = read
            .pointer("/ProfileResourceAssociation/Status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if status == COMPLETE {
            assert_eq!(
                read.pointer("/ProfileResourceAssociation/ResourceArn")
                    .and_then(Value::as_str),
                Some(expected_arn),
                "setup: the resource association must report the zone it carries, got {read}"
            );
            assert_eq!(
                read.pointer("/ProfileResourceAssociation/ResourceType")
                    .and_then(Value::as_str),
                Some("HOSTEDZONE"),
                "setup: the resource association must report the kind of resource it carries, \
                 got {read}"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the Profile's resource association must settle, it reports {read}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Look at the VPC association `association_id` again until it reports `COMPLETE`.
async fn settled_vpc_association(router: &MultiServiceRouter, association_id: &str) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let read = profiles_ok(
            router,
            "GET",
            &format!("/profileassociation/{association_id}"),
            None,
        )
        .await;
        if read
            .pointer("/ProfileAssociation/Status")
            .and_then(Value::as_str)
            == Some(COMPLETE)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the Profile's VPC association must settle, it reports {read}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// RULE: a private hosted zone a Route 53 Profile carries is answered by the Resolver of every
/// VPC that Profile is associated with — exactly as a zone associated with the VPC is, and only
/// for the zones the Profile was given.
#[tokio::test]
async fn a_profile_shared_private_zone_answers_inside_the_associated_vpc() {
    let router = build_router();
    let (home_vpc, network) = ec2_networks(&router).await;

    // Two private hosted zones, both homed on the OTHER VPC: the one to share, and the one to
    // leave out of the Profile.
    let shared_zone_id =
        private_zone(&router, SHARED_ZONE, &home_vpc, &shared_zone_records()).await;
    private_zone(&router, WITHHELD_ZONE, &home_vpc, &withheld_zone_records()).await;
    let shared_arn = hosted_zone_arn(&shared_zone_id);

    let profile = profiles_ok(
        &router,
        "POST",
        "/profile",
        Some(&json!({ "ClientToken": STACK, "Name": format!("{STACK}-profile") })),
    )
    .await;
    let profile_id = member_of(&profile, "Profile", "Id");
    deploy(&router, &network).await;
    let table = rows();

    // Before the Profile shares anything: neither zone reaches the VPC under test, so no name
    // of either is answered there.
    let before = "before the Profile shares the zone";
    assert_phase(
        &router,
        before,
        RANGE_RESOLVER,
        OVER_UDP,
        &table,
        |row| row.unshared.clone(),
    )
    .await;

    // The zone reaches the Profile, and the Profile reaches the VPC.
    let resource_association = profiles_ok(
        &router,
        "POST",
        "/profileresourceassociation",
        Some(&json!({
            "ProfileId": profile_id,
            "Name": format!("{STACK}-zone"),
            "ResourceArn": shared_arn,
        })),
    )
    .await;
    let resource_association_id =
        member_of(&resource_association, "ProfileResourceAssociation", "Id");
    settled_resource_association(&router, &resource_association_id, &shared_arn).await;
    let vpc_association = profiles_ok(
        &router,
        "POST",
        "/profileassociation",
        Some(&json!({
            "ProfileId": profile_id,
            "Name": format!("{STACK}-vpc"),
            "ResourceId": network.vpc,
        })),
    )
    .await;
    assert_eq!(
        vpc_association
            .pointer("/ProfileAssociation/ResourceId")
            .and_then(Value::as_str),
        Some(network.vpc.as_str()),
        "setup: the association must name the VPC it was made for, got {vpc_association}"
    );
    let vpc_association_id = member_of(&vpc_association, "ProfileAssociation", "Id");
    settled_vpc_association(&router, &vpc_association_id).await;

    // The Profile carries exactly the one zone it was given, which is what the share may push.
    let carried = profiles_ok(
        &router,
        "GET",
        &format!("/profileresourceassociations/profileid/{profile_id}"),
        None,
    )
    .await;
    let arns: Vec<String> = carried
        .get("ProfileResourceAssociations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|association| {
            association
                .get("ResourceArn")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert_eq!(
        arns,
        vec![shared_arn.clone()],
        "the Profile must carry exactly the one zone ARN it was given, got {carried}"
    );

    // While the share is in force: asked over both transports the Resolver answers on, and at
    // both addresses it answers at.
    let during = "while the Profile shares the zone with the VPC";
    for (resolver, transport) in [
        (RANGE_RESOLVER, OVER_UDP),
        (RANGE_RESOLVER, OVER_TCP),
        (LINK_LOCAL_RESOLVER, OVER_UDP),
        (LINK_LOCAL_RESOLVER, OVER_TCP),
    ] {
        assert_phase(&router, during, resolver, transport, &table, |row| {
            row.shared.clone()
        })
        .await;
    }

    // The share is the ASSOCIATION's: removing it takes the zone away from the VPC again, with
    // no record set and no resource association changed.
    profiles_ok(
        &router,
        "DELETE",
        &format!(
            "/profileassociation/Profileid/{profile_id}/resourceid/{}",
            network.vpc
        ),
        None,
    )
    .await;
    let after = "after the Profile is disassociated from the VPC";
    assert_phase(&router, after, RANGE_RESOLVER, OVER_UDP, &table, |row| {
        row.unshared.clone()
    })
    .await;
}
