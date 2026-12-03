// SPDX-License-Identifier: CC0-1.0

//! WHERE the V2 logging delivery happens relative to the session it is about: beside it, never
//! inside it.
//!
//! The rule this suite pins, one level above the recorded case:
//!
//! > An account that has configured V2 logging (`SetV2LoggingOptions`) holds the service-owned
//! > CloudWatch Logs group `AWSIotLogsV2` from that moment — before any session has made an event
//! > to log — unless the options disable every log, which turns nothing on. And a log entry is a
//! > record of a packet the message broker has ALREADY served, so the broker answers every packet
//! > of a session on its own account: the CONNACK of the CONNECT, the SUBACK of each SUBSCRIBE,
//! > the PUBACK of each publication and the message written back to a subscriber all arrive
//! > whatever the entries that session owes, however many of them there are — and each of those
//! > events then reaches the group as one entry naming the client id, the event type and the
//! > topic it is about, in the order the events happened in.
//!
//! Only a cross-service suite can pin it: the logging options and the broker belong to the IoT
//! control plane, and whether a group exists and holds an entry at all is Amazon CloudWatch Logs'.
//! Every assertion reads the outcome back through CloudWatch Logs' own readers
//! (`DescribeLogGroups`, `FilterLogEvents`), and every session is a REAL MQTT 3.1.1 connection to
//! the address the control plane published, spoken with the codec the broker itself reads the
//! protocol with — so a session whose packets the broker stopped answering while it wrote a log
//! record cannot pass here.
//!
//! The rows differ along what the rule generalises over: whether the configured options turn
//! logging on at all (two levels that log, and the switch that disables every log), the event each
//! entry is about (the connect, the filter subscribed, the publication taken, the message written
//! back, the close), and HOW MANY events one session owes — one packet exchange at a time, and a
//! burst of publications whose entries are all owed at once, which is the dimension a delivery
//! made inside the session would show up in.
//!
//! Every wait is on a CONDITION (a packet the broker wrote, an entry the group holds), looked for
//! again until a generous deadline passes; nothing here asserts how fast the host runs.

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::{Bytes, BytesMut};
use serde_json::{json, Value};
// The MQTT codec the broker itself reads and writes the protocol with, reached through the
// service whose operations report on the sessions it holds: the suite speaks the wire a client
// library speaks rather than laying packets out by hand.
use service_com_amazonaws_iotdataplane_iotmoonrakerservice::state::iot_mqtt_broker::mqttbytes::{
    self, v4, QoS,
};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The Region every call below is signed for; the account's logging options are account-wide, so
/// no assertion depends on it.
const REGION: &str = "ap-southeast-2";

/// The address this emulator's API is served at. The broker's own socket is a DIFFERENT address —
/// one port serves one wire — and which one that is, is the core's to choose, so the device reads
/// it back rather than naming it.
const SERVED_AT: &str = "https://127.0.0.1:39437";

/// The service-owned CloudWatch Logs group AWS IoT delivers V2 log entries into.
const V2_LOG_GROUP: &str = "AWSIotLogsV2";

/// How long a leg waits for a CONDITION, and how long between two looks. Generous: what is
/// asserted is that the condition holds at all, never how fast the host runs.
const DEADLINE: Duration = Duration::from_secs(60);
/// See [`DEADLINE`].
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The `eventType` of each broker event an entry is about, as AWS IoT names them.
const CONNECT_EVENT: &str = "Connect";
/// See [`CONNECT_EVENT`].
const DISCONNECT_EVENT: &str = "Disconnect";
/// See [`CONNECT_EVENT`].
const SUBSCRIBE_EVENT: &str = "Subscribe";
/// See [`CONNECT_EVENT`].
const PUBLISH_IN_EVENT: &str = "Publish-In";
/// See [`CONNECT_EVENT`].
const PUBLISH_OUT_EVENT: &str = "Publish-Out";

/// How many publications the BURST session makes: more than one packet exchange, so the entries
/// it owes pile up while the broker is still answering its packets, and small enough that the
/// suite stays fast.
const BURST_PUBLICATIONS: usize = 8;

/// What one call answered.
struct Reply {
    status: u16,
    body: Bytes,
}

