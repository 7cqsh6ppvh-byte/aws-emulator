// SPDX-License-Identifier: CC0-1.0

//! The DELEGATION a public Route 53 hosted zone publishes, followed the only way a client can
//! follow one: from inside this emulated environment, by a handler that resolves the zone's own
//! published name servers and exchanges a DNS message with the server at the address one of them
//! resolves to.
//!
//! RULE: every host a zone's `DelegationSet$NameServers` publishes RESOLVES inside this emulated
//! environment, and the server at the address it resolves to answers a query for a name of that
//! zone AUTHORITATIVELY out of the zone's own record sets — the values and the TTL
//! `ChangeResourceRecordSets` wrote, whichever of the published hosts the client followed — while
//! a name the zone holds nothing at is answered as one that does not exist, with the zone's own
//! `SOA` in the authority section, and a name under no public zone of this account is refused.
//!
//! Three services have to agree for that to hold, which is why this suite is here rather than in
//! one crate's own tests: Route 53 owns the hosted zone, its delegation set and its record sets,
//! IAM owns the role the handler runs as, and AWS Lambda runs the handler whose datagram reaches
//! the name server. The handler frames and reads the DNS messages itself, so what is asserted is
//! a real exchange on a socket rather than a shape this emulator agreed with itself.
//!
//! The records below are the ones an email provider asks a domain owner to publish in that zone —
//! the Easy DKIM alias of an identity, a custom MAIL FROM subdomain's mail exchange and its
//! sender policy — because those are the records whose whole point is being resolvable from
//! outside the control plane.
//!
//! The rows differ along what the rule generalises over: which of the four published hosts the
//! client follows, the record TYPE asked about (`CNAME`, `MX`, `TXT`, `A`), the number of values
//! at one name, and the three outcomes a query has at an authoritative server (an answer, a name
//! that does not exist, a name under no zone the server holds).

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The XML namespace every Route 53 request body carries.
const XMLNS: &str = "https://route53.amazonaws.com/doc/2013-04-01/";

/// The zone the delegation is followed into, and the email identity whose records it holds.
const ZONE: &str = "relay.example.com";

/// The DNS record types the probes ask for, as RFC 1035 §3.2.2 numbers them.
const TYPE_A: u64 = 1;
/// See [`TYPE_A`].
const TYPE_CNAME: u64 = 5;
/// See [`TYPE_A`].
const TYPE_MX: u64 = 15;
/// See [`TYPE_A`].
const TYPE_TXT: u64 = 16;
/// See [`TYPE_A`]: the type a negative answer carries in its authority section.
const TYPE_SOA: u64 = 6;

/// The response codes an authoritative name server answers with, as RFC 1035 §4.1.1 numbers them.
const RCODE_NOERROR: u64 = 0;
/// See [`RCODE_NOERROR`].
const RCODE_NXDOMAIN: u64 = 3;
/// See [`RCODE_NOERROR`]: what a server answers for a name under no zone it holds.
const RCODE_REFUSED: u64 = 5;

/// What the stack declares, and what the relay it deploys is configured with.
const ROLE: &str = "RelayRole";
/// See [`ROLE`].
const RUNTIME: &str = "python3.12";
/// See [`ROLE`].
const HANDLER: &str = "index.handler";
/// See [`ROLE`]. Generous: no row here measures a span, and the invocation's own timeout is the
/// only bound on the handler's waits.
const FUNCTION_TIMEOUT: u64 = 120;
/// See [`ROLE`].
const FUNCTION_MEMORY_MB: u64 = 1_024;

/// The stack the relay is deployed by.
const STACK: &str = "xsvc-r53-delegation";

/// The status a stack that was created reports, and the suffix of every status that is an
/// operation still in flight.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
/// See [`CREATE_COMPLETE`].
const IN_PROGRESS: &str = "_IN_PROGRESS";

/// How long this suite looks for work a service's own clock owes — a stack settling, a function
/// becoming active — and how often it looks again. Nothing here sleeps for a fixed span: every
/// wait is for the CONDITION, and the deadline is generous, far past what any step takes, so a
/// loaded host cannot decide an outcome.
const LOOK: Duration = Duration::from_millis(50);
/// See [`LOOK`].
const DEADLINE: Duration = Duration::from_secs(180);

