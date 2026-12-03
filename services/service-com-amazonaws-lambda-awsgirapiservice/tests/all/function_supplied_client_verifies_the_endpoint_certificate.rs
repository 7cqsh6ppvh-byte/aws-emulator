// SPDX-License-Identifier: CC0-1.0

//! A client library the DEPLOYMENT PACKAGE ships, VERIFYING the service endpoint it dialled:
//! it resolves the endpoint host, opens its own socket, runs the TLS client and then checks
//! the host it dialled against the certificate the peer presented — the identity check of
//! RFC 6125, which such a library performs on the parsed certificate itself.
//!
//! RULE: a client that verifies the peer of a session it negotiated with this emulator's API
//! endpoint finds the endpoint host it dialled in that peer's certificate: the endpoint
//! presents a certificate ISSUED FOR THE SERVER NAME the client asked for, signed by the one
//! certificate authority of this process, and the TLS layer of the runtime reports that
//! certificate's own fields — so the check comes out the same way it does against AWS, and a
//! context that validates no certificate at all still reports the empty mapping the standard
//! library reports then.
//!
//! The rows differ along what the rule generalises over: WHICH endpoint host the client dialled
//! (a regional one, a global one, one in the dual-stack endpoint zone), whether the client
//! VALIDATES the certificate at all, and a name the certificate must NOT cover.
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

/// The Region the regional endpoint hosts of the rows name.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which the identity the answered call reports names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The function every row runs, and a well-formed execution role ARN for it.
const FUNCTION: &str = "own-client-verifies-the-endpoint";
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The handler every row runs: it opens its OWN socket to the endpoint host, negotiates TLS
/// with the context the row asks for, reads the peer's certificate back and performs the
/// identity check a client library performs — then writes an HTTP request on the session and
/// reports what it read off it.
const PROBE_HANDLER: &str = r##"
import socket
import ssl

BODY = b"Action=GetCallerIdentity&Version=2011-06-15"


def _dns_names(cert):
    """The host names a certificate covers, which is where a client that verifies the host it
    dialled looks (RFC 6125)."""
    return sorted(value for kind, value in cert.get("subjectAltName", ()) if kind == "DNS")


def _covers(cert, host):
    """Whether the certificate covers `host`, matched the way a name is matched: without
    regard to case."""
    return host.lower() in [name.lower() for name in _dns_names(cert)]


def _common_name(name):
    """The common name one distinguished name carries, or the empty string for one with
    none."""
    for relative in name:
        for attribute, value in relative:
            if attribute == "commonName":
                return value
    return ""


def _context(case):
    if case["verify"]:
        # Verification on and the host name checked: what a client of a service builds.
        return ssl.create_default_context()
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.check_hostname = False
    context.verify_mode = ssl.CERT_NONE
    return context


def _spoken(case):
    host = case["host"]
    try:
        opened = socket.create_connection((host, 443), 30)
    except OSError as failed:
        return {"ok": False, "error_type": type(failed).__name__, "error": str(failed)}
    try:
        try:
            secured = _context(case).wrap_socket(opened, server_hostname=host)
        except ssl.SSLError as failed:
            return {"ok": False, "error_type": type(failed).__name__, "error": str(failed)}
        cert = secured.getpeercert()
        read = {
            "ok": True,
            "fields": sorted(cert.keys()),
            "dns_names": _dns_names(cert),
            "covers_the_host": _covers(cert, host),
            "covers_another_host": _covers(cert, case["another"]),
            "subject": _common_name(cert.get("subject", ())),
            "issuer": _common_name(cert.get("issuer", ())),
            "version": cert.get("version"),
            "serial_number": cert.get("serialNumber"),
            "not_before": cert.get("notBefore"),
            "not_after": cert.get("notAfter"),
            "presented_bytes": len(secured.getpeercert(True) or b""),
            "protocol": secured.version(),
        }
        request = (
            "POST / HTTP/1.1\r\n"
            "Host: %s\r\n"
            "Content-Type: application/x-www-form-urlencoded; charset=utf-8\r\n"
            "Accept: application/json\r\n"
            "Content-Length: %d\r\n"
            "Connection: close\r\n"
            "\r\n"
        ) % (host, len(BODY))
        secured.sendall(request.encode("ascii") + BODY)
        answered = b""
        while True:
            chunk = secured.recv(65536)
            if not chunk:
                break
            answered += chunk
    except OSError as failed:
        return {"ok": False, "error_type": type(failed).__name__, "error": str(failed)}
    finally:
        try:
            opened.close()
        except OSError:
            pass
    head, _, body = answered.decode("utf-8", "replace").partition("\r\n\r\n")
    lines = head.split("\r\n")
    read["status_line"] = lines[0] if lines else ""
    read["body"] = body
    return read


def handler(event, context):
    return {case["case"]: _spoken(case) for case in event["cases"]}
"##;

/// One row: the endpoint host the client dialled, whether it validated the certificate, and a
/// host the certificate it was presented must not cover.
struct Row {
    case: &'static str,
    host: String,
    verify: bool,
    another: String,
    /// Whether the row's request reaches a service mounted in this suite's router, and so is
    /// answered with the identity document.
    answered_by_the_service: bool,
}

