// SPDX-License-Identifier: CC0-1.0

//! A certificate Certificate Manager ISSUED itself, serving an Application Load Balancing
//! HTTPS listener — the whole hand-off across the four services it spans, over every one of
//! their own wires (`awsJson1_1` for Certificate Manager and the registrar, restXml for
//! Route 53, awsQuery for Elastic Load Balancing) on ONE engine, exactly as
//! `core/router/src/lib.rs` mounts them.
//!
//! RULE under test: **a certificate Certificate Manager issues itself is real material, so
//! the listener configured with it terminates TLS presenting THAT certificate and then
//! answers the request from its own actions.** A certificate "enters status PENDING_VALIDATION
//! upon being requested" and "if validation succeeds, the certificate enters status ISSUED"
//! (`smithy_query(query="doc", shape="com.amazonaws.acm#CertificateDetail", member="Status")`),
//! `GetCertificate` then "retrieves an Amazon-issued certificate and its certificate chain",
//! and `CertificateKeyPairOrigin` `AWS_MANAGED` says of such a certificate that the issuing
//! service holds the key pair behind it — so from that status on there is a leaf, a chain
//! and a key for it, which is what a `Certificates[].CertificateArn` on an HTTPS listener
//! hands the load balancer. The answer is then the listener's own: a `fixed-response`
//! action "is used to drop client requests and return a custom HTTP response" with "the
//! HTTP response code (2XX, 4XX, or 5XX)", "the content type" and "the message body"
//! the action was configured with (`FixedResponseActionConfig`), served with no target
//! involved, and a request matching a higher-priority rule's `http-header` condition gets
//! THAT rule's action instead.
//!
//! What makes this suite cross-service is that no one service can show it: the certificate
//! and its validation are Certificate Manager's, the published CNAME that proves the domain
//! and the registration that puts the zone in the public DNS are Route 53's and the
//! registrar's, and the listener, its rules and the address a client dials are Elastic Load
//! Balancing's. The client is a real `rustls` client dialling the address the load balancer
//! published, and it VERIFIES the chain Certificate Manager reports for the certificate — so
//! an answer not served under the certificate that service issued cannot pass.
//!
//! The rows span what the rule generalises over: the listener port, the configured status
//! (a 4XX and a 5XX default, a 2XX rule answer), the configured content type and message
//! body, the header name and value a rule matches on, and — per listener — a request
//! carrying no header, one carrying the wrong value and one carrying the right value. One
//! further case covers the certificate's own names: a client asking for a name the
//! certificate does not cover is refused by its own verification.
//!
//! Nothing here sleeps for a span the emulator owes: every wait polls for the CONDITION it
//! is waiting on.

use std::io::{Read as _, Write as _};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The two services' wires are the sibling suites': ONE writer of each for this crate, so no
// two suites drift on how a hand-off is wired.
use crate::elbv2_certificate_in_use_by_acm::{acm, described, elbv2_ok};
use crate::query_wire::{blocks_of, element, members_of, opt_element};
use crate::route53_zone_discovery::{create_zone, publish_record};

/// The registrable name this suite holds a registration for, which is what delegates the
/// zone below to this account in the public DNS: registering a domain "[c]reates a Route 53
/// hosted zone that has the same name as the domain. Route 53 assigns four name servers to
/// your hosted zone and automatically updates your domain registration with the names of
/// these name servers" (`RegisterDomain` doc).
const REGISTERED_NAME: &str = "issued-listener-probe.net";

/// The custom name the certificate covers and the client asks for: one label inside the
/// zone the account holds.
const CUSTOM_NAME: &str = "secure.issued-listener-probe.net";

/// A name of the same zone that the certificate does NOT cover, for the case that asks for
/// one.
const UNCOVERED_NAME: &str = "elsewhere.issued-listener-probe.net";

/// The TTL every record this suite publishes carries. Immaterial to the rule — nothing reads
/// it back — but a record set has one.
const RECORD_TTL: &str = "60";

/// How long a wait for a status the clock owes may run. Generous: every wait below polls for
/// the CONDITION, so this bounds only a status that never arrives at all.
const STATUS_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits before asking the owning service again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How long one dial, handshake and exchange on the published address may take. All of it is
/// in this process, so a case that cannot finish inside it has found a defect rather than a
/// slow machine.
const EXCHANGE_DEADLINE: Duration = Duration::from_secs(30);

