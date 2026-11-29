// SPDX-License-Identifier: CC0-1.0

//! The Amazon MSK bootstrap endpoint, driven by a client that MULTIPLEXES its connection — the
//! way every maintained Kafka client library drives one.
//!
//! RULE: a client reaching a data-plane address this emulator published does not have to read it
//! with a blocking socket. A socket this runtime hands a function is watched by a descriptor the
//! waiting interface and the selector built on it report its readiness on, a wait on it ends when
//! the broker at the other end writes, and a read of it in non-blocking mode answers with what
//! has arrived — so a program whose whole I/O loop is "register the connection, wait for it to
//! have something, read it without blocking" completes the Apache Kafka SASL_SSL handshake on the
//! advertised address and is served its requests. A library that cannot register its connection
//! with a selector cannot reach the endpoint at all, whatever the broker behind it serves, and
//! that is the one shape every Kafka, database and cache client library has.
//!
//! Three services have to agree for that to hold — Amazon EC2 owns the VPC the cluster sits in,
//! Amazon MSK opens the cluster's brokers and publishes the SASL/IAM address
//! `GetBootstrapBrokers` advertises, and Lambda runs the client that dials it — so all three are
//! mounted here on ONE engine, exactly as the assembled router mounts them.
//!
//! The rows differ along what the rule generalises over: WHICH multiplexer the client waits with
//! (`select`, and the selector the standard library picks for this platform, which is what a
//! client library uses), WHICH of the two IAM mechanisms Amazon MSK offers it authenticates with
//! (`AWS_MSK_IAM`, the Java client's exchange, and `OAUTHBEARER`, the one every other client
//! uses), and whether the credential it carries is scoped to this cluster's Region at all. Every
//! row runs the sequence a client library runs on a fresh connection: `ApiVersions`,
//! `SaslHandshake`, `SaslAuthenticate`, then `Metadata`.
//!
//! What ADMITS a connection here is the broker's own SASL exchange reading that credential
//! (`services/service-com-amazonaws-kafka-kafka/src/state/broker_plane/sasl.rs`, whose
//! `scoped_access_key_id` refuses a credential not scoped to this cluster's Region and to the MSK
//! data plane's signing name), which is why the rows carry a wrong-Region credential and assert it
//! is refused with the Apache Kafka error number for a refused exchange. Verifying a SIGNATURE is
//! the core's, never a service's, so the signature a row's token carries decides nothing on this
//! plane.
//!
//! What this suite is about is the SOCKET the client drives; the VANTAGE POINT a VPC-only address
//! is reachable from is pinned by `core/router/tests/all/msk_bootstrap_reached_from_an_in_vpc_function.rs`.
//! It lives in THIS crate because the seam under test is this crate's own — the sockets its
//! Python runtime hands a handler — and a broker of another service is what proves that seam
//! carries a real protocol rather than a contrived one.
//!
//! The suite RUNS a handler, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use service_com_amazonaws_lambda_awsgirapiservice::EmulatedService;

use crate::function_lifecycle::{
    create_function, json_call, make_activation_due, zip_file, Answer, REGION, ROLE,
};
use crate::invoke_request_id::one_invocation_stream_at_a_time;
use crate::synchronous_invoke_run::package;
use crate::vpc_attachment_interfaces::{ec2_client, network, Network};

/// The second octet of the VPC the cluster is placed in.
const PREFIX: u8 = 71;

/// The cluster every row dials, and the function that dials it.
const CLUSTER: &str = "msk-mux-cluster";
const FUNCTION: &str = "msk-mux-client";

/// The module and attribute the deployment package carries its handler as.
const HANDLER: &str = "lambda_function.handler";

/// The access key id the client's SigV4 credential names, which is the principal the broker reads
/// off the IAM exchange. The emulator's own requests here are signed with the same key, so one
/// identity drives the whole run.
const ACCESS_KEY_ID: &str = "emulator-test-key";

/// How long one invocation is given, as the function's own `Timeout`: well past what one SASL
/// exchange needs on any host, because what is under test is what the client completes and not
/// how fast an interpreter gets through it.
const FUNCTION_TIMEOUT: u64 = 120;

/// The memory the client is configured for. No row tests a memory limit, so the bound is
/// generous: an interpreter standing up on a loaded host must not decide the outcome.
const FUNCTION_MEMORY: u64 = 3_008;

