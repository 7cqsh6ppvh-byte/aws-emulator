// SPDX-License-Identifier: CC0-1.0

//! The RESOLVER CONFIGURATION a function's execution environment publishes, end to end over
//! the wire: a `python3.x` handler that opens `/etc/resolv.conf`, reads the nameserver out of
//! it and exchanges one DNS message with that server itself, over a datagram and over a
//! connection on the DNS port.
//!
//! RULE: the filesystem of an execution environment publishes that environment's resolver
//! configuration at the path a POSIX environment publishes one at, naming the address where
//! the resolver of the network the function runs in answers — so a program that reads its
//! nameserver out of the file reaches a server that really answers its queries, and what it is
//! answered is the same reading of a name as every lookup that run makes: the addresses the
//! environment holds for a name, and the `NXDOMAIN` of a name it holds none under. For a
//! function attached to a VPC the server behind that address is that VPC's own Amazon-provided
//! resolver, which answers out of the VPC's own zones.
//!
//! The rows differ along what the rule generalises over: the TRANSPORT that carries the
//! exchange (a datagram, a connection), the ZONE the name belongs to (this machine's own names,
//! an endpoint of this emulator, a name nothing holds, the internal zone of the function's own
//! VPC), the record type asked for, and whether the function is attached to a VPC at all. The
//! DNS messages are framed and read by the handler itself, so what is asserted is a real
//! exchange on a socket of the run.
//!
//! The address the published file names is compared with the one the crate states
//! ([`service_com_amazonaws_lambda_awsgirapiservice::state::execution::environment_resolver`]),
//! so the file a run reads and the server this emulator answers at cannot drift apart.
//!
//! Each test here RUNS a handler, so it takes the one invocation stream the suites that run
//! handlers share ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::io::Write as _;

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::execution::environment_resolver;

use crate::function_lifecycle::{create_function, json_call, make_activation_due, zip_file, ROLE};
use crate::invoke_request_id::one_invocation_stream_at_a_time;
use crate::vpc_attachment_interfaces::{emulator, function_interfaces, network, Emulator};

/// The module and attribute the deployment package below carries its handler as.
const HANDLER: &str = "index.probe";

/// The DNS record types a probe asks for, as RFC 1035 numbers them.
const TYPE_A: u64 = 1;
const TYPE_MX: u64 = 15;

/// The response codes the resolver answers with, as RFC 1035 §4.1.1 numbers them.
const RCODE_NOERROR: u64 = 0;
const RCODE_NXDOMAIN: u64 = 3;

/// The private DNS domain of the Region the shared harness signs for
/// (`crate::function_lifecycle::REGION` is `us-east-1`): "AWS uses `ec2.internal` in
/// `us-east-1`" (Amazon VPC User Guide, "DHCP option sets").
const INTERNAL_DOMAIN: &str = "ec2.internal";

/// The second octet of the VPC the attached row runs in: its range is `10.<prefix>.0.0/16` and
/// its one subnet is `10.<prefix>.0.0/24`, as the shared network helper mints them.
const PREFIX: u8 = 37;

/// The handler every row runs: it reads the nameserver out of the environment's own resolver
/// configuration and then asks that server about each name the event names, over the transport
/// the probe names.
const HANDLER_SOURCE: &str = r#"
import socket
import struct

# Where a POSIX environment publishes its resolver configuration.
RESOLV_CONF = "/etc/resolv.conf"

# How long one exchange waits for its reply. Generous for an answer served in this same
# process, and no row measures a span: the invocation's own Timeout bounds every wait besides.
WAIT = 10


def _published():
    """The resolver configuration this environment publishes, and the nameserver it names."""
    with open(RESOLV_CONF) as held:
        text = held.read()
    named = None
    for line in text.splitlines():
        fields = line.split()
        if len(fields) >= 2 and fields[0] == "nameserver":
            named = fields[1]
            break
    return {"text": text, "nameserver": named}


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
        length = int.from_bytes(reply[pos + 8 : pos + 10], "big")
        start = pos + 10
        pos = start + length
        if kind == 1 and length == 4:
            value = ".".join(str(octet) for octet in reply[start:pos])
        else:
            value = _read_name(reply, start)
        answered.append({"type": kind, "value": value})
    return answered


def _read(reply):
    return {
        "ok": True,
        "id": int.from_bytes(reply[0:2], "big"),
        "rcode": reply[3] & 0x0F,
        "records": _records(reply),
    }


def _over_udp(resolver, name, kind, qid):
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.settimeout(WAIT)
    try:
        sock.sendto(_query(name, kind, qid), (resolver, 53))
        reply, _peer = sock.recvfrom(4096)
    except OSError as failed:
        return {"ok": False, "error": "%s: %s" % (type(failed).__name__, failed)}
    finally:
        sock.close()
    return _read(reply)


