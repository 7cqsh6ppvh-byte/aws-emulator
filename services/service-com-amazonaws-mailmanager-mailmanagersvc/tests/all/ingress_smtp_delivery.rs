// SPDX-License-Identifier: CC0-1.0

//! Mail DELIVERED to an ingress endpoint, end to end: the address a read of the endpoint
//! publishes, the SMTP conversation that address answers, the traffic policy that decides every
//! `RCPT TO`, and the rule set that archives an accepted message — read back through
//! `StartArchiveSearch`, `GetArchiveSearchResults` and `GetArchiveMessageContent`.
//!
//! Every control-plane assertion goes through the real request path
//! (`MultiServiceRouter::dispatch` with `awsJson1_0` bodies, `POST /` and
//! `X-Amz-Target: MailManagerSvc.<Operation>`), and every data-plane assertion goes through a
//! real socket: the suite takes the `ARecord` the control plane published and DIALS it, exactly
//! as a client that points an MX record at the published address would.
//!
//! The tests are tables: each row is one input drawn from the class the rule covers — every
//! `IngressPointType` and `IngressPointConfiguration`, the `TlsPolicy` values, every
//! `IngressStringOperator` a policy statement can match a recipient with, both
//! `IngressBooleanOperator` values over an address list, both `AcceptAction` values as the
//! default, the `SASL` mechanisms a sender authenticates with, the three handles an
//! `ArchiveAction` can name its target archive by, and the rule conditions that decide whether a
//! rule's actions run at all.
//!
//! Nothing here waits for a fixed time: where a status the clock owes matters, the CONDITION is
//! polled for, and the rows that are not about that transition place the due instant in the
//! store so neither side of it has to be waited for.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_mailmanager_mailmanagersvc::state::{
    self, INGRESS_POINT_STATUS_ACTIVE, INGRESS_POINT_STATUS_PROVISIONING,
};
use service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpStream;

/// The region the suite signs for: a US region, because `TlsPolicy` `FIPS` "is only valid in US
/// and Canada regions" and one of the rows below creates a FIPS endpoint.
const REGION: &str = "us-east-1";

/// An SMTP password inside `SmtpPassword`'s modelled 8..64 length and pattern.
const SMTP_PASSWORD: &str = "Str0ng!Passw0rd-42";

/// A Secrets Manager secret ARN inside `SecretArn`'s modelled pattern.
const SECRET_ARN: &str = "arn:aws:secretsmanager:us-east-1:123456789012:secret:mail-smtp-aBcDeF";

/// A PEM-shaped trust store body for a mutual-TLS endpoint; `CAContent` is only modelled as a
/// bounded string.
const CA_CONTENT: &str = "-----BEGIN CERTIFICATE-----\nQUJD\n-----END CERTIFICATE-----";

/// How long the suite waits for a condition the clock owes — an endpoint reporting `ACTIVE`, a
/// search reporting its results — before giving up. Generous, because what is waited for is a
/// CONDITION and not a duration: a loaded host may take much longer than the span to get round
/// to the next call. Nothing here reads the clock or asserts on elapsed time.
const CONDITION_DEADLINE: Duration = Duration::from_secs(60);

/// How often the suite looks again while waiting for one of those conditions.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How long one read of the SMTP wire may take before the suite gives up on it. Generous for the
/// same reason as [`CONDITION_DEADLINE`]: it bounds a hang, it is not a timing assertion.
const WIRE_DEADLINE: Duration = Duration::from_secs(60);

/// The reply text AWS refuses an unauthorised recipient with, which is fixed text with no
/// variable part.
const DELIVERY_NOT_AUTHORIZED: &str = "5.7.1 Delivery not authorized, message refused";

