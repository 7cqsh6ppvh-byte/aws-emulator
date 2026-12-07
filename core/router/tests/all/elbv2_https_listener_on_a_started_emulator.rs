// SPDX-License-Identifier: CC0-1.0

//! An Application Load Balancer's HTTPS listener, on an ACM-ISSUED certificate, driven against
//! the emulator a customer STARTS: the built binary, on its own port, with request
//! authentication on, every control-plane call signed over TLS, and the viewer request made by a
//! client that holds nothing but the address the load balancer published.
//!
//! RULE under test: **the address a load balancer publishes as its `DNSName` answers a client
//! that was handed it on the emulator a customer runs — the HTTPS listener terminates TLS there
//! presenting the certificate Certificate Manager holds for its `Certificates[]`, and answers
//! out of its own actions: a request matching no rule gets the listener's `DefaultActions`
//! `fixed-response` and one matching a rule's `http-header` condition gets that rule's.**
//! `LoadBalancer$DNSName` is "the public DNS name of the load balancer"; a `fixed-response`
//! action "is used to drop client requests and return a custom HTTP response" with "the HTTP
//! response code (2XX, 4XX, or 5XX)", "the content type" and "the message body" the action was
//! configured with (`FixedResponseActionConfig`); "rules are evaluated in priority order … if
//! the conditions for no rules are met, the actions for the default rule are performed"
//! (`CreateRule`), and an `http-header` condition compares its values case-insensitively
//! (`HttpHeaderConditionConfig`).
//!
//! Why this suite is on a STARTED emulator rather than on a router a test assembles in its own
//! process: what the rule is about is an address a client was HANDED. On the emulator a customer
//! runs, that address is a per-resource listener of ANOTHER process — the socket is opened by
//! the binary, its TLS is terminated in band there, the credentials of every control-plane call
//! are verified at the front door, and the viewer request carries none at all. The sibling
//! suite [`crate::acm_issued_certificate_serves_an_https_listener`] drives the same rule in
//! process and spans the listener port, the configured statuses, content types and bodies; what
//! this one adds is that it holds on the binary, where the listener the viewer reaches is a
//! socket of a process no test is inside.
//!
//! The rows span what the rule generalises over: the name the client asks for in the handshake
//! (the certificate's own name, and no name at all — a client that dialled an address), and what
//! the request states for the rule's header (nothing, a value the rule does not match, and the
//! one it does).
//!
//! Every clock-owed move is POLLED for until it holds, never slept for, and each deadline is
//! generous: a row asserts that the move HAPPENS, not how fast this host runs.

use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::element;

/// The API versions the two query wires carry.
const EC2_VERSION: &str = "2016-11-15";
const ELB_VERSION: &str = "2015-12-01";

/// The XML namespace every Route 53 request document of this API version carries.
const ROUTE53_XMLNS: &str = "https://route53.amazonaws.com/doc/2013-04-01/";

/// The registrable name this suite holds a registration for, which is what delegates the zone
/// below to this account in the public DNS, and the one label inside it the certificate covers
/// and the client asks for.
const APEX: &str = "started-listener-probe.net";
const CUSTOM_NAME: &str = "secure.started-listener-probe.net";

/// The name the load balancer, its security group and its network are created under.
const LOAD_BALANCER: &str = "started-https-listener";

/// The header the listener's rule matches on and the value that matches it. Neither is part of
/// any requirement — what the rows pin is that the STATED value decides which action answers.
const SECRET_HEADER: &str = "x-probe-origin-token";
const SECRET_VALUE: &str = "the-value-the-rule-matches";

/// What the listener's DEFAULT action answers, and what its priority-10 rule answers instead.
const DEFAULT_STATUS: u16 = 403;
const DEFAULT_BODY: &str = "started fixed refusal";
const RULE_STATUS: u16 = 200;
const RULE_BODY: &str = "started rule marker";

/// The content type both actions are configured with, one of the values
/// `FixedResponseActionConfig$ContentType` names.
const CONTENT_TYPE: &str = "text/plain";

/// The priority the rule carries: any value ahead of the default action's implicit last place.
const RULE_PRIORITY: &str = "10";

/// The TTL every record this suite publishes carries.
const RECORD_TTL: &str = "60";

