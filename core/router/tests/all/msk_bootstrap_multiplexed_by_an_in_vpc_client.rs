// SPDX-License-Identifier: CC0-1.0

//! The Amazon MSK Serverless bootstrap address, reached from INSIDE the cluster's own VPC by a
//! client that MULTIPLEXES its connection — which is both halves of what a real Kafka client is.
//!
//! RULE: the SASL/IAM address `GetBootstrapBrokers` advertises for a serverless cluster is one a
//! client running inside that cluster's VPC reaches and is served the Apache Kafka wire protocol
//! on, and it is served to a client that drives its socket the way every maintained client library
//! does: the socket is registered with the platform's own multiplexer, each answer is waited for on
//! it, and every read is a non-blocking one. A client whose socket the multiplexer will not take,
//! or whose non-blocking read waits instead of answering, never gets a frame out — whatever the
//! broker behind the address serves.
//!
//! Four services have to agree for that to hold — Amazon EC2 owns the VPC and its subnets, Amazon
//! MSK opens the cluster's brokers and publishes their address, CloudFormation deploys the function
//! with its execution role, and Lambda runs it attached to that VPC — so the suite lives here. The
//! network, the control-plane calls and the router are the sibling suite's
//! ([`crate::msk_bootstrap_reached_from_an_in_vpc_function`], which drives the published addresses
//! of a PROVISIONED cluster with a BLOCKING socket); what is this suite's own is the serverless
//! cluster, the multiplexed client and what it asserts.
//!
//! The rows differ along which multiplexer the client waits with: `select`, and the selector the
//! standard library picks for this platform, which is the one a client library uses.
//!
//! What this suite drives is the first frame of a connection, `ApiVersions`, which a broker answers
//! before any authentication. The SASL/IAM exchange over the same address — the credential the
//! broker admits, and the one it refuses — is pinned by the suite of the crate that owns the socket
//! seam (`services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/handler_msk_sasl_iam_multiplexed_session.rs`).

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::msk_bootstrap_reached_from_an_in_vpc_function::{
    build_router, cloudformation, ec2_network, kafka, lambda, Network, CREATE_COMPLETE,
    FUNCTION_MEMORY, FUNCTION_TIMEOUT, LOOK, LOOKS,
};
use crate::query_wire::{elements, form_encode, opt_element, physical_ids_of};

/// The cluster every row dials, the stack that carries the client, and its parts.
const CLUSTER: &str = "xsvc-msk-mux-cluster";
const STACK: &str = "xsvc-msk-mux-client";
const EXEC_ROLE: &str = "xsvc-msk-mux-exec";
const FUNCTION: &str = "xsvc-msk-mux-client-fn";

/// The handler the client runs: it drives the broker connection the way a client library drives one
/// — a socket in non-blocking mode, the answer waited for on a multiplexer — and reports what the
/// broker answered.
const CLIENT_HANDLER: &str = r#"
import select
import selectors
import socket
import ssl

# The API keys this client names, as the Apache Kafka protocol numbers them.
API_VERSIONS = 18
METADATA = 3
SASL_AUTHENTICATE = 36

# The client this handler identifies itself to the broker as.
CLIENT_ID = b"in-vpc-multiplexing-client"

# How long one wait for the broker's answer is given, in seconds. Generous: what is under test is
# WHETHER the wait ends when the broker writes, never how fast a host answers, and the
# invocation's own Timeout bounds every wait besides.
WAIT = 30.0


def _awaited(stream, which):
    """The descriptors `which` reports ready for a read on `stream` — the whole of how a client
    library waits: it hands the connection to the platform's multiplexer and is told when that
    connection has something."""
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
    """Read `count` bytes, waiting for each of them on the multiplexer and never blocking."""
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