/// The rows: a service's own endpoint host under three namings, a client that validates
/// nothing, and the name no certificate of another host covers.
fn rows() -> Vec<Row> {
    let regional = format!("sts.{REGION}.amazonaws.com");
    let dual_stack = format!("dynamodb.{REGION}.api.aws");
    vec![
        Row {
            case: "a regional endpoint host, verified",
            host: regional.clone(),
            verify: true,
            another: format!("iam.{REGION}.amazonaws.com"),
            answered_by_the_service: true,
        },
        Row {
            case: "a global endpoint host, verified",
            host: "sts.amazonaws.com".to_string(),
            verify: true,
            another: regional.clone(),
            answered_by_the_service: true,
        },
        Row {
            case: "the dual-stack endpoint zone, verified",
            host: dual_stack,
            verify: true,
            another: regional.clone(),
            answered_by_the_service: false,
        },
        Row {
            case: "the same regional host, validating nothing",
            host: regional,
            verify: false,
            another: "sts.amazonaws.com".to_string(),
            answered_by_the_service: true,
        },
    ]
}

/// Lambda on one engine with the security token service mounted beside it, as the production
/// router mounts them: the call the function's own client makes comes back into THIS router.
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

/// RULE, over the table: the peer of a session a function-supplied client negotiates with this
/// emulator's API endpoint presents a certificate issued for the endpoint host that client
/// dialled, signed by the one authority of this process, and reported in the fields the
/// standard library reports — so the client's own identity check succeeds, and the session
/// then carries its request.
#[tokio::test]
async fn a_function_supplied_client_verifies_the_endpoint_it_dialled() {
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
                "verify": row.verify,
                "another": row.another,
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

    // The issuer every verified row was answered under, which has to be ONE authority.
    let mut issuers: Vec<String> = Vec::new();
    for row in &rows {
        let case = row.case;
        let spoken = &payload[case];
        assert_eq!(
            spoken["ok"],
            json!(true),
            "case {case:?}: the session must be negotiated and the request answered, got \
             {spoken}"
        );
        let status_line = spoken["status_line"].as_str().unwrap_or_default();
        assert!(
            status_line.starts_with("HTTP/1.1 "),
            "case {case:?}: expected the status line of an answered request, got \
             {status_line:?} in {spoken}"
        );
        assert!(
            spoken["presented_bytes"].as_u64().unwrap_or_default() > 0,
            "case {case:?}: expected the peer's certificate to be presented, got {spoken}"
        );

        if !row.verify {
            // The standard library's own rule for a context that validates no certificate:
            // the parsed form is the empty mapping, whatever the peer presented.
            assert_eq!(
                spoken["fields"],
                json!([]),
                "case {case:?}: expected no parsed certificate for a context that validates \
                 none, got {spoken}"
            );
            continue;
        }

        for field in [
            "issuer",
            "notAfter",
            "notBefore",
            "serialNumber",
            "subject",
            "subjectAltName",
            "version",
        ] {
            assert!(
                spoken["fields"]
                    .as_array()
                    .is_some_and(|fields| fields.iter().any(|read| read == field)),
                "case {case:?}: expected the certificate's {field} to be reported, got {spoken}"
            );
        }
        assert_eq!(
            spoken["covers_the_host"],
            json!(true),
            "case {case:?}: expected the certificate to cover {:?}, got {spoken}",
            row.host
        );
        assert_eq!(
            spoken["covers_another_host"],
            json!(false),
            "case {case:?}: expected the certificate not to cover {:?}, got {spoken}",
            row.another
        );
        assert_eq!(
            spoken["dns_names"],
            json!([row.host]),
            "case {case:?}: expected the certificate to be issued for the host dialled, got \
             {spoken}"
        );
        assert_eq!(
            spoken["subject"],
            json!(row.host),
            "case {case:?}: expected the host dialled as the subject, got {spoken}"
        );
        assert_eq!(
            spoken["version"],
            json!(3),
            "case {case:?}: expected a version 3 certificate, got {spoken}"
        );
        let serial = spoken["serial_number"].as_str().unwrap_or_default();
        assert!(
            !serial.is_empty() && serial.chars().all(|digit| digit.is_ascii_hexdigit()),
            "case {case:?}: expected the serial number in hexadecimal, got {serial:?}"
        );
        for bound in ["not_before", "not_after"] {
            let stated = spoken[bound].as_str().unwrap_or_default();
            assert!(
                stated.ends_with(" GMT") && stated.len() >= 24,
                "case {case:?}: expected {bound} as a certificate time, got {stated:?}"
            );
        }
        issuers.push(spoken["issuer"].as_str().unwrap_or_default().to_string());

        if !row.answered_by_the_service {
            continue;
        }
        assert!(
            status_line.starts_with("HTTP/1.1 200"),
            "case {case:?}: expected the service's own answer, got {status_line:?} in {spoken}"
        );
        let body = spoken["body"].as_str().unwrap_or_default();
        let document: Value = ::serde_json::from_str(body)
            .unwrap_or_else(|error| panic!("case {case:?}: expected JSON ({error}): {body:?}"));
        assert_eq!(
            document["GetCallerIdentityResponse"]["GetCallerIdentityResult"]["Account"],
            json!(ACCOUNT),
            "case {case:?}: expected the identity the call answered, got {document}"
        );
    }
    let first = issuers.first().cloned().unwrap_or_default();
    assert!(
        !first.is_empty() && issuers.iter().all(|issuer| *issuer == first),
        "expected one certificate authority behind every endpoint name, got {issuers:?}"
    );
}