/// One emulator holding one MailManager service on one shared engine.
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential below is
        // not this process's signing key.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// Call one operation signed for [`REGION`] and return `(http status, parsed body)`.
    async fn call(&self, operation: &str, body: Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("MailManagerSvc.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261021/{REGION}/ses/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid HTTP request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Call one operation that must answer 200, and return its body.
    async fn served(&self, case: &str, operation: &str, body: Value) -> Value {
        let (status, out) = self.call(operation, body.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {operation} must answer 200 for {body}, got {status} {out:?}"
        );
        out
    }

    /// The id a create answered, read out of `member`.
    async fn created(&self, case: &str, operation: &str, member: &str, body: Value) -> String {
        let out = self.served(case, operation, body).await;
        out[member]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: {operation} returned no {member}: {out:?}"))
            .to_string()
    }

    /// Create an archive and return its `ArchiveId`.
    async fn archive(&self, case: &str, name: &str) -> String {
        self.created(
            case,
            "CreateArchive",
            "ArchiveId",
            json!({ "ArchiveName": name }),
        )
        .await
    }

    /// Create a rule set and return its `RuleSetId`.
    async fn rule_set(&self, case: &str, name: &str, rules: Value) -> String {
        self.created(
            case,
            "CreateRuleSet",
            "RuleSetId",
            json!({ "RuleSetName": name, "Rules": rules }),
        )
        .await
    }

    /// Create a traffic policy and return its `TrafficPolicyId`.
    async fn traffic_policy(
        &self,
        case: &str,
        name: &str,
        statements: Value,
        default_action: &str,
    ) -> String {
        self.created(
            case,
            "CreateTrafficPolicy",
            "TrafficPolicyId",
            json!({
                "TrafficPolicyName": name,
                "PolicyStatements": statements,
                "DefaultAction": default_action,
            }),
        )
        .await
    }

    /// Create an ingress endpoint and return its `IngressPointId`.
    async fn ingress_point(&self, case: &str, body: Value) -> String {
        self.created(case, "CreateIngressPoint", "IngressPointId", body)
            .await
    }

    /// `GetIngressPoint`, which must answer 200.
    async fn get_ingress_point(&self, case: &str, ingress_point_id: &str) -> Value {
        self.served(
            case,
            "GetIngressPoint",
            json!({ "IngressPointId": ingress_point_id }),
        )
        .await
    }

    /// Poll `GetIngressPoint` until the endpoint reports `ACTIVE`, then answer the `ARecord` it
    /// publishes — the flow a client follows: read the endpoint, take the address, dial it.
    async fn published_a_record(&self, case: &str, ingress_point_id: &str) -> String {
        let deadline = Instant::now() + CONDITION_DEADLINE;
        loop {
            let out = self.get_ingress_point(case, ingress_point_id).await;
            if out["Status"].as_str() == Some(INGRESS_POINT_STATUS_ACTIVE) {
                return out["ARecord"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!(
                            "case {case:?}: an ACTIVE ingress endpoint must publish the ARecord a \
                             sender dials, got {out:?}"
                        )
                    })
                    .to_string();
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the endpoint never reported {INGRESS_POINT_STATUS_ACTIVE}, got \
                 {out:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Place the instant an endpoint's `ACTIVE` status falls due, so a row that is not about the
    /// provisioning transition does not have to wait for it.
    fn set_active_at(&self, ingress_point_id: &str, active_at_millis: i64) {
        let store = state::service_state(&*self.engine).expect("this service's store");
        let mut store = store.lock();
        let record = store
            .ingress_points
            .get_mut(ingress_point_id)
            .unwrap_or_else(|| panic!("the store holds ingress point {ingress_point_id}"));
        record.active_at_millis = active_at_millis;
    }

    /// The address the endpoint's socket answers at, with the endpoint made `ACTIVE` at once.
    async fn ready_a_record(&self, case: &str, ingress_point_id: &str) -> String {
        self.set_active_at(ingress_point_id, state::now_millis());
        let out = self.get_ingress_point(case, ingress_point_id).await;
        assert_eq!(
            out["Status"].as_str(),
            Some(INGRESS_POINT_STATUS_ACTIVE),
            "case {case:?}: the endpoint must report ACTIVE once its provisioning is due, got \
             {out:?}"
        );
        out["ARecord"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: an ACTIVE endpoint must publish an ARecord, got {out:?}")
            })
            .to_string()
    }

    /// How many messages this service's store holds in `archive_id`.
    fn archived_count(&self, archive_id: &str) -> usize {
        self.archived(archive_id).len()
    }

    /// The archived messages of `archive_id`, as `(ArchivedMessageId, HasAttachments)`.
    fn archived(&self, archive_id: &str) -> Vec<(String, bool)> {
        let store = state::service_state(&*self.engine).expect("this service's store");
        let store = store.lock();
        store
            .archived_messages
            .values()
            .filter(|message| message.archive_id == archive_id)
            .map(|message| {
                (
                    message.archived_message_id.clone(),
                    message.metadata.has_attachments.unwrap_or(false),
                )
            })
            .collect()
    }
}

/// What one delivery row asks for: the rule set, the traffic policy and the ingress endpoint it
/// delivers to.
///
/// A struct rather than a parameter list, because a row chooses only the few things it is about
/// and takes the rest as they are.
struct EndpointSpec {
    /// What the row's own resource names end with, so one harness can hold every row's
    /// resources.
    suffix: String,
    /// The rule set's rules; `Value::Null` asks for the one rule that archives everything into
    /// the row's own archive.
    rules: Value,
    /// The traffic policy's statements and default action.
    statements: Value,
    default_action: &'static str,
    /// The endpoint's `IngressPointConfiguration` (`Value::Null` for none), type and
    /// `TlsPolicy`.
    configuration: Value,
    point_type: &'static str,
    tls_policy: Option<&'static str>,
    /// Whether the row WAITS for the endpoint's `ACTIVE` status by polling `GetIngressPoint` —
    /// the documented client flow — or places the instant that status falls due in the store so
    /// a row that is not about the transition does not have to wait for it.
    polled: bool,
}

impl EndpointSpec {
    /// The default row: an `OPEN` endpoint under an `ALLOW` policy with no statements, a rule
    /// set that archives everything, and the endpoint made `ACTIVE` at once.
    fn new(suffix: &str) -> Self {
        Self {
            suffix: suffix.to_string(),
            rules: Value::Null,
            statements: json!([]),
            default_action: "ALLOW",
            configuration: Value::Null,
            point_type: "OPEN",
            tls_policy: None,
            polled: false,
        }
    }
}

/// The set-up one delivery row needs: an archive, a rule set that archives into it, a traffic
/// policy and an ingress endpoint, with the endpoint ready to receive.
struct Endpoint {
    ingress_point_id: String,
    a_record: String,
    archive_id: String,
    rule_set_id: String,
}

/// Create the archive, rule set, traffic policy and ingress endpoint one row delivers to, and
/// answer the handles plus the address the endpoint published.
async fn given_endpoint(harness: &Harness, case: &str, spec: EndpointSpec) -> Endpoint {
    let suffix = spec.suffix;
    let archive_id = harness.archive(case, &format!("archive-{suffix}")).await;
    let rules = if spec.rules.is_null() {
        json!([{ "Actions": [{ "Archive": { "TargetArchive": archive_id } }] }])
    } else {
        spec.rules
    };
    let rule_set_id = harness
        .rule_set(case, &format!("rules-{suffix}"), rules)
        .await;
    let traffic_policy_id = harness
        .traffic_policy(
            case,
            &format!("policy-{suffix}"),
            spec.statements,
            spec.default_action,
        )
        .await;
    let mut body = json!({
        "IngressPointName": format!("endpoint-{suffix}"),
        "Type": spec.point_type,
        "RuleSetId": rule_set_id,
        "TrafficPolicyId": traffic_policy_id,
    });
    if !spec.configuration.is_null() {
        body["IngressPointConfiguration"] = spec.configuration;
    }
    if let Some(tls_policy) = spec.tls_policy {
        body["TlsPolicy"] = json!(tls_policy);
    }
    let ingress_point_id = harness.ingress_point(case, body).await;
    let a_record = match spec.polled {
        true => harness.published_a_record(case, &ingress_point_id).await,
        false => harness.ready_a_record(case, &ingress_point_id).await,
    };
    Endpoint {
        ingress_point_id,
        a_record,
        archive_id,
        rule_set_id,
    }
}

/// An `IngressPointConfiguration` naming the SMTP password every authenticated row uses.
fn smtp_password_configuration() -> Value {
    json!({ "SmtpPassword": SMTP_PASSWORD })
}

/// A policy statement matching a recipient with one `IngressStringOperator`.
fn recipient_statement(operator: &str, values: &[&str], action: &str) -> Value {
    json!([{
        "Conditions": [{
            "StringExpression": {
                "Evaluate": { "Attribute": "RECIPIENT" },
                "Operator": operator,
                "Values": values,
            }
        }],
        "Action": action,
    }])
}

/// A stream a case speaks SMTP over: the connection it dialled, or the TLS session it negotiated
/// on that connection with `STARTTLS`.
trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

/// The client half of the SMTP conversation: what a sender dialling the published address says,
/// and what it reads back.
struct Smtp {
    stream: Box<dyn Duplex>,
    buffered: Vec<u8>,
}

/// One reply read off the wire.
#[derive(Debug, Clone)]
struct Reply {
    code: u16,
    /// Every line's text, in order, without the reply code.
    lines: Vec<String>,
}

impl Reply {
    /// The whole reply as one string, for an assertion message and for a `contains` check over a
    /// multi-line greeting.
    fn text(&self) -> String {
        self.lines.join("\n")
    }
}

impl Smtp {
    /// Dial the `host:port` an ingress endpoint published as its `ARecord`.
    async fn dial(case: &str, a_record: &str) -> Self {
        let (host, port) = a_record.rsplit_once(':').unwrap_or_else(|| {
            panic!(
                "case {case:?}: a published ARecord names the host:port a sender dials, got \
                 {a_record:?}"
            )
        });
        let port: u16 = port.parse().unwrap_or_else(|_| {
            panic!("case {case:?}: the published port must parse, got {a_record:?}")
        });
        assert!(
            host == "127.0.0.1" || host == "localhost" || host == "[::1]",
            "case {case:?}: an endpoint publishes the loopback address this emulator bound, got \
             {a_record:?}"
        );
        let stream = tokio::time::timeout(WIRE_DEADLINE, TcpStream::connect(("127.0.0.1", port)))
            .await
            .unwrap_or_else(|_| panic!("case {case:?}: dialling {a_record} must be answered"))
            .unwrap_or_else(|error| {
                panic!("case {case:?}: the published address {a_record} must accept a connection, got {error}")
            });
        Self {
            stream: Box::new(stream),
            buffered: Vec::new(),
        }
    }

    /// Read one reply, following its continuation lines.
    async fn reply(&mut self, case: &str) -> Reply {
        let mut lines = Vec::new();
        loop {
            let line = self.line(case).await;
            let (stated, rest) = line.split_at(line.len().min(3));
            let code: u16 = stated.parse().unwrap_or_else(|_| {
                panic!("case {case:?}: an SMTP reply opens with its code, got {line:?}")
            });
            let continued = rest.starts_with('-');
            lines.push(rest.get(1..).unwrap_or_default().to_string());
            if !continued {
                return Reply { code, lines };
            }
        }
    }

    /// Read one line off the wire.
    async fn line(&mut self, case: &str) -> String {
        loop {
            if let Some(end) = self.buffered.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.buffered.drain(..=end).collect();
                return String::from_utf8_lossy(&line)
                    .trim_end_matches(['\r', '\n'])
                    .to_string();
            }
            let mut chunk = [0u8; 4096];
            let read = tokio::time::timeout(WIRE_DEADLINE, self.stream.read(&mut chunk))
                .await
                .unwrap_or_else(|_| panic!("case {case:?}: the server must answer"))
                .unwrap_or_else(|error| {
                    panic!("case {case:?}: reading the server's answer failed: {error}")
                });
            assert!(
                read > 0,
                "case {case:?}: the server closed the connection before answering"
            );
            self.buffered.extend_from_slice(&chunk[..read]);
        }
    }

    /// Say one command and read the reply it is answered with.
    async fn command(&mut self, case: &str, line: &str) -> Reply {
        self.write(case, &format!("{line}\r\n")).await;
        self.reply(case).await
    }

    /// Write bytes to the server.
    async fn write(&mut self, case: &str, text: &str) {
        tokio::time::timeout(WIRE_DEADLINE, self.stream.write_all(text.as_bytes()))
            .await
            .unwrap_or_else(|_| panic!("case {case:?}: writing to the server must complete"))
            .unwrap_or_else(|error| panic!("case {case:?}: writing to the server failed: {error}"));
    }

    /// Run the client half of a `STARTTLS` negotiation and read the session over the TLS it
    /// negotiated, accepting the emulator's own self-signed listener certificate.
    async fn upgraded(self, case: &str) -> Self {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .expect("the provider supports the default protocol versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptTheEmulatorsCertificate(provider)))
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        let server_name = rustls::pki_types::ServerName::try_from("localhost")
            .expect("localhost is a server name");
        assert!(
            self.buffered.is_empty(),
            "case {case:?}: the server must say nothing between its 220 and the handshake"
        );
        let session = tokio::time::timeout(
            WIRE_DEADLINE,
            connector.connect(server_name, self.stream),
        )
        .await
        .unwrap_or_else(|_| panic!("case {case:?}: the TLS handshake must complete"))
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the server must run the server half of the handshake, got {error}")
        });
        Self {
            stream: Box::new(session),
            buffered: Vec::new(),
        }
    }

    /// Say `AUTH PLAIN` with its initial response (RFC 4616's `authzid NUL authcid NUL passwd`).
    async fn auth_plain(&mut self, case: &str, user: &str, password: &str) -> Reply {
        let response = ::aws_smithy_types::base64::encode(format!("\0{user}\0{password}"));
        self.command(case, &format!("AUTH PLAIN {response}")).await
    }

    /// Say `AUTH LOGIN` and answer its two challenges.
    async fn auth_login(&mut self, case: &str, user: &str, password: &str) -> Reply {
        let opened = self.command(case, "AUTH LOGIN").await;
        assert_eq!(
            opened.code, 334,
            "case {case:?}: AUTH LOGIN must be challenged for the user name, got {opened:?}"
        );
        let challenged = self
            .command(case, &::aws_smithy_types::base64::encode(user))
            .await;
        assert_eq!(
            challenged.code, 334,
            "case {case:?}: AUTH LOGIN must be challenged for the password, got {challenged:?}"
        );
        self.command(case, &::aws_smithy_types::base64::encode(password))
            .await
    }

    /// Send one document and read the reply the server answers the end of it with.
    async fn data(&mut self, case: &str, document: &str) -> Reply {
        let opened = self.command(case, "DATA").await;
        assert_eq!(
            opened.code, 354,
            "case {case:?}: DATA must be answered with the invitation to send, got {opened:?}"
        );
        self.write(case, &format!("{document}\r\n.\r\n")).await;
        self.reply(case).await
    }
}

/// See [`Smtp::upgraded`]: the emulator's listeners present the process's own self-signed
/// certificate, which no public root signs.
#[derive(Debug)]
struct AcceptTheEmulatorsCertificate(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AcceptTheEmulatorsCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// One message a case delivers, with the headers the archived copy reports.
fn document(subject: &str, from: &str, to: &str, body: &str) -> String {
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nMessage-ID: \
         <{subject}@example.test>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}"
    )
}