def handler(event, context):
    host, _, port = event["broker"].rpartition(":")
    opened = socket.socket()
    opened.settimeout(WAIT)
    try:
        opened.connect((host, int(port)))
    except OSError as refused:
        opened.close()
        return {"connected": False, "refused": str(refused)}
    try:
        secure = ssl.create_default_context()
        stream = secure.wrap_socket(opened, server_hostname=host)
        # From here on the socket is driven exactly as a client library drives one: it never
        # blocks, and the answer is waited for on the platform's own multiplexer.
        stream.setblocking(False)
        session = {"stream": stream, "multiplexer": event["multiplexer"], "waits": []}
        # `ApiVersions` is the first frame of every connection, answered before any
        # authentication: a request header of the non-flexible form (header version 1), and an
        # empty body at version 0.
        frame = (
            API_VERSIONS.to_bytes(2, "big")
            + (0).to_bytes(2, "big")
            + (11).to_bytes(4, "big")
            + len(CLIENT_ID).to_bytes(2, "big")
            + CLIENT_ID
        )
        stream.sendall(len(frame).to_bytes(4, "big") + frame)
        length = int.from_bytes(_read_exact(session, 4), "big")
        reply = _read_exact(session, length)
        count = int.from_bytes(reply[6:10], "big", signed=True)
        served = [
            int.from_bytes(reply[10 + index * 6 : 12 + index * 6], "big", signed=True)
            for index in range(count)
        ]
        return {
            "connected": True,
            "tls_version": stream.version(),
            "descriptor": stream.fileno(),
            "correlation": int.from_bytes(reply[0:4], "big"),
            "error_code": int.from_bytes(reply[4:6], "big", signed=True),
            "serves_sasl_authenticate": SASL_AUTHENTICATE in served,
            "serves_metadata": METADATA in served,
            "waits": len(session["waits"]),
            "every_wait_named_this_socket": all(session["waits"]),
        }
    finally:
        opened.close()
"#;