/// How long a condition is waited for, and how often it is looked at again. GENEROUS: every
/// wait is on the CONDITION, so this only decides when something that never settles fails.
const SETTLE_DEADLINE: Duration = Duration::from_secs(90);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// How long one dial, handshake and exchange on the published address may take. All of it is on
/// this machine, so a row that cannot finish inside it has found a defect rather than a slow
/// host.
const EXCHANGE_DEADLINE: Duration = Duration::from_secs(30);

/// One member of a form body.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One form-wire call of `signing_name` that must be served, answered with its XML body.
fn query(
    started: &Started,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(String, String)],
) -> String {
    let borrowed: Vec<(&str, &str)> = members
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let (status, answered) = started.form_call(signing_name, version, action, &borrowed);
    assert_eq!(
        status, 200,
        "setup: {signing_name} {action} must answer 200, got {status} with {answered}; the \
         log:\n{}",
        started.log()
    );
    answered
}

/// One Amazon EC2 call that must be served.
fn ec2(started: &Started, action: &str, members: &[(String, String)]) -> String {
    query(started, "ec2", EC2_VERSION, action, members)
}

/// One Elastic Load Balancing call that must be served.
fn elbv2(started: &Started, action: &str, members: &[(String, String)]) -> String {
    query(started, "elasticloadbalancing", ELB_VERSION, action, members)
}

/// One Certificate Manager call over its `awsJson1_1` wire that must be served.
fn acm(started: &Started, operation: &str, body: &Value) -> Value {
    let (status, answered) = started.rpc(
        "acm",
        &format!("CertificateManager.{operation}"),
        "application/x-amz-json-1.1",
        body,
    );
    assert_eq!(
        status, 200,
        "setup: acm {operation} must answer 200, got {status} with {answered}; the log:\n{}",
        started.log()
    );
    serde_json::from_str(&answered).unwrap_or(Value::Null)
}

/// One Route 53 call over its restXml wire, requiring HTTP `expected`.
fn route53(started: &Started, method: &str, path: &str, document: &str, expected: u16) -> String {
    let headers: Vec<(&str, &str)> = match document.is_empty() {
        true => Vec::new(),
        false => vec![("content-type", "application/xml")],
    };
    let (status, answered) = started.call(
        "route53",
        method,
        path,
        &headers,
        document.as_bytes().to_vec(),
    );
    assert_eq!(
        status, expected,
        "setup: route53 {method} {path} must answer {expected}, got {status} with {answered}; \
         the log:\n{}",
        started.log()
    );
    answered
}

/// Hold the registration that delegates [`APEX`] to this account's own DNS: registering a
/// domain "[c]reates a Route 53 hosted zone that has the same name as the domain … and
/// automatically updates your domain registration with the names of these name servers"
/// (`RegisterDomain`), which is what makes a record published in the zone below resolvable from
/// the root — the only thing a certificate's DNS challenge is proved by.
fn register_the_name(started: &Started) {
    let contact = json!({
        "FirstName": "Listener",
        "LastName": "Prober",
        "ContactType": "PERSON",
        "AddressLine1": "410 Terry Ave N",
        "City": "Seattle",
        "State": "WA",
        "CountryCode": "US",
        "ZipCode": "98109",
        "PhoneNumber": "+1.2065550100",
        "Email": "listener-prober@started-listener-probe.net",
    });
    let (status, answered) = started.rpc(
        "route53domains",
        "Route53Domains_v20140515.RegisterDomain",
        "application/x-amz-json-1.1",
        &json!({
            "DomainName": APEX,
            "DurationInYears": 1,
            "AdminContact": contact,
            "RegistrantContact": contact,
            "TechContact": contact,
        }),
    );
    assert_eq!(
        status, 200,
        "setup: registering {APEX} must be accepted, got {status} with {answered}; the log:\n{}",
        started.log()
    );
}

/// Create the public hosted zone for [`APEX`] and answer the bare (`Z…`) id Route 53 minted.
fn create_zone(started: &Started) -> String {
    let created = route53(
        started,
        "POST",
        "/2013-04-01/hostedzone",
        &format!(
            "<CreateHostedZoneRequest xmlns=\"{ROUTE53_XMLNS}\"><Name>{APEX}</Name>\
             <CallerReference>{LOAD_BALANCER}</CallerReference></CreateHostedZoneRequest>"
        ),
        201,
    );
    let id = element(&created, "Id");
    assert!(
        !id.is_empty(),
        "setup: the created zone must carry an Id, got {created}"
    );
    id.rsplit('/').next().unwrap_or_default().to_string()
}