/// How long a wait for work a service's own clock owes is given, and how often to look. Every
/// wait is for the CONDITION, and the deadline is generous so a loaded host cannot decide the
/// outcome.
const CLOCK_BUDGET: Duration = Duration::from_secs(120);
/// See [`CLOCK_BUDGET`].
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// Lambda, Amazon EC2 and Amazon MSK over ONE shared engine, as `core/router/src/lib.rs` mounts
/// them: the cluster the client dials is the one this suite created, and the socket it opens is a
/// connection to that cluster's own brokers.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
    ec2: aws_sdk_ec2::Client,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Pinned off so the suite does not depend on how the emulator process was started; what is
    // under test is the session the client opens, not the emulator's SigV4 check.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_kafka_kafka::EmulatedService::new(
        Arc::clone(&engine),
    ));
    let callback = EmbeddedEmulator::from_router(router.clone());
    Emulator {
        ec2: ec2_client(&callback),
        engine,
        router,
    }
}

/// One Amazon MSK `restJson1` call that must be served, as its parsed body.
async fn kafka(router: &MultiServiceRouter, method: &str, uri: &str, body: &Value) -> Value {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(body).expect("the test request body must serialize")
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("kafka.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={ACCESS_KEY_ID}/20260101/{REGION}/kafka/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "setup: MSK {method} {uri} must be served, got {status} with {answered}"
    );
    answered
}

/// A value this emulator's own path form carries, percent-encoded the way a client encodes an ARN
/// into a URI path segment.
fn encoded(value: &str) -> String {
    value
        .chars()
        .map(|character| match character {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => character.to_string(),
            other => other
                .to_string()
                .into_bytes()
                .iter()
                .map(|byte| format!("%{byte:02X}"))
                .collect(),
        })
        .collect()
}

/// Create the MSK Serverless cluster in `network`, wait until MSK reports it `ACTIVE`, and answer
/// the first `host:port` pair of the SASL/IAM bootstrap string it publishes.
///
/// MSK Serverless offers ONE access path — a client authenticates with IAM access control over
/// TLS — so `bootstrapBrokerStringSaslIam` is the string a client of such a cluster dials.
async fn published_sasl_iam_address(router: &MultiServiceRouter, network: &Network) -> String {
    let created = kafka(
        router,
        "POST",
        "/api/v2/clusters",
        &json!({
            "clusterName": CLUSTER,
            "serverless": {
                "vpcConfigs": [{
                    "subnetIds": network.subnet_ids,
                    "securityGroupIds": [network.group_id],
                }],
                "clientAuthentication": {"sasl": {"iam": {"enabled": true}}},
            },
        }),
    )
    .await;
    let arn = created
        .get("clusterArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup: the create must report a clusterArn, got {created}"))
        .to_string();
    let uri = format!("/api/v2/clusters/{}", encoded(&arn));
    let deadline = Instant::now() + CLOCK_BUDGET;
    loop {
        let described = kafka(router, "GET", &uri, &Value::Null).await;
        if described.pointer("/clusterInfo/state").and_then(Value::as_str) == Some("ACTIVE") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the cluster never reached ACTIVE, last reported {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    let published = kafka(
        router,
        "GET",
        &format!("/v1/clusters/{}/bootstrap-brokers", encoded(&arn)),
        &Value::Null,
    )
    .await;
    let advertised = published
        .get("bootstrapBrokerStringSaslIam")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("setup: a serverless cluster must publish a SASL/IAM string, got {published}")
        });
    advertised
        .split(',')
        .map(|pair| pair.trim().to_string())
        .next()
        .expect("setup: the published string carries a host:port pair")
}

/// The handler every row runs: it drives the broker connection the way a client library drives one
/// — a socket in non-blocking mode, every answer waited for with a multiplexer — and reports what
/// the broker answered.
const CLIENT_SOURCE: &str = r#"
import base64
import json
import select
import selectors
import socket
import ssl

# The API keys this client sends, as the Apache Kafka protocol numbers them.
API_VERSIONS = 18
METADATA = 3
SASL_HANDSHAKE = 17
SASL_AUTHENTICATE = 36

# The client this handler identifies itself to the broker as.
CLIENT_ID = b"multiplexing-client"