/// Create the MSK Serverless cluster in `network`, wait until MSK reports it `ACTIVE`, and answer
/// the first `host:port` pair of the SASL/IAM bootstrap string it publishes — the one access path a
/// serverless cluster offers.
async fn published_sasl_iam_address(router: &MultiServiceRouter, network: &Network) -> String {
    let (status, created) = kafka(
        router,
        "POST",
        "/api/v2/clusters",
        Some(json!({
            "clusterName": CLUSTER,
            "serverless": {
                "vpcConfigs": [{
                    "subnetIds": network.subnets,
                    "securityGroupIds": [network.group],
                }],
                "clientAuthentication": {"sasl": {"iam": {"enabled": true}}},
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateClusterV2 must succeed, got {status} with {created}"
    );
    let arn = created
        .get("clusterArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup: the create must report a clusterArn, got {created}"))
        .to_string();
    let uri = format!("/api/v2/clusters/{}", form_encode(&arn));
    let mut last = Value::Null;
    for _ in 0..LOOKS {
        let (status, described) = kafka(router, "GET", &uri, None).await;
        assert_eq!(
            status, 200,
            "setup: DescribeClusterV2 must succeed, got {status} with {described}"
        );
        last = described;
        if last.pointer("/clusterInfo/state").and_then(Value::as_str) == Some("ACTIVE") {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    assert_eq!(
        last.pointer("/clusterInfo/state").and_then(Value::as_str),
        Some("ACTIVE"),
        "setup: the cluster must reach ACTIVE, last reported {last}"
    );
    let (status, published) = kafka(
        router,
        "GET",
        &format!("/v1/clusters/{}/bootstrap-brokers", form_encode(&arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: GetBootstrapBrokers must succeed, got {status} with {published}"
    );
    published
        .get("bootstrapBrokerStringSaslIam")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("setup: a serverless cluster must publish a SASL/IAM string, got {published}")
        })
        .split(',')
        .map(|pair| pair.trim().to_string())
        .next()
        .expect("setup: the published string carries a host:port pair")
}

/// Deploy the client: the execution role, and the function ATTACHED to the cluster's own VPC. The
/// inline source is archived into the deployment package by CloudFormation, which is how a function
/// whose handler is written here comes to exist. Answers the physical id of each resource.
async fn deploy(router: &MultiServiceRouter, network: &Network) -> BTreeMap<String, String> {
    let template = json!({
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
                    "Policies": [{
                        "PolicyName": "client-grants",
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
            "Client": {
                "Type": "AWS::Lambda::Function",
                "Properties": {
                    "FunctionName": FUNCTION,
                    "Runtime": "python3.12",
                    "Handler": "index.handler",
                    "Role": {"Fn::GetAtt": ["ExecRole", "Arn"]},
                    "Timeout": FUNCTION_TIMEOUT,
                    "MemorySize": FUNCTION_MEMORY,
                    "VpcConfig": {
                        "SubnetIds": network.subnets,
                        "SecurityGroupIds": [network.group],
                    },
                    "Code": {"ZipFile": CLIENT_HANDLER},
                },
            },
        },
    })
    .to_string();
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
        "setup: CreateStack({STACK:?}) must be accepted, got {status} with {answered}"
    );
    let mut reported = String::new();
    let mut described = String::new();
    for _ in 0..LOOKS {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", STACK)]).await;
        assert_eq!(
            status, 200,
            "setup: DescribeStacks({STACK:?}) must succeed, got {status} with {body}"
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
            cloudformation(router, "DescribeStackEvents", &[("StackName", STACK)]).await;
        elements(&events, "ResourceStatusReason")
    };
    assert_eq!(
        reported, CREATE_COMPLETE,
        "setup: the stack must reach {CREATE_COMPLETE}, got {described} with resource failures \
         {failures:?}"
    );
    let (status, resources) =
        cloudformation(router, "DescribeStackResources", &[("StackName", STACK)]).await;
    assert_eq!(
        status, 200,
        "setup: DescribeStackResources({STACK:?}) must succeed, got {status} with {resources}"
    );
    physical_ids_of(&resources)
}

/// Wait until Lambda reports the client function `Active`.
async fn wait_until_active(router: &MultiServiceRouter) {
    let mut last = Value::Null;
    for _ in 0..LOOKS {
        let (_status, _headers, configuration) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{FUNCTION}/configuration"),
            &[],
        )
        .await;
        if configuration["State"].as_str() == Some("Active") {
            return;
        }
        last = configuration;
        tokio::time::sleep(LOOK).await;
    }
    panic!("setup: Lambda must report {FUNCTION:?} Active, last reported {last}");
}

/// Invoke the client with one row's event, and answer the report the handler returned.
async fn invoke(router: &MultiServiceRouter, case: &str, event: &Value) -> Value {
    let (status, headers, payload) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/invocations"),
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
        "case {case:?}: the client must run to completion, got {raised:?} with {payload}"
    );
    payload
}

/// RULE: a multiplexing, non-blocking client inside the cluster's VPC is served on the advertised
/// serverless address.
#[tokio::test]
async fn an_in_vpc_multiplexing_client_is_served_on_the_advertised_serverless_address() {
    let router = build_router();
    let network = ec2_network(&router).await;
    let address = published_sasl_iam_address(&router, &network).await;
    let physical = deploy(&router, &network).await;
    assert_eq!(
        physical.get("Client").map(String::as_str),
        Some(FUNCTION),
        "setup: the stack must carry the client function, got {physical:?}"
    );
    wait_until_active(&router).await;
    // The rows: which multiplexer the client waits on its connection with.
    for multiplexer in ["select", "selectors"] {
        let case = format!("a client waiting with {multiplexer}");
        let answered = invoke(
            &router,
            &case,
            &json!({"broker": address, "multiplexer": multiplexer}),
        )
        .await;
        assert_eq!(
            answered["connected"],
            json!(true),
            "case {case:?}: expected the advertised address to accept the connection from inside \
             the VPC, got {answered}"
        );
        let version = answered["tls_version"].as_str().unwrap_or_default();
        assert!(
            version.starts_with("TLSv1"),
            "case {case:?}: expected a negotiated TLS session, got {answered}"
        );
        assert!(
            answered["descriptor"].as_i64().unwrap_or(-1) > 2,
            "case {case:?}: expected the socket to hold a descriptor the multiplexer can watch, \
             got {answered}"
        );
        assert_eq!(
            answered["error_code"],
            json!(0),
            "case {case:?}: expected the broker to answer ApiVersions, got {answered}"
        );
        assert_eq!(
            answered["correlation"],
            json!(11),
            "case {case:?}: expected the answer to carry the request's own correlation id, got \
             {answered}"
        );
        for served in ["serves_sasl_authenticate", "serves_metadata"] {
            assert_eq!(
                answered[served],
                json!(true),
                "case {case:?}: expected the broker to advertise {served}, got {answered}"
            );
        }
        assert!(
            answered["waits"].as_i64().unwrap_or_default() > 0,
            "case {case:?}: expected the answer to have been waited for on the multiplexer, got \
             {answered}"
        );
        assert_eq!(
            answered["every_wait_named_this_socket"],
            json!(true),
            "case {case:?}: expected each wait to report this socket and no other, got {answered}"
        );
    }
}