def _over_tcp(resolver, name, kind, qid):
    """The same query on a CONNECTION to the DNS port, where each message is prefixed by its
    own two-byte length (RFC 1035 section 4.2.2)."""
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
    except OSError as failed:
        return {"ok": False, "error": "%s: %s" % (type(failed).__name__, failed)}
    finally:
        sock.close()
    return _read(reply)


def probe(event, context):
    published = _published()
    resolver = published["nameserver"]
    results = []
    for index, asked in enumerate(event.get("probes") or []):
        qid = 0x700 + index
        if resolver is None:
            results.append({"ok": False, "error": "the environment published no nameserver"})
        elif asked["transport"] == "tcp":
            results.append(_over_tcp(resolver, asked["name"], int(asked["type"]), qid))
        else:
            results.append(_over_udp(resolver, asked["name"], int(asked["type"]), qid))
    return {"published": published, "results": results}
"#;

/// A .zip deployment package holding [`HANDLER_SOURCE`] as `index.py`.
fn package() -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("index.py", options)
            .expect("the entry starts");
        writer
            .write_all(HANDLER_SOURCE.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// One probe the handler makes: the name, the record type and the transport that carries the
/// exchange.
struct Probe {
    case: &'static str,
    name: String,
    kind: u64,
    transport: &'static str,
    /// The response code the reply must carry.
    rcode: u64,
    /// The address records the answer must carry, when the row pins them; `None` where the row
    /// only requires that the name resolve at all.
    addresses: Option<Vec<String>>,
}

/// Create the function `name`, attached to `vpc_config` when one is named, and bring its
/// activation forward so it can be invoked — the CLOCK owes that window, so nothing waits.
async fn create_probe_function(emulator: &Emulator, name: &str, vpc_config: Option<Value>) {
    let mut body = json!({
        "FunctionName": name,
        "Role": ROLE,
        "Runtime": "python3.12",
        "Handler": HANDLER,
        "Timeout": 30,
        "Code": { "ZipFile": zip_file(&package()) },
    });
    if let Some(vpc_config) = vpc_config {
        body["VpcConfig"] = vpc_config;
    }
    let created = create_function(&emulator.router, &body).await;
    assert_eq!(
        created.status,
        201,
        "expected HTTP 201 from CreateFunction for {name}, got {} ({})",
        created.status,
        created.json()
    );
    make_activation_due(&emulator.engine);
}

/// Invoke `name` with `probes` and answer what the handler reported: the file it read, and one
/// result per probe.
async fn probed(emulator: &Emulator, name: &str, probes: &[Probe]) -> (Value, Vec<Value>) {
    let asked: Vec<Value> = probes
        .iter()
        .map(|probe| {
            json!({
                "name": probe.name,
                "type": probe.kind,
                "transport": probe.transport,
            })
        })
        .collect();
    let answered = json_call(
        &emulator.router,
        "POST",
        &format!("/2015-03-31/functions/{name}/invocations"),
        &json!({ "probes": asked }),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "expected HTTP 200 from Invoke of {name}, got {} ({})",
        answered.status,
        answered.json()
    );
    assert_eq!(
        answered.header("x-amz-function-error"),
        None,
        "the handler of {name} must run to completion, got {}",
        answered.json()
    );
    let reported = answered.json();
    let results = reported
        .get("results")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("the handler of {name} must report one result per probe"));
    assert_eq!(
        results.len(),
        probes.len(),
        "expected one result per probe, got {results:?}"
    );
    (
        reported.get("published").cloned().unwrap_or(Value::Null),
        results,
    )
}

/// Assert that the configuration the handler read publishes the nameserver this crate states
/// the environment's resolver answers at.
fn assert_published(case: &str, published: &Value) {
    let text = published
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: the handler must report the file it read"));
    let named = published.get("nameserver").and_then(Value::as_str);
    assert_eq!(
        named,
        Some(environment_resolver::RESOLVER_ADDRESS.to_string().as_str()),
        "case {case:?}: expected the published nameserver to be {}, got {named:?} out of \
         {text:?}",
        environment_resolver::RESOLVER_ADDRESS
    );
}

