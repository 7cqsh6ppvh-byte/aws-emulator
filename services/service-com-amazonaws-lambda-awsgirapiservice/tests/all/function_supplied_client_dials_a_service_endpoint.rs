// SPDX-License-Identifier: CC0-1.0

//! A client library the DEPLOYMENT PACKAGE ships, reaching a service of this emulator the way
//! such a library does: it resolves the service's own endpoint host, opens a socket to it, and
//! speaks HTTP on it.
//!
//! RULE: the endpoint of a service of this emulator is an address of the execution environment
//! that really answers — a host naming a service's own endpoint resolves to this machine, and
//! a connection opened there is answered by this emulator's own router, over the connection
//! the function opened and whichever scheme it dialled. That is what lets a function bring its
//! own SDK at all: such a library has its own HTTP stack and reaches a service by name and
//! socket rather than through the runtime's own client. A host naming a RESOURCE is not an
//! endpoint of a service: what a control plane publishes for a resource is the address of the
//! listener this emulator opened for it, so such a host resolves to nothing here.
//!
//! The rows differ along what the rule generalises over: the SCHEME the function dialled (the
//! clear and the encrypted port a service endpoint answers on), what the request asked to be
//! answered in (JSON and this protocol's own XML), and a host that names no service endpoint
//! at all.
//!
//! The suite RUNS a handler, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{await_function_active, call};
// The one .zip writer this crate's suites package a handler with, exported by the suite that
// first needed it rather than written again here.
use crate::node_invoke_run::package;

/// Where `CreateFunction` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The Region the endpoint host of every row names.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which the identity the answered call reports names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The function every row runs, and a well-formed execution role ARN for it. Nothing here is
/// about authorization: what is under test is which address answers.
const FUNCTION: &str = "own-client-endpoint-probe";
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The handler every row runs: it resolves the host the row names, opens its OWN socket to it,
/// writes the awsQuery request a client of that service writes, and reports what it read back.
///
/// Nothing of the runtime's own HTTP client is used — the bytes are written to the socket and
/// read off it — so what this reports is what answers at that address.
const PROBE_HANDLER: &str = r##"
import socket
import ssl

BODY = b"Action=GetCallerIdentity&Version=2011-06-15"


def _resolved(host):
    try:
        answered = socket.getaddrinfo(host, 443, socket.AF_UNSPEC, socket.SOCK_STREAM)
    except OSError as failed:
        return {"ok": False, "error_type": type(failed).__name__}
    return {"ok": True, "addresses": sorted({entry[4][0] for entry in answered})}


def _spoken(case):
    host = case["host"]
    try:
        opened = socket.create_connection((host, case["port"]), 10)
    except OSError as failed:
        return {"ok": False, "error_type": type(failed).__name__}
    try:
        if case["tls"]:
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
            context.check_hostname = False
            context.verify_mode = ssl.CERT_NONE
            opened = context.wrap_socket(opened, server_hostname=host)
        request = (
            "POST / HTTP/1.1\r\n"
            "Host: %s\r\n"
            "Content-Type: application/x-www-form-urlencoded; charset=utf-8\r\n"
            "Accept: %s\r\n"
            "Content-Length: %d\r\n"
            "Connection: close\r\n"
            "\r\n"
        ) % (host, case["accept"], len(BODY))
        opened.sendall(request.encode("ascii") + BODY)
        read = b""
        while True:
            chunk = opened.recv(65536)
            if not chunk:
                break
            read += chunk
    except OSError as failed:
        return {"ok": False, "error_type": type(failed).__name__}
    finally:
        try:
            opened.close()
        except OSError:
            pass
    answer = read.decode("utf-8", "replace")
    head, _, body = answer.partition("\r\n\r\n")
    lines = head.split("\r\n")
    return {"ok": True, "status_line": lines[0] if lines else "", "body": body}


def handler(event, context):
    return {
        "resolved": {case["case"]: _resolved(case["host"]) for case in event["cases"]},
        "spoken": {case["case"]: _spoken(case) for case in event["cases"]},
    }
"##;

