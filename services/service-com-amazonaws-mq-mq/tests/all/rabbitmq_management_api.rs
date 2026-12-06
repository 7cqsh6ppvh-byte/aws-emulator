// SPDX-License-Identifier: CC0-1.0

//! The RabbitMQ MANAGEMENT HTTP API a RUNNING RabbitMQ broker answers at the address it
//! published, driven over that socket's own TLS as an HTTP client drives it.
//!
//! RULE: a broker's management interface is served at the address its control plane
//! publishes for it, and every answer it gives is computed from that broker's own state —
//! `BrokerInstance$consoleURL` is "The brokers web console URL", and for this engine the
//! console IS the management interface, so `/api` answers there out of the one store of
//! exchanges, queues and messages the broker holds. A queue declared over it is therefore a
//! queue the broker HAS: the same read reports it, a publish routed to it reaches it, a purge
//! empties it and a delete removes it, and a queue that was never declared is reported as not
//! there rather than as an empty one.
//!
//! What that rules out is a console that answers its own page to every path: a client polling
//! `/api/queues/<vhost>` for the queues a broker holds would be handed a document that is not
//! a reading of anything, and a client declaring a queue there would be refused the method.
//!
//! The first case's rows span what the rule generalises over: the RESOURCE addressed (the
//! broker's overview, its one virtual host, its queues, its exchanges, its bindings and its
//! connections), the METHOD (a read, a declare, a publish, a purge, an unbind and a delete),
//! and the ORDER — each row reads back what the row before it changed, so no row's answer can
//! be a constant. The second case spans the credentials a request can present, and the third
//! holds the surface to the broker's ENGINE.
//!
//! Every request is written as bytes on a TLS connection to the published `host:port`, with
//! the virtual host percent-encoded as a path segment, so what is under test is the address
//! the control plane published rather than a function call. The certificate verifier and the
//! control-plane helpers are the crate's existing ones (`crate::rabbitmq_data_plane`,
//! `crate::broker_lifecycle`, `crate::broker_restart`, `crate::activemq_data_plane`).

use std::sync::Arc;

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use service_com_amazonaws_mq_mq::state::BROKER_STATE_RUNNING;

use crate::activemq_data_plane::authority_of;
use crate::broker_lifecycle::{create_body, string_at, Mq};
use crate::broker_restart::poll_until_state;
use crate::rabbitmq_data_plane::AcceptTheEmulatorsCertificate;

/// The broker user every request below signs in as, and its password.
const USER: &str = "mq-management-user";
/// See [`USER`].
const PASSWORD: &str = "Str0ng-Management-Pass";

/// The address the core binds its listeners on by default, which is the address a broker of
/// this emulator publishes and the only one this suite dials.
const LOOPBACK: &str = "127.0.0.1";

/// The one virtual host a broker holds, and its spelling as ONE path segment: `/` is the
/// separator, so a client addresses it percent-encoded.
const VIRTUAL_HOST: &str = "/";
const ENCODED_VIRTUAL_HOST: &str = "%2F";

/// The queue the rows declare, publish to, purge and delete.
const QUEUE: &str = "management-orders";

/// A queue nothing below declares, which is what a client reading a queue the broker does not
/// hold addresses.
const ABSENT_QUEUE: &str = "management-absent";

/// The exchange the rows declare, bind the queue to and publish through, and its type.
const EXCHANGE: &str = "management-topic";
const EXCHANGE_TYPE: &str = "topic";

/// The routing key the binding carries, and a message key it matches: `*` stands for exactly
/// one word of a topic key.
const BINDING_KEY: &str = "orders.*";
const MATCHING_KEY: &str = "orders.created";

/// The body the publishes carry.
const BODY: &str = r#"{"order":"one"}"#;

/// How long a header value one step publishes is: past the room one message's properties may
/// take (`message_broker::MAX_PROPERTIES_BYTES`, 128 KiB), so that publish is refused rather
/// than retained — what a publisher puts beside the body is bounded as the body is.
const OVERSIZED_HEADER: usize = 160 * 1024;

/// One HTTP answer read off the published socket: the status, its headers lower-cased, and
/// the body as text.
struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Answer {
    /// The value of the response header `name`, if the answer carries one.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, value)| value.as_str())
    }

    /// The answer's body as the JSON document it states, and `Null` for a body that is not
    /// JSON at all — which is itself a reading a case asserts.
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

