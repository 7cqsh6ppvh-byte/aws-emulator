// SPDX-License-Identifier: CC0-1.0

//! What an event source mapping on an Amazon MQ for RABBITMQ broker consumes once the queue
//! it names is DECLARED — over the broker's own management HTTP API, at the address Amazon MQ
//! published for that broker's console.
//!
//! The RULE asserted here, in one sentence: a mapping that reports `Enabled` on a broker
//! consumes the one queue its `Queues` names on that broker whenever that queue exists —
//! "Lambda reads items from the event source and invokes the function" — so while the queue
//! has never been declared the mapping delivers nothing and records that it could not reach
//! its source as its `LastProcessingResult`, and the moment the queue IS declared the same
//! mapping consumes it and hands what is published there to its function.
//!
//! What makes that one rule rather than two is the STORE: the queues the broker's management
//! API declares and publishes to are the queues its AMQP clients and this mapping's poller
//! read, so a queue declared over that API is a queue the mapping sees. This suite is the only
//! place that can ask it — Amazon MQ owns the broker and its management API, AWS Lambda owns
//! the poller, and CloudWatch Logs holds what the handler wrote — and it asks it end to end:
//! the declare and the publish are HTTP requests written on the socket the control plane
//! published for the console, and the evidence of delivery is the line the function's own run
//! left in its log group.
//!
//! `mq_event_source_delivery` asserts what a mapping consumes of a queue that already exists,
//! with the messages published over the broker's `amqps://` endpoint; this one is the other
//! half: the queue that does NOT exist when the mapping is made, declared and fed over the
//! broker's management API afterwards.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_lambda_awsgirapiservice::state::LAST_PROCESSING_RESULT_BROKER_CONNECT_FAILED;
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::Instant;

use crate::event_source_mappings::{
    await_mapping_state, create_mapping, create_request, create_running_function, get_mapping,
    mq_call, LOOK_AGAIN, STATE_ENABLED,
};
use crate::mq_event_source_delivery::AcceptTheEmulatorsCertificate;
use crate::sqs_event_source_log_delivery::{emulator, logged_lines};

/// The broker this suite creates, and the user its management requests sign in as.
const BROKER: &str = "rmq-management-broker";
const USER: &str = "mq-management-user";
/// See [`USER`].
const PASSWORD: &str = "Str0ng-Management-Pass";

/// The function the mapping invokes, and the log group its runs write to.
const FUNCTION: &str = "rmq-management-consumer";

/// The queue the mapping names, which nothing declares until the mapping has recorded that it
/// could not reach it.
const QUEUE: &str = "rmq-management-orders";

/// The one virtual host a broker of this emulator holds, and its spelling as ONE path
/// segment: `/` is the separator, so a client addresses it percent-encoded.
const VIRTUAL_HOST: &str = "/";
const ENCODED_VIRTUAL_HOST: &str = "%2F";

/// The body published to the declared queue, which the handler writes into its log.
const MARKER: &str = "declared-after-the-mapping";

/// The address the core binds its listeners on by default, which is the address a broker of
/// this emulator publishes and the only one this suite dials.
const LOOPBACK: &str = "127.0.0.1";

/// The `BrokerState` Amazon MQ reports a broker in once it has come up.
const BROKER_RUNNING: &str = "RUNNING";

/// How long this suite waits for work no caller controls — the broker coming up, the function
/// going `Active`, the mapping settling, a pass of its poller, the handler's run and the write
/// of its log. Generous: it fails only when the work did not happen at all, so a loaded host
/// cannot decide the outcome, and nothing here is asserted about elapsed time.
const BUDGET: Duration = Duration::from_secs(120);

/// The `Timeout` the function runs inside, in seconds.
const FUNCTION_TIMEOUT: i64 = 10;

/// The handler the function runs: it writes one line per record it was handed, naming the
/// queue key the batch arrived under and the message's own body — so a line in the log group is
/// evidence that this mapping delivered that message.
fn logging_handler() -> String {
    r#"
import base64


def lambda_handler(event, context):
    if event["eventSource"] != "aws:rmq":
        raise ValueError("eventSource is " + repr(event.get("eventSource")))
    delivered = 0
    for key, records in event["rmqMessagesByQueue"].items():
        for record in records:
            body = base64.b64decode(record["data"]).decode()
            print("Queue: " + key + " Message: " + body)
            delivered += 1
    if delivered == 0:
        raise ValueError("a batch was handed over holding no record")
    return {"delivered": delivered}
"#
    .to_string()
}

/// The line the handler writes for the message published to the declared queue: the key a
/// RabbitMQ batch arrives under is the queue and the broker's virtual host.
fn expected_line() -> String {
    format!("Queue: {QUEUE}::{VIRTUAL_HOST} Message: {MARKER}")
}