# How long one wait for the broker's answer is given, in seconds. Generous: what is under test is
# WHETHER a wait on this socket ends when the broker writes, never how fast a host answers, and
# the invocation's own Timeout bounds every wait besides.
WAIT = 30.0


def _header(api_key, api_version, correlation):
    """The request header of a non-flexible Apache Kafka request (header version 1)."""
    return (
        api_key.to_bytes(2, "big")
        + api_version.to_bytes(2, "big")
        + correlation.to_bytes(4, "big")
        + len(CLIENT_ID).to_bytes(2, "big")
        + CLIENT_ID
    )


def _string(data, at):
    length = int.from_bytes(data[at : at + 2], "big", signed=True)
    if length < 0:
        return (None, at + 2)
    return (data[at + 2 : at + 2 + length].decode("utf-8"), at + 2 + length)


def _string_bytes(text):
    raw = text.encode("utf-8")
    return len(raw).to_bytes(2, "big") + raw


def _awaited(stream, which):
    """The descriptors `which` reports ready for a read on `stream`.

    This is the whole of how a client library waits: it hands the connection to the platform's
    multiplexer and is told when that connection has something.
    """
    if which == "select":
        readable, _writable, _exceptional = select.select([stream], [], [], WAIT)
        return [entry.fileno() for entry in readable]
    selector = selectors.DefaultSelector()
    selector.register(stream, selectors.EVENT_READ)
    try:
        return [key.fd for key, _events in selector.select(WAIT)]
    finally:
        selector.close()


def _read_exact(session, count):
    """Read `count` bytes, waiting for each of them with the multiplexer and never blocking."""
    stream = session["stream"]
    taken = b""
    while len(taken) < count:
        ready = _awaited(stream, session["multiplexer"])
        session["waits"].append(ready == [stream.fileno()])
        if not ready:
            raise OSError("the broker did not answer inside the wait")
        try:
            chunk = stream.recv(count - len(taken))
        except BlockingIOError:
            continue
        if not chunk:
            raise OSError("the broker closed the connection")
        taken += chunk
    return taken


def _call(session, api_key, api_version, correlation, body=b""):
    """One request frame, and the whole of the answer to it."""
    frame = _header(api_key, api_version, correlation) + body
    session["stream"].sendall(len(frame).to_bytes(4, "big") + frame)
    length = int.from_bytes(_read_exact(session, 4), "big")
    return _read_exact(session, length)


def _credential(event):
    """The SigV4 credential the client's token carries: the key that signed it, scoped to this
    cluster's Region and to the MSK data plane's signing name."""
    return "%s/20260101/%s/kafka-cluster/aws4_request" % (
        event["access_key"],
        event["region"],
    )


def _iam_payload(event):
    """The `AWS_MSK_IAM` payload: the signed `kafka-cluster:Connect` request, as the Java
    client's exchange sends it."""
    return json.dumps(
        {
            "version": "2020_10_22",
            "host": event["host"],
            "user-agent": "multiplexing-client",
            "action": "kafka-cluster:Connect",
            "x-amz-algorithm": "AWS4-HMAC-SHA256",
            "x-amz-credential": _credential(event),
            "x-amz-date": "20260101T000000Z",
            "x-amz-signedheaders": "host",
            "x-amz-signature": "6a7b8c9d0e1f2a3b",
        }
    ).encode("utf-8")


def _oauth_bearer_payload(event):
    """The RFC 7628 message: the same signed `kafka-cluster:Connect` request, carried
    base64url-encoded in the `auth=Bearer` field, which is how every non-Java client
    authenticates with MSK's IAM access control."""
    presigned = (
        "https://%s/?Action=kafka-cluster%%3AConnect"
        "&X-Amz-Algorithm=AWS4-HMAC-SHA256"
        "&X-Amz-Credential=%s"
        "&X-Amz-Date=20260101T000000Z"
        "&X-Amz-Expires=900"
        "&X-Amz-SignedHeaders=host"
        "&X-Amz-Signature=6a7b8c9d0e1f2a3b"
    ) % (event["host"], _credential(event))
    token = base64.urlsafe_b64encode(presigned.encode("utf-8")).decode("ascii")
    return ("n,,\x01auth=Bearer " + token + "\x01\x01").encode("utf-8")


