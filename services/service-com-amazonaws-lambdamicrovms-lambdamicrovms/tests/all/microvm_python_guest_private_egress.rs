// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the PRIVATE destinations a MicroVM's PYTHON guest reaches through
//! its `egressNetworkConnectors`: that the connection its own `socket` opens is decided by
//! the emulated network and by nothing about the language the image's command starts, and
//! that the guest observes the decision as its own standard library reports it.
//!
//! The suite beside this one (`microvm_guest_data_plane`) states the same rule over a
//! JavaScript guest and over a destination that is a bare network interface. This one
//! drives it over the other engine and over the destination form a client reaches a managed
//! service by — an INTERFACE VPC endpoint's own network interface, created through Amazon
//! EC2's `CreateVpcEndpoint` — and over the ingress rule being revoked and authorized
//! again while the same request is repeated, because what admits the path is the
//! destination's security group rather than anything held about the MicroVM.
//!
//! Each test states a RULE and exercises it over a SET of inputs; the addresses, ports and
//! ids any one row carries are examples, not the specification. The control plane is driven
//! over the wire through the router the emulator boots, with Amazon S3 (the code artifact),
//! Amazon EC2 (the VPC, the subnet, the endpoint and the security groups) and lambda-core
//! (the connector) mounted beside this service on one engine, so every answer is computed
//! from records those services really hold; the endpoint itself is driven through
//! `state::microvm_endpoint::serve_request`, the one decision the core's HTTPS listener
//! hands every request on that address to.
//!
//! The guest's program is written here and materialised by the image's own build steps: it
//! answers `/health`, and for `/connect?host=&port=` it opens ONE connection with
//! `socket.create_connection` and reports what its own standard library observed of it.
//! Nothing in the assertions below is a value this emulator chose.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_lambdamicrovms_lambdamicrovms::state::microvm_network::LINK_LOCAL_PREFIX;
use smithy_server_runtime::MultiServiceRouter;

use crate::microvm_guest_data_plane::{
    active_connector, auth_token, ec2, emulator, guest_image, ingress, internet_egress_arn,
    network, running_microvm, specification_only_artifact, stage_artifact, Network,
};
use crate::microvm_lifecycle::REGION;

/// The port the rows admit first, and the one a MicroVM reaches a private HTTPS
/// destination on.
const FIRST_PORT: i32 = 443;

/// A second port, admitted by a rule of its own part-way through the table: what shows the
/// admitted PORT is what the rule carries rather than the destination.
const SECOND_PORT: i32 = 8_443;

/// A port no rule of this suite ever admits.
const UNADMITTED_PORT: i32 = 9_999;

/// The first and last port of the IANA dynamic (ephemeral) range, which a guest's own
/// outbound connection takes its local port from — the bounds IANA's Service Name and
/// Transport Protocol Port Number Registry gives that range.
const EPHEMERAL_RANGE: (i64, i64) = (49_152, 65_535);

/// The interface endpoint service this suite's VPC endpoint is created to: one name of the
/// catalogue `DescribeVpcEndpointServices` reports, in the `com.amazonaws.<region>.<label>`
/// form AWS publishes its own services under.
fn endpoint_service_name() -> String {
    format!("com.amazonaws.{REGION}.secretsmanager")
}

/// The PYTHON guest this suite runs: an `http.server` program that answers `/health` and,
/// for `/connect?host=&port=`, opens ONE outbound connection and reports what its own
/// `socket` call observed — the peer and the local end of a connection that was carried,
/// and the class of what was raised for one that was not.
const PYTHON_GUEST: &str = r#"
import errno
import json
import socket
import urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        parsed = urllib.parse.urlparse(self.path)
        query = urllib.parse.parse_qs(parsed.query)
        if parsed.path == "/health":
            self.answer(200, {"healthy": True})
            return
        if parsed.path != "/connect":
            self.answer(404, {"error": "no such path"})
            return
        host = query.get("host", [""])[0]
        port = int(query.get("port", ["0"])[0])
        self.answer(200, self.connected(host, port))

    def connected(self, host, port):
        try:
            opened = socket.create_connection((host, port), timeout=8)
        except TimeoutError as raised:
            # `socket.timeout` is this class, which is what an address nothing answers at
            # ends a connection attempt with.
            return {
                "connected": False,
                "outcome": "timed_out",
                "peer": [host, port],
                "detail": str(raised)[:200],
            }
        except ConnectionRefusedError:
            return {"connected": False, "outcome": "refused", "peer": [host, port]}
        except OSError as raised:
            unreachable = (errno.EHOSTUNREACH, errno.ENETUNREACH)
            outcome = (
                "unreachable"
                if raised.errno in unreachable
                else "error:" + type(raised).__name__
            )
            return {"connected": False, "outcome": outcome, "peer": [host, port]}
        try:
            return {
                "connected": True,
                "outcome": "connected",
                "peer": list(opened.getpeername()),
                "local": list(opened.getsockname()),
            }
        finally:
            opened.close()

    def answer(self, status, body):
        payload = json.dumps(body).encode("utf-8")
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


