// SPDX-License-Identifier: CC0-1.0

//! WHERE an ingress endpoint is published, for a caller that reached this emulator at any
//! address of its own.
//!
//! RULE: the `ARecord` an `ACTIVE` ingress endpoint publishes is the `host:port` of the SMTP
//! socket this emulator opened for that endpoint — an address that socket accepts a connection
//! at, on the socket's OWN port — so a client outside this process takes the value as given,
//! dials it and finds SMTP answering there. The address the caller reached the CONTROL plane at
//! does not change which socket answers or which port it is on: a socket the core bound on one
//! address of this machine accepts a connection at that address alone, and the port a plane
//! answers on is never the port the control plane was called at.
//!
//! Every row below is one address a caller can reach this emulator at — none stated, the
//! loopback literal, the loopback by name, the IPv6 loopback, a host of AWS's own (a caller
//! that resolves those rather than a local endpoint) and an address a forwarding front end
//! states its client dialled — and each one is asserted by DIALLING the published value over a
//! real socket, exactly as a sender that points an MX record at it would.
//!
//! The provisioning transition itself is not what this suite is about (the delivery suite polls
//! for it), so each row places the instant its endpoint's `ACTIVE` status falls due rather than
//! waiting for it; nothing here reads the clock or sleeps.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_mailmanager_mailmanagersvc::state::{self, INGRESS_POINT_STATUS_ACTIVE};
use service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

/// The region this suite signs for; nothing here depends on which one it is.
const REGION: &str = "us-east-1";

/// How long one read of the SMTP wire may take before the suite gives up on it. Generous: it
/// bounds a hang, it is not a timing assertion.
const WIRE_DEADLINE: Duration = Duration::from_secs(60);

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

    /// Call one operation with the headers `reached` says the request arrived with, and answer
    /// its body; the call must be served.
    async fn served(
        &self,
        case: &str,
        operation: &str,
        reached: &Reached,
        body: Value,
    ) -> Value {
        let mut request = http::Request::builder()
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
            );
        for (name, value) in reached.headers() {
            request = request.header(name, value);
        }
        let request = request
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid HTTP request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let out: Value = if response.body().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        assert_eq!(
            status, 200,
            "case {case:?}: {operation} must answer 200 for {body}, got {status} {out:?}"
        );
        out
    }

    /// Create the rule set, traffic policy and ingress endpoint one row needs, made `ACTIVE` at
    /// once, and answer `(IngressPointId, ARecord)`.
    async fn ingress_endpoint(&self, case: &str, suffix: &str, reached: &Reached) -> (String, String) {
        let rule_set = self
            .served(
                case,
                "CreateRuleSet",
                reached,
                json!({
                    "RuleSetName": format!("rules-{suffix}"),
                    "Rules": [{ "Actions": [{ "Drop": {} }] }],
                }),
            )
            .await;
        let rule_set_id = id_of(case, "CreateRuleSet", "RuleSetId", &rule_set);
        let policy = self
            .served(
                case,
                "CreateTrafficPolicy",
                reached,
                json!({
                    "TrafficPolicyName": format!("policy-{suffix}"),
                    "PolicyStatements": [],
                    "DefaultAction": "ALLOW",
                }),
            )
            .await;
        let traffic_policy_id = id_of(case, "CreateTrafficPolicy", "TrafficPolicyId", &policy);
        let created = self
            .served(
                case,
                "CreateIngressPoint",
                reached,
                json!({
                    "IngressPointName": format!("endpoint-{suffix}"),
                    "Type": "OPEN",
                    "RuleSetId": rule_set_id,
                    "TrafficPolicyId": traffic_policy_id,
                }),
            )
            .await;
        let ingress_point_id = id_of(case, "CreateIngressPoint", "IngressPointId", &created);

        // The endpoint's `ACTIVE` status is placed rather than waited for: this suite is about
        // the ADDRESS, and the delivery suite covers the transition itself.
        let store = state::service_state(&*self.engine).expect("this service's store");
        store
            .lock()
            .ingress_points
            .get_mut(&ingress_point_id)
            .unwrap_or_else(|| panic!("case {case:?}: the store holds {ingress_point_id}"))
            .active_at_millis = state::now_millis();

        let read = self.get_ingress_point(case, reached, &ingress_point_id).await;
        assert_eq!(
            read["Status"].as_str(),
            Some(INGRESS_POINT_STATUS_ACTIVE),
            "case {case:?}: the endpoint must report ACTIVE once its provisioning is due, got \
             {read:?}"
        );
        let a_record = read["ARecord"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: an ACTIVE endpoint publishes the address a sender dials, got {read:?}")
            })
            .to_string();
        (ingress_point_id, a_record)
    }

    /// `GetIngressPoint`, as the caller `reached` states it arrived.
    async fn get_ingress_point(
        &self,
        case: &str,
        reached: &Reached,
        ingress_point_id: &str,
    ) -> Value {
        self.served(
            case,
            "GetIngressPoint",
            reached,
            json!({ "IngressPointId": ingress_point_id }),
        )
        .await
    }
}