def _api_versions(session):
    reply = _call(session, API_VERSIONS, 0, 11)
    count = int.from_bytes(reply[6:10], "big", signed=True)
    served = [
        int.from_bytes(reply[10 + index * 6 : 12 + index * 6], "big", signed=True)
        for index in range(count)
    ]
    return {
        "error_code": int.from_bytes(reply[4:6], "big", signed=True),
        "serves_sasl_authenticate": SASL_AUTHENTICATE in served,
        "serves_metadata": METADATA in served,
    }


def _metadata(session):
    # Every topic, which version 1 asks for with a null topic array.
    reply = _call(session, METADATA, 1, 14, (-1).to_bytes(4, "big", signed=True))
    at = 4
    count = int.from_bytes(reply[at : at + 4], "big", signed=True)
    at += 4
    brokers = []
    for _each in range(count):
        node = int.from_bytes(reply[at : at + 4], "big", signed=True)
        at += 4
        host, at = _string(reply, at)
        port = int.from_bytes(reply[at : at + 4], "big", signed=True)
        at += 4
        _rack, at = _string(reply, at)
        brokers.append({"node": node, "host": host, "port": port})
    return {"brokers": brokers}


def handler(event, context):
    opened = socket.socket()
    opened.settimeout(WAIT)
    try:
        opened.connect((event["host"], event["port"]))
    except OSError as refused:
        opened.close()
        return {"connected": False, "refused": str(refused)}
    try:
        secure = ssl.create_default_context()
        stream = secure.wrap_socket(opened, server_hostname=event["host"])
        # From here on the socket is driven exactly as a client library drives one: it never
        # blocks, and every answer is waited for with the platform's own multiplexer.
        stream.setblocking(False)
        session = {"stream": stream, "multiplexer": event["multiplexer"], "waits": []}
        answered = {
            "connected": True,
            "tls_version": stream.version(),
            "descriptor": stream.fileno(),
        }
        answered["api_versions"] = _api_versions(session)
        handshake = _call(
            session, SASL_HANDSHAKE, 1, 12, _string_bytes(event["mechanism"])
        )
        answered["handshake_error"] = int.from_bytes(handshake[4:6], "big", signed=True)
        payload = (
            _iam_payload(event)
            if event["mechanism"] == "AWS_MSK_IAM"
            else _oauth_bearer_payload(event)
        )
        authenticated = _call(
            session, SASL_AUTHENTICATE, 1, 13, len(payload).to_bytes(4, "big") + payload
        )
        answered["authenticate_error"] = int.from_bytes(
            authenticated[4:6], "big", signed=True
        )
        # Only an ADMITTED connection asks the broker anything else: a refused exchange leaves
        # the connection unauthenticated, and the client of one has nothing to read back.
        if answered["authenticate_error"] == 0:
            answered["metadata"] = _metadata(session)
        answered["waits"] = len(session["waits"])
        answered["every_wait_named_this_socket"] = all(session["waits"])
        return answered
    finally:
        opened.close()
"#;

/// Create the client function and bring its activation forward, which is what waiting it out
/// would do.
async fn deploy_the_client(emulator: &Emulator) {
    let created = create_function(
        &emulator.router,
        &json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Timeout": FUNCTION_TIMEOUT,
            "MemorySize": FUNCTION_MEMORY,
            "Code": {"ZipFile": zip_file(&package(CLIENT_SOURCE))},
        }),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "setup: CreateFunction must succeed, got {} with {}",
        created.status,
        created.json()
    );
    make_activation_due(&emulator.engine);
}

/// Invoke the client and answer with the payload it produced.
async fn invoke(router: &MultiServiceRouter, case: &str, event: &Value) -> Value {
    let answered: Answer = json_call(
        router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/invocations"),
        event,
    )
    .await;
    let payload = answered.json();
    assert_eq!(
        answered.status, 200,
        "case {case:?}: expected HTTP 200 from Invoke, got {} ({payload})",
        answered.status
    );
    assert_eq!(
        answered.header("x-amz-function-error"),
        None,
        "case {case:?}: the client must run to completion, got {payload}"
    );
    payload
}

/// Kafka's own protocol error number for a refused SASL exchange (`SASL_AUTHENTICATION_FAILED`),
/// which is an Apache Kafka constant rather than a value of this account.
const SASL_AUTHENTICATION_FAILED: i64 = 58;