/// Greet the server, which answers the extensions it serves.
async fn greeted(client: &mut Smtp, case: &str) -> Reply {
    let greeting = client.reply(case).await;
    assert_eq!(
        greeting.code, 220,
        "case {case:?}: an ingress endpoint's socket opens with its 220 greeting, got {greeting:?}"
    );
    let ehlo = client.command(case, "EHLO sender.example.test").await;
    assert_eq!(
        ehlo.code, 250,
        "case {case:?}: EHLO must be answered 250 with the extensions served, got {ehlo:?}"
    );
    ehlo
}

/// RULE: an ingress endpoint that reports `ACTIVE` publishes an `ARecord`, and that address is an
/// address this emulator answers SMTP on — whatever the endpoint's type, authentication
/// configuration and TLS policy.
#[tokio::test]
async fn an_active_ingress_endpoint_publishes_an_address_that_answers_smtp() {
    let harness = Harness::new();
    // Every `IngressPointType`, every `IngressPointConfiguration` variant and the TLS policies.
    // The FIRST row takes the documented client flow — poll `GetIngressPoint` until the endpoint
    // reports `ACTIVE`, then take the address — so the provisioning this emulator owes an
    // endpoint is waited for as a CONDITION at least once; the rest place the due instant in the
    // store instead of waiting for it again.
    let rows: Vec<(&str, &str, Value, Option<&str>, bool)> = vec![
        (
            "an OPEN endpoint under the default TLS policy",
            "OPEN",
            Value::Null,
            None,
            true,
        ),
        (
            "an AUTH endpoint with an SMTP password, TLS optional",
            "AUTH",
            smtp_password_configuration(),
            Some("OPTIONAL"),
            false,
        ),
        (
            "an AUTH endpoint whose credentials live in a secret, TLS required",
            "AUTH",
            json!({ "SecretArn": SECRET_ARN }),
            Some("REQUIRED"),
            false,
        ),
        (
            "an MTLS endpoint under the FIPS policy",
            "MTLS",
            json!({ "TlsAuthConfiguration": { "TrustStore": { "CAContent": CA_CONTENT } } }),
            Some("FIPS"),
            false,
        ),
    ];

    for (index, (case, point_type, configuration, tls_policy, polled)) in
        rows.into_iter().enumerate()
    {
        let endpoint = given_endpoint(
            &harness,
            case,
            EndpointSpec {
                configuration,
                point_type,
                tls_policy,
                polled,
                ..EndpointSpec::new(&format!("published-{index}"))
            },
        )
        .await;

        // The address is stable across reads: a client may keep the value it was handed.
        let again = harness
            .get_ingress_point(case, &endpoint.ingress_point_id)
            .await;
        assert_eq!(
            again["ARecord"].as_str(),
            Some(endpoint.a_record.as_str()),
            "case {case:?}: two reads of one endpoint must publish one address, got {again:?}"
        );

        let mut client = Smtp::dial(case, &endpoint.a_record).await;
        let greeting = client.reply(case).await;
        assert_eq!(
            greeting.code, 220,
            "case {case:?}: the published address must answer with an SMTP greeting, got \
             {greeting:?}"
        );
        assert!(
            greeting.text().contains(&endpoint.a_record),
            "case {case:?}: the greeting names the address the sender dialled, got {:?}",
            greeting.text()
        );
        let ehlo = client.command(case, "EHLO sender.example.test").await;
        assert_eq!(
            ehlo.code, 250,
            "case {case:?}: EHLO must be answered 250, got {ehlo:?}"
        );
        assert!(
            ehlo.lines.iter().any(|line| line == "STARTTLS"),
            "case {case:?}: an endpoint receiving in the clear offers STARTTLS, got {ehlo:?}"
        );
        let quit = client.command(case, "QUIT").await;
        assert_eq!(
            quit.code, 221,
            "case {case:?}: QUIT must be answered 221, got {quit:?}"
        );
    }
}