impl Reply {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// The services this rule spans, over ONE shared engine: the IoT control plane that holds the
/// logging options and publishes the broker's address, and the CloudWatch Logs the entries are
/// delivered into.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signature verification is the front door's concern: the credential scope is what routes
        // a request in this harness.
        router.set_request_authentication(false);
        router.set_url_base(
            EndpointUrl::parse(SERVED_AT).expect("the served base is a usable endpoint"),
        );
        router.register_service(
            service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_iot_awsiotservice::EmulatedService::new(engine),
        );
        Self { router }
    }

    /// Dispatch one request as it arrives on the wire, routed by the signing name its credential
    /// scope carries.
    async fn dispatch(
        &self,
        method: &str,
        path: &str,
        signing_name: &str,
        headers: &[(&str, &str)],
        body: Bytes,
    ) -> Reply {
        let host = format!("{signing_name}.{REGION}.amazonaws.com");
        let mut builder = http::Request::builder()
            .method(method)
            .uri(format!("{SERVED_AT}{path}"))
            .header("host", host)
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
                     SignedHeaders=host, Signature=0123456789abcdef"
                ),
            );
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let response = self
            .router
            .dispatch(builder.body(body).expect("the request is well formed"))
            .await;
        let (parts, body) = response.into_parts();
        Reply {
            status: parts.status.as_u16(),
            body,
        }
    }

    /// `POST /v2LoggingOptions`: the call that configures V2 logging.
    async fn set_v2_logging_options(&self, case: &str, options: &Value) {
        let reply = self
            .dispatch(
                "POST",
                "/v2LoggingOptions",
                "iot",
                &[],
                Bytes::from(options.to_string()),
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "case {case:?}: SetV2LoggingOptions({options}) must answer 200, got {} with {}",
            reply.status,
            reply.text()
        );
    }

    /// `GET /endpoint?endpointType=iot:Data-ATS`: the address a device opens its MQTT connection
    /// to, which this call creates.
    async fn data_endpoint(&self) -> String {
        let reply = self
            .dispatch(
                "GET",
                "/endpoint?endpointType=iot%3AData-ATS",
                "iot",
                &[],
                Bytes::new(),
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "setup: DescribeEndpoint must answer 200, got {} with {}",
            reply.status,
            reply.text()
        );
        reply
            .json()
            .get("endpointAddress")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("setup: no endpointAddress in {}", reply.text()))
            .to_string()
    }

    /// One Amazon CloudWatch Logs call over its own `awsJson1_1` wire.
    async fn logs(&self, operation: &str, body: &Value) -> Reply {
        self.dispatch(
            "POST",
            "/",
            "logs",
            &[
                ("content-type", "application/x-amz-json-1.1"),
                ("x-amz-target", &format!("Logs_20140328.{operation}")),
            ],
            Bytes::from(body.to_string()),
        )
        .await
    }

    /// The names of the log groups CloudWatch Logs holds under the prefix `AWSIotLogsV2`, as
    /// `DescribeLogGroups` reports them — which is how a client asks whether the group IoT
    /// publishes is there at all.
    async fn log_groups(&self) -> Vec<String> {
        let reply = self
            .logs(
                "DescribeLogGroups",
                &json!({ "logGroupNamePrefix": V2_LOG_GROUP }),
            )
            .await;
        assert_eq!(
            reply.status,
            200,
            "DescribeLogGroups must answer 200, got {} with {}",
            reply.status,
            reply.text()
        );
        reply
            .json()
            .get("logGroups")
            .and_then(Value::as_array)
            .map(|groups| {
                groups
                    .iter()
                    .filter_map(|group| group.get("logGroupName").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Every entry the V2 logging group holds, as the JSON document each event's message is — and
    /// an empty list for a group CloudWatch Logs does not hold at all, which is what "nothing has
    /// been delivered" looks like to a client.
    async fn delivered_entries(&self) -> Vec<Value> {
        let reply = self
            .logs("FilterLogEvents", &json!({ "logGroupName": V2_LOG_GROUP }))
            .await;
        if reply.status != 200 {
            return Vec::new();
        }
        reply
            .json()
            .get("events")
            .and_then(Value::as_array)
            .map(|events| {
                events
                    .iter()
                    .filter_map(|event| event.get("message").and_then(Value::as_str))
                    .map(|message| serde_json::from_str(message).unwrap_or(Value::Null))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The entries the group holds about the session of `client_id`.
    async fn entries_of(&self, client_id: &str) -> Vec<Value> {
        self.delivered_entries()
            .await
            .into_iter()
            .filter(|entry| entry.get("clientId").and_then(Value::as_str) == Some(client_id))
            .collect()
    }

    /// Wait until the group holds an entry about `client_id` whose `eventType` is `event_type` and
    /// whose `topicName` is `topic`, answering with it — the condition a delivery brings about,
    /// looked for again until [`DEADLINE`] passes.
    async fn await_entry(
        &self,
        case: &str,
        client_id: &str,
        event_type: &str,
        topic: Option<&str>,
    ) -> Value {
        let deadline = SystemTime::now() + DEADLINE;
        let mut seen = Vec::new();
        while SystemTime::now() < deadline {
            seen = self.entries_of(client_id).await;
            if let Some(entry) = seen.iter().find(|entry| {
                entry.get("eventType").and_then(Value::as_str) == Some(event_type)
                    && entry.get("topicName").and_then(Value::as_str) == topic
            }) {
                return entry.clone();
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
        panic!(
            "case {case:?}: no {event_type} entry about {topic:?} for {client_id} was ever \
             delivered to {V2_LOG_GROUP}; the group holds {seen:?}"
        );
    }
}

/// The account's options as `SetV2LoggingOptions` takes them: the logging role, the default level
/// and whether all logs are disabled.
fn options(level: &str, disable_all_logs: bool) -> Value {
    json!({
        "roleArn": format!(
            "arn:aws:iam::{account}:role/iot-v2-logging",
            account = engine::emulator_account_id()
        ),
        "defaultLogLevel": level,
        "disableAllLogs": disable_all_logs,
    })
}

/// A DEVICE: a real connection to the published address, speaking MQTT 3.1.1 on it with the codec
/// the broker itself reads and writes the protocol with.
struct Device {
    client_id: String,
    socket: TcpStream,
    buffer: BytesMut,
    /// The packet identifier the next packet of this device carries: non-zero and distinct across
    /// the exchanges in flight, which is all one has to be.
    next_packet_id: u16,
}

impl Device {
    /// Dial the published address and send the CONNECT, answering with the connected device.
    async fn connect(address: &str, client_id: &str) -> Self {
        let port = loopback_port(address);
        let dialling = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
        let socket = tokio::time::timeout(DEADLINE, dialling)
            .await
            .unwrap_or_else(|_| panic!("dialling the published address {address} timed out"))
            .unwrap_or_else(|error| {
                panic!("the published address {address} must accept a connection: {error}")
            });
        let mut device = Self {
            client_id: client_id.to_string(),
            socket,
            buffer: BytesMut::new(),
            next_packet_id: 1,
        };
        let mut connect = v4::Connect::new(client_id.to_string());
        connect.clean_session = true;
        connect.keep_alive = 60;
        device.write(|buffer| connect.write(buffer)).await;
        let answered = device.expect_packet().await;
        let v4::Packet::ConnAck(connack) = answered else {
            panic!("device {client_id}: expected a CONNACK, got {answered:?}");
        };
        assert_eq!(
            connack.code,
            v4::ConnectReturnCode::Success,
            "device {client_id}: the broker must accept the CONNECT, got {:?}",
            connack.code
        );
        device
    }

    /// The next packet identifier this device uses.
    fn packet_id(&mut self) -> u16 {
        let packet_id = self.next_packet_id;
        self.next_packet_id = self.next_packet_id.checked_add(1).unwrap_or(1);
        packet_id
    }

    /// Subscribe to `filter` at QoS 1 and read the SUBACK that grants it.
    async fn subscribe(&mut self, filter: &str) {
        let packet_id = self.packet_id();
        let mut subscribe = v4::Subscribe::new(filter, QoS::AtLeastOnce);
        subscribe.pkid = packet_id;
        self.write(|buffer| subscribe.write(buffer)).await;
        let answered = self.expect_packet().await;
        assert!(
            matches!(answered, v4::Packet::SubAck(_)),
            "device {}: expected a SUBACK, got {answered:?}",
            self.client_id
        );
    }

    /// Publish `payload` on `topic` at QoS 1, reading both answers the broker owes this session:
    /// the PUBACK of the publication, and the delivery of it back to this device, which subscribes
    /// to a filter covering the topic. They arrive in either order, and reading both is what makes
    /// the exchange complete before a case looks at the group.
    async fn publish(&mut self, topic: &str, payload: &str) {
        let packet_id = self.packet_id();
        let mut publish = v4::Publish::new(topic, QoS::AtLeastOnce, payload.as_bytes().to_vec());
        publish.pkid = packet_id;
        self.write(|buffer| publish.write(buffer)).await;
        for _ in 0..2 {
            let answered = self.expect_packet().await;
            assert!(
                matches!(answered, v4::Packet::PubAck(_) | v4::Packet::Publish(_)),
                "device {}: expected the PUBACK and the delivery of {topic}, got {answered:?}",
                self.client_id
            );
        }
    }

    /// Send the client's own DISCONNECT and close the socket behind it.
    async fn disconnect(&mut self) {
        self.write(|buffer| v4::Disconnect.write(buffer)).await;
        let _ = self.socket.shutdown().await;
    }

    /// Write one packet, rendered by the codec.
    async fn write<Render>(&mut self, render: Render)
    where
        Render: FnOnce(&mut BytesMut) -> Result<usize, mqttbytes::Error>,
    {
        let mut rendered = BytesMut::new();
        render(&mut rendered).unwrap_or_else(|error| {
            panic!("device {}: the packet renders: {error}", self.client_id)
        });
        self.socket
            .write_all(&rendered)
            .await
            .unwrap_or_else(|error| {
                panic!("device {}: the session takes it: {error}", self.client_id)
            });
    }

    /// Read one packet the broker wrote, waiting for it until [`DEADLINE`].
    async fn expect_packet(&mut self) -> v4::Packet {
        let client_id = self.client_id.clone();
        let read = tokio::time::timeout(DEADLINE, async {
            loop {
                match v4::read(&mut self.buffer, 256 * 1024) {
                    Ok(packet) => return Some(packet),
                    Err(mqttbytes::Error::InsufficientBytes(_)) => {}
                    Err(error) => panic!("device {client_id}: the broker wrote no packet: {error}"),
                }
                let mut chunk = [0u8; 4096];
                match self.socket.read(&mut chunk).await {
                    Ok(0) => return None,
                    Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
                    Err(error) => panic!("device {client_id}: reading the session failed: {error}"),
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("device {client_id}: the broker wrote nothing in time"));
        read.unwrap_or_else(|| panic!("device {client_id}: the broker closed the connection"))
    }
}

/// The port a published address names, checked to be on the LOOPBACK interface this emulator's
/// listeners are bound on.
fn loopback_port(address: &str) -> u16 {
    let (host, port) = address
        .rsplit_once(':')
        .unwrap_or_else(|| panic!("the published address {address:?} names no port"));
    assert_eq!(
        host,
        Ipv4Addr::LOCALHOST.to_string(),
        "expected the published address on the loopback interface, got {address:?}"
    );
    port.parse()
        .unwrap_or_else(|error| panic!("{address:?} names no port: {error}"))
}

/// One row of the group table: the options an account configures, and whether CloudWatch Logs then
/// holds the group IoT publishes its entries into.
struct GroupRow {
    case: &'static str,
    level: &'static str,
    disable_all_logs: bool,
    holds_the_group: bool,
}

/// RULE: configuring V2 logging is what brings the service-owned group into existence, so an
/// account that has turned logging on holds `AWSIotLogsV2` before any session has made an event to
/// log — and one whose options disable every log has turned nothing on and holds no such group.
#[tokio::test]
async fn the_group_iot_publishes_is_there_as_soon_as_logging_is_configured() {
    // The rows span what the options say about logging being on: a level that carries a session's
    // whole flow, one that carries its refusals alone, and the switch that disables every log
    // whatever the level says.
    let rows: &[GroupRow] = &[
        GroupRow {
            case: "defaultLogLevel=DEBUG, disableAllLogs=false",
            level: "DEBUG",
            disable_all_logs: false,
            holds_the_group: true,
        },
        GroupRow {
            case: "defaultLogLevel=ERROR, disableAllLogs=false",
            level: "ERROR",
            disable_all_logs: false,
            holds_the_group: true,
        },
        GroupRow {
            case: "defaultLogLevel=DEBUG, disableAllLogs=true",
            level: "DEBUG",
            disable_all_logs: true,
            holds_the_group: false,
        },
    ];
    for row in rows {
        // An emulator of its own per row: what is asserted is what THIS configuration brought
        // about, not what an earlier one left behind.
        let emulator = Emulator::new();
        let before = emulator.log_groups().await;
        assert!(
            before.is_empty(),
            "case {:?}: expected no {V2_LOG_GROUP} before the account configured logging, got \
             {before:?}",
            row.case
        );
        emulator
            .set_v2_logging_options(row.case, &options(row.level, row.disable_all_logs))
            .await;
        let held = emulator.log_groups().await;
        assert_eq!(
            held.contains(&V2_LOG_GROUP.to_string()),
            row.holds_the_group,
            "case {:?}: expected CloudWatch Logs to hold {V2_LOG_GROUP} {}, got {held:?}",
            row.case,
            row.holds_the_group
        );
        // ... and nothing is in it: the group is there because logging was turned on, not because
        // anything has been logged.
        let delivered = emulator.delivered_entries().await;
        assert!(
            delivered.is_empty(),
            "case {:?}: expected no entry before any session, got {delivered:?}",
            row.case
        );
    }
}

/// One row of the event table: the event an entry is about, and the topic it must name.
type EventRow = (&'static str, Option<&'static str>);

/// RULE: the broker answers every packet of a session itself — the CONNACK, the SUBACK, the PUBACK
/// and the message written back to the subscriber all arrive — and each event of that session is
/// then delivered into the service-owned group as one entry naming the client id, the event type
/// and the topic the event is about.
#[tokio::test]
async fn a_sessions_packets_are_answered_and_each_of_its_events_is_delivered() {
    let emulator = Emulator::new();
    let case = "a session that connects, subscribes, publishes once and hangs up";
    emulator
        .set_v2_logging_options(case, &options("DEBUG", false))
        .await;
    let address = emulator.data_endpoint().await;

    // The whole session, every packet of which the device reads the broker's own answer to.
    let client_id = "beside-the-session-device";
    let topic = "v2logging/beside/sensor-1/telemetry";
    let mut device = Device::connect(&address, client_id).await;
    device.subscribe(topic).await;
    device.publish(topic, "{\"temperature\":21}").await;
    device.disconnect().await;

    // The rows span the five events one session of this broker serves, and what each names.
    let rows: &[EventRow] = &[
        (CONNECT_EVENT, None),
        (SUBSCRIBE_EVENT, Some(topic)),
        (PUBLISH_IN_EVENT, Some(topic)),
        (PUBLISH_OUT_EVENT, Some(topic)),
        (DISCONNECT_EVENT, None),
    ];
    for &(event_type, topic_name) in rows {
        let entry = emulator
            .await_entry(case, client_id, event_type, topic_name)
            .await;
        assert_eq!(
            (
                entry.get("clientId").and_then(Value::as_str),
                entry.get("eventType").and_then(Value::as_str),
                entry.get("topicName").and_then(Value::as_str),
                entry.get("protocol").and_then(Value::as_str),
            ),
            (Some(client_id), Some(event_type), topic_name, Some("MQTT")),
            "case {case:?} / {event_type}: expected the entry of this session's own event, got \
             {entry}"
        );
    }
}

/// RULE: the same holds however many entries a session owes at once — a device that publishes a
/// burst is answered for every publication, and every one of those publications reaches the group
/// as its own entry naming its own topic.
#[tokio::test]
async fn a_burst_of_publications_is_answered_and_every_one_is_delivered() {
    let emulator = Emulator::new();
    let case = "a session that publishes a burst";
    emulator
        .set_v2_logging_options(case, &options("DEBUG", false))
        .await;
    let address = emulator.data_endpoint().await;

    let client_id = "beside-the-session-burst";
    let mut device = Device::connect(&address, client_id).await;
    device.subscribe("v2logging/burst/#").await;
    // Each publication is its own topic, so each entry is told from the others by the topic it
    // names rather than by counting.
    let topics: Vec<String> = (0..BURST_PUBLICATIONS)
        .map(|index| format!("v2logging/burst/sensor-{index}/telemetry"))
        .collect();
    for topic in &topics {
        device.publish(topic, "{\"temperature\":21}").await;
    }
    device.disconnect().await;

    for topic in &topics {
        let entry = emulator
            .await_entry(case, client_id, PUBLISH_IN_EVENT, Some(topic))
            .await;
        assert_eq!(
            entry.get("topicName").and_then(Value::as_str),
            Some(topic.as_str()),
            "case {case:?}: expected an entry naming {topic}, got {entry}"
        );
    }
    // ... and the session's own connect is in the group too, so the burst did not displace the
    // entries the rest of the session owed.
    emulator
        .await_entry(case, client_id, CONNECT_EVENT, None)
        .await;
}