/// One record set the zone is seeded with: the name, the type, the TTL and the values, beside the
/// values the answer must carry — a `TXT` record set holds its strings QUOTED, and what travels
/// on the wire is the string itself.
struct Published {
    case: &'static str,
    name: &'static str,
    rr_type: &'static str,
    asked_type: u64,
    ttl: u32,
    values: &'static [&'static str],
    answered: &'static [&'static str],
}

/// The records the rows read back: an email identity's Easy DKIM alias, its custom MAIL FROM
/// subdomain's mail exchange and sender policy, and two addresses at one name.
const PUBLISHED: &[Published] = &[
    Published {
        case: "the Easy DKIM alias of the identity",
        name: "token1._domainkey.relay.example.com",
        rr_type: "CNAME",
        asked_type: TYPE_CNAME,
        ttl: 1800,
        values: &["token1.dkim.amazonses.com"],
        answered: &["token1.dkim.amazonses.com"],
    },
    Published {
        case: "the MAIL FROM subdomain's mail exchange",
        name: "mail.relay.example.com",
        rr_type: "MX",
        asked_type: TYPE_MX,
        ttl: 600,
        values: &["10 feedback-smtp.us-west-2.amazonses.com"],
        answered: &["10 feedback-smtp.us-west-2.amazonses.com"],
    },
    Published {
        case: "its sender policy",
        name: "mail.relay.example.com",
        rr_type: "TXT",
        asked_type: TYPE_TXT,
        ttl: 600,
        values: &["\"v=spf1 include:amazonses.com ~all\""],
        answered: &["v=spf1 include:amazonses.com ~all"],
    },
    Published {
        case: "two addresses at one name",
        name: "api.relay.example.com",
        rr_type: "A",
        asked_type: TYPE_A,
        ttl: 60,
        values: &["192.0.2.10", "192.0.2.11"],
        answered: &["192.0.2.10", "192.0.2.11"],
    },
];

/// A name under the zone that was never published — the shape of an unpublished DKIM token — and
/// a name under no zone of this account.
const ABSENT_NAME: &str = "token9._domainkey.relay.example.com";
/// See [`ABSENT_NAME`].
const FOREIGN_NAME: &str = "www.example.net";

/// The handler the relay runs: for each probe the event lists it RESOLVES the published
/// name-server host, sends it the query the probe names and reads the reply back, reporting the
/// response code, the authoritative-answer flag, the answer section and the types and names of
/// the authority section.
///
/// Everything is framed and read here, by the client, so what the rows assert is a real exchange;
/// a failure resolving the host or sending the query is reported as the error the sandbox saw, so
/// an assertion can quote it.
///
/// `pub(crate)` so a sibling suite that follows the SAME delegation from inside this environment
/// — `cloudfront_alias_answered_by_the_zones_name_servers` — runs this one client rather than a
/// second copy of it.
pub(crate) const RELAY_SOURCE: &str = r#"
import socket
import struct

# How long one exchange waits for its reply. Generous for an answer served in this same
# process, and no row measures a span: the invocation's own Timeout bounds every wait besides.
WAIT = 30

# The port DNS is served at.
DNS_PORT = 53


def _name_bytes(name):
    labels = [label for label in name.rstrip(".").split(".") if label]
    return b"".join(bytes([len(label)]) + label.encode("ascii") for label in labels) + b"\x00"


def _query(name, kind, qid):
    return (
        struct.pack(">HHHHHH", qid, 0x0000, 1, 0, 0, 0)
        + _name_bytes(name)
        + struct.pack(">HH", kind, 1)
    )


def _read_name(data, at):
    labels = []
    while True:
        length = data[at]
        if length == 0:
            at += 1
            break
        if length & 0xC0 == 0xC0:
            pointer = ((length & 0x3F) << 8) | data[at + 1]
            labels.extend(_read_name(data, pointer)[0])
            at += 2
            break
        at += 1
        labels.append(data[at : at + length].decode("ascii"))
        at += length
    return labels, at


def _value(data, kind, start, length):
    if kind == 1:
        return ".".join(str(octet) for octet in data[start : start + 4])
    if kind == 28:
        # The sixteen octets as eight hexadecimal groups, uncompressed: the reader of this value
        # parses it as an address, so no shortening rule has to be agreed on here.
        groups = [data[at] * 256 + data[at + 1] for at in range(start, start + 16, 2)]
        return ":".join("%04x" % group for group in groups)
    if kind in (2, 5, 12):
        return ".".join(_read_name(data, start)[0])
    if kind == 15:
        preference = int.from_bytes(data[start : start + 2], "big")
        return "%d %s" % (preference, ".".join(_read_name(data, start + 2)[0]))
    if kind == 16:
        at = start
        strings = []
        while at < start + length:
            size = data[at]
            strings.append(data[at + 1 : at + 1 + size].decode("ascii"))
            at += 1 + size
        return " ".join(strings)
    if kind == 6:
        primary, at = _read_name(data, start)
        mailbox, _at = _read_name(data, at)
        return "%s %s" % (".".join(primary), ".".join(mailbox))
    return data[start : start + length].hex()