/// A Region that is NOT the cluster's: a credential scoped to it is not a credential for this
/// cluster's brokers, whoever presents it.
const ANOTHER_REGION: &str = "eu-west-1";

/// RULE: a client that multiplexes its connection completes the SASL_SSL / IAM handshake on the
/// address `GetBootstrapBrokers` published and is served its requests — and the broker ADMITS it
/// on the credential the exchange carries, refusing one that is not scoped to this cluster.
#[tokio::test]
async fn a_multiplexing_client_is_served_on_the_published_sasl_iam_address() {
    let _stream = one_invocation_stream_at_a_time().await;
    let emulator = emulator();
    let network = network(&emulator.ec2, "the cluster's network", PREFIX, 2).await;
    let address = published_sasl_iam_address(&emulator.router, &network).await;
    let (host, port) = address
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("setup: the published address carries a port, got {address:?}"));
    let port: u32 = port
        .parse()
        .unwrap_or_else(|_| panic!("setup: the published port is a number, got {address:?}"));
    deploy_the_client(&emulator).await;
    // The rows: which multiplexer the client waits with, which of the two IAM mechanisms Amazon
    // MSK offers it authenticates with, and whether the credential it carries is scoped to this
    // cluster's Region at all — the last being what decides whether the broker admits it.
    for multiplexer in ["select", "selectors"] {
        for mechanism in ["AWS_MSK_IAM", "OAUTHBEARER"] {
            for (scope, admitted) in [(REGION, true), (ANOTHER_REGION, false)] {
                let case = format!(
                    "{mechanism} scoped to {scope}, waited on with {multiplexer}"
                );
                let answered = invoke(
                    &emulator.router,
                    &case,
                    &json!({
                        "host": host,
                        "port": port,
                        "multiplexer": multiplexer,
                        "mechanism": mechanism,
                        "access_key": ACCESS_KEY_ID,
                        "region": scope,
                    }),
                )
                .await;
                assert_eq!(
                    answered["connected"],
                    json!(true),
                    "case {case:?}: expected the published address to accept the connection, got \
                     {answered}"
                );
                let version = answered["tls_version"].as_str().unwrap_or_default();
                assert!(
                    version.starts_with("TLSv1"),
                    "case {case:?}: expected a negotiated TLS session, got {answered}"
                );
                assert!(
                    answered["descriptor"].as_i64().unwrap_or(-1) > 2,
                    "case {case:?}: expected the socket to hold a descriptor a selector can \
                     watch, got {answered}"
                );
                assert_eq!(
                    answered.pointer("/api_versions/error_code"),
                    Some(&json!(0)),
                    "case {case:?}: expected the broker to answer ApiVersions, got {answered}"
                );
                for served in ["serves_sasl_authenticate", "serves_metadata"] {
                    assert_eq!(
                        answered.pointer(&format!("/api_versions/{served}")),
                        Some(&json!(true)),
                        "case {case:?}: expected the broker to advertise {served}, got {answered}"
                    );
                }
                assert_eq!(
                    answered["handshake_error"],
                    json!(0),
                    "case {case:?}: expected the cluster to offer this mechanism, got {answered}"
                );
                let expected = match admitted {
                    true => 0,
                    false => SASL_AUTHENTICATION_FAILED,
                };
                assert_eq!(
                    answered["authenticate_error"],
                    json!(expected),
                    "case {case:?}: expected the exchange to answer {expected}, got {answered}"
                );
                let brokers = answered
                    .pointer("/metadata/brokers")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                match admitted {
                    true => assert!(
                        brokers.iter().any(|broker| {
                            broker["host"] == json!(host) && broker["port"] == json!(port)
                        }),
                        "case {case:?}: expected Metadata to report the broker at the published \
                         address {address:?}, got {answered}"
                    ),
                    false => assert!(
                        brokers.is_empty(),
                        "case {case:?}: a refused exchange must leave the connection \
                         unauthenticated, got {answered}"
                    ),
                }
                assert!(
                    answered["waits"].as_i64().unwrap_or_default() > 0,
                    "case {case:?}: expected every answer to have been waited for, got {answered}"
                );
                assert_eq!(
                    answered["every_wait_named_this_socket"],
                    json!(true),
                    "case {case:?}: expected each wait to report this socket and no other, got \
                     {answered}"
                );
            }
        }
    }
}