if __name__ == "__main__":
    HTTPServer(("0.0.0.0", 8080), Handler).serve_forever()
"#;

/// Where the build step writes this suite's guest, and so the module its command starts:
/// a directory the build itself makes, which is not the path any other suite stages a
/// Python guest at — the rule is about the program, never about where it sits.
const GUEST_MODULE: &str = "/opt/egress/guest.py";

/// The container specification that declares that guest the way a client's build context
/// does: the interpreter installed, the directory made, the module written by a `RUN` step
/// out of a decoded pipeline, and the command starting it through a shell.
fn guest_specification() -> String {
    let encoded = aws_smithy_types::base64::encode(PYTHON_GUEST);
    let directory = GUEST_MODULE
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or_default();
    format!(
        "FROM public.ecr.aws/amazonlinux/amazonlinux:2023\n\
         RUN dnf install -y python3 && dnf clean all\n\
         RUN mkdir -p {directory}\n\
         RUN echo {encoded} | base64 -d > {GUEST_MODULE}\n\
         CMD [\"/bin/sh\", \"-c\", \"python3 {GUEST_MODULE}\"]\n"
    )
}

/// Everything this suite stands up once: the network, the ACTIVE VPC-egress connector, the
/// interface VPC endpoint the rows reach, and the two MicroVMs running the Python guest.
struct Standing {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
    network: Network,
    /// The address the interface VPC endpoint's own network interface holds.
    endpoint_address: String,
    /// The MicroVM attached to the ACTIVE VPC-egress connector, and its auth token.
    connected: (String, String),
    /// The MicroVM attached only to the AWS-managed internet-egress connector, and its
    /// token.
    internet_only: (String, String),
}

/// Create an INTERFACE VPC endpoint in `network`'s subnet carrying `network`'s destination
/// security group, and answer the private address its own network interface holds — read
/// back from Amazon EC2 rather than chosen here.
async fn vpc_endpoint_address(router: &MultiServiceRouter, network: &Network) -> String {
    let client = ec2(router);
    let created = client
        .create_vpc_endpoint()
        .vpc_id(&network.vpc_id)
        .service_name(endpoint_service_name())
        .vpc_endpoint_type(aws_sdk_ec2::types::VpcEndpointType::Interface)
        .subnet_ids(&network.subnet_id)
        .security_group_ids(&network.target_group)
        .private_dns_enabled(false)
        .send()
        .await
        .unwrap_or_else(|error| panic!("the VPC endpoint is created: {error:?}"));
    let interfaces: Vec<String> = created
        .vpc_endpoint()
        .map(|endpoint| endpoint.network_interface_ids().to_vec())
        .unwrap_or_default();
    assert!(
        !interfaces.is_empty(),
        "an interface VPC endpoint stands up network interfaces of its own, got {created:?}"
    );
    let described = client
        .describe_network_interfaces()
        .set_network_interface_ids(Some(interfaces.clone()))
        .send()
        .await
        .unwrap_or_else(|error| panic!("the endpoint's interfaces are described: {error:?}"));
    described
        .network_interfaces()
        .iter()
        .find_map(|interface| interface.private_ip_address().map(str::to_string))
        .unwrap_or_else(|| {
            panic!("the endpoint's interface {interfaces:?} holds a private address: {described:?}")
        })
}

/// Stand all of that up.
async fn standing() -> Standing {
    let (router, engine) = emulator();
    let network = network(&router).await;
    ingress(&router, &network.target_group, FIRST_PORT, true).await;
    let endpoint_address = vpc_endpoint_address(&router, &network).await;
    let connector = active_connector(&router, &network).await;
    stage_artifact(
        &router,
        "mvm-python-egress",
        "guest.zip",
        specification_only_artifact(&guest_specification()),
    )
    .await;
    let image = guest_image(
        &router,
        "python-private-egress",
        "s3://mvm-python-egress/guest.zip",
    )
    .await;
    let (connected_id, _) = running_microvm(&router, &image, &[connector]).await;
    let (internet_id, _) = running_microvm(&router, &image, &[internet_egress_arn()]).await;
    let connected_token = auth_token(&router, &connected_id).await;
    let internet_token = auth_token(&router, &internet_id).await;
    Standing {
        router,
        engine,
        network,
        endpoint_address,
        connected: (connected_id, connected_token),
        internet_only: (internet_id, internet_token),
    }
}