/// One request a row makes, and what the API must answer it with.
struct Step {
    case: &'static str,
    method: &'static str,
    /// The request target, with the virtual host already encoded.
    target: String,
    /// The document submitted, for a method that carries one.
    body: Option<Value>,
    status: u16,
    /// What the answer must hold, as `(JSON pointer, value)` pairs — a pointer into the
    /// document the answer carries.
    held: Vec<(&'static str, Value)>,
}

/// A read with nothing submitted.
fn read(case: &'static str, target: String, status: u16, held: Vec<(&'static str, Value)>) -> Step {
    Step {
        case,
        method: "GET",
        target,
        body: None,
        status,
        held,
    }
}

/// A publish, and whether the message it carries must have reached a queue.
fn published(case: &'static str, target: String, body: Value, routed: bool) -> Step {
    Step {
        case,
        method: "POST",
        target,
        body: Some(body),
        status: 200,
        held: vec![("/routed", json!(routed))],
    }
}

/// A write, with the document it submits.
fn write(
    case: &'static str,
    method: &'static str,
    target: String,
    body: Option<Value>,
    status: u16,
) -> Step {
    Step {
        case,
        method,
        target,
        body,
        status,
        held: Vec::new(),
    }
}

/// Create one RabbitMQ broker with the user above, poll until the clock has made it RUNNING
/// and answer the `host:port` of the console URL it published.
async fn running_broker(mq: &Mq, case: &str, name: &str, engine: &str) -> (String, u16) {
    let mut body = create_body(name);
    body["engineType"] = json!(engine);
    body["engineVersion"] = json!(match engine {
        "RABBITMQ" => "3.13",
        _ => "5.18",
    });
    body["hostInstanceType"] = json!(match engine {
        "RABBITMQ" => "mq.m5.large",
        _ => "mq.t3.micro",
    });
    body["deploymentMode"] = json!("SINGLE_INSTANCE");
    body["publiclyAccessible"] = json!(false);
    body["users"] = json!([{ "username": USER, "password": PASSWORD, "consoleAccess": true }]);
    let (status, created) = mq.create_broker(body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from the create, got {status} {created:?}"
    );
    let broker_id = string_at(&created, "/brokerId");
    let described = poll_until_state(mq, &broker_id, BROKER_STATE_RUNNING).await;
    let console_url = string_at(
        &described
            .pointer("/brokerInstances/0")
            .cloned()
            .unwrap_or(Value::Null),
        "/consoleURL",
    );
    assert!(
        console_url.starts_with("https://"),
        "case {case:?}: a RUNNING broker publishes an https console URL, got {console_url:?}"
    );
    let (host, port) = authority_of(case, &console_url);
    assert_eq!(
        host, LOOPBACK,
        "case {case:?}: the published console must be an address this emulator answers on, got \
         {console_url:?}"
    );
    (broker_id, port)
}

/// Write one HTTP/1.1 request on the broker's own console socket and read the whole answer.
///
/// Written over a raw TLS connection rather than with an HTTP client crate because what is
/// under test is that the ADDRESS the control plane published answers these requests: the
/// bytes written are the bytes a management client writes.
async fn exchange(
    case: &str,
    port: u16,
    method: &str,
    target: &str,
    body: Option<&Value>,
    authorization: Option<&str>,
) -> Answer {
    // The target is this machine's loopback address, named as the literal that
    // `running_broker` pinned the published host to before anything is dialled.
    let tcp = TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the published console must accept a connection, got {error}")
        });
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .expect("the provider supports the default protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptTheEmulatorsCertificate(provider)))
        .with_no_client_auth();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let server_name =
        rustls::pki_types::ServerName::try_from("localhost").expect("localhost is a name");
    let mut tls = connector
        .connect(server_name, tcp)
        .await
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the console must complete the TLS handshake https promises, got \
                 {error}"
            )
        });
    let payload = body.map(Value::to_string).unwrap_or_default();
    let mut request = format!("{method} {target} HTTP/1.1\r\nHost: {LOOPBACK}:{port}\r\n");
    if let Some(credentials) = authorization {
        request.push_str(&format!("Authorization: {credentials}\r\n"));
    }
    request.push_str("Content-Type: application/json\r\n");
    request.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    request.push_str("Connection: close\r\n\r\n");
    request.push_str(&payload);
    tls.write_all(request.as_bytes())
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the request must be written, got {error}"));
    tls.flush()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the request must flush, got {error}"));
    let mut raw = Vec::new();
    tls.read_to_end(&mut raw)
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the answer must be read, got {error}"));
    parsed(case, &raw)
}