/// The id a create answered, read out of `member`.
fn id_of(case: &str, operation: &str, member: &str, out: &Value) -> String {
    out[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {operation} returned no {member}: {out:?}"))
        .to_string()
}

/// The address a caller reached this emulator at, as the request carries it.
struct Reached {
    /// The `Host` header, where the caller stated one.
    host: Option<&'static str>,
    /// What a forwarding front end states about the address its client dialled:
    /// `x-forwarded-host` and `x-forwarded-port`.
    forwarded: Option<(&'static str, &'static str)>,
}

impl Reached {
    /// A caller that stated the `Host` it dialled and nothing else.
    fn host(host: &'static str) -> Self {
        Self {
            host: Some(host),
            forwarded: None,
        }
    }

    /// A caller that stated no address at all — an in-process call, which carries no `Host`.
    fn nothing() -> Self {
        Self {
            host: None,
            forwarded: None,
        }
    }

    /// A request a front end re-addressed to this process, stating where its client dialled it.
    fn forwarded_from(host: &'static str, port: &'static str) -> Self {
        Self {
            host: Some("127.0.0.1:9297"),
            forwarded: Some((host, port)),
        }
    }

    /// The headers a request of this shape carries.
    fn headers(&self) -> Vec<(&'static str, &'static str)> {
        let mut headers: Vec<(&'static str, &'static str)> = Vec::new();
        if let Some(host) = self.host {
            headers.push(("host", host));
        }
        if let Some((host, port)) = self.forwarded {
            headers.push(("x-forwarded-host", host));
            headers.push(("x-forwarded-port", port));
        }
        headers
    }

    /// The port this caller reached the control plane at, where it stated one — which is never
    /// the port a plane of its own answers on.
    fn port(&self) -> Option<u16> {
        let authority = self.forwarded.map_or(self.host?, |(host, _)| host);
        ::service_common::data_plane_addressing::addressed_port(Some(authority))
            .or_else(|| {
                self.forwarded
                    .and_then(|(_, port)| port.parse::<i32>().ok())
            })
            .and_then(|port| u16::try_from(port).ok())
    }
}

/// Dial the address `a_record` publishes and answer the greeting line the socket there writes.
async fn greeting_dialling(case: &str, a_record: &str) -> String {
    let (host, port) = a_record.rsplit_once(':').unwrap_or_else(|| {
        panic!("case {case:?}: a published ARecord names the host:port a sender dials, got {a_record:?}")
    });
    let port: u16 = port
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: the published port must parse, got {a_record:?}"));
    // Every listener of this process is bound on the interface the core binds, which under test is
    // the loopback it binds by default — the one address the published host is asserted to name
    // (every spelling of it reaches the same socket), so the connection is opened on the loopback
    // literal itself.
    assert!(
        ::service_common::data_plane_addressing::names_the_loopback_interface(host),
        "case {case:?}: the published address must be one this emulator's socket answers at, got \
         {a_record:?}"
    );
    let mut stream = tokio::time::timeout(WIRE_DEADLINE, TcpStream::connect(("127.0.0.1", port)))
        .await
        .unwrap_or_else(|_| panic!("case {case:?}: dialling {a_record} must be answered"))
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the published address {a_record} must accept a connection, got {error}")
        });
    let greeting = line(case, &mut stream).await;
    let ehlo = command(case, &mut stream, "EHLO sender.example.test").await;
    assert!(
        ehlo.starts_with("250"),
        "case {case:?}: EHLO at {a_record} must be answered 250, got {ehlo:?}"
    );
    greeting
}