/// RULE: an endpoint publishes its address, and serves mail at it, only while it is `ACTIVE`: one
/// that is still provisioning publishes none and its socket refuses the conversation.
#[tokio::test]
async fn an_endpoint_that_is_not_active_publishes_no_address_and_serves_no_mail() {
    let harness = Harness::new();
    let case = "an endpoint whose provisioning has not fallen due";
    let endpoint = given_endpoint(&harness, case, EndpointSpec::new("provisioning")).await;

    // Put the endpoint back into PROVISIONING by placing the instant its ACTIVE status falls due
    // in the future, so both sides of the transition are read without waiting for either.
    harness.set_active_at(
        &endpoint.ingress_point_id,
        state::now_millis() + 3_600_000,
    );
    let out = harness
        .get_ingress_point(case, &endpoint.ingress_point_id)
        .await;
    assert_eq!(
        out["Status"].as_str(),
        Some(INGRESS_POINT_STATUS_PROVISIONING),
        "case {case:?}: the endpoint must report PROVISIONING, got {out:?}"
    );
    assert!(
        out.get("ARecord").is_none_or(Value::is_null),
        "case {case:?}: an endpoint that is still provisioning publishes no address, got {out:?}"
    );

    let mut client = Smtp::dial(case, &endpoint.a_record).await;
    let greeting = client.reply(case).await;
    assert_eq!(
        greeting.code, 421,
        "case {case:?}: the socket of an endpoint that is not receiving mail refuses the \
         conversation, got {greeting:?}"
    );

    // Once the status falls due the same address serves the conversation.
    harness.set_active_at(&endpoint.ingress_point_id, state::now_millis());
    let mut client = Smtp::dial(case, &endpoint.a_record).await;
    let greeting = client.reply(case).await;
    assert_eq!(
        greeting.code, 220,
        "case {case:?}: an ACTIVE endpoint's socket greets the sender, got {greeting:?}"
    );
}

/// RULE: every `RCPT TO` is decided by the traffic policy attached to the endpoint — the first
/// statement whose conditions all match decides with its own action, and a recipient no statement
/// addresses falls to the policy's default action; a refused recipient is answered `550` with the
/// text AWS words that refusal in, and an admitted one `250`.
#[tokio::test]
async fn the_attached_traffic_policy_decides_every_recipient() {
    let harness = Harness::new();
    // Every `IngressStringOperator`, both `AcceptAction` values as a statement's action and as
    // the default, and the case folding of a mail address.
    let rows: Vec<(&str, Value, &str, &str, u16)> = vec![
        (
            "a DENY statement matching the recipient exactly",
            recipient_statement("EQUALS", &["blocked@example.test"], "DENY"),
            "ALLOW",
            "blocked@example.test",
            550,
        ),
        (
            "a recipient that same statement does not match",
            recipient_statement("EQUALS", &["blocked@example.test"], "DENY"),
            "ALLOW",
            "welcome@example.test",
            250,
        ),
        (
            "a DENY statement matching the recipient's domain",
            recipient_statement("ENDS_WITH", &["@blocked.example.test"], "DENY"),
            "ALLOW",
            "anyone@blocked.example.test",
            550,
        ),
        (
            "a DENY statement matching the local part",
            recipient_statement("STARTS_WITH", &["noreply"], "DENY"),
            "ALLOW",
            "noreply@example.test",
            550,
        ),
        (
            "a DENY statement matching a substring of the recipient",
            recipient_statement("CONTAINS", &["+spam"], "DENY"),
            "ALLOW",
            "mailbox+spam@example.test",
            550,
        ),
        (
            "a DENY statement for every recipient but one, on that one",
            recipient_statement("NOT_EQUALS", &["only@example.test"], "DENY"),
            "ALLOW",
            "only@example.test",
            250,
        ),
        (
            "a DENY statement for every recipient but one, on another",
            recipient_statement("NOT_EQUALS", &["only@example.test"], "DENY"),
            "ALLOW",
            "somebody@example.test",
            550,
        ),
        (
            "a statement whose value is spelled in another case",
            recipient_statement("EQUALS", &["Blocked@Example.TEST"], "DENY"),
            "ALLOW",
            "blocked@example.test",
            550,
        ),
        (
            "a policy that addresses the recipient with no statement at all, defaulting to DENY",
            json!([]),
            "DENY",
            "anyone@example.test",
            550,
        ),
        (
            "an ALLOW statement under a DENY default, on the recipient it names",
            recipient_statement("EQUALS", &["invited@example.test"], "ALLOW"),
            "DENY",
            "invited@example.test",
            250,
        ),
        (
            "an ALLOW statement under a DENY default, on a recipient it does not name",
            recipient_statement("EQUALS", &["invited@example.test"], "ALLOW"),
            "DENY",
            "gatecrasher@example.test",
            550,
        ),
    ];

    for (index, (case, statements, default_action, recipient, expected)) in
        rows.into_iter().enumerate()
    {
        let endpoint = given_endpoint(
            &harness,
            case,
            EndpointSpec {
                statements,
                default_action,
                ..EndpointSpec::new(&format!("policy-{index}"))
            },
        )
        .await;
        let mut client = Smtp::dial(case, &endpoint.a_record).await;
        greeted(&mut client, case).await;
        let sender = client
            .command(case, "MAIL FROM:<sender@sender.example.test>")
            .await;
        assert_eq!(
            sender.code, 250,
            "case {case:?}: an OPEN endpoint takes the envelope sender, got {sender:?}"
        );
        let answered = client
            .command(case, &format!("RCPT TO:<{recipient}>"))
            .await;
        assert_eq!(
            answered.code, expected,
            "case {case:?}: expected RCPT TO:<{recipient}> to be answered {expected}, got \
             {answered:?}"
        );
        if expected == 550 {
            assert_eq!(
                answered.text(),
                DELIVERY_NOT_AUTHORIZED,
                "case {case:?}: a refused recipient carries the text AWS words this refusal in, \
                 got {:?}",
                answered.text()
            );
        }
    }
}