/// The body the guest of `microvm` answered a `/connect` of `address`:`port` with, which
/// must be the guest's own 200.
async fn guest_connect(
    standing: &Standing,
    case: &str,
    microvm: &(String, String),
    address: &str,
    port: i32,
) -> Value {
    let (status, body) = crate::microvm_guest_data_plane::through_endpoint(
        &standing.router,
        &standing.engine,
        &microvm.0,
        &format!("/connect?host={address}&port={port}"),
        &microvm.1,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GET /connect?host={address}&port={port} on {} must be answered by \
         the guest itself, got {status} {body}",
        microvm.0
    );
    body
}

/// Which destination a row reaches: the address is read off Amazon EC2's own records in
/// both cases, so neither is a value this suite chose.
#[derive(Clone, Copy, Debug)]
enum Destination {
    /// The interface VPC endpoint's own network interface.
    VpcEndpoint,
    /// A bare network interface of the same subnet.
    Interface,
}

/// One row of the reachability table: what a failing assertion calls it, the MicroVM
/// asked, the destination, the port, the ingress rule change made first (the port and
/// whether it is authorized or revoked), and whether the connection is carried.
struct ConnectRow<'a> {
    case: &'a str,
    microvm: Source,
    destination: Destination,
    port: i32,
    change: Option<(i32, bool)>,
    connects: bool,
}

/// Which MicroVM a row asks: the one on the customer's VPC-egress connector, or the one on
/// the AWS-managed internet-egress connector alone.
#[derive(Clone, Copy, Debug)]
enum Source {
    VpcEgress,
    InternetEgressOnly,
}

/// RULE: a MicroVM guest's outbound connection is carried only by an attached ACTIVE
/// VPC-egress connector whose VPC holds the destination address and whose path the
/// destination's own security groups admit TCP on that port from the connector's subnet —
/// a decision about the emulated network alone, so it is the same whatever language the
/// image's command starts the guest in and whichever resource of the VPC holds the
/// destination address. The guest observes a carried connection as established, with the
/// destination as its peer and the MicroVM's own link-local address as the local end, and
/// an uncarried one as the timeout its own `socket` call raised.
///
/// The rows differ along the destination form (an interface VPC endpoint's network
/// interface, a bare network interface), the port (one a rule admits, one admitted
/// part-way through, one nothing admits), the MicroVM's attachment (the VPC-egress
/// connector, internet egress alone) and the ingress rule being revoked and authorized
/// again under the same request.
#[tokio::test(flavor = "multi_thread")]
async fn a_python_guests_private_connection_is_decided_by_the_connector_and_the_target_group() {
    let standing = standing().await;
    let group = standing.network.target_group.clone();

    let rows = vec![
        ConnectRow {
            case: "the interface endpoint of the connector's VPC, on the admitted port",
            microvm: Source::VpcEgress,
            destination: Destination::VpcEndpoint,
            port: FIRST_PORT,
            change: None,
            connects: true,
        },
        ConnectRow {
            case: "a bare interface of the same subnet, on the admitted port",
            microvm: Source::VpcEgress,
            destination: Destination::Interface,
            port: FIRST_PORT,
            change: None,
            connects: true,
        },
        ConnectRow {
            case: "the interface endpoint on a port no rule admits",
            microvm: Source::VpcEgress,
            destination: Destination::VpcEndpoint,
            port: UNADMITTED_PORT,
            change: None,
            connects: false,
        },
        ConnectRow {
            case: "the interface endpoint from a MicroVM attached only to internet egress",
            microvm: Source::InternetEgressOnly,
            destination: Destination::VpcEndpoint,
            port: FIRST_PORT,
            change: None,
            connects: false,
        },
        ConnectRow {
            case: "a bare interface from that same MicroVM",
            microvm: Source::InternetEgressOnly,
            destination: Destination::Interface,
            port: FIRST_PORT,
            change: None,
            connects: false,
        },
        ConnectRow {
            case: "the interface endpoint once the rule admitting the port is revoked",
            microvm: Source::VpcEgress,
            destination: Destination::VpcEndpoint,
            port: FIRST_PORT,
            change: Some((FIRST_PORT, false)),
            connects: false,
        },
        ConnectRow {
            case: "the bare interface under that same revocation",
            microvm: Source::VpcEgress,
            destination: Destination::Interface,
            port: FIRST_PORT,
            change: None,
            connects: false,
        },
        ConnectRow {
            case: "the interface endpoint on a second port a rule of its own admits",
            microvm: Source::VpcEgress,
            destination: Destination::VpcEndpoint,
            port: SECOND_PORT,
            change: Some((SECOND_PORT, true)),
            connects: true,
        },
        ConnectRow {
            case: "the first port, which that rule does not admit",
            microvm: Source::VpcEgress,
            destination: Destination::VpcEndpoint,
            port: FIRST_PORT,
            change: None,
            connects: false,
        },
        ConnectRow {
            case: "the first port once its own rule is authorized again",
            microvm: Source::VpcEgress,
            destination: Destination::VpcEndpoint,
            port: FIRST_PORT,
            change: Some((FIRST_PORT, true)),
            connects: true,
        },
    ];

    for row in rows {
        let case = row.case;
        if let Some((port, admit)) = row.change {
            ingress(&standing.router, &group, port, admit).await;
        }
        let microvm = match row.microvm {
            Source::VpcEgress => &standing.connected,
            Source::InternetEgressOnly => &standing.internet_only,
        };
        let address = match row.destination {
            Destination::VpcEndpoint => standing.endpoint_address.clone(),
            Destination::Interface => standing.network.target_address.clone(),
        };
        let body = guest_connect(&standing, case, microvm, &address, row.port).await;

        assert_eq!(
            body["connected"].as_bool(),
            Some(row.connects),
            "case {case:?}: expected connected={}, got {body}",
            row.connects
        );
        let expected_outcome = if row.connects { "connected" } else { "timed_out" };
        assert_eq!(
            body["outcome"].as_str(),
            Some(expected_outcome),
            "case {case:?}: expected outcome {expected_outcome:?}, got {body}"
        );
        assert_eq!(
            body["peer"],
            json!([address, row.port]),
            "case {case:?}: the guest reports the peer it was asked for, got {body}"
        );
        if !row.connects {
            assert!(
                body["local"].is_null(),
                "case {case:?}: a connection nothing carried has no local end, got {body}"
            );
            continue;
        }
        let local = body["local"][0].as_str().unwrap_or_else(|| {
            panic!("case {case:?}: a carried connection reports its local end: {body}")
        });
        assert!(
            is_link_local(local),
            "case {case:?}: expected a local address inside {LINK_LOCAL_PREFIX}, got {local:?}"
        );
        let local_port = body["local"][1].as_i64().unwrap_or_default();
        assert!(
            (EPHEMERAL_RANGE.0..=EPHEMERAL_RANGE.1).contains(&local_port),
            "case {case:?}: expected a local port inside the ephemeral range \
             {EPHEMERAL_RANGE:?}, got {local_port} in {body}"
        );
    }
}

