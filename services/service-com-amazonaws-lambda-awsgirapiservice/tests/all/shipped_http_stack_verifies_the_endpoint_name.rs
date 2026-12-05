// SPDX-License-Identifier: CC0-1.0

//! A client library the DEPLOYMENT PACKAGE ships — its own HTTP stack, resolved from the task
//! root — reaching a service of this emulator and CHECKING THE NAME IT DIALLED itself.
//!
//! Such a library does not go through the SDK the runtime bundles: it resolves the service's
//! own endpoint host, opens its own socket, runs the TLS client and then matches the host it
//! dialled against the names the certificate the peer presented covers — the identity check of
//! RFC 6125, which a client library performs on the parsed certificate whether or not the TLS
//! layer performed it too. A session whose peer could not be named that way is refused by the
//! library after the handshake it just completed, so the endpoint has to answer under a
//! certificate issued FOR THE SERVER NAME the client asked for.
//!
//! RULE: a client that asks for a service's endpoint host in its handshake with this emulator's
//! API endpoint is answered under a certificate covering exactly that host — one name, that
//! name as the subject, and one certificate authority behind every name — so the library's own
//! name check passes for the host it dialled, refuses any other host, and the session then
//! carries the library's request to the service that answers it.
//!
//! The rows differ along what the rule generalises over: WHICH endpoint host the client asked
//! for (a regional one, a global one, one in another partition's endpoint zone) and in which
//! SPELLING (a name matched without regard to case), each paired with a host the certificate
//! must not cover.
//!
//! The sibling suite `function_supplied_client_verifies_the_endpoint_certificate` reads the
//! certificate's own fields off a session a handler negotiates inline; what is this suite's own
//! is the LIBRARY: the check is run by a module of the function's own package, over its own
//! connection, and its verdict — not the fields — is what every row asserts.
//!
//! The suite RUNS a handler, so it takes the target's one invocation stream
//! ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mappings::{await_function_active, call};
use crate::invoke_request_id::one_invocation_stream_at_a_time;
// The one .zip writer this crate's suites package a handler with.
use crate::node_invoke_run::package;

/// Where `CreateFunction` and `Invoke` are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The Region the regional endpoint host of the rows names.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which the answered call's identity names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The function the suite runs, and a well-formed execution role ARN for it.
const FUNCTION: &str = "shipped-http-stack-verifies";
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The CLIENT LIBRARY the deployment package ships, at its own path under the task root: its
/// own HTTP stack, which opens the socket, negotiates the session and then performs the name
/// check itself.
const SHIPPED_LIBRARY: &str = r##"
"""The HTTP stack this deployment package ships, which verifies the peer it dialled.

Nothing of the runtime's own client is used: the socket is opened here, the TLS client is
run here, and the host dialled is matched here against the names the certificate the peer
presented covers (RFC 6125) — the check a shipped client library performs on the parsed
certificate whatever the TLS layer already did.
"""

import socket
import ssl

# The port the `https` scheme of a service endpoint URL implies.
PORT = 443


class NameMismatch(Exception):
    """What this stack raises when the peer's certificate does not cover the host dialled."""


def covered_names(certificate):
    """The host names `certificate` covers, which is where the check below looks."""
    return [value for kind, value in certificate.get("subjectAltName", ()) if kind == "DNS"]


def common_name(name):
    """The common name one distinguished name carries, and "" for one carrying none."""
    for relative in name:
        for attribute, value in relative:
            if attribute == "commonName":
                return value
    return ""


def match_hostname(certificate, hostname):
    """Raise unless `hostname` is one of the names `certificate` covers.

    A host name is matched without regard to case, and a certificate with nothing in it —
    the empty mapping a session that validated none reports — covers no host at all.
    """
    if not certificate:
        raise NameMismatch(
            "empty or no certificate, a host name cannot be matched against one"
        )
    covered = covered_names(certificate)
    if hostname.lower() not in [name.lower() for name in covered]:
        raise NameMismatch(
            "hostname %r doesn't match any of %s"
            % (hostname, ", ".join(repr(name) for name in covered))
        )