/// What a row expects the function to have read back.
enum Expected {
    /// The JSON document the request asked for, naming the identity the call answered.
    Json,
    /// This protocol's own XML document.
    Xml,
    /// Nothing answered: the error a host answers with, by its Python class.
    Refused(&'static str),
}

/// One row: how the function addressed the service, and what the answer must be.
struct Row {
    case: &'static str,
    host: String,
    port: u16,
    tls: bool,
    accept: &'static str,
    /// The address the host must resolve to, or `None` for one that resolves to nothing.
    resolves: Option<&'static str>,
    expected: Expected,
}

/// The rows: a service's own endpoint host over both ports and both serializations, and a host
/// that names a resource rather than a service.
fn rows() -> Vec<Row> {
    let endpoint = format!("sts.{REGION}.amazonaws.com");
    vec![
        Row {
            case: "the endpoint host over the clear port, asked for as JSON",
            host: endpoint.clone(),
            port: 80,
            tls: false,
            accept: "application/json",
            resolves: Some("127.0.0.1"),
            expected: Expected::Json,
        },
        Row {
            case: "the same host over the encrypted port",
            host: endpoint.clone(),
            port: 443,
            tls: true,
            accept: "application/json",
            resolves: Some("127.0.0.1"),
            expected: Expected::Json,
        },
        Row {
            case: "the same host asked for as this protocol's own XML",
            host: endpoint,
            port: 80,
            tls: false,
            accept: "text/xml",
            resolves: Some("127.0.0.1"),
            expected: Expected::Xml,
        },
        Row {
            case: "a host naming a resource rather than a service endpoint",
            host: format!("probe-1.cluster-abc.{REGION}.docdb.amazonaws.com"),
            port: 443,
            tls: false,
            accept: "application/json",
            resolves: None,
            expected: Expected::Refused("gaierror"),
        },
    ]
}

/// Lambda on one engine with the security token service mounted beside it, as the production
/// router mounts them: the call the function's own client makes comes back into THIS router, so
/// what answers it is that service's own handler.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        ::service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router
}

/// RULE, over the table: a client the package ships resolves a service's own endpoint host to
/// this machine and is answered there by this emulator's own router, on the clear port and the
/// encrypted one and in the serialization its request asked for — and a host naming a resource
/// resolves to nothing.
#[tokio::test]
async fn a_function_supplied_client_dials_a_service_endpoint_and_is_answered() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let router = emulator();
    let created = call(
        &router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Timeout": 60,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(&[("index.py", PROBE_HANDLER)])),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "expected CreateFunction to answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_function_active(&router, "the probe", FUNCTION).await;

    let rows = rows();
    let cases: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "case": row.case,
                "host": row.host,
                "port": row.port,
                "tls": row.tls,
                "accept": row.accept,
            })
        })
        .collect();
    let answered = call(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/{FUNCTION}/invocations"),
        &json!({ "cases": cases }),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "expected HTTP 200 from Invoke, got {} {}",
        answered.status,
        answered.text()
    );
    assert_eq!(
        answered.header("x-amz-function-error"),
        None,
        "the handler must run to completion, got {}",
        answered.text()
    );
    let payload = answered.json();

    for row in &rows {
        let case = row.case;
        let resolved = &payload["resolved"][case];
        match row.resolves {
            Some(address) => assert_eq!(
                resolved["addresses"],
                json!([address]),
                "case {case:?}: expected {:?} to resolve to {address}, got {resolved}",
                row.host
            ),
            None => assert_eq!(
                resolved["ok"],
                json!(false),
                "case {case:?}: expected {:?} to resolve to nothing, got {resolved}",
                row.host
            ),
        }

        let spoken = &payload["spoken"][case];
        if let Expected::Refused(class) = row.expected {
            assert_eq!(
                spoken["error_type"],
                json!(class),
                "case {case:?}: expected the {class} a host answers with, got {spoken}"
            );
            continue;
        }
        assert_eq!(
            spoken["ok"],
            json!(true),
            "case {case:?}: the connection must be answered, got {spoken}"
        );
        let status_line = spoken["status_line"].as_str().unwrap_or_default();
        assert!(
            status_line.starts_with("HTTP/1.1 200"),
            "case {case:?}: expected the status line of an answered request, got \
             {status_line:?} in {spoken}"
        );
        let body = spoken["body"].as_str().unwrap_or_default();
        match row.expected {
            Expected::Json => {
                let document: Value = ::serde_json::from_str(body).unwrap_or_else(|error| {
                    panic!("case {case:?}: expected a JSON document ({error}): {body:?}")
                });
                let result =
                    &document["GetCallerIdentityResponse"]["GetCallerIdentityResult"];
                assert_eq!(
                    result["Account"],
                    json!(ACCOUNT),
                    "case {case:?}: expected the identity the call answered, got {document}"
                );
                let arn = result["Arn"].as_str().unwrap_or_default();
                assert!(
                    arn.starts_with("arn:aws:"),
                    "case {case:?}: expected the caller's own ARN, got {arn:?} in {document}"
                );
            }
            Expected::Xml => {
                assert!(
                    body.contains("<GetCallerIdentityResponse"),
                    "case {case:?}: expected this protocol's own XML document, got {body:?}"
                );
            }
            Expected::Refused(_) => unreachable!("answered above"),
        }
    }
}