/// One row of the endpoint-answer table: what a failing assertion calls it, the MicroVM
/// asked with its token, the guest path, and the status and body the guest's own program
/// must answer with.
type AnswerRow<'a> = (&'a str, &'a (String, String), &'a str, u16, Value);

/// RULE: the connectors a MicroVM is attached to decide its OUTBOUND connections and
/// nothing about its own endpoint, so the guest of a MicroVM reaching nothing private
/// answers a request on its published endpoint exactly as the guest of one whose connector
/// carries everything does.
#[tokio::test(flavor = "multi_thread")]
async fn a_python_guest_answers_its_own_endpoint_whatever_its_egress_carries() {
    let standing = standing().await;

    // (the case, the MicroVM asked, the path, the status and body its guest answers with)
    let rows: Vec<AnswerRow> = vec![
        (
            "the health path of the MicroVM on the VPC-egress connector",
            &standing.connected,
            "/health",
            200,
            json!({"healthy": true}),
        ),
        (
            "the health path of the MicroVM on internet egress alone",
            &standing.internet_only,
            "/health",
            200,
            json!({"healthy": true}),
        ),
        (
            "a path that guest answers with a status of its own",
            &standing.internet_only,
            "/nothing-here",
            404,
            json!({"error": "no such path"}),
        ),
    ];

    for (case, microvm, path, status, expected) in rows {
        let (actual_status, actual) = crate::microvm_guest_data_plane::through_endpoint(
            &standing.router,
            &standing.engine,
            &microvm.0,
            path,
            &microvm.1,
        )
        .await;
        assert_eq!(
            actual_status, status,
            "case {case:?}: expected the guest's own status {status}, got {actual_status} \
             {actual}"
        );
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the guest's own body {expected}, got {actual}"
        );
    }
}

/// Whether `address` sits inside the block the MicroVM's own interface address comes out
/// of, as this service publishes that block (`microvm_network::LINK_LOCAL_PREFIX`): the
/// prefix's own leading octets, read off the published value rather than written again
/// here.
fn is_link_local(address: &str) -> bool {
    let (network, bits) = LINK_LOCAL_PREFIX
        .split_once('/')
        .expect("the published prefix is a CIDR");
    let prefix: usize = bits
        .parse::<usize>()
        .expect("the published prefix names its length in bits");
    let leading = prefix / 8;
    let expected: Vec<&str> = network.split('.').take(leading).collect();
    let held: Vec<&str> = address.split('.').take(leading).collect();
    !expected.is_empty() && expected == held
}