def _refusal(certificate, hostname):
    """What this stack says about `hostname`, and None for a host it accepts."""
    try:
        match_hostname(certificate, hostname)
    except NameMismatch as refused:
        return str(refused)
    return None


def _read_all(session):
    answered = b""
    while True:
        chunk = session.recv(65536)
        if not chunk:
            return answered
        answered += chunk


def post(host, body, another):
    """One POST to `host` over a session this stack negotiated and named itself.

    `another` is a host the same certificate is asked about too, so the caller sees both
    halves of the check: the host dialled, and a host that is not it.
    """
    read = {"host": host}
    try:
        opened = socket.create_connection((host, PORT), 30)
    except OSError as failed:
        read["error_type"] = type(failed).__name__
        read["error"] = str(failed)
        return read
    try:
        session = ssl.create_default_context().wrap_socket(opened, server_hostname=host)
        # A session that reported no certificate at all is a certificate with nothing in it,
        # which is the shape the check below refuses rather than one it raises on.
        certificate = session.getpeercert() or {}
        read["dns_names"] = sorted(covered_names(certificate))
        read["subject"] = common_name(certificate.get("subject", ()))
        read["issuer"] = common_name(certificate.get("issuer", ()))
        read["refused"] = _refusal(certificate, host)
        read["verified"] = read["refused"] is None
        read["another_refused"] = _refusal(certificate, another)
        if not read["verified"]:
            # A library that cannot name its peer sends nothing on the session.
            return read
        request = (
            "POST / HTTP/1.1\r\n"
            "Host: %s\r\n"
            "Content-Type: application/x-www-form-urlencoded; charset=utf-8\r\n"
            "Accept: application/json\r\n"
            "Content-Length: %d\r\n"
            "Connection: close\r\n"
            "\r\n"
        ) % (host, len(body))
        session.sendall(request.encode("ascii") + body.encode("utf-8"))
        answered = _read_all(session)
    except OSError as failed:
        read["error_type"] = type(failed).__name__
        read["error"] = str(failed)
        return read
    finally:
        try:
            opened.close()
        except OSError:
            pass
    head, _, document = answered.decode("utf-8", "replace").partition("\r\n\r\n")
    read["status_line"] = head.split("\r\n")[0] if head else ""
    read["body"] = document
    return read
"##;

/// The handler every row runs: it calls the library its own package ships, and nothing else.
const HANDLER: &str = r##"
import shipped_client


def handler(event, context):
    return {
        case["case"]: shipped_client.post(case["host"], event["body"], case["another"])
        for case in event["cases"]
    }
"##;

/// The request body the shipped library writes on the session: the query form of an identity
/// call, which is what the security token service answers.
const BODY: &str = "Action=GetCallerIdentity&Version=2011-06-15";

/// One row: the endpoint host the shipped library asked for, the name its certificate has to
/// cover, a host it must not cover, and whether the request reaches a service this suite mounts.
struct Row {
    case: &'static str,
    /// What the library dialled and asked for in the handshake.
    host: String,
    /// The one name the certificate it is answered under has to cover: the host asked for, as
    /// a server name is held — a name is case-insensitive, so a host asked for in capitals is
    /// covered under its own lower-case spelling.
    covered: String,
    /// A host the same certificate must not cover, which the library's check has to refuse.
    another: String,
    /// Whether the `Host` the library sent reaches the security token service of this router,
    /// and so is answered with the identity document.
    answered_by_the_service: bool,
}

/// The rows.
fn rows() -> Vec<Row> {
    let regional = format!("sts.{REGION}.amazonaws.com");
    vec![
        Row {
            case: "a regional endpoint host",
            host: regional.clone(),
            covered: regional.clone(),
            another: format!("iam.{REGION}.amazonaws.com"),
            answered_by_the_service: true,
        },
        Row {
            case: "a global endpoint host",
            host: "sts.amazonaws.com".to_string(),
            covered: "sts.amazonaws.com".to_string(),
            another: regional.clone(),
            answered_by_the_service: true,
        },
        Row {
            case: "another partition's endpoint zone",
            host: "sts.cn-north-1.amazonaws.com.cn".to_string(),
            covered: "sts.cn-north-1.amazonaws.com.cn".to_string(),
            another: regional.clone(),
            answered_by_the_service: false,
        },
        Row {
            case: "the same regional host asked for in capitals",
            host: regional.to_ascii_uppercase(),
            covered: regional.clone(),
            another: format!("iam.{REGION}.amazonaws.com"),
            answered_by_the_service: true,
        },
    ]
}