def _records(data, at, count):
    read = []
    for _ in range(count):
        name, at = _read_name(data, at)
        kind = int.from_bytes(data[at : at + 2], "big")
        ttl = int.from_bytes(data[at + 4 : at + 8], "big")
        length = int.from_bytes(data[at + 8 : at + 10], "big")
        start = at + 10
        at = start + length
        read.append(
            {
                "name": ".".join(name),
                "type": kind,
                "ttl": ttl,
                "value": _value(data, kind, start, length),
            }
        )
    return read, at


def _asked(probe, qid):
    host = probe["server"]
    # The delegation is followed exactly as a client follows one: the published host is resolved
    # first, and the query goes to the address it resolves to.
    try:
        resolved = socket.getaddrinfo(host, DNS_PORT, socket.AF_INET, socket.SOCK_DGRAM)
        address = resolved[0][4][0]
    except OSError as failed:
        return {"ok": False, "error": "%s: %s" % (type(failed).__name__, failed)}
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.settimeout(WAIT)
    try:
        sock.sendto(_query(probe["name"], int(probe["type"]), qid), (address, DNS_PORT))
        reply, peer = sock.recvfrom(4096)
    except OSError as failed:
        return {"ok": False, "error": "%s: %s" % (type(failed).__name__, failed)}
    finally:
        sock.close()
    at = 12
    for _ in range(int.from_bytes(reply[4:6], "big")):
        at = _read_name(reply, at)[1] + 4
    answers, at = _records(reply, at, int.from_bytes(reply[6:8], "big"))
    authority, _at = _records(reply, at, int.from_bytes(reply[8:10], "big"))
    return {
        "ok": True,
        "address": address,
        "from": peer[0],
        "id": int.from_bytes(reply[0:2], "big"),
        "rcode": reply[3] & 0x0F,
        "authoritative": bool(reply[2] & 0x04),
        "answers": answers,
        "authority": authority,
    }


def handler(event, context):
    return {
        "replies": [
            _asked(probe, 0x4a0 + index)
            for index, probe in enumerate(event.get("probes", []))
        ]
    }
"#;

/// The assembled emulator, on ONE engine, exactly as the router mounts it: the services that own
/// the zone, the role and the function all read and write the same records.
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

/// One form-encoded call over an `awsQuery` wire, as its status and its XML body.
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
        .expect("a well-formed request")
        ;
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).into_owned())
}

/// One AWS Lambda `restJson1` call, as its status and its parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let host = format!("lambda.{REGION}.amazonaws.com");
    let payload = body.map_or_else(Vec::new, |document| document.to_string().into_bytes());
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header(http::header::HOST, host)
        .header(http::header::AUTHORIZATION, authorization("lambda"))
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|_| {
            Value::String(String::from_utf8_lossy(response.body()).into_owned())
        })
    };
    (status, parsed)
}

/// Every `<NameServer>` the body carries, in the order it lists them.
fn published_name_servers(body: &str) -> Vec<String> {
    let mut hosts = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("<NameServer>") {
        let after = &rest[start + "<NameServer>".len()..];
        let Some(end) = after.find("</NameServer>") else {
            break;
        };
        hosts.push(after[..end].to_string());
        rest = &after[end..];
    }
    hosts
}

/// The estate every test of this suite asks from: the zone, the hosts it is delegated to, and the
/// relay that follows the delegation.
struct Estate {
    router: MultiServiceRouter,
    /// The hosts the zone's delegation set publishes, in the order the create listed them.
    hosts: Vec<String>,
    /// The name Lambda holds the deployed relay under.
    function: String,
}