/// One listener a row stands up: the port it answers on, the `fixed-response` its DEFAULT
/// action is configured with, the `http-header` condition its priority-10 rule matches on
/// and the `fixed-response` that rule answers with.
struct Listener {
    case: &'static str,
    port: &'static str,
    default_status: &'static str,
    default_content_type: &'static str,
    default_body: &'static str,
    header_name: &'static str,
    header_value: &'static str,
    rule_status: &'static str,
    rule_content_type: &'static str,
    rule_body: &'static str,
}

/// The listeners, spanning the ports and every configured value of the two actions: a 4XX
/// default refusal in plain text and a 5XX one in JSON, each gated by a rule of its own
/// answering a 2XX.
const LISTENERS: &[Listener] = &[
    Listener {
        case: "an HTTPS listener on 443 refusing in plain text",
        port: "443",
        default_status: "403",
        default_content_type: "text/plain",
        default_body: "refused by the listener default action",
        header_name: "x-gate-token",
        header_value: "the-token-the-rule-matches",
        rule_status: "200",
        rule_content_type: "text/plain",
        rule_body: "served to the request carrying the header",
    },
    Listener {
        case: "an HTTPS listener on 8443 refusing in JSON",
        port: "8443",
        default_status: "503",
        default_content_type: "application/json",
        default_body: "{\"refused\":\"no gate header\"}",
        header_name: "X-Second-Gate",
        header_value: "another-value-entirely",
        rule_status: "202",
        rule_content_type: "application/json",
        rule_body: "{\"served\":\"the rule matched\"}",
    },
];

/// One request a client makes on a listener: what it carries at the header the rule matches
/// on, and which of the two configured answers it must get.
struct Request {
    case: &'static str,
    header: Header,
    rule_answer: bool,
}

/// What a request carries at the rule's header.
enum Header {
    /// Nothing at all.
    Absent,
    /// A value other than the one the rule matches on.
    Wrong,
    /// The value the rule matches on.
    Matching,
}

/// The requests, spanning the three ways a request meets or misses the rule's condition.
const REQUESTS: &[Request] = &[
    Request {
        case: "a request carrying no header",
        header: Header::Absent,
        rule_answer: false,
    },
    Request {
        case: "a request carrying the wrong header value",
        header: Header::Wrong,
        rule_answer: false,
    },
    Request {
        case: "a request carrying the header value the rule matches",
        header: Header::Matching,
        rule_answer: true,
    },
];