/// RULE: a boolean policy condition over an address list admits exactly the recipients that list
/// holds — `IS_TRUE` for the listed ones and `IS_FALSE` for the rest — and an address list holds
/// mail addresses and bare domains alike.
#[tokio::test]
async fn an_address_list_gated_policy_admits_only_the_listed_recipients() {
    let harness = Harness::new();
    let case = "an address list of one mailbox and one domain";
    let address_list_id = harness
        .created(
            case,
            "CreateAddressList",
            "AddressListId",
            json!({ "AddressListName": "allowed-recipients" }),
        )
        .await;
    for member in ["listed@example.test", "listed.example.test"] {
        harness
            .served(
                case,
                "RegisterMemberToAddressList",
                json!({ "AddressListId": address_list_id, "Address": member }),
            )
            .await;
    }
    let address_list_arn = harness
        .served(
            case,
            "GetAddressList",
            json!({ "AddressListId": address_list_id }),
        )
        .await["AddressListArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: GetAddressList must report the list's ARN"))
        .to_string();

    // One statement per `IngressBooleanOperator`: the listed recipients are admitted and the rest
    // refused, and then the other way round.
    let rows: Vec<(&str, &str, &str, &str, u16)> = vec![
        (
            "a listed mailbox, admitted by an IS_TRUE statement",
            "IS_TRUE",
            "ALLOW",
            "listed@example.test",
            250,
        ),
        (
            "a mailbox in a listed domain, admitted by the same statement",
            "IS_TRUE",
            "ALLOW",
            "anyone@listed.example.test",
            250,
        ),
        (
            "a recipient the list does not hold, refused by the DENY default",
            "IS_TRUE",
            "ALLOW",
            "stranger@example.test",
            550,
        ),
        (
            "a listed mailbox, refused by an IS_FALSE statement that admits the unlisted",
            "IS_FALSE",
            "ALLOW",
            "listed@example.test",
            550,
        ),
        (
            "an unlisted mailbox, admitted by that same IS_FALSE statement",
            "IS_FALSE",
            "ALLOW",
            "stranger@example.test",
            250,
        ),
    ];

    for (index, (case, operator, action, recipient, expected)) in rows.into_iter().enumerate() {
        let statements = json!([{
            "Conditions": [{
                "BooleanExpression": {
                    "Evaluate": {
                        "IsInAddressList": {
                            "Attribute": "RECIPIENT",
                            "AddressLists": [address_list_arn],
                        }
                    },
                    "Operator": operator,
                }
            }],
            "Action": action,
        }]);
        let endpoint = given_endpoint(
            &harness,
            case,
            EndpointSpec {
                statements,
                // Everything the statement does not admit falls to the default, which refuses.
                default_action: "DENY",
                ..EndpointSpec::new(&format!("gated-{index}"))
            },
        )
        .await;
        let mut client = Smtp::dial(case, &endpoint.a_record).await;
        greeted(&mut client, case).await;
        client
            .command(case, "MAIL FROM:<sender@sender.example.test>")
            .await;
        let answered = client
            .command(case, &format!("RCPT TO:<{recipient}>"))
            .await;
        assert_eq!(
            answered.code, expected,
            "case {case:?}: expected RCPT TO:<{recipient}> to be answered {expected}, got \
             {answered:?}"
        );
    }
}

/// RULE: an authenticated ingress endpoint takes mail only from a sender that presented the
/// endpoint's own SMTP credential — its `IngressPointId` as the user name and the `SmtpPassword`
/// the create carried — and an `OPEN` endpoint, which authenticates nobody, takes mail without
/// one.
#[tokio::test]
async fn an_authenticated_endpoint_admits_only_its_own_smtp_credential() {
    let harness = Harness::new();
    let case = "an AUTH endpoint with an SMTP password";
    let endpoint = given_endpoint(
        &harness,
        case,
        EndpointSpec {
            configuration: smtp_password_configuration(),
            point_type: "AUTH",
            tls_policy: Some("OPTIONAL"),
            ..EndpointSpec::new("credential")
        },
    )
    .await;

    // Both `SASL` mechanisms, the wrong password, the wrong user, and no credential at all.
    enum Presented {
        Plain(String, String),
        Login(String, String),
        None,
    }
    let rows: Vec<(&str, Presented, u16)> = vec![
        (
            "the endpoint's own credential over AUTH PLAIN",
            Presented::Plain(
                endpoint.ingress_point_id.clone(),
                SMTP_PASSWORD.to_string(),
            ),
            235,
        ),
        (
            "the endpoint's own credential over AUTH LOGIN",
            Presented::Login(
                endpoint.ingress_point_id.clone(),
                SMTP_PASSWORD.to_string(),
            ),
            235,
        ),
        (
            "the endpoint's id with another password",
            Presented::Plain(endpoint.ingress_point_id.clone(), "not-it-at-all".to_string()),
            535,
        ),
        (
            "another user with the endpoint's password",
            Presented::Login("somebody-else".to_string(), SMTP_PASSWORD.to_string()),
            535,
        ),
        ("no credential at all", Presented::None, 530),
    ];

    for (case, presented, expected) in rows {
        let mut client = Smtp::dial(case, &endpoint.a_record).await;
        let ehlo = greeted(&mut client, case).await;
        assert!(
            ehlo.lines.iter().any(|line| line.starts_with("AUTH ")),
            "case {case:?}: an endpoint that authenticates senders offers AUTH, got {ehlo:?}"
        );
        let answered = match presented {
            Presented::Plain(user, password) => client.auth_plain(case, &user, &password).await,
            Presented::Login(user, password) => client.auth_login(case, &user, &password).await,
            // A sender that authenticates with nothing is refused at the envelope instead.
            Presented::None => {
                client
                    .command(case, "MAIL FROM:<sender@sender.example.test>")
                    .await
            }
        };
        assert_eq!(
            answered.code, expected,
            "case {case:?}: expected {expected}, got {answered:?}"
        );
    }

    // An OPEN endpoint authenticates nobody, so the same envelope is taken without a credential.
    let case = "an OPEN endpoint";
    let open = given_endpoint(&harness, case, EndpointSpec::new("open-credential")).await;
    let mut client = Smtp::dial(case, &open.a_record).await;
    greeted(&mut client, case).await;
    let sender = client
        .command(case, "MAIL FROM:<sender@sender.example.test>")
        .await;
    assert_eq!(
        sender.code, 250,
        "case {case:?}: an endpoint that authenticates nobody takes the envelope, got {sender:?}"
    );
}