/// Stand the estate up: the public hosted zone holding [`PUBLISHED`], and the relay function that
/// queries its name servers.
async fn estate() -> Estate {
    let router = build_router();

    let created = route53(
        &router,
        "POST",
        "/2013-04-01/hostedzone",
        &format!(
            "<CreateHostedZoneRequest xmlns=\"{XMLNS}\"><Name>{ZONE}</Name>\
             <CallerReference>{STACK}</CallerReference></CreateHostedZoneRequest>"
        ),
    )
    .await;
    assert_eq!(
        created.0, 201,
        "CreateHostedZone must answer 201, got {} with {}",
        created.0, created.1
    );
    let zone_id = opt_element(&created.1, "Id")
        .expect("the create must answer the zone's Id")
        .trim_start_matches("/hostedzone/")
        .to_string();
    let hosts = published_name_servers(&created.1);
    assert!(
        hosts.len() >= 4,
        "the create must publish the zone's four name servers, got {hosts:?}"
    );

    let changes: String = PUBLISHED
        .iter()
        .map(|row| {
            let records: String = row
                .values
                .iter()
                .map(|value| format!("<ResourceRecord><Value>{value}</Value></ResourceRecord>"))
                .collect();
            format!(
                "<Change><Action>CREATE</Action><ResourceRecordSet><Name>{}</Name>\
                 <Type>{}</Type><TTL>{}</TTL><ResourceRecords>{records}</ResourceRecords>\
                 </ResourceRecordSet></Change>",
                row.name, row.rr_type, row.ttl
            )
        })
        .collect();
    let submitted = route53(
        &router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &format!(
            "<ChangeResourceRecordSetsRequest xmlns=\"{XMLNS}\"><ChangeBatch>\
             <Comment>the records the relay reads back</Comment><Changes>{changes}</Changes>\
             </ChangeBatch></ChangeResourceRecordSetsRequest>"
        ),
    )
    .await;
    assert_eq!(
        submitted.0, 200,
        "ChangeResourceRecordSets must be served, got {} with {}",
        submitted.0, submitted.1
    );

    // The relay itself, deployed by CloudFormation because that is what archives the handler
    // written above into a deployment package.
    let function = format!("{STACK}-relay");
    let template = json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Resources": {
            ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "RoleName": format!("{STACK}-role"),
                    "AssumeRolePolicyDocument": {
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {"Service": "lambda.amazonaws.com"},
                            "Action": "sts:AssumeRole",
                        }],
                    },
                },
            },
            "Relay": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": function.clone(),
                    "Runtime": RUNTIME,
                    "Handler": HANDLER,
                    "Role": {"Fn::GetAtt": [ROLE, "Arn"]},
                    "Timeout": FUNCTION_TIMEOUT,
                    "MemorySize": FUNCTION_MEMORY_MB,
                    "Code": {"ZipFile": RELAY_SOURCE},
                },
            },
        },
    })
    .to_string();
    let (status, answered) = form_call(
        &router,
        "cloudformation",
        "2010-05-15",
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
        "CreateStack must be accepted, got {status} with {answered}"
    );
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (_status, described) = form_call(
            &router,
            "cloudformation",
            "2010-05-15",
            "DescribeStacks",
            &[("StackName", STACK)],
        )
        .await;
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if reported == CREATE_COMPLETE {
            break;
        }
        assert!(
            reported.ends_with(IN_PROGRESS) && Instant::now() < giving_up_at,
            "the stack must reach {CREATE_COMPLETE}, last reported {reported:?} with {described}"
        );
        tokio::time::sleep(LOOK).await;
    }
    let giving_up_at = Instant::now() + DEADLINE;
    loop {
        let (_status, configuration) = lambda(
            &router,
            "GET",
            &format!("/2015-03-31/functions/{function}/configuration"),
            None,
        )
        .await;
        if configuration["State"].as_str() == Some("Active") {
            break;
        }
        assert!(
            Instant::now() < giving_up_at,
            "Lambda must report the relay Active, last read {configuration}"
        );
        tokio::time::sleep(LOOK).await;
    }

    Estate {
        router,
        hosts,
        function,
    }
}

/// One query for the relay to make: the published host to follow, the name to ask about and the
/// type.
fn probe(host: &str, name: &str, kind: u64) -> Value {
    json!({ "server": host, "name": name, "type": kind })
}