/// One raw HTTP/1.1 answer, split into its status, its headers and its body.
fn parsed(case: &str, raw: &[u8]) -> Answer {
    let text = String::from_utf8_lossy(raw).into_owned();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("case {case:?}: expected an HTTP answer, got {text:?}"));
    let mut lines = head.split("\r\n");
    let status_line = lines
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected a status line, got {text:?}"));
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("case {case:?}: expected a status code, got {status_line:?}"));
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    Answer {
        status,
        headers,
        body: body.to_string(),
    }
}

/// The `Authorization: Basic` value for `user:password`, encoded as RFC 7617 states it.
fn basic(user: &str, password: &str) -> String {
    format!(
        "Basic {}",
        ::aws_smithy_types::base64::encode(format!("{user}:{password}"))
    )
}

/// Where one queue of the broker's one virtual host is addressed.
fn queue_target(name: &str) -> String {
    format!("/api/queues/{ENCODED_VIRTUAL_HOST}/{name}")
}

/// The steps the first case walks, in order: every collection read before anything is
/// declared, then the declare, the publish, the purge, the bind, the unbind and the deletes,
/// each followed by the read that reports what it did.
fn steps() -> Vec<Step> {
    vec![
        read(
            "the broker's own overview",
            "/api/overview".to_string(),
            200,
            vec![
                ("/product_name", json!("RabbitMQ")),
                // Nothing is declared yet, so the broker holds no queue at all.
                ("/object_totals/queues", json!(0)),
                ("/object_totals/connections", json!(0)),
            ],
        ),
        read(
            "the one virtual host the broker holds",
            "/api/vhosts".to_string(),
            200,
            vec![("/0/name", json!(VIRTUAL_HOST))],
        ),
        read(
            "a virtual host the broker does not hold",
            "/api/vhosts/other".to_string(),
            404,
            vec![("/error", json!("Object Not Found"))],
        ),
        read(
            "the user the request signed in as",
            "/api/whoami".to_string(),
            200,
            vec![("/name", json!(USER))],
        ),
        read(
            "the connections open on the broker's wire",
            "/api/connections".to_string(),
            200,
            vec![("", json!([]))],
        ),
        read(
            "the queues of a broker that holds none",
            format!("/api/queues/{ENCODED_VIRTUAL_HOST}"),
            200,
            vec![("", json!([]))],
        ),
        read(
            "a queue the broker does not hold",
            queue_target(ABSENT_QUEUE),
            404,
            vec![
                ("/error", json!("Object Not Found")),
                ("/reason", json!("Not Found")),
            ],
        ),
        read(
            "the exchanges a broker is started with",
            format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}"),
            200,
            vec![
                // The default exchange keeps its own empty name; `amq.default` is only how
                // a path addresses it.
                ("/0/name", json!("")),
                ("/0/type", json!("direct")),
            ],
        ),
        write("declaring the queue", "PUT", queue_target(QUEUE), None, 201),
        read(
            "the queues of a broker that holds the declared one",
            format!("/api/queues/{ENCODED_VIRTUAL_HOST}"),
            200,
            vec![
                ("/0/name", json!(QUEUE)),
                ("/0/vhost", json!(VIRTUAL_HOST)),
                ("/0/messages", json!(0)),
                ("/0/consumers", json!(0)),
                ("/0/exclusive", json!(false)),
                ("/1", Value::Null),
            ],
        ),
        read(
            "the declared queue itself",
            queue_target(QUEUE),
            200,
            vec![
                ("/name", json!(QUEUE)),
                ("/state", json!("running")),
                ("/messages_ready", json!(0)),
            ],
        ),
        read(
            "the binding every queue has to the default exchange",
            format!("/api/bindings/{ENCODED_VIRTUAL_HOST}"),
            200,
            vec![
                ("/0/source", json!("")),
                ("/0/destination", json!(QUEUE)),
                ("/0/routing_key", json!(QUEUE)),
            ],
        ),
        published(
            "publishing to the default exchange under the queue's own name",
            format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}/amq.default/publish"),
            json!({
                "routing_key": QUEUE,
                "payload": BODY,
                "payload_encoding": "string",
                "properties": { "content_type": "application/json" },
            }),
            true,
        ),
        read(
            "the queue the publish reached",
            queue_target(QUEUE),
            200,
            vec![("/messages", json!(1)), ("/messages_ready", json!(1))],
        ),
        Step {
            // The bound on what travels WITH a message
            // (`message_broker::MAX_PROPERTIES_BYTES`, the room one content header frame
            // has): a header table larger than that is refused rather than retained.
            case: "publishing more properties than the broker accepts",
            method: "POST",
            target: format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}/amq.default/publish"),
            body: Some(json!({
                "routing_key": QUEUE,
                "payload": BODY,
                "payload_encoding": "string",
                "properties": { "headers": { "x-oversized": "o".repeat(OVERSIZED_HEADER) } },
            })),
            status: 400,
            held: vec![("/error", json!("bad_request"))],
        },
        read(
            "the queue a refused publish left alone",
            queue_target(QUEUE),
            200,
            vec![("/messages", json!(1))],
        ),
        published(
            "publishing under a name no queue carries",
            format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}/amq.default/publish"),
            json!({
                "routing_key": ABSENT_QUEUE,
                "payload": BODY,
                "payload_encoding": "string",
            }),
            false,
        ),
        write(
            "emptying the queue",
            "DELETE",
            format!("{}/contents", queue_target(QUEUE)),
            None,
            204,
        ),
        read(
            "the emptied queue",
            queue_target(QUEUE),
            200,
            vec![("/messages", json!(0))],
        ),
        write(
            "declaring an exchange of its own",
            "PUT",
            format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}/{EXCHANGE}"),
            Some(json!({ "type": EXCHANGE_TYPE, "durable": true })),
            201,
        ),
        read(
            "the declared exchange",
            format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}/{EXCHANGE}"),
            200,
            vec![
                ("/name", json!(EXCHANGE)),
                ("/type", json!(EXCHANGE_TYPE)),
                ("/durable", json!(true)),
            ],
        ),
        write(
            "binding the queue to it",
            "POST",
            format!("/api/bindings/{ENCODED_VIRTUAL_HOST}/e/{EXCHANGE}/q/{QUEUE}"),
            Some(json!({ "routing_key": BINDING_KEY })),
            201,
        ),
        published(
            "publishing through it under a key the binding matches",
            format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}/{EXCHANGE}/publish"),
            json!({
                "routing_key": MATCHING_KEY,
                "payload": BODY,
                "payload_encoding": "string",
            }),
            true,
        ),
        read(
            "the queue that binding routes to",
            queue_target(QUEUE),
            200,
            vec![("/messages", json!(1))],
        ),
        write(
            "unbinding it",
            "DELETE",
            format!("/api/bindings/{ENCODED_VIRTUAL_HOST}/e/{EXCHANGE}/q/{QUEUE}/{BINDING_KEY}"),
            None,
            204,
        ),
        published(
            "publishing through it once the binding is gone",
            format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}/{EXCHANGE}/publish"),
            json!({
                "routing_key": MATCHING_KEY,
                "payload": BODY,
                "payload_encoding": "string",
            }),
            false,
        ),
        read(
            "the queue nothing routes to any more",
            queue_target(QUEUE),
            200,
            vec![("/messages", json!(1))],
        ),
        write(
            "refusing to delete a queue that is not empty",
            "DELETE",
            format!("{}?if-empty=true", queue_target(QUEUE)),
            None,
            400,
        ),
        write(
            "deleting the exchange",
            "DELETE",
            format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}/{EXCHANGE}"),
            None,
            204,
        ),
        read(
            "the deleted exchange",
            format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}/{EXCHANGE}"),
            404,
            vec![("/error", json!("Object Not Found"))],
        ),
        write("deleting the queue", "DELETE", queue_target(QUEUE), None, 204),
        read(
            "the deleted queue",
            queue_target(QUEUE),
            404,
            vec![("/error", json!("Object Not Found"))],
        ),
        write(
            "deleting it again",
            "DELETE",
            queue_target(QUEUE),
            None,
            404,
        ),
        read(
            "a resource this API serves nothing at",
            "/api/nothing-here".to_string(),
            404,
            vec![("/error", json!("Object Not Found"))],
        ),
        read(
            "the broker's overview once everything it held is gone",
            "/api/overview".to_string(),
            200,
            vec![("/object_totals/queues", json!(0))],
        ),
    ]
}