/// RULE: a message a rule set accepted through an `ArchiveAction` is IN the archive that action
/// named — findable by an archive search, with the envelope and headers of the delivery, and its
/// body readable through `GetArchiveMessageContent` — whichever handle the action named the
/// archive by.
#[tokio::test]
async fn a_message_archived_by_a_rule_set_is_findable_through_the_archive_reads() {
    let harness = Harness::new();
    let case = "a message delivered to an authenticated endpoint";
    // Every handle `ArchiveAction$TargetArchive` ("NameOrArn") can name an archive by.
    let rows = ["the archive's id", "the archive's name", "the archive's ARN"];

    for (index, case_handle) in rows.into_iter().enumerate() {
        let archive_name = format!("findable-{index}");
        let archive_id = harness.archive(case, &archive_name).await;
        let archive_arn = harness
            .served(case, "GetArchive", json!({ "ArchiveId": archive_id }))
            .await["ArchiveArn"]
            .as_str()
            .unwrap_or_else(|| panic!("GetArchive must report the archive's ARN"))
            .to_string();
        let target_archive = match case_handle {
            "the archive's id" => archive_id.clone(),
            "the archive's name" => archive_name.clone(),
            _ => archive_arn.clone(),
        };
        let rules = json!([{
            "Name": "archive-everything",
            "Actions": [{ "Archive": { "TargetArchive": target_archive } }],
        }]);
        let endpoint = given_endpoint(
            &harness,
            case_handle,
            EndpointSpec {
                rules,
                configuration: smtp_password_configuration(),
                point_type: "AUTH",
                tls_policy: Some("OPTIONAL"),
                ..EndpointSpec::new(&format!("archived-{index}"))
            },
        )
        .await;

        let subject = format!("Quarterly report {index}");
        let body = format!("The figures for quarter {index}.");
        let sent_at = state::now_millis();
        let mut client = Smtp::dial(case_handle, &endpoint.a_record).await;
        greeted(&mut client, case_handle).await;
        let authenticated = client
            .auth_plain(case_handle, &endpoint.ingress_point_id, SMTP_PASSWORD)
            .await;
        assert_eq!(
            authenticated.code, 235,
            "case {case_handle:?}: the endpoint must admit its own credential, got \
             {authenticated:?}"
        );
        let sender = client
            .command(case_handle, "MAIL FROM:<reports@sender.example.test>")
            .await;
        assert_eq!(sender.code, 250, "case {case_handle:?}: got {sender:?}");
        let recipient = client
            .command(case_handle, "RCPT TO:<finance@example.test>")
            .await;
        assert_eq!(recipient.code, 250, "case {case_handle:?}: got {recipient:?}");
        let accepted = client
            .data(
                case_handle,
                &document(
                    &subject,
                    "Reports <reports@sender.example.test>",
                    "finance@example.test",
                    &body,
                ),
            )
            .await;
        assert_eq!(
            accepted.code, 250,
            "case {case_handle:?}: an accepted message is answered 250, got {accepted:?}"
        );

        // The archive the action named holds exactly the one message that was delivered.
        assert_eq!(
            harness.archived_count(&archive_id),
            1,
            "case {case_handle:?}: the archive the action named must hold the delivered message"
        );

        // … and an archive SEARCH reports it, with the envelope and headers of the delivery.
        let search_id = harness
            .created(
                case_handle,
                "StartArchiveSearch",
                "SearchId",
                json!({
                    "ArchiveId": archive_id,
                    "FromTimestamp": (sent_at - 60_000) as f64 / 1000.0,
                    "ToTimestamp": (sent_at + 3_600_000) as f64 / 1000.0,
                    "MaxResults": 10,
                }),
            )
            .await;
        let rows = searched(&harness, case_handle, &search_id).await;
        assert_eq!(
            rows.len(),
            1,
            "case {case_handle:?}: the search must report the one delivered message, got {rows:?}"
        );
        let row = &rows[0];
        assert_eq!(
            row["Subject"].as_str(),
            Some(subject.as_str()),
            "case {case_handle:?}: the archived row carries the message's Subject, got {row:?}"
        );
        assert_eq!(
            row["To"].as_str(),
            Some("finance@example.test"),
            "case {case_handle:?}: the archived row carries the message's To header, got {row:?}"
        );
        assert_eq!(
            row["IngressPointId"].as_str(),
            Some(endpoint.ingress_point_id.as_str()),
            "case {case_handle:?}: the row names the endpoint the message arrived at, got {row:?}"
        );
        assert_eq!(
            row["Envelope"]["From"].as_str(),
            Some("reports@sender.example.test"),
            "case {case_handle:?}: the row carries the envelope sender, got {row:?}"
        );
        assert_eq!(
            row["Envelope"]["To"],
            json!(["finance@example.test"]),
            "case {case_handle:?}: the row carries every envelope recipient, got {row:?}"
        );
        assert_eq!(
            row["Envelope"]["Helo"].as_str(),
            Some("sender.example.test"),
            "case {case_handle:?}: the row carries the name the sender greeted with, got {row:?}"
        );
        assert_eq!(
            row["HasAttachments"].as_bool(),
            Some(false),
            "case {case_handle:?}: a message of one text part carries no attachment, got {row:?}"
        );
        let rule_set_arn = harness
            .served(
                case_handle,
                "GetRuleSet",
                json!({ "RuleSetId": endpoint.rule_set_id }),
            )
            .await["RuleSetArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            row["SourceArn"].as_str(),
            Some(rule_set_arn.as_str()),
            "case {case_handle:?}: the row names the rule set that archived it, got {row:?}"
        );

        // … and the message's own body is readable.
        let archived_message_id = row["ArchivedMessageId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case_handle:?}: the row carries the message's id"))
            .to_string();
        let content = harness
            .served(
                case_handle,
                "GetArchiveMessageContent",
                json!({ "ArchivedMessageId": archived_message_id }),
            )
            .await;
        assert_eq!(
            content["Body"]["Text"].as_str().map(str::trim),
            Some(body.as_str()),
            "case {case_handle:?}: the archived message's text body must be readable, got \
             {content:?}"
        );
        assert_eq!(
            content["Body"]["MessageMalformed"].as_bool(),
            Some(false),
            "case {case_handle:?}: a message this emulator could read is not malformed, got \
             {content:?}"
        );
    }

    // An id no archived message is held under is refused rather than answered with an empty body.
    let (status, out) = harness
        .call(
            "GetArchiveMessageContent",
            json!({ "ArchivedMessageId": "am-nothing-is-archived-under-this" }),
        )
        .await;
    assert_eq!(
        status, 400,
        "an unresolvable ArchivedMessageId is refused, got {status} {out:?}"
    );
    assert_eq!(
        out["Message"].as_str(),
        Some("Invalid ArchivedMessageId"),
        "the refusal names the member it was handed, got {out:?}"
    );
}