/// Publish one record set in `zone`, which is how the account answers the challenge Certificate
/// Manager handed it.
fn publish_record(started: &Started, zone: &str, name: &str, record_type: &str, value: &str) {
    route53(
        started,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone}/rrset"),
        &format!(
            "<ChangeResourceRecordSetsRequest xmlns=\"{ROUTE53_XMLNS}\"><ChangeBatch><Changes>\
             <Change><Action>UPSERT</Action><ResourceRecordSet><Name>{name}</Name>\
             <Type>{record_type}</Type><TTL>{RECORD_TTL}</TTL><ResourceRecords><ResourceRecord>\
             <Value>{value}</Value></ResourceRecord></ResourceRecords></ResourceRecordSet>\
             </Change></Changes></ChangeBatch></ChangeResourceRecordSetsRequest>"
        ),
        200,
    );
}

/// Alias [`CUSTOM_NAME`] at the load balancer, the way AWS documents a custom name is pointed
/// at one: an `A` record whose `AliasTarget` names the load balancer's own hosted zone
/// (`CanonicalHostedZoneId`) and the address it published (`DNSName`).
fn publish_alias(started: &Started, zone: &str, canonical: &str, published: &str) {
    route53(
        started,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone}/rrset"),
        &format!(
            "<ChangeResourceRecordSetsRequest xmlns=\"{ROUTE53_XMLNS}\"><ChangeBatch><Changes>\
             <Change><Action>CREATE</Action><ResourceRecordSet><Name>{CUSTOM_NAME}</Name>\
             <Type>A</Type><AliasTarget><HostedZoneId>{canonical}</HostedZoneId>\
             <DNSName>{published}</DNSName><EvaluateTargetHealth>false</EvaluateTargetHealth>\
             </AliasTarget></ResourceRecordSet></Change></Changes></ChangeBatch>\
             </ChangeResourceRecordSetsRequest>"
        ),
        200,
    );
}

/// What Certificate Manager reports for `arn`.
fn described(started: &Started, arn: &str) -> Value {
    acm(started, "DescribeCertificate", &json!({ "CertificateArn": arn }))["Certificate"].clone()
}