/// Lambda on one engine with the security token service mounted beside it, as the production
/// router mounts them: the call the shipped library makes comes back into THIS router.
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

/// RULE, over the table: the endpoint answers the shipped library's handshake under a
/// certificate issued for the server name it asked for, so the library's own name check passes
/// for the host it dialled and refuses one that is not it — and the session then carries its
/// request to the service.
#[tokio::test]
async fn a_shipped_http_stack_names_the_endpoint_it_dialled() {
    let _stream = one_invocation_stream_at_a_time().await;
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
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(&[
                    ("index.py", HANDLER),
                    ("shipped_client/__init__.py", SHIPPED_LIBRARY),
                ])),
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
    await_function_active(&router, "the shipped library", FUNCTION).await;

    let rows = rows();
    let cases: Vec<Value> = rows
        .iter()
        .map(|row| json!({ "case": row.case, "host": row.host, "another": row.another }))
        .collect();
    let answered = call(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/{FUNCTION}/invocations"),
        &json!({ "cases": cases, "body": BODY }),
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

    // The authority behind every row, which has to be ONE for the whole process.
    let mut issuers: Vec<String> = Vec::new();
    for row in &rows {
        let case = row.case;
        let spoken = &payload[case];
        assert_eq!(
            spoken["error_type"],
            Value::Null,
            "case {case:?}: the library must reach the endpoint and negotiate a session, got \
             {spoken}"
        );
        assert_eq!(
            spoken["verified"],
            json!(true),
            "case {case:?}: expected the library's own name check to accept {:?}, got {spoken}",
            row.host
        );
        assert_eq!(
            spoken["dns_names"],
            json!([row.covered]),
            "case {case:?}: expected a certificate covering exactly {:?}, got {spoken}",
            row.covered
        );
        assert_eq!(
            spoken["subject"],
            json!(row.covered),
            "case {case:?}: expected {:?} as the certificate's subject, got {spoken}",
            row.covered
        );
        // The other half of the check: a host that is not the one dialled is refused, and the
        // refusal names it, so the acceptance above is not an acceptance of everything.
        let refused = spoken["another_refused"].as_str().unwrap_or_default();
        assert!(
            refused.contains(row.another.as_str()),
            "case {case:?}: expected the check to refuse {:?}, got {spoken}",
            row.another
        );
        issuers.push(spoken["issuer"].as_str().unwrap_or_default().to_string());

        let status_line = spoken["status_line"].as_str().unwrap_or_default();
        assert!(
            status_line.starts_with("HTTP/1.1 "),
            "case {case:?}: expected the status line of an answered request, got {spoken}"
        );
        if !row.answered_by_the_service {
            continue;
        }
        assert!(
            status_line.starts_with("HTTP/1.1 200"),
            "case {case:?}: expected the service's own answer, got {spoken}"
        );
        let body = spoken["body"].as_str().unwrap_or_default();
        let document: Value = ::serde_json::from_str(body)
            .unwrap_or_else(|error| panic!("case {case:?}: expected JSON ({error}): {body:?}"));
        assert_eq!(
            document["GetCallerIdentityResponse"]["GetCallerIdentityResult"]["Account"],
            json!(ACCOUNT),
            "case {case:?}: expected the identity the library's call answered, got {document}"
        );
    }
    let first = issuers.first().cloned().unwrap_or_default();
    assert!(
        !first.is_empty() && issuers.iter().all(|issuer| *issuer == first),
        "expected one certificate authority behind every endpoint name, got {issuers:?}"
    );
}