/// One emulator carrying Certificate Manager, Route 53, the registrar and Elastic Load
/// Balancing over ONE shared engine — the four services the rule spans.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_acm_certificatemanager::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_route53domains_route53domains_v20140515::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// One Route 53 Domains call over its `awsJson1_1` wire.
async fn registrar(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header(http::header::HOST, "route53domains.us-east-1.amazonaws.com")
        .header(http::header::CONTENT_TYPE, "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("Route53Domains_v20140515.{operation}"),
        )
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(&response.into_body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Hold the registration that delegates [`REGISTERED_NAME`] to this account's own DNS.
async fn register_the_name(router: &MultiServiceRouter) {
    // The contacts are required members the registry stores as sent; nothing reads them
    // back, so one contact stands for all three.
    let contact = json!({
        "FirstName": "Listener",
        "LastName": "Prober",
        "ContactType": "PERSON",
        "AddressLine1": "1 Published Address Way",
        "City": "Seattle",
        "State": "WA",
        "CountryCode": "US",
        "ZipCode": "98109",
        "PhoneNumber": "+1.2065550100",
        "Email": "listener-prober@issued-listener-probe.net",
    });
    let (status, answered) = registrar(
        router,
        "RegisterDomain",
        &json!({
            "DomainName": REGISTERED_NAME,
            "DurationInYears": 1,
            "AdminContact": contact,
            "RegistrantContact": contact,
            "TechContact": contact,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: registering {REGISTERED_NAME} must be accepted, got {status} {answered}"
    );
}

/// Request one public certificate for [`CUSTOM_NAME`] validated by DNS, and answer the ARN
/// Certificate Manager minted.
async fn request_certificate(router: &MultiServiceRouter) -> String {
    let (status, answered) = acm(
        router,
        "RequestCertificate",
        &json!({ "DomainName": CUSTOM_NAME, "ValidationMethod": "DNS" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: RequestCertificate must answer 200, got {status} {answered}"
    );
    answered["CertificateArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: no CertificateArn in {answered}"))
        .to_string()
}

/// The CNAME Certificate Manager handed out for the one name the certificate covers: the
/// name, the type and the value, which is what the account publishes to prove the domain.
fn validation_record(case: &str, detail: &Value) -> (String, String, String) {
    let record = &detail["DomainValidationOptions"][0]["ResourceRecord"];
    let read = |member: &str| {
        record[member]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the validation record must carry {member}, got {detail}")
            })
            .to_string()
    };
    (read("Name"), read("Type"), read("Value"))
}

/// Poll Certificate Manager until it reports `ISSUED` for `arn`, which is what a client's
/// waiter does, and answer what it then reports.
async fn issued(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let deadline = Instant::now() + STATUS_DEADLINE;
    loop {
        let detail = described(router, case, arn).await;
        if detail["Status"].as_str() == Some("ISSUED") {
            return detail;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: waiting for the certificate to be issued gave up, still {detail}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The certificate and the chain `GetCertificate` reports for `arn` — "an Amazon-issued
/// certificate and its certificate chain" — as the PEM a client reads them from.
async fn certificate_material(router: &MultiServiceRouter, case: &str, arn: &str) -> (String, String) {
    let (status, answered) = acm(
        router,
        "GetCertificate",
        &json!({ "CertificateArn": arn }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCertificate must answer 200 for an issued certificate, got {status} \
         {answered}"
    );
    let read = |member: &str| {
        answered[member]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no {member} in {answered}"))
            .to_string()
    };
    (read("Certificate"), read("CertificateChain"))
}

/// Create one internet-facing Application Load Balancer and answer its ARN and the address
/// it published as its `DNSName` — "the public DNS name of the load balancer", the address a
/// client then dials.
async fn load_balancer(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let created = elbv2_ok(
        router,
        case,
        "CreateLoadBalancer",
        &[
            ("Name", name),
            ("Scheme", "internet-facing"),
            ("Subnets.member.1", "subnet-11111111"),
            ("Subnets.member.2", "subnet-22222222"),
        ],
    )
    .await;
    (
        element(&created, "LoadBalancerArn"),
        element(&created, "DNSName"),
    )
}

/// Poll `DescribeLoadBalancers` until the load balancer reports `active`, the state a load
/// balancer carrying traffic is in.
async fn active(router: &MultiServiceRouter, case: &str, lb_arn: &str) {
    let deadline = Instant::now() + STATUS_DEADLINE;
    loop {
        let reported = elbv2_ok(
            router,
            case,
            "DescribeLoadBalancers",
            &[("LoadBalancerArns.member.1", lb_arn)],
        )
        .await;
        if opt_element(&reported, "Code").as_deref() == Some("active") {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: waiting for the load balancer to be active gave up, got {reported}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create one HTTPS listener for `row` on `certificate_arn`, whose default action is the
/// row's `fixed-response`, and answer its ARN.
async fn create_listener(
    router: &MultiServiceRouter,
    row: &Listener,
    lb_arn: &str,
    certificate_arn: &str,
) -> String {
    let created = elbv2_ok(
        router,
        row.case,
        "CreateListener",
        &[
            ("LoadBalancerArn", lb_arn),
            ("Protocol", "HTTPS"),
            ("Port", row.port),
            ("Certificates.member.1.CertificateArn", certificate_arn),
            ("DefaultActions.member.1.Type", "fixed-response"),
            (
                "DefaultActions.member.1.FixedResponseConfig.StatusCode",
                row.default_status,
            ),
            (
                "DefaultActions.member.1.FixedResponseConfig.ContentType",
                row.default_content_type,
            ),
            (
                "DefaultActions.member.1.FixedResponseConfig.MessageBody",
                row.default_body,
            ),
        ],
    )
    .await;
    element(&created, "ListenerArn")
}

/// The priority of the rule each listener carries. Any priority above the default action's
/// implicit last place will do; one value keeps the rows comparable.
const RULE_PRIORITY: &str = "10";

/// Create the row's priority-10 rule: an `http-header` condition on the row's header,
/// answering the row's own `fixed-response`.
async fn create_rule(router: &MultiServiceRouter, row: &Listener, listener_arn: &str) {
    elbv2_ok(
        router,
        row.case,
        "CreateRule",
        &[
            ("ListenerArn", listener_arn),
            ("Priority", RULE_PRIORITY),
            ("Conditions.member.1.Field", "http-header"),
            (
                "Conditions.member.1.HttpHeaderConfig.HttpHeaderName",
                row.header_name,
            ),
            (
                "Conditions.member.1.HttpHeaderConfig.Values.member.1",
                row.header_value,
            ),
            ("Actions.member.1.Type", "fixed-response"),
            (
                "Actions.member.1.FixedResponseConfig.StatusCode",
                row.rule_status,
            ),
            (
                "Actions.member.1.FixedResponseConfig.ContentType",
                row.rule_content_type,
            ),
            (
                "Actions.member.1.FixedResponseConfig.MessageBody",
                row.rule_body,
            ),
        ],
    )
    .await;
}

/// The client-side TLS configuration every case dials with: the chain Certificate Manager
/// reports for the certificate as the ONLY trust anchor.
///
/// A real verification rather than an accept-everything verifier, because that is the rule:
/// the listener has to present the certificate the owning service issued, under a name the
/// client asked for — so a listener presenting anything else, or presenting it for another
/// name, fails the handshake here.
fn trusting(case: &str, chain_pem: &str) -> Arc<rustls::ClientConfig> {
    use rustls::pki_types::pem::PemObject as _;

    let anchor = rustls::pki_types::CertificateDer::from_pem_slice(chain_pem.as_bytes())
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the reported chain must be PEM certificates: {error}")
        });
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(anchor)
        .unwrap_or_else(|error| panic!("case {case:?}: the chain must be a trust anchor: {error}"));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the provider supports the default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

/// What one exchange on the published address observed: the leaf the listener presented and
/// the whole answer it sent.
struct Served {
    leaf: Vec<u8>,
    answer: String,
}

/// The port of a published address, which is the port a client dials on loopback.
///
/// The core binds the listener it opens for a load balancer on loopback, so only the PORT is
/// taken from the published authority — and the assertion that the authority names a host this
/// machine resolves to that interface, with a port on it, is what pins the published value to
/// one a client can dial (the one reading of that question this crate holds,
/// `crate::elbv2_published_address_enforces_its_web_acl::dialable_port`).
fn published_port(case: &str, published: &str) -> u16 {
    crate::elbv2_published_address_enforces_its_web_acl::dialable_port(case, published)
}

/// Dial the published address, complete a TLS handshake asking for `server_name`, send
/// `request` and read the answer.
///
/// Blocking on purpose: a stock client of a published address is a socket, and this is the
/// `rustls` client that speaks to one. It runs on the blocking pool, so the runtime's workers
/// stay free to serve the listener it is talking to.
fn exchange(
    port: u16,
    server_name: String,
    trust: Arc<rustls::ClientConfig>,
    request: String,
) -> Result<Served, String> {
    let asked_for = rustls::pki_types::ServerName::try_from(server_name.clone())
        .map_err(|error| format!("{server_name} is no server name: {error}"))?;
    let connection = rustls::ClientConnection::new(trust, asked_for)
        .map_err(|error| format!("no TLS client could be built: {error}"))?;
    let socket = std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
        .map_err(|error| format!("the published address refused a connection: {error}"))?;
    socket
        .set_read_timeout(Some(EXCHANGE_DEADLINE))
        .and_then(|()| socket.set_write_timeout(Some(EXCHANGE_DEADLINE)))
        .map_err(|error| format!("the connection could not be bounded: {error}"))?;
    let mut stream = rustls::StreamOwned::new(connection, socket);
    // The handshake runs here, so a certificate the client does not accept is this error.
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("the request was not served: {error}"))?;
    let leaf = stream
        .conn
        .peer_certificates()
        .and_then(|chain| chain.first().map(|leaf| leaf.as_ref().to_vec()))
        .ok_or_else(|| "the listener presented no certificate".to_string())?;
    let mut answer = Vec::new();
    // A connection the listener closes after its answer reaches end of file, which is what
    // `Connection: close` asks for; anything already read is the answer.
    if let Err(error) = stream.read_to_end(&mut answer) {
        if answer.is_empty() {
            return Err(format!("the answer was not read: {error}"));
        }
    }
    Ok(Served {
        leaf,
        answer: String::from_utf8_lossy(&answer).to_string(),
    })
}

/// [`exchange`] run off the runtime's workers, requiring that it was served.
async fn served(
    case: &str,
    port: u16,
    server_name: &str,
    trust: &Arc<rustls::ClientConfig>,
    request: String,
) -> Served {
    let name = server_name.to_string();
    let trust = Arc::clone(trust);
    tokio::task::spawn_blocking(move || exchange(port, name, trust, request))
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the client did not run: {error}"))
        .unwrap_or_else(|error| panic!("case {case:?}: {error}"))
}

/// The request one row sends: `GET /` for the custom name, carrying whatever the row carries
/// at the rule's header.
fn request_text(row: &Listener, request: &Request) -> String {
    let header = match request.header {
        Header::Absent => String::new(),
        Header::Wrong => format!("{}: not-the-value-the-rule-matches\r\n", row.header_name),
        Header::Matching => format!("{}: {}\r\n", row.header_name, row.header_value),
    };
    format!(
        "GET / HTTP/1.1\r\nHost: {CUSTOM_NAME}\r\n{header}Accept: */*\r\nConnection: close\r\n\r\n"
    )
}

/// The status code of an HTTP/1.1 answer's status line.
fn status_of(case: &str, answer: &str) -> u16 {
    answer
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("case {case:?}: no status line in {answer:?}"))
}

/// The body of an HTTP/1.1 answer: everything after the header block.
fn body_of(answer: &str) -> String {
    answer
        .split_once("\r\n\r\n")
        .map(|(_head, body)| body.to_string())
        .unwrap_or_default()
}

/// Whether an HTTP/1.1 answer carries `Content-Type: value`, matched without regard to the
/// case of the field name, as a field name is compared.
fn carries_content_type(answer: &str, value: &str) -> bool {
    let head = answer.split_once("\r\n\r\n").map_or(answer, |(head, _)| head);
    head.lines().any(|line| {
        line.split_once(':').is_some_and(|(name, carried)| {
            name.eq_ignore_ascii_case("content-type") && carried.trim() == value
        })
    })
}

/// RULE: a certificate Certificate Manager issued itself serves the HTTPS listener it was
/// given to — the listener presents that very certificate for the name it covers, answers
/// every request that matches no rule with its default `fixed-response` and a request
/// matching its rule's `http-header` condition with that rule's own — while a client asking
/// for a name the certificate does not cover is refused by its own verification.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_issued_certificate_serves_an_https_listeners_fixed_responses() {
    use rustls::pki_types::pem::PemObject as _;

    let router = emulator();
    let case = "a DNS-validated certificate for a name in the account's own zone";

    // 1. A zone the public DNS reaches, which is where the proof of the domain is published.
    register_the_name(&router).await;
    let zone = create_zone(&router, case, REGISTERED_NAME, false, "issued-listener-probe").await;

    // 2. The certificate, and the CNAME the account publishes to prove its domain.
    let certificate_arn = request_certificate(&router).await;
    let pending = described(&router, case, &certificate_arn).await;
    assert_eq!(
        pending["Status"].as_str(),
        Some("PENDING_VALIDATION"),
        "case {case:?}: a requested certificate waits on its validation first, got {pending}"
    );
    let (name, record_type, value) = validation_record(case, &pending);
    publish_record(
        &router,
        case,
        &zone,
        &name,
        &record_type,
        RECORD_TTL,
        &value,
    )
    .await;

    // 3. The status a client waits for, and the material the owning service then reports.
    let detail = issued(&router, case, &certificate_arn).await;
    assert_eq!(
        (
            detail["Type"].as_str(),
            detail["CertificateKeyPairOrigin"].as_str(),
            detail["DomainName"].as_str(),
        ),
        (
            Some("AMAZON_ISSUED"),
            Some("AWS_MANAGED"),
            Some(CUSTOM_NAME),
        ),
        "case {case:?}: an issued public certificate is the owning service's own, for the \
         requested name, got {detail}"
    );
    let serial = detail["Serial"].as_str().unwrap_or_default().to_string();
    assert!(
        !serial.is_empty(),
        "case {case:?}: an issued certificate was signed by an authority, so it carries that \
         authority's serial, got {detail}"
    );
    let (leaf_pem, chain_pem) = certificate_material(&router, case, &certificate_arn).await;
    let reported_leaf = rustls::pki_types::CertificateDer::from_pem_slice(leaf_pem.as_bytes())
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the reported certificate must be PEM: {error}")
        })
        .as_ref()
        .to_vec();
    let trust = trusting(case, &chain_pem);

    // 4. One load balancer per row, so each row's listener is reached on its own published
    // address: WHICH listener a TLS connection reaches is decided by the kind of connection
    // the client opened, so two TLS-terminating listeners of one load balancer answer at one
    // address.
    let mut stood_up = Vec::new();
    for (index, row) in LISTENERS.iter().enumerate() {
        let (lb_arn, published) =
            load_balancer(&router, row.case, &format!("issued-cert-alb-{index}")).await;
        let port = published_port(row.case, &published);
        active(&router, row.case, &lb_arn).await;
        let listener_arn = create_listener(&router, row, &lb_arn, &certificate_arn).await;
        create_rule(&router, row, &listener_arn).await;
        let reported = elbv2_ok(
            &router,
            row.case,
            "DescribeListenerCertificates",
            &[("ListenerArn", &listener_arn)],
        )
        .await;
        let listed: Vec<String> = blocks_of(&reported, "Certificates")
            .first()
            .map(|list| {
                members_of(list)
                    .into_iter()
                    .filter_map(|member| opt_element(member, "CertificateArn"))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            listed,
            vec![certificate_arn.clone()],
            "case {:?}: the listener must hold the certificate it was created with, got {listed:?}",
            row.case
        );
        stood_up.push((row, port));
    }

    // 5. The data plane: every row dialled at the published address over TLS.
    for (row, port) in &stood_up {
        let port = *port;
        for request in REQUESTS {
            let full = format!("{} / {}", row.case, request.case);
            let observed = served(&full, port, CUSTOM_NAME, &trust, request_text(row, request))
                .await;
            assert_eq!(
                observed.leaf, reported_leaf,
                "case {full:?}: the listener must present the certificate the owning service \
                 issued, byte for byte"
            );
            let (expected_status, expected_body, expected_type) = if request.rule_answer {
                (row.rule_status, row.rule_body, row.rule_content_type)
            } else {
                (
                    row.default_status,
                    row.default_body,
                    row.default_content_type,
                )
            };
            let status = status_of(&full, &observed.answer);
            assert_eq!(
                status.to_string(),
                expected_status,
                "case {full:?}: expected the configured status {expected_status}, got {status} in \
                 {:?}",
                observed.answer
            );
            let body = body_of(&observed.answer);
            assert_eq!(
                body, expected_body,
                "case {full:?}: expected the configured body {expected_body:?}, got {body:?}"
            );
            assert!(
                carries_content_type(&observed.answer, expected_type),
                "case {full:?}: expected the configured content type {expected_type:?}, got {:?}",
                observed.answer
            );
        }
    }

    // 6. The certificate's NAMES are the certificate's own: a client asking for a name it
    // does not cover is refused by its own verification rather than served.
    let uncovered = "a client asking for a name the certificate does not cover";
    let name = UNCOVERED_NAME.to_string();
    let refused = tokio::task::spawn_blocking({
        let trust = Arc::clone(&trust);
        let port = stood_up
            .first()
            .map(|(_row, port)| *port)
            .unwrap_or_else(|| panic!("case {uncovered:?}: a listener must have been stood up"));
        move || {
            exchange(
                port,
                name,
                trust,
                format!("GET / HTTP/1.1\r\nHost: {UNCOVERED_NAME}\r\nConnection: close\r\n\r\n"),
            )
        }
    })
    .await
    .unwrap_or_else(|error| panic!("case {uncovered:?}: the client did not run: {error}"));
    assert!(
        refused.is_err(),
        "case {uncovered:?}: a certificate covering only {CUSTOM_NAME} must not satisfy a client \
         asking for {UNCOVERED_NAME}"
    );
}