/// RULE: the `STARTTLS` negotiation is served on the same published address, and an endpoint whose
/// `TlsPolicy` is not the one that refuses nobody takes no envelope before the session is
/// encrypted.
#[tokio::test]
async fn an_endpoint_that_requires_tls_serves_the_delivery_over_a_negotiated_session() {
    let harness = Harness::new();
    let case = "a FIPS endpoint reached in the clear and then over STARTTLS";
    let endpoint = given_endpoint(
        &harness,
        case,
        EndpointSpec {
            configuration: smtp_password_configuration(),
            point_type: "AUTH",
            tls_policy: Some("FIPS"),
            ..EndpointSpec::new("starttls")
        },
    )
    .await;

    let mut client = Smtp::dial(case, &endpoint.a_record).await;
    let ehlo = greeted(&mut client, case).await;
    assert!(
        ehlo.lines.iter().any(|line| line == "STARTTLS"),
        "case {case:?}: the endpoint offers STARTTLS in the clear, got {ehlo:?}"
    );
    assert!(
        !ehlo.lines.iter().any(|line| line.starts_with("AUTH ")),
        "case {case:?}: an endpoint that requires TLS offers no AUTH in the clear, got {ehlo:?}"
    );
    let refused = client
        .command(case, "MAIL FROM:<reports@sender.example.test>")
        .await;
    assert_eq!(
        refused.code, 530,
        "case {case:?}: an endpoint that requires TLS takes no envelope in the clear, got \
         {refused:?}"
    );
    assert_eq!(
        refused.text(),
        "5.7.0 Must issue a STARTTLS command first",
        "case {case:?}: the refusal tells the sender to encrypt the session, got {:?}",
        refused.text()
    );

    let ready = client.command(case, "STARTTLS").await;
    assert_eq!(
        ready.code, 220,
        "case {case:?}: STARTTLS must be answered with the server's readiness, got {ready:?}"
    );
    let mut client = client.upgraded(case).await;
    let ehlo = client.command(case, "EHLO sender.example.test").await;
    assert_eq!(
        ehlo.code, 250,
        "case {case:?}: the session continues over the negotiated TLS, got {ehlo:?}"
    );
    assert!(
        ehlo.lines.iter().any(|line| line.starts_with("AUTH ")),
        "case {case:?}: an encrypted session carries AUTH, got {ehlo:?}"
    );
    assert!(
        !ehlo.lines.iter().any(|line| line == "STARTTLS"),
        "case {case:?}: an already-encrypted session must not offer STARTTLS again, got {ehlo:?}"
    );
    let authenticated = client
        .auth_plain(case, &endpoint.ingress_point_id, SMTP_PASSWORD)
        .await;
    assert_eq!(
        authenticated.code, 235,
        "case {case:?}: the endpoint admits its own credential over TLS, got {authenticated:?}"
    );
    let sender = client
        .command(case, "MAIL FROM:<reports@sender.example.test>")
        .await;
    assert_eq!(
        sender.code, 250,
        "case {case:?}: the encrypted session takes the envelope, got {sender:?}"
    );
    let recipient = client.command(case, "RCPT TO:<finance@example.test>").await;
    assert_eq!(recipient.code, 250, "case {case:?}: got {recipient:?}");
    let accepted = client
        .data(
            case,
            &document(
                "Sent over TLS",
                "reports@sender.example.test",
                "finance@example.test",
                "Encrypted in transit.",
            ),
        )
        .await;
    assert_eq!(
        accepted.code, 250,
        "case {case:?}: the message delivered over TLS is accepted, got {accepted:?}"
    );
    assert_eq!(
        harness.archived_count(&endpoint.archive_id),
        1,
        "case {case:?}: the rule set archived the message delivered over TLS"
    );
}

/// RULE: a rule's actions run for an envelope recipient only when every one of its conditions
/// matches that recipient's message and none of its "unless conditions" does; a condition this
/// emulator cannot evaluate matches nothing.
#[tokio::test]
async fn a_rules_conditions_decide_whether_its_actions_run() {
    let harness = Harness::new();
    let recipient = "finance@example.test";
    let subject = "Quarterly report";
    let sender = "reports@sender.example.test";

    // One row per condition kind the model declares for a rule, each with the answer for the
    // message below: the string attributes off the envelope and off the headers, the boolean
    // attributes, the number attribute, the "unless" half, and a verdict condition nothing
    // evaluated.
    let rows: Vec<(&str, Value, Value, usize)> = vec![
        ("no conditions at all", json!([]), json!([]), 1),
        (
            "a RECIPIENT condition naming this recipient",
            json!([{ "StringExpression": { "Evaluate": { "Attribute": "RECIPIENT" }, "Operator": "EQUALS", "Values": [recipient] } }]),
            json!([]),
            1,
        ),
        (
            "a RECIPIENT condition naming somebody else",
            json!([{ "StringExpression": { "Evaluate": { "Attribute": "RECIPIENT" }, "Operator": "EQUALS", "Values": ["nobody@example.test"] } }]),
            json!([]),
            0,
        ),
        (
            "a SUBJECT condition matching a substring of the subject",
            json!([{ "StringExpression": { "Evaluate": { "Attribute": "SUBJECT" }, "Operator": "CONTAINS", "Values": ["Quarterly"] } }]),
            json!([]),
            1,
        ),
        (
            "a MAIL_FROM condition matching the envelope sender's domain",
            json!([{ "StringExpression": { "Evaluate": { "Attribute": "MAIL_FROM" }, "Operator": "ENDS_WITH", "Values": ["@sender.example.test"] } }]),
            json!([]),
            1,
        ),
        (
            "a HELO condition matching the name the sender greeted with",
            json!([{ "StringExpression": { "Evaluate": { "Attribute": "HELO" }, "Operator": "EQUALS", "Values": ["sender.example.test"] } }]),
            json!([]),
            1,
        ),
        (
            "an X-header condition matching a header the message carries",
            json!([{ "StringExpression": { "Evaluate": { "MimeHeaderAttribute": "X-Priority" }, "Operator": "EQUALS", "Values": ["3"] } }]),
            json!([]),
            0,
        ),
        (
            "a TLS condition asserting the session was in the clear",
            json!([{ "BooleanExpression": { "Evaluate": { "Attribute": "TLS" }, "Operator": "IS_FALSE" } }]),
            json!([]),
            1,
        ),
        (
            "a TLS condition asserting the session was encrypted",
            json!([{ "BooleanExpression": { "Evaluate": { "Attribute": "TLS" }, "Operator": "IS_TRUE" } }]),
            json!([]),
            0,
        ),
        (
            "a MESSAGE_SIZE condition every message of this size satisfies",
            json!([{ "NumberExpression": { "Evaluate": { "Attribute": "MESSAGE_SIZE" }, "Operator": "GREATER_THAN", "Value": 0.0 } }]),
            json!([]),
            1,
        ),
        (
            "a MESSAGE_SIZE condition no message of this size satisfies",
            json!([{ "NumberExpression": { "Evaluate": { "Attribute": "MESSAGE_SIZE" }, "Operator": "GREATER_THAN", "Value": 10_000_000.0 } }]),
            json!([]),
            0,
        ),
        (
            "an SPF verdict condition, which nothing evaluated",
            json!([{ "VerdictExpression": { "Evaluate": { "Attribute": "SPF" }, "Operator": "EQUALS", "Values": ["PASS"] } }]),
            json!([]),
            0,
        ),
        (
            "no conditions, with an unless condition that matches",
            json!([]),
            json!([{ "StringExpression": { "Evaluate": { "Attribute": "RECIPIENT" }, "Operator": "EQUALS", "Values": [recipient] } }]),
            0,
        ),
        (
            "no conditions, with an unless condition that does not match",
            json!([]),
            json!([{ "StringExpression": { "Evaluate": { "Attribute": "RECIPIENT" }, "Operator": "EQUALS", "Values": ["nobody@example.test"] } }]),
            1,
        ),
    ];

    for (index, (case, conditions, unless, expected)) in rows.into_iter().enumerate() {
        let archive_id = harness.archive(case, &format!("conditional-{index}")).await;
        let rules = json!([{
            "Name": "archive-when-it-matches",
            "Conditions": conditions,
            "Unless": unless,
            "Actions": [{ "Archive": { "TargetArchive": archive_id } }],
        }]);
        let rule_set_id = harness
            .rule_set(case, &format!("conditional-rules-{index}"), rules)
            .await;
        let traffic_policy_id = harness
            .traffic_policy(case, &format!("conditional-policy-{index}"), json!([]), "ALLOW")
            .await;
        let ingress_point_id = harness
            .ingress_point(
                case,
                json!({
                    "IngressPointName": format!("conditional-{index}"),
                    "Type": "OPEN",
                    "RuleSetId": rule_set_id,
                    "TrafficPolicyId": traffic_policy_id,
                }),
            )
            .await;
        let a_record = harness.ready_a_record(case, &ingress_point_id).await;

        let mut client = Smtp::dial(case, &a_record).await;
        greeted(&mut client, case).await;
        client.command(case, &format!("MAIL FROM:<{sender}>")).await;
        let admitted = client
            .command(case, &format!("RCPT TO:<{recipient}>"))
            .await;
        assert_eq!(
            admitted.code, 250,
            "case {case:?}: the policy admits the recipient, got {admitted:?}"
        );
        let accepted = client
            .data(case, &document(subject, sender, recipient, "The figures."))
            .await;
        assert_eq!(
            accepted.code, 250,
            "case {case:?}: an accepted message is answered 250 whether or not a rule ran, got \
             {accepted:?}"
        );
        assert_eq!(
            harness.archived_count(&archive_id),
            expected,
            "case {case:?}: expected {expected} archived message(s)"
        );
    }
}