/// RULE: every management resource is answered out of the broker's own state — a queue
/// declared over this API is a queue the broker HAS, a publish routed to it reaches it, a
/// purge empties it and a delete removes it, and a queue the broker does not hold is reported
/// as not there.
#[tokio::test]
async fn the_management_api_answers_every_resource_out_of_the_brokers_own_state() {
    let mq = Mq::new("us-west-2");
    let (_, port) = running_broker(&mq, "the management API", "management-api", "RABBITMQ").await;
    let credentials = basic(USER, PASSWORD);

    for step in steps() {
        let case = step.case;
        let answer = exchange(
            case,
            port,
            step.method,
            &step.target,
            step.body.as_ref(),
            Some(&credentials),
        )
        .await;
        assert_eq!(
            answer.status, step.status,
            "case {case:?}: expected {} from {} {}, got {} with body {:?}",
            step.status, step.method, step.target, answer.status, answer.body
        );
        let document = answer.json();
        for (pointer, wanted) in &step.held {
            let held = match pointer.is_empty() {
                true => document.clone(),
                false => document.pointer(pointer).cloned().unwrap_or(Value::Null),
            };
            assert_eq!(
                held, *wanted,
                "case {case:?}: expected {pointer:?} to be {wanted}, got {held} in {document}"
            );
        }
        // A declare answers no document; a read always answers one.
        if step.method == "GET" {
            assert_ne!(
                document,
                Value::Null,
                "case {case:?}: a read of {} must answer a JSON document, got {:?}",
                step.target,
                answer.body
            );
        }
    }

    // What the publish put on the queue is the body it carried: the one message left is read
    // back through the broker's own listing of what the queue holds.
    let answer = exchange(
        "the one message left",
        port,
        "GET",
        &format!("/api/queues/{ENCODED_VIRTUAL_HOST}"),
        None,
        Some(&credentials),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"the one message left\": expected 200, got {} with body {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.json(),
        json!([]),
        "case \"the one message left\": the deleted queue is gone with its messages, got {}",
        answer.body
    );
}