/// Create the broker, wait until Amazon MQ reports it RUNNING, and answer its ARN and the
/// `host:port` of the console URL it published.
async fn running_broker(router: &MultiServiceRouter, case: &str) -> (String, String, u16) {
    let created = mq_call(
        router,
        "POST",
        "/v1/brokers",
        Some(&json!({
            "brokerName": BROKER,
            "engineType": "RABBITMQ",
            "engineVersion": "3.13",
            "deploymentMode": "SINGLE_INSTANCE",
            "hostInstanceType": "mq.m5.large",
            "publiclyAccessible": false,
            "users": [{ "username": USER, "password": PASSWORD }],
        })),
    )
    .await;
    assert_eq!(
        created.status,
        200,
        "case {case:?}: expected CreateBroker to answer 200, got {} {}",
        created.status,
        created.text()
    );
    let broker_arn = created.string("brokerArn").unwrap_or_default();
    let broker_id = created.string("brokerId").unwrap_or_default();
    assert!(
        !broker_arn.is_empty() && !broker_id.is_empty(),
        "case {case:?}: CreateBroker must answer the broker it minted, got {}",
        created.text()
    );

    // The move to RUNNING is owed on the broker's own clock: waited for as a CONDITION.
    let deadline = Instant::now() + BUDGET;
    let uri = format!("/v1/brokers/{broker_id}");
    loop {
        let read = mq_call(router, "GET", &uri, None).await;
        let described = read.json();
        if described.pointer("/brokerState").and_then(Value::as_str) == Some(BROKER_RUNNING) {
            let console = described
                .pointer("/brokerInstances/0/consoleURL")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let (host, port) = authority_of(case, &console);
            assert_eq!(
                host, LOOPBACK,
                "case {case:?}: the published console must be an address this emulator answers \
                 on, got {console:?}"
            );
            return (broker_arn, console, port);
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the broker never reported {BROKER_RUNNING}: {}",
            read.text()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The host and port a published `https://host:port` URL names.
fn authority_of(case: &str, url: &str) -> (String, u16) {
    let authority = url
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case:?}: expected an https URL, got {url:?}"));
    let (host, port) = authority
        .split_once(':')
        .unwrap_or_else(|| panic!("case {case:?}: expected a host and a port, got {url:?}"));
    (
        host.to_string(),
        port.trim_end_matches('/')
            .parse::<u16>()
            .unwrap_or_else(|_| panic!("case {case:?}: expected a port, got {url:?}")),
    )
}

/// One answer read off the console socket: the status and the body as text.
struct Answered {
    status: u16,
    body: String,
}

impl Answered {
    /// The body as the JSON document it states, and `Null` for a body that is not JSON.
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

/// Write one HTTP/1.1 request on the broker's own console socket and read the whole answer,
/// signed in as the broker's user.
///
/// Written over a raw TLS connection because what is under test is that the ADDRESS the
/// control plane published answers these requests: the bytes written are the bytes a
/// management client writes.
async fn management(
    case: &str,
    port: u16,
    method: &str,
    target: &str,
    body: Option<&Value>,
) -> Answered {
    // The target is this machine's loopback address, named as the literal `running_broker`
    // pinned the published host to before anything is dialled.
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
            panic!("case {case:?}: the console must complete its TLS handshake, got {error}")
        });
    let payload = body.map(Value::to_string).unwrap_or_default();
    let credentials = ::aws_smithy_types::base64::encode(format!("{USER}:{PASSWORD}"));
    let request = format!(
        "{method} {target} HTTP/1.1\r\nHost: {LOOPBACK}:{port}\r\nAuthorization: Basic \
         {credentials}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: \
         close\r\n\r\n{payload}",
        payload.len()
    );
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
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("case {case:?}: expected an HTTP answer, got {text:?}"));
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("case {case:?}: expected a status code, got {head:?}"));
    Answered {
        status,
        body: body.to_string(),
    }
}