/// RULE: the document a sender delivers is read as a MIME message only within the bounds this
/// emulator parses one in — a document declaring more nested containers than it parses is
/// archived as MALFORMED rather than handed to the parser — and a message within them has its
/// text body and its attachment flag read off its parts.
#[tokio::test]
async fn a_delivered_document_is_read_within_the_bounds_this_emulator_parses_one_in() {
    use service_com_amazonaws_mailmanager_mailmanagersvc::state::received_message::MAX_MULTIPART_CONTAINERS;

    let harness = Harness::new();
    let recipient = "finance@example.test";
    let sender = "reports@sender.example.test";

    // A document of each shape the reader has an answer for: one text part, a container holding
    // a text part and an attachment, and a document nesting past the ceiling.
    let nested_past_the_bound: String = {
        let levels = MAX_MULTIPART_CONTAINERS + 1;
        let mut document = String::new();
        for level in 0..levels {
            document.push_str(&format!(
                "Content-Type: multipart/mixed; boundary=b{level}\r\n\r\n--b{level}\r\n"
            ));
        }
        document.push_str("Content-Type: text/plain\r\n\r\nburied\r\n");
        document
    };
    let rows: Vec<(&str, String, Option<&str>, bool, bool)> = vec![
        (
            "a single text part",
            document("Plain", sender, recipient, "The figures."),
            Some("The figures."),
            false,
            false,
        ),
        (
            "a container holding a text part and an attachment",
            format!(
                "From: {sender}\r\nTo: {recipient}\r\nSubject: With an \
                 attachment\r\nContent-Type: multipart/mixed; \
                 boundary=outer\r\n\r\n--outer\r\nContent-Type: text/plain\r\n\r\nThe \
                 figures.\r\n--outer\r\nContent-Type: application/octet-stream\r\n\
                 Content-Disposition: attachment; filename=\"q.bin\"\r\n\r\nAAEC\r\n--outer--\r\n"
            ),
            Some("The figures."),
            true,
            false,
        ),
        (
            "a document nesting one container past the bound",
            nested_past_the_bound,
            None,
            false,
            true,
        ),
    ];

    for (index, (case, body, text, attachments, malformed)) in rows.into_iter().enumerate() {
        let endpoint = given_endpoint(&harness, case, EndpointSpec::new(&format!("read-{index}"))).await;
        let mut client = Smtp::dial(case, &endpoint.a_record).await;
        greeted(&mut client, case).await;
        client.command(case, &format!("MAIL FROM:<{sender}>")).await;
        client
            .command(case, &format!("RCPT TO:<{recipient}>"))
            .await;
        let accepted = client.data(case, &body).await;
        assert_eq!(
            accepted.code, 250,
            "case {case:?}: every one of these documents is accepted on the wire, got {accepted:?}"
        );

        let archived = harness.archived(&endpoint.archive_id);
        assert_eq!(
            archived.len(),
            1,
            "case {case:?}: the rule set archived the delivered message, got {archived:?}"
        );
        let (archived_message_id, has_attachments) = archived
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the archive holds the message"));
        assert_eq!(
            has_attachments, attachments,
            "case {case:?}: expected HasAttachments {attachments}, got {has_attachments}"
        );
        let content = harness
            .served(
                case,
                "GetArchiveMessageContent",
                json!({ "ArchivedMessageId": archived_message_id }),
            )
            .await;
        assert_eq!(
            content["Body"]["MessageMalformed"].as_bool(),
            Some(malformed),
            "case {case:?}: expected MessageMalformed {malformed}, got {content:?}"
        );
        assert_eq!(
            content["Body"]["Text"].as_str().map(str::trim),
            text,
            "case {case:?}: expected the text body {text:?}, got {content:?}"
        );
    }
}

/// The rows a search reports once it has completed, polling for that CONDITION.
async fn searched(harness: &Harness, case: &str, search_id: &str) -> Vec<Value> {
    let deadline = Instant::now() + CONDITION_DEADLINE;
    loop {
        let (status, out) = harness
            .call("GetArchiveSearchResults", json!({ "SearchId": search_id }))
            .await;
        if status == 200 {
            return out["Rows"].as_array().cloned().unwrap_or_default();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the search never reported its results, got {status} {out:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