/// Write one command and read the first line of its reply.
async fn command(case: &str, stream: &mut TcpStream, command: &str) -> String {
    tokio::time::timeout(WIRE_DEADLINE, stream.write_all(format!("{command}\r\n").as_bytes()))
        .await
        .unwrap_or_else(|_| panic!("case {case:?}: writing {command:?} must be accepted"))
        .unwrap_or_else(|error| panic!("case {case:?}: writing {command:?} failed: {error}"));
    line(case, stream).await
}

/// One CRLF-terminated line read off the wire.
async fn line(case: &str, stream: &mut TcpStream) -> String {
    let mut read = Vec::new();
    loop {
        let mut byte = [0u8; 1];
        let count = tokio::time::timeout(WIRE_DEADLINE, stream.read(&mut byte))
            .await
            .unwrap_or_else(|_| panic!("case {case:?}: the socket must answer a line"))
            .unwrap_or_else(|error| panic!("case {case:?}: reading the wire failed: {error}"));
        assert!(
            count == 1,
            "case {case:?}: the socket closed before a whole line arrived, got {:?}",
            String::from_utf8_lossy(&read)
        );
        if byte[0] == b'\n' {
            while read.last() == Some(&b'\r') {
                read.pop();
            }
            return String::from_utf8_lossy(&read).to_string();
        }
        read.push(byte[0]);
    }
}

/// RULE: an `ACTIVE` ingress endpoint publishes the `host:port` of the socket this emulator
/// opened for it — an address that socket answers SMTP at, on its own port — whatever address
/// the caller reached the control plane at, and one address per endpoint.
#[tokio::test]
async fn an_endpoint_publishes_the_address_its_own_socket_answers_smtp_at() {
    let harness = Harness::new();
    // The rows span the addresses a caller can reach this emulator at: none stated at all, the
    // loopback literal with the port the core serves on, the loopback by name, the IPv6
    // loopback, a host of AWS's own (a caller that resolves those instead of a local endpoint),
    // and the address a forwarding front end states its client dialled.
    let rows: Vec<(&str, Reached)> = vec![
        ("a caller that stated no address", Reached::nothing()),
        ("a caller on the loopback address", Reached::host("127.0.0.1:9297")),
        ("a caller naming the loopback", Reached::host("localhost:9297")),
        ("a caller on the IPv6 loopback", Reached::host("[::1]:9297")),
        (
            "a caller that resolves AWS's own hosts",
            Reached::host("mailmanager.us-east-1.amazonaws.com"),
        ),
        (
            "a front end stating the address its client dialled",
            Reached::forwarded_from("127.0.0.1", "8443"),
        ),
    ];

    let mut published = BTreeSet::new();
    for (index, (case, reached)) in rows.iter().enumerate() {
        let (ingress_point_id, a_record) = harness
            .ingress_endpoint(case, &format!("published-{index}"), reached)
            .await;

        let host = ::service_common::data_plane_addressing::host_only(&a_record);
        // Every listener of this process is bound on the interface the core binds, which under
        // test is the loopback it binds by default — the only address such a socket accepts a
        // connection at, so the only one that may be published.
        assert!(
            ::service_common::data_plane_addressing::names_the_loopback_interface(host),
            "case {case:?}: the published address must be one this emulator's socket answers \
             at, got {a_record:?}"
        );
        let port = ::service_common::data_plane_addressing::addressed_port(Some(a_record.as_str()));
        assert!(
            port.is_some_and(|port| port > 0),
            "case {case:?}: the published address carries the port the endpoint receives on, \
             got {a_record:?}"
        );
        if let Some(control_plane_port) = reached.port() {
            assert_ne!(
                port,
                Some(i32::from(control_plane_port)),
                "case {case:?}: an endpoint receives on a socket of its own, not on the port the \
                 control plane was called at, got {a_record:?}"
            );
        }

        // A client keeps the value it was handed: a second read publishes the same address.
        let again = harness
            .get_ingress_point(case, reached, &ingress_point_id)
            .await;
        assert_eq!(
            again["ARecord"].as_str(),
            Some(a_record.as_str()),
            "case {case:?}: two reads of one endpoint must publish one address, got {again:?}"
        );

        // The address is DIALLED as published, which is the whole purpose of the member.
        let greeting = greeting_dialling(case, &a_record).await;
        assert!(
            greeting.starts_with("220") && greeting.contains(&a_record),
            "case {case:?}: the published address must answer with a greeting naming it, got \
             {greeting:?}"
        );

        assert!(
            published.insert(a_record.clone()),
            "case {case:?}: each endpoint receives on a socket of its own, but {a_record:?} was \
             published twice"
        );
    }
}