/// Run the relay with `probes` and answer the replies it reported, one per probe.
async fn relayed(estate: &Estate, case: &str, probes: Vec<Value>) -> Vec<Value> {
    let asked = probes.len();
    let (status, answered) = lambda(
        &estate.router,
        "POST",
        &format!("/2015-03-31/functions/{}/invocations", estate.function),
        Some(&json!({ "probes": probes })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the invocation must be served, got {status} with {answered}"
    );
    assert!(
        answered.get("errorMessage").is_none(),
        "case {case:?}: the handler must run to completion, got {answered}"
    );
    let replies: Vec<Value> = answered["replies"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the relay must report its replies, got {answered}")
        })
        .clone();
    assert_eq!(
        replies.len(),
        asked,
        "case {case:?}: the relay must report one reply per probe, got {answered}"
    );
    for reply in &replies {
        assert_eq!(
            reply["ok"].as_bool(),
            Some(true),
            "case {case:?}: the relay must exchange the query rather than fail before it is \
             sent, got {reply}"
        );
    }
    replies
}

/// The values of a reply's answer section, in the order it carried them.
fn answered_values(reply: &Value) -> Vec<String> {
    reply["answers"]
        .as_array()
        .map(|records| {
            records
                .iter()
                .map(|record| record["value"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: every host the zone's delegation set publishes resolves inside this environment, and the
/// server at the address it resolves to answers a query for a name of the zone with the record
/// set's own values and TTL, authoritatively — whichever of the published hosts the client
/// followed.
#[tokio::test]
async fn a_relay_following_the_delegation_reads_the_records_the_zone_holds() {
    let estate = estate().await;
    for host in &estate.hosts {
        let probes: Vec<Value> = PUBLISHED
            .iter()
            .map(|row| probe(host, row.name, row.asked_type))
            .collect();
        let replies = relayed(&estate, host, probes).await;
        for (row, reply) in PUBLISHED.iter().zip(&replies) {
            let case = format!("{} followed through {host}", row.case);
            assert_eq!(
                reply["rcode"].as_u64(),
                Some(RCODE_NOERROR),
                "case {case:?}: expected NOERROR, got {reply}"
            );
            assert_eq!(
                reply["authoritative"].as_bool(),
                Some(true),
                "case {case:?}: the zone's own name server answers with authority, got {reply}"
            );
            let values = answered_values(reply);
            let expected: Vec<String> = row
                .answered
                .iter()
                .map(|value| (*value).to_string())
                .collect();
            assert_eq!(
                values, expected,
                "case {case:?}: expected the record set's values {expected:?}, got {reply}"
            );
            for record in reply["answers"].as_array().unwrap_or(&Vec::new()) {
                assert_eq!(
                    record["ttl"].as_u64(),
                    Some(u64::from(row.ttl)),
                    "case {case:?}: the record carries the record set's own TTL, got {reply}"
                );
                assert!(
                    record["name"]
                        .as_str()
                        .unwrap_or_default()
                        .eq_ignore_ascii_case(row.name),
                    "case {case:?}: the record is answered under the name asked about, got \
                     {reply}"
                );
            }
        }
    }
}

/// RULE: at an authoritative server, a name the zone holds nothing at does not exist and the
/// answer carries the zone's own `SOA` in its authority section, while a name under no public
/// zone of this account is REFUSED — the server is authoritative for the zones it holds and
/// recurses for nothing.
#[tokio::test]
async fn a_name_the_zone_does_not_hold_is_absent_and_one_outside_it_is_refused() {
    let estate = estate().await;
    let host = &estate.hosts[0];
    let replies = relayed(
        &estate,
        "the absent and the foreign name",
        vec![
            probe(host, ABSENT_NAME, TYPE_CNAME),
            probe(host, FOREIGN_NAME, TYPE_A),
        ],
    )
    .await;

    let absent = &replies[0];
    assert_eq!(
        absent["rcode"].as_u64(),
        Some(RCODE_NXDOMAIN),
        "a DKIM token the zone never published does not exist, got {absent}"
    );
    assert!(
        answered_values(absent).is_empty(),
        "a name that does not exist is answered with no record, got {absent}"
    );
    let authority: Vec<String> = absent["authority"]
        .as_array()
        .map(|records| {
            records
                .iter()
                .filter(|record| record["type"].as_u64() == Some(TYPE_SOA))
                .map(|record| record["name"].as_str().unwrap_or_default().to_lowercase())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        authority,
        vec![ZONE.to_string()],
        "the negative answer carries the zone's own SOA in its authority section, got {absent}"
    );

    let foreign = &replies[1];
    assert_eq!(
        foreign["rcode"].as_u64(),
        Some(RCODE_REFUSED),
        "a name under no zone of this account is refused, got {foreign}"
    );
    assert_eq!(
        foreign["authoritative"].as_bool(),
        Some(false),
        "the server claims no authority for a name it refuses, got {foreign}"
    );
}