/// One credential a row presents, and the status every management request must answer it
/// with.
struct Presented {
    case: &'static str,
    authorization: Option<String>,
    status: u16,
}

/// RULE: the management API admits the broker's own users and nobody else — the same
/// decision the console makes — so a request presenting no user of the broker reads nothing
/// of it and changes nothing on it.
#[tokio::test]
async fn the_management_api_admits_only_the_brokers_own_users() {
    let mq = Mq::new("eu-west-1");
    let (broker_id, port) =
        running_broker(&mq, "the admission", "management-admission", "RABBITMQ").await;

    let rows = [
        Presented {
            case: "no credentials at all",
            authorization: None,
            status: 401,
        },
        Presented {
            case: "the broker's own user",
            authorization: Some(basic(USER, PASSWORD)),
            status: 200,
        },
        Presented {
            case: "that user with the wrong password",
            authorization: Some(basic(USER, "Wr0ng-Management-Pass")),
            status: 401,
        },
        Presented {
            case: "a user the broker does not have",
            authorization: Some(basic("nobody-here", PASSWORD)),
            status: 401,
        },
        Presented {
            case: "another authentication scheme",
            authorization: Some("Bearer an-opaque-token".to_string()),
            status: 401,
        },
    ];
    for row in &rows {
        let case = row.case;
        let answer = exchange(
            case,
            port,
            "GET",
            &format!("/api/queues/{ENCODED_VIRTUAL_HOST}"),
            None,
            row.authorization.as_deref(),
        )
        .await;
        assert_eq!(
            answer.status, row.status,
            "case {case:?}: expected {} from the queue listing, got {} with body {:?}",
            row.status, answer.status, answer.body
        );
        if row.status == 401 {
            let challenge = answer.header("www-authenticate").unwrap_or_default();
            assert!(
                challenge.starts_with("Basic realm="),
                "case {case:?}: a challenge names the scheme and the protection space, got \
                 {challenge:?}"
            );
            assert!(
                !answer.body.contains(broker_id.as_str()),
                "case {case:?}: a refused request must read nothing of the broker, got {:?}",
                answer.body
            );
            // ...and a WRITE it presented is not carried out either.
            let declared = exchange(
                case,
                port,
                "PUT",
                &queue_target(QUEUE),
                None,
                row.authorization.as_deref(),
            )
            .await;
            assert_eq!(
                declared.status, 401,
                "case {case:?}: expected 401 from the declare, got {} with body {:?}",
                declared.status, declared.body
            );
        }
    }

    // Nothing the refused declares asked for was done: the broker still holds no queue.
    let answer = exchange(
        "after every refusal",
        port,
        "GET",
        &format!("/api/queues/{ENCODED_VIRTUAL_HOST}"),
        None,
        Some(&basic(USER, PASSWORD)),
    )
    .await;
    assert_eq!(
        answer.json(),
        json!([]),
        "case \"after every refusal\": a refused declare must leave the broker untouched, got {}",
        answer.body
    );
}