/// Look at the mapping `uuid` names until its `LastProcessingResult` is `wanted`, answering
/// what was last read.
async fn result_until(router: &MultiServiceRouter, uuid: &str, wanted: &str) -> Option<String> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let reading = get_mapping(router, uuid).await;
        let reported = reading.string("LastProcessingResult");
        if reported.as_deref() == Some(wanted) || Instant::now() >= deadline {
            return reported;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Read the function's log group until it holds the line, answering every line last read.
async fn lines_until(router: &MultiServiceRouter, case: &str, group: &str, wanted: &str) -> Vec<String> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let lines = logged_lines(router, case, group).await;
        let held = lines.iter().any(|line| line.contains(wanted));
        if held || Instant::now() >= deadline {
            return lines;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: a mapping `Enabled` on a broker consumes the one queue its `Queues` names whenever
/// that queue exists — so while the queue was never declared it delivers nothing and records
/// that it could not reach its source, and once the queue is declared over the broker's own
/// management API the same mapping consumes it and hands what is published there to its
/// function.
#[tokio::test]
async fn a_queue_declared_over_the_management_api_is_consumed_by_the_waiting_mapping() {
    let case = "a queue declared after the mapping was made";
    let router = emulator();
    let (broker_arn, console, port) = running_broker(&router, case).await;

    create_running_function(
        &router,
        case,
        FUNCTION,
        &logging_handler(),
        FUNCTION_TIMEOUT,
        &json!({}),
    )
    .await;

    let created = create_mapping(
        &router,
        &create_request(
            FUNCTION,
            Some(&broker_arn),
            &json!({ "Queues": [QUEUE], "BatchSize": 1 }),
        ),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "case {case:?}: expected CreateEventSourceMapping to answer 202, got {} {}",
        created.status,
        created.text()
    );
    let uuid = created.string("UUID").unwrap_or_else(|| {
        panic!(
            "case {case:?}: CreateEventSourceMapping must answer a UUID, got {}",
            created.text()
        )
    });
    await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;

    // ---- While the queue has never been declared: the mapping records that it could not
    // reach its source, and the broker reports no such queue. ----
    let reported = result_until(
        &router,
        &uuid,
        LAST_PROCESSING_RESULT_BROKER_CONNECT_FAILED,
    )
    .await;
    assert_eq!(
        reported.as_deref(),
        Some(LAST_PROCESSING_RESULT_BROKER_CONNECT_FAILED),
        "case {case:?}: a mapping whose queue the broker does not hold must report that it \
         could not reach its source, got {reported:?}"
    );

    let listed = management(
        case,
        port,
        "GET",
        &format!("/api/queues/{ENCODED_VIRTUAL_HOST}"),
        None,
    )
    .await;
    assert_eq!(
        (listed.status, listed.json()),
        (200, json!([])),
        "case {case:?}: {console} must report the queues the broker holds, which is none, got \
         {} {:?}",
        listed.status,
        listed.body
    );
    let absent = management(
        case,
        port,
        "GET",
        &format!("/api/queues/{ENCODED_VIRTUAL_HOST}/{QUEUE}"),
        None,
    )
    .await;
    assert_eq!(
        absent.status, 404,
        "case {case:?}: a queue the broker does not hold is not there, got {} {:?}",
        absent.status, absent.body
    );
    let connections = management(case, port, "GET", "/api/connections", None).await;
    assert_eq!(
        (connections.status, connections.json()),
        (200, json!([])),
        "case {case:?}: nothing is connected to the broker's wire, got {} {:?}",
        connections.status,
        connections.body
    );
    // Nothing was delivered while the queue did not exist: the function never ran, so it has
    // no log group at all.
    let group = format!("/aws/lambda/{FUNCTION}");
    let lines = logged_lines(&router, case, &group).await;
    assert!(
        lines.is_empty(),
        "case {case:?}: a mapping that reached no queue delivers nothing, got {lines:?}"
    );

    // ---- The queue is declared and fed over the broker's management API. ----
    let declared = management(
        case,
        port,
        "PUT",
        &format!("/api/queues/{ENCODED_VIRTUAL_HOST}/{QUEUE}"),
        Some(&json!({ "durable": true })),
    )
    .await;
    assert_eq!(
        declared.status, 201,
        "case {case:?}: declaring the queue must create it, got {} {:?}",
        declared.status, declared.body
    );
    let published = management(
        case,
        port,
        "POST",
        &format!("/api/exchanges/{ENCODED_VIRTUAL_HOST}/amq.default/publish"),
        Some(&json!({
            "routing_key": QUEUE,
            "payload": MARKER,
            "payload_encoding": "string",
            "properties": { "content_type": "text/plain" },
        })),
    )
    .await;
    assert_eq!(
        (published.status, published.json()),
        (200, json!({ "routed": true })),
        "case {case:?}: a publish under the declared queue's own name must reach it, got {} {:?}",
        published.status,
        published.body
    );

    // ---- The waiting mapping consumes it: the handler's own run says so. ----
    let wanted = expected_line();
    let lines = lines_until(&router, case, &group, &wanted).await;
    assert!(
        lines.iter().any(|line| line.contains(&wanted)),
        "case {case:?}: expected the function's log group to hold {wanted:?}, got {lines:?}"
    );

    // The mapping is the one it was: still polling, and no longer reporting that it cannot
    // reach its source.
    let settled = get_mapping(&router, &uuid).await;
    assert_eq!(
        settled.string("State").as_deref(),
        Some(STATE_ENABLED),
        "case {case:?}: the mapping keeps polling once its queue is there, got {}",
        settled.text()
    );
    assert_ne!(
        settled.string("LastProcessingResult").as_deref(),
        Some(LAST_PROCESSING_RESULT_BROKER_CONNECT_FAILED),
        "case {case:?}: the reading of a reachable source replaces the connect failure, got {}",
        settled.text()
    );

    // And the queue it drained is reported as empty by the same management API.
    let drained = management(
        case,
        port,
        "GET",
        &format!("/api/queues/{ENCODED_VIRTUAL_HOST}/{QUEUE}"),
        None,
    )
    .await;
    assert_eq!(
        drained.json().pointer("/messages"),
        Some(&json!(0)),
        "case {case:?}: the mapping took what it delivered out of the queue, got {:?}",
        drained.body
    );
}