/// Assert what the handler reported for ONE probe.
fn assert_probe(case: &str, probe: &Probe, result: &Value) {
    assert_eq!(
        result.get("ok").and_then(Value::as_bool),
        Some(true),
        "case {case:?} / {:?}: the exchange must have been made, got {result}",
        probe.case
    );
    assert_eq!(
        result.get("rcode").and_then(Value::as_u64),
        Some(probe.rcode),
        "case {case:?} / {:?}: expected response code {}, got {result}",
        probe.case,
        probe.rcode
    );
    let answered: Vec<String> = result
        .get("records")
        .and_then(Value::as_array)
        .map(|records| {
            records
                .iter()
                .filter(|record| record.get("type").and_then(Value::as_u64) == Some(TYPE_A))
                .filter_map(|record| {
                    record
                        .get("value")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    match &probe.addresses {
        Some(expected) => assert_eq!(
            &answered, expected,
            "case {case:?} / {:?}: expected the addresses {expected:?}, got {result}",
            probe.case
        ),
        None => assert!(
            !answered.is_empty(),
            "case {case:?} / {:?}: expected the name to resolve to at least one address, got \
             {result}",
            probe.case
        ),
    }
}

/// A function attached to NO VPC: the environment publishes its own resolver, and that resolver
/// answers out of the same reading of a name every lookup of the run is answered out of.
#[tokio::test]
async fn the_environments_own_resolver_answers_the_exchange_a_run_makes() {
    let _stream = one_invocation_stream_at_a_time().await;
    let emulator = emulator();
    let name = "resolv-conf-probe";
    create_probe_function(&emulator, name, None).await;

    // The rows: this machine's own names and a name under the `localhost` domain RFC 6761 §6.3
    // reserves for it, an endpoint of this emulator, a type that name holds no record of, and a
    // name no zone this environment can read names an address under — each over both
    // transports a resolver answers on.
    let mut probes: Vec<Probe> = Vec::new();
    for transport in ["udp", "tcp"] {
        probes.push(Probe {
            case: "a name of this machine",
            name: "localhost".to_string(),
            kind: TYPE_A,
            transport,
            rcode: RCODE_NOERROR,
            addresses: Some(vec!["127.0.0.1".to_string()]),
        });
        probes.push(Probe {
            case: "a name under the domain reserved for it",
            name: "db.localhost".to_string(),
            kind: TYPE_A,
            transport,
            rcode: RCODE_NOERROR,
            addresses: Some(vec!["127.0.0.1".to_string()]),
        });
        probes.push(Probe {
            case: "an endpoint of this emulator",
            name: "lambda.us-east-1.amazonaws.com".to_string(),
            kind: TYPE_A,
            transport,
            rcode: RCODE_NOERROR,
            addresses: None,
        });
        probes.push(Probe {
            case: "a type the name holds no record of",
            name: "localhost".to_string(),
            kind: TYPE_MX,
            transport,
            rcode: RCODE_NOERROR,
            addresses: Some(Vec::new()),
        });
        probes.push(Probe {
            case: "a name this environment resolves to nothing",
            name: "nothing.example.invalid".to_string(),
            kind: TYPE_A,
            transport,
            rcode: RCODE_NXDOMAIN,
            addresses: Some(Vec::new()),
        });
    }

    let (published, results) = probed(&emulator, name, &probes).await;
    assert_published("a function attached to no VPC", &published);
    for (probe, result) in probes.iter().zip(results.iter()) {
        assert_probe("a function attached to no VPC", probe, result);
    }
}

/// A function ATTACHED to a VPC: the environment publishes the same configuration, and the
/// server behind that address is the VPC's own Amazon-provided resolver — so an
/// Amazon-provided hostname of an address in the VPC resolves to that very address.
#[tokio::test]
async fn an_attached_function_is_answered_by_the_resolver_of_its_own_vpc() {
    let _stream = one_invocation_stream_at_a_time().await;
    let emulator = emulator();
    let case = "a function attached to a VPC";
    let built = network(&emulator.ec2, case, PREFIX, 1).await;
    let name = "resolv-conf-probe-in-vpc";
    create_probe_function(
        &emulator,
        name,
        Some(json!({
            "SubnetIds": built.subnet_ids,
            "SecurityGroupIds": [built.group_id],
        })),
    )
    .await;

    // The address EC2 itself handed the interface Lambda attached the function through, read
    // back through EC2's own API — so the name below is built from the account's inventory
    // rather than from a value this suite chose.
    let interfaces = function_interfaces(&emulator.ec2, name).await;
    let address = interfaces
        .first()
        .and_then(|interface| interface.private_ip_address())
        .unwrap_or_else(|| panic!("case {case:?}: EC2 must report the function's interface"))
        .to_string();
    // The Amazon-provided hostname of a private address: "ip-" followed by the address with
    // its dots replaced by dashes, under the Region's private DNS domain.
    let hostname = format!("ip-{}.{INTERNAL_DOMAIN}", address.replace('.', "-"));

    let probes = vec![
        Probe {
            case: "the Amazon-provided hostname of the function's own address",
            name: hostname,
            kind: TYPE_A,
            transport: "udp",
            rcode: RCODE_NOERROR,
            addresses: Some(vec![address.clone()]),
        },
        Probe {
            case: "a name of that zone naming an address the VPC does not hold",
            name: format!("ip-192-0-2-1.{INTERNAL_DOMAIN}"),
            kind: TYPE_A,
            transport: "tcp",
            rcode: RCODE_NXDOMAIN,
            addresses: Some(Vec::new()),
        },
    ];
    let (published, results) = probed(&emulator, name, &probes).await;
    assert_published(case, &published);
    for (probe, result) in probes.iter().zip(results.iter()) {
        assert_probe(case, probe, result);
    }
}