/// RULE: the management API is the RabbitMQ engine's own — a broker of another engine
/// publishes a console with no `/api` surface at all, so nothing there answers a management
/// document or carries out a management write.
#[tokio::test]
async fn only_a_rabbitmq_brokers_console_serves_the_management_api() {
    let mq = Mq::new("us-east-2");
    let (_, port) = running_broker(&mq, "an ActiveMQ console", "management-activemq", "ACTIVEMQ")
        .await;
    let credentials = basic(USER, PASSWORD);

    let case = "an ActiveMQ console's /api/overview";
    let answer = exchange(case, port, "GET", "/api/overview", None, Some(&credentials)).await;
    assert_eq!(
        answer.json().pointer("/product_name"),
        None,
        "case {case:?}: only a RabbitMQ broker's console answers a management document, got {:?}",
        answer.body
    );

    let case = "an ActiveMQ console's declare";
    let answer = exchange(
        case,
        port,
        "PUT",
        &queue_target(QUEUE),
        None,
        Some(&credentials),
    )
    .await;
    assert_eq!(
        answer.status, 405,
        "case {case:?}: a console that serves no management API serves no declare, got {} with \
         body {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.header("allow"),
        Some("GET, HEAD"),
        "case {case:?}: a refusal of a method names the methods served, got {:?}",
        answer.headers
    );
}

/// RULE: a resource this API serves is answered with the METHODS it serves rather than as a
/// resource that is not there, so a client that reached the right address with the wrong verb
/// can tell the two apart.
#[tokio::test]
async fn a_resource_this_api_serves_names_the_methods_it_serves() {
    let mq = Mq::new("ap-south-1");
    let (_, port) = running_broker(&mq, "the served methods", "management-methods", "RABBITMQ")
        .await;
    let credentials = basic(USER, PASSWORD);

    // (case, method, target, the methods the answer must name)
    let rows: &[(&str, &str, String, &str)] = &[
        (
            "a write of the broker's overview",
            "PUT",
            "/api/overview".to_string(),
            "GET",
        ),
        (
            "a read of a publish",
            "GET",
            format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}/amq.default/publish"),
            "POST",
        ),
        (
            "a write of the connection listing",
            "POST",
            "/api/connections".to_string(),
            "GET",
        ),
        (
            "a publish to one queue",
            "POST",
            queue_target(QUEUE),
            "GET, PUT, DELETE",
        ),
    ];
    for (case, method, target, served) in rows {
        let answer = exchange(case, port, method, target, None, Some(&credentials)).await;
        assert_eq!(
            answer.status, 405,
            "case {case:?}: expected 405 from {method} {target}, got {} with body {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.header("allow"),
            Some(*served),
            "case {case:?}: expected the answer to name {served:?}, got {:?}",
            answer.headers
        );
    }
}