/// Request one public certificate for [`CUSTOM_NAME`] validated by DNS, publish the record its
/// validation asks for, and answer `(the ARN, the leaf PEM, the chain PEM)` once Certificate
/// Manager reports it `ISSUED` — the status a listener can present a certificate from.
fn issued_certificate(started: &Started, zone: &str) -> (String, String, String) {
    let requested = acm(
        started,
        "RequestCertificate",
        &json!({ "DomainName": CUSTOM_NAME, "ValidationMethod": "DNS" }),
    );
    let arn = requested["CertificateArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: RequestCertificate reports no ARN: {requested}"))
        .to_string();
    let pending = described(started, &arn);
    let record = pending["DomainValidationOptions"][0]["ResourceRecord"].clone();
    let read = |member: &str| {
        record[member]
            .as_str()
            .unwrap_or_else(|| {
                panic!("setup: the validation record must carry {member}, got {pending}")
            })
            .to_string()
    };
    publish_record(started, zone, &read("Name"), &read("Type"), &read("Value"));

    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let detail = described(started, &arn);
        if detail["Status"].as_str() == Some("ISSUED") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "setup: the certificate never reached ISSUED inside {SETTLE_DEADLINE:?}, last answer \
             {detail}; the log:\n{}",
            started.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
    let material = acm(started, "GetCertificate", &json!({ "CertificateArn": arn }));
    let leaf = material["Certificate"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: GetCertificate reports no certificate: {material}"))
        .to_string();
    let chain = material["CertificateChain"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: GetCertificate reports no chain: {material}"))
        .to_string();
    (arn, leaf, chain)
}

/// The network an internet-facing load balancer is placed in, built through Amazon EC2 itself so
/// every id the placement carries is one EC2 handed out: a VPC with an internet gateway
/// attached, two subnets in two zones, and a security group admitting `tcp/443` — the standard
/// way an HTTPS front door is reached.
///
/// Answers `(subnet ids, security group id)`.
fn public_network(started: &Started) -> (Vec<String>, String) {
    let vpc = element(
        &ec2(started, "CreateVpc", &[p("CidrBlock", "10.78.0.0/16")]),
        "vpcId",
    );
    let gateway = element(
        &ec2(started, "CreateInternetGateway", &[]),
        "internetGatewayId",
    );
    ec2(
        started,
        "AttachInternetGateway",
        &[p("InternetGatewayId", &gateway), p("VpcId", &vpc)],
    );
    let mut subnets = Vec::new();
    for (index, zone) in [format!("{REGION}a"), format!("{REGION}b")]
        .iter()
        .enumerate()
    {
        let created = ec2(
            started,
            "CreateSubnet",
            &[
                p("VpcId", &vpc),
                p("CidrBlock", &format!("10.78.{}.0/24", index + 1)),
                p("AvailabilityZone", zone),
            ],
        );
        subnets.push(element(&created, "subnetId"));
    }
    let security_group = element(
        &ec2(
            started,
            "CreateSecurityGroup",
            &[
                p("GroupName", LOAD_BALANCER),
                p("GroupDescription", "admits the clients of an HTTPS listener"),
                p("VpcId", &vpc),
            ],
        ),
        "groupId",
    );
    ec2(
        started,
        "AuthorizeSecurityGroupIngress",
        &[
            p("GroupId", &security_group),
            p("IpPermissions.1.IpProtocol", "tcp"),
            p("IpPermissions.1.FromPort", "443"),
            p("IpPermissions.1.ToPort", "443"),
            p("IpPermissions.1.IpRanges.1.CidrIp", "0.0.0.0/0"),
        ],
    );
    (subnets, security_group)
}

/// One internet-facing Application Load Balancer carrying an `HTTPS:443` listener on
/// `certificate_arn`, whose default action is the fixed refusal and whose priority-10 rule
/// answers the marker for the secret header. Answers `(its ARN, the address it published)` once
/// the clock owes it `active`.
fn load_balancer(
    started: &Started,
    placement: &(Vec<String>, String),
    certificate_arn: &str,
) -> (String, String, String) {
    let (subnets, security_group) = placement;
    let mut create = vec![
        p("Name", LOAD_BALANCER),
        p("Type", "application"),
        p("Scheme", "internet-facing"),
        p("IpAddressType", "ipv4"),
        p("SecurityGroups.member.1", security_group),
    ];
    for (index, subnet) in subnets.iter().enumerate() {
        create.push(p(&format!("Subnets.member.{}", index + 1), subnet));
    }
    let created = elbv2(started, "CreateLoadBalancer", &create);
    let arn = element(&created, "LoadBalancerArn");
    let published = element(&created, "DNSName");
    let listener = elbv2(
        started,
        "CreateListener",
        &[
            p("LoadBalancerArn", &arn),
            p("Protocol", "HTTPS"),
            p("Port", "443"),
            p("Certificates.member.1.CertificateArn", certificate_arn),
            p("DefaultActions.member.1.Type", "fixed-response"),
            p(
                "DefaultActions.member.1.FixedResponseConfig.StatusCode",
                &DEFAULT_STATUS.to_string(),
            ),
            p(
                "DefaultActions.member.1.FixedResponseConfig.ContentType",
                CONTENT_TYPE,
            ),
            p(
                "DefaultActions.member.1.FixedResponseConfig.MessageBody",
                DEFAULT_BODY,
            ),
        ],
    );
    let listener_arn = element(&listener, "ListenerArn");
    elbv2(
        started,
        "CreateRule",
        &[
            p("ListenerArn", &listener_arn),
            p("Priority", RULE_PRIORITY),
            p("Conditions.member.1.Field", "http-header"),
            p(
                "Conditions.member.1.HttpHeaderConfig.HttpHeaderName",
                SECRET_HEADER,
            ),
            p(
                "Conditions.member.1.HttpHeaderConfig.Values.member.1",
                SECRET_VALUE,
            ),
            p("Actions.member.1.Type", "fixed-response"),
            p(
                "Actions.member.1.FixedResponseConfig.StatusCode",
                &RULE_STATUS.to_string(),
            ),
            p(
                "Actions.member.1.FixedResponseConfig.ContentType",
                CONTENT_TYPE,
            ),
            p("Actions.member.1.FixedResponseConfig.MessageBody", RULE_BODY),
        ],
    );
    // The listener holds the certificate it was created with, which is what the handshake below
    // has to present.
    let held = elbv2(
        started,
        "DescribeListenerCertificates",
        &[p("ListenerArn", &listener_arn)],
    );
    assert!(
        held.contains(certificate_arn),
        "setup: the listener must hold {certificate_arn}, got {held}"
    );

    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = elbv2(
            started,
            "DescribeLoadBalancers",
            &[p("LoadBalancerArns.member.1", &arn)],
        );
        if described.contains("<Code>active</Code>") {
            assert!(
                described.contains(&format!("<DNSName>{published}</DNSName>")),
                "setup: DescribeLoadBalancers must report the address the create published, got \
                 {described}"
            );
            let canonical = element(&described, "CanonicalHostedZoneId");
            assert!(
                !canonical.is_empty(),
                "setup: an aliasable load balancer reports the hosted zone a record of it names, \
                 got {described}"
            );
            return (arn, published, canonical);
        }
        assert!(
            Instant::now() < deadline,
            "setup: the load balancer never reported itself active inside {SETTLE_DEADLINE:?}, \
             last answer {described}; the log:\n{}",
            started.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// The client-side TLS configuration every row dials with: the chain Certificate Manager reports
/// for the certificate as the ONLY trust anchor.
///
/// A real verification rather than an accept-everything verifier, because that is the rule: the
/// listener has to present the certificate the owning service issued, for the name the client
/// asked for.
fn trusting(chain_pem: &str) -> Arc<rustls::ClientConfig> {
    use rustls::pki_types::pem::PemObject as _;

    let anchor = rustls::pki_types::CertificateDer::from_pem_slice(chain_pem.as_bytes())
        .unwrap_or_else(|error| panic!("the reported chain must be PEM certificates: {error}"));
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(anchor)
        .unwrap_or_else(|error| panic!("the chain must be a trust anchor: {error}"));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the provider supports the default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

/// What one exchange on the published address observed: the leaf the listener presented and the
/// whole answer it sent.
struct Served {
    leaf: Vec<u8>,
    answer: String,
}

/// Dial the published address, complete a TLS handshake asking for `server_name`, send `request`
/// and read the answer. `Err` carries the transport's own diagnosis, so an address that answers
/// nothing is a case this suite reports rather than a hang.
fn exchange(
    port: u16,
    server_name: rustls::pki_types::ServerName<'static>,
    trust: Arc<rustls::ClientConfig>,
    request: &str,
) -> Result<Served, String> {
    let connection = rustls::ClientConnection::new(trust, server_name)
        .map_err(|error| format!("no TLS client could be built: {error}"))?;
    let socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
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

/// What one row states for the rule's header.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Header {
    Absent,
    Wrong,
    Matching,
}

/// One row: what the client states for the rule's header, and what the listener must answer it.
struct Row {
    case: &'static str,
    header: Header,
    status: u16,
    body: &'static str,
}

/// The rows the one listener decides: the header the request states is what chooses between the
/// rule's action and the listener's default one.
const ROWS: &[Row] = &[
    Row {
        case: "no header stated",
        header: Header::Absent,
        status: DEFAULT_STATUS,
        body: DEFAULT_BODY,
    },
    Row {
        case: "a value the rule does not match",
        header: Header::Wrong,
        status: DEFAULT_STATUS,
        body: DEFAULT_BODY,
    },
    Row {
        case: "the value the rule matches",
        header: Header::Matching,
        status: RULE_STATUS,
        body: RULE_BODY,
    },
];

/// The request one row sends: `GET /` for the custom name, carrying whatever the row states at
/// the rule's header.
fn request_text(row: &Row) -> String {
    let header = match row.header {
        Header::Absent => String::new(),
        Header::Wrong => format!("{SECRET_HEADER}: not-the-value-the-rule-matches\r\n"),
        Header::Matching => format!("{SECRET_HEADER}: {SECRET_VALUE}\r\n"),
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

/// Whether an HTTP/1.1 answer carries `Content-Type: value`, matched without regard to the case
/// of the field name, as a field name is compared.
fn carries_content_type(answer: &str, value: &str) -> bool {
    let head = answer.split_once("\r\n\r\n").map_or(answer, |(head, _)| head);
    head.lines().any(|line| {
        line.split_once(':').is_some_and(|(name, carried)| {
            name.eq_ignore_ascii_case("content-type") && carried.trim() == value
        })
    })
}

/// Assert that one exchange carried the answer `row` states, naming the leg it was made on.
fn answers(leg: &str, row: &Row, served: &Served) {
    let case = format!("{leg}, {}", row.case);
    let status = status_of(&case, &served.answer);
    assert_eq!(
        status, row.status,
        "case {case:?}: expected HTTP {}, got {status} with {:?}",
        row.status, served.answer
    );
    let body = body_of(&served.answer);
    assert_eq!(
        body, row.body,
        "case {case:?}: expected the configured message body {:?}, got {body:?}",
        row.body
    );
    assert!(
        carries_content_type(&served.answer, CONTENT_TYPE),
        "case {case:?}: expected the configured content type {CONTENT_TYPE:?}, got {:?}",
        served.answer
    );
}

/// RULE: on the emulator a customer starts, every address a load balancer is reachable at
/// answers a client that was handed it — the address it published and the name the account
/// ALIASED to it in its own zone. The HTTPS listener terminates TLS at the published socket
/// presenting the certificate Certificate Manager issued for the name, and answers out of its
/// own actions either way: a request matching no rule gets the listener's `DefaultActions`
/// `fixed-response` and one matching its rule's `http-header` condition gets that rule's. And
/// Certificate Manager then reports the load balancer as a user of that certificate.
#[test]
fn a_started_emulator_serves_an_https_listeners_fixed_responses_under_its_acm_certificate() {
    use rustls::pki_types::pem::PemObject as _;

    let started = Started::start();

    // 1. The zone the public DNS reaches, which is where the proof of the domain is published.
    register_the_name(&started);
    let zone = create_zone(&started);

    // 2. The certificate, issued once the account has answered its DNS challenge.
    let (certificate_arn, leaf_pem, chain_pem) = issued_certificate(&started, &zone);
    let reported_leaf = rustls::pki_types::CertificateDer::from_pem_slice(leaf_pem.as_bytes())
        .unwrap_or_else(|error| panic!("the reported certificate must be PEM: {error}"))
        .as_ref()
        .to_vec();
    let trust = trusting(&chain_pem);

    // 3. The load balancer and the listener a client is then handed an address for, and the
    // name the account aliases to it — the standard way a custom name reaches a load balancer.
    let placement = public_network(&started);
    let (lb_arn, published, canonical) = load_balancer(&started, &placement, &certificate_arn);
    let port = crate::elbv2_published_address_enforces_its_web_acl::dialable_port(
        "the address the load balancer published",
        &published,
    );
    publish_alias(&started, &zone, &canonical, &published);

    // 4. The data plane at the address the load balancer published, dialled with no credential
    // of any kind, asking for the certificate's own name in the handshake.
    for row in ROWS {
        let case = row.case;
        let asked_for = rustls::pki_types::ServerName::try_from(CUSTOM_NAME)
            .expect("the certificate's name is a server name")
            .to_owned();
        let served = exchange(port, asked_for, Arc::clone(&trust), &request_text(row))
            .unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: the address {published:?} the load balancer published must \
                     serve its listener, got {error}"
                )
            });
        assert_eq!(
            served.leaf, reported_leaf,
            "case {case:?}: the listener must present the very certificate Certificate Manager \
             reports for {certificate_arn}, got {} bytes against the reported {} bytes",
            served.leaf.len(),
            reported_leaf.len()
        );
        answers("the address the load balancer published", row, &served);
    }

    // 5. The same rows at the emulator's OWN endpoint, addressed by the name the account
    // aliased to the load balancer: a client that holds that name and nothing else reaches the
    // same listener, because the name resolves to this load balancer.
    let endpoint_trust = Arc::new(
        crate::cfn_deployed_pipeline_on_a_started_emulator::trusting_tls(&started.certificate()),
    );
    let endpoint_port = started
        .authority()
        .rsplit_once(':')
        .and_then(|(_host, port)| port.parse::<u16>().ok())
        .expect("the emulator's own endpoint names a port");
    for row in ROWS {
        let case = row.case;
        let asked_for =
            rustls::pki_types::ServerName::IpAddress(std::net::IpAddr::V4(Ipv4Addr::LOCALHOST).into());
        let served = exchange(
            endpoint_port,
            asked_for,
            Arc::clone(&endpoint_trust),
            &request_text(row),
        )
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the emulator's own endpoint must serve the name aliased to the \
                 load balancer, got {error}"
            )
        });
        answers("the aliased name at the emulator's own endpoint", row, &served);
    }

    // 5. The join back: a certificate serving a listener is a certificate in use by the load
    // balancer that holds it ("A list of ARNs of the AWS resources that are using the
    // certificate", `CertificateDetail$InUseBy`).
    let detail = described(&started, &certificate_arn);
    let in_use_by: Vec<String> = detail["InUseBy"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        in_use_by,
        vec![lb_arn.clone()],
        "the certificate serving the listener must be reported in use by {lb_arn}, got {detail}"
    );
}
