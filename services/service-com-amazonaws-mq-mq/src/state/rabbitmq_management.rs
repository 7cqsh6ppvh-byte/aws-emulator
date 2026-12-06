// SPDX-License-Identifier: CC0-1.0

//! The RabbitMQ MANAGEMENT HTTP API a RabbitMQ broker answers, on the same address its
//! web console is published at.
//!
//! RULE: a broker's management interface is served at the address its control plane
//! publishes for it, and every answer it gives is computed from that broker's own state.
//! For this engine the console IS the management interface — RabbitMQ's management plugin
//! serves the operator's pages and the `/api` resources on one socket — so
//! `BrokerInstance$consoleURL`, "The brokers web console URL", is also where `/api`
//! answers, and it answers out of the one store of exchanges, queues and messages the
//! broker holds ([`super::rabbitmq_plane::message_broker`]). That store is the same one
//! every AMQP client of the broker publishes to and consumes from, and the same one an
//! event source mapping onto the broker polls, so a queue declared over this API is a
//! queue those clients see, and a message published over it is a message they are handed.
//!
//! WHO may call it is the broker's own users, decided exactly as the console decides it
//! ([`super::broker_console::admitted`]) and read from the control plane's store on every
//! request: a request presenting no user of this broker is answered `401` and reads
//! nothing of it.
//!
//! WHAT is answered is the broker as the store holds it NOW and nothing composed from the
//! request: the queues it holds, the exchanges it was started with and those a client
//! declared, the bindings between them, and the connections open on its wire. A reading
//! reports what the broker knows — a count it does not keep is left out of the document
//! rather than filled in.
//!
//! The RESOURCES are addressed as that API addresses them: `/api/<collection>/<vhost>` and
//! `/api/<collection>/<vhost>/<name>`, with the virtual host percent-encoded (`%2F` for the
//! one virtual host a broker holds, [`VIRTUAL_HOST`]) and the default exchange addressed as
//! `amq.default` ([`DEFAULT_EXCHANGE_PATH_NAME`]), its own name being the empty one, which
//! is no path segment at all.

use std::time::{SystemTime, UNIX_EPOCH};

use ::amq_protocol::protocol::basic::AMQPProperties;
use ::amq_protocol::types::{AMQPValue, FieldArray, FieldTable, LongString, ShortString};
use ::serde_json::{json, Map, Number, Value};

use super::broker_console::{admitted, presented_credentials, Admission};
use super::rabbitmq_plane::message_broker::{
    BindingReport, BrokerError, ConnectionReport, ExchangeReport, MessageBroker, QueueDeclaration,
    QueueReport, DEFAULT_EXCHANGE, VIRTUAL_HOST,
};
use super::*;

/// The path prefix every management resource hangs off.
pub const MANAGEMENT_PREFIX: &str = "/api";

/// The name the management API addresses the DEFAULT exchange by. That exchange's own name
/// is the empty one ([`DEFAULT_EXCHANGE`]), which is no path segment at all, so the
/// management plugin's own pages address it under this name instead.
pub const DEFAULT_EXCHANGE_PATH_NAME: &str = "amq.default";

/// The media type every management answer is served as.
const MANAGEMENT_MEDIA_TYPE: &str = "application/json";

/// The authentication scheme and protection space this API challenges with: the
/// user-name-and-password scheme a broker user signs in with (RFC 7617).
const MANAGEMENT_CHALLENGE: &str = "Basic realm=\"RabbitMQ Management\", charset=\"UTF-8\"";

/// The product the management API belongs to, as `GET /api/overview` reports it.
const PRODUCT_NAME: &str = "RabbitMQ";

/// The `type` every queue of this broker reports: a classic queue, the one kind a broker of
/// this emulator holds.
const QUEUE_TYPE: &str = "classic";

/// The `state` a queue or a connection this broker holds reports. A queue it holds is
/// serving and a connection it holds is open: one that ends is removed from the broker
/// rather than left in a listing in some other state.
const RUNNING: &str = "running";

/// The wire a connection this broker recorded speaks, as its listing reports it.
const AMQP_0_9_1: &str = "AMQP 0-9-1";

/// The permission tag a broker user holds. Amazon MQ's per-user API does not apply to this
/// engine — such a broker's users are managed on the broker itself — so every user it has
/// is one of its administrators.
const ADMINISTRATOR_TAG: &str = "administrator";

/// The `destination_type` a binding of a QUEUE reports; this broker binds queues to
/// exchanges and never an exchange to an exchange.
const DESTINATION_QUEUE: &str = "queue";

/// The `properties_key` of a binding whose routing key is the empty one: a binding is
/// addressed by its routing key, and no path segment is empty, so that one is addressed by
/// this.
const EMPTY_PROPERTIES_KEY: &str = "~";

/// `payload_encoding` naming a payload that is the message body's own text, and the one
/// naming a payload carrying those bytes base64-encoded.
const ENCODING_STRING: &str = "string";
const ENCODING_BASE64: &str = "base64";

/// Whether `path` addresses a management resource rather than one of the console's pages.
pub fn is_management_path(path: &str) -> bool {
    path == MANAGEMENT_PREFIX
        || path
            .strip_prefix(MANAGEMENT_PREFIX)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// One management request, answered out of the broker whose address it was sent to.
///
/// A read of a collection is a READ: the only write behind one is the clock's own — a
/// message that has outlived its time to live leaves its queue, which was owed at this
/// instant whether or not anybody called. A declare, a delete, a purge, a bind and a
/// publish each do what this API states they do, and change the broker addressed.
pub fn management_response(
    state: &::engine::ServiceState<ComAmazonawsMqMqState>,
    broker: &Broker,
    request: &::http::Request<Vec<u8>>,
) -> ::http::Response<Vec<u8>> {
    let user = match admitted(broker, presented_credentials(request.headers())) {
        Admission::Granted(username) => username,
        Admission::Unauthenticated | Admission::Forbidden => return not_authorised(),
    };
    // The broker's own exchanges and queues, taken out of the control plane's store with
    // that store RELEASED before they are locked, so no two locks are ever held at once.
    let held = {
        let store = state.lock();
        store
            .broker_data_planes
            .get(&broker.broker_id)
            .map(|plane| plane.broker().clone())
    };
    let Some(held) = held else {
        // This broker has no wire socket of its own, so it holds no exchanges or queues at
        // all. Nothing is composed for it: the caller is told the resource is not served.
        return refusal(
            ::http::StatusCode::SERVICE_UNAVAILABLE,
            "not_available",
            "this broker serves no message wire, so it holds no queues",
        );
    };
    let segments: Vec<String> = request
        .uri()
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(::service_common::percent_decode_path_label)
        .collect();
    let addressed: Vec<&str> = segments.iter().map(String::as_str).collect();
    let Some(resource) = addressed_resource(&addressed) else {
        return not_found();
    };
    // A `HEAD` asks for the headers the same `GET` would answer with, so it is served as
    // that `GET` and the body left off at the end.
    let head = request.method() == ::http::Method::HEAD;
    let method = match head {
        true => "GET",
        false => request.method().as_str(),
    };
    let now = SystemTime::now();
    let mut broker_state = held.lock();
    // A message the clock has already expired is gone before anything reports what a queue
    // holds: the same reading a caller would have been given had nobody called.
    broker_state.expire_due(now);
    let call = Call {
        broker,
        user: &user,
        query: request.uri().query().unwrap_or_default(),
        body: request.body(),
        now,
    };
    let mut served = answered(&mut broker_state, &call, &resource, method);
    if head {
        served.body_mut().clear();
    }
    served
}

/// Everything about one management request other than which resource it addresses.
struct Call<'a> {
    /// The broker the address belongs to, as the control plane holds it.
    broker: &'a Broker,
    /// The broker user the request authenticated as.
    user: &'a str,
    /// The request's query string, which carries the conditions a delete states.
    query: &'a str,
    body: &'a [u8],
    now: SystemTime,
}

/// The management resource one request addresses.
///
/// Read off the path before any method is looked at, so a request to a resource this API
/// does serve is answered with the METHODS it serves rather than with a `404`.
enum Resource<'a> {
    /// `/api/overview`: the broker itself.
    Overview,
    /// `/api/whoami`: the user the request authenticated as.
    WhoAmI,
    /// `/api/vhosts` and `/api/vhosts/<vhost>`.
    Vhosts,
    Vhost,
    /// `/api/connections`: the connections open on the broker's wire.
    Connections,
    /// `/api/queues` and `/api/queues/<vhost>`, which are the same collection: a broker
    /// holds one virtual host.
    Queues,
    /// `/api/queues/<vhost>/<name>`.
    Queue(&'a str),
    /// `/api/queues/<vhost>/<name>/contents`: what that queue holds.
    QueueContents(&'a str),
    /// `/api/exchanges` and `/api/exchanges/<vhost>`.
    Exchanges,
    /// `/api/exchanges/<vhost>/<name>`.
    Exchange(&'a str),
    /// `/api/exchanges/<vhost>/<name>/publish`.
    ExchangePublish(&'a str),
    /// `/api/bindings` and `/api/bindings/<vhost>`.
    Bindings,
    /// `/api/bindings/<vhost>/e/<exchange>/q/<queue>`.
    Binding { exchange: &'a str, queue: &'a str },
    /// `/api/bindings/<vhost>/e/<exchange>/q/<queue>/<properties-key>`.
    BoundKey {
        exchange: &'a str,
        queue: &'a str,
        properties_key: &'a str,
    },
}

/// The resource `segments` addresses, or `None` for a path this API serves nothing at —
/// every path naming a virtual host this broker does not hold included.
fn addressed_resource<'a>(segments: &[&'a str]) -> Option<Resource<'a>> {
    match segments {
        ["api", "overview"] => Some(Resource::Overview),
        ["api", "whoami"] => Some(Resource::WhoAmI),
        ["api", "vhosts"] => Some(Resource::Vhosts),
        ["api", "vhosts", vhost] => held_by_the_broker(vhost).then_some(Resource::Vhost),
        ["api", "connections"] => Some(Resource::Connections),
        ["api", "queues"] => Some(Resource::Queues),
        ["api", "queues", vhost] => held_by_the_broker(vhost).then_some(Resource::Queues),
        ["api", "queues", vhost, name] => {
            held_by_the_broker(vhost).then_some(Resource::Queue(name))
        }
        ["api", "queues", vhost, name, "contents"] => {
            held_by_the_broker(vhost).then_some(Resource::QueueContents(name))
        }
        ["api", "exchanges"] => Some(Resource::Exchanges),
        ["api", "exchanges", vhost] => held_by_the_broker(vhost).then_some(Resource::Exchanges),
        ["api", "exchanges", vhost, name] => {
            held_by_the_broker(vhost).then_some(Resource::Exchange(name))
        }
        ["api", "exchanges", vhost, name, "publish"] => {
            held_by_the_broker(vhost).then_some(Resource::ExchangePublish(name))
        }
        ["api", "bindings"] => Some(Resource::Bindings),
        ["api", "bindings", vhost] => held_by_the_broker(vhost).then_some(Resource::Bindings),
        ["api", "bindings", vhost, "e", exchange, "q", queue] => {
            held_by_the_broker(vhost).then_some(Resource::Binding { exchange, queue })
        }
        ["api", "bindings", vhost, "e", exchange, "q", queue, properties_key] => {
            held_by_the_broker(vhost).then_some(Resource::BoundKey {
                exchange,
                queue,
                properties_key,
            })
        }
        _ => None,
    }
}

/// Whether `vhost` is the one virtual host a broker of this emulator holds.
fn held_by_the_broker(vhost: &str) -> bool {
    vhost == VIRTUAL_HOST
}

/// The answer to one addressed request: what the method asks of that resource, or the
/// methods the resource serves.
fn answered(
    broker: &mut MessageBroker,
    call: &Call<'_>,
    resource: &Resource<'_>,
    method: &str,
) -> ::http::Response<Vec<u8>> {
    match (resource, method) {
        (Resource::Overview, "GET") => reading(&overview(broker, call)),
        (Resource::Overview, _) => only(&["GET"]),
        (Resource::WhoAmI, "GET") => {
            reading(&json!({ "name": call.user, "tags": [ADMINISTRATOR_TAG] }))
        }
        (Resource::WhoAmI, _) => only(&["GET"]),
        (Resource::Vhosts, "GET") => reading(&json!([virtual_host()])),
        (Resource::Vhosts, _) => only(&["GET"]),
        (Resource::Vhost, "GET") => reading(&virtual_host()),
        (Resource::Vhost, _) => only(&["GET"]),
        (Resource::Connections, "GET") => reading(&Value::Array(
            broker
                .connection_reports()
                .iter()
                .map(one_connection)
                .collect(),
        )),
        (Resource::Connections, _) => only(&["GET"]),
        (Resource::Queues, "GET") => reading(&Value::Array(
            broker
                .queue_reports()
                .iter()
                .map(|report| one_queue(call.broker, report))
                .collect(),
        )),
        (Resource::Queues, _) => only(&["GET"]),
        (Resource::Queue(name), "GET") => match broker.queue_report(name) {
            Some(report) => reading(&one_queue(call.broker, &report)),
            None => not_found(),
        },
        (Resource::Queue(name), "PUT") => declare_queue(broker, call, name),
        (Resource::Queue(name), "DELETE") => emptied(broker.delete_queue(
            name,
            asked_for(call.query, "if-unused"),
            asked_for(call.query, "if-empty"),
        )),
        (Resource::Queue(_), _) => only(&["GET", "PUT", "DELETE"]),
        (Resource::QueueContents(name), "DELETE") => emptied(broker.purge_queue(name)),
        (Resource::QueueContents(_), _) => only(&["DELETE"]),
        (Resource::Exchanges, "GET") => reading(&Value::Array(
            broker
                .exchange_reports()
                .iter()
                .map(one_exchange)
                .collect(),
        )),
        (Resource::Exchanges, _) => only(&["GET"]),
        (Resource::Exchange(name), "GET") => match broker.exchange_report(&exchange_named(name)) {
            Some(report) => reading(&one_exchange(&report)),
            None => not_found(),
        },
        (Resource::Exchange(name), "PUT") => declare_exchange(broker, call, name),
        (Resource::Exchange(name), "DELETE") => emptied(
            broker
                .delete_exchange(&exchange_named(name), asked_for(call.query, "if-unused"))
                .map(|()| 0),
        ),
        (Resource::Exchange(_), _) => only(&["GET", "PUT", "DELETE"]),
        (Resource::ExchangePublish(name), "POST") => publish(broker, call, name),
        (Resource::ExchangePublish(_), _) => only(&["POST"]),
        (Resource::Bindings, "GET") => reading(&Value::Array(
            broker.binding_reports().iter().map(one_binding).collect(),
        )),
        (Resource::Bindings, _) => only(&["GET"]),
        (Resource::Binding { exchange, queue }, "POST") => bind(broker, call, exchange, queue),
        (Resource::Binding { .. }, _) => only(&["POST"]),
        (
            Resource::BoundKey {
                exchange,
                queue,
                properties_key,
            },
            "DELETE",
        ) => emptied(
            broker
                .unbind_queue(
                    queue,
                    &exchange_named(exchange),
                    &routing_key_of(properties_key),
                )
                .map(|()| 0),
        ),
        (Resource::BoundKey { .. }, _) => only(&["DELETE"]),
    }
}

// ---------------------------------------------------------------------------
// The writes: a declare, a bind and a publish
// ---------------------------------------------------------------------------

/// Declare the queue `name`, as `PUT /api/queues/<vhost>/<name>` does.
///
/// A queue declared over HTTP belongs to no connection, so it is never `exclusive`: that
/// flag makes a queue the property of the one AMQP connection that declared it, and this
/// request is not one.
fn declare_queue(
    broker: &mut MessageBroker,
    call: &Call<'_>,
    name: &str,
) -> ::http::Response<Vec<u8>> {
    let declaration = match submitted(call.body) {
        Ok(document) => document,
        Err(reason) => return bad_request(&reason),
    };
    let arguments = field_table_of(declaration.get("arguments"));
    let declared = broker.declare_queue(
        &QueueDeclaration {
            name,
            passive: false,
            durable: flag(&declaration, "durable"),
            exclusive: false,
            auto_delete: flag(&declaration, "auto_delete"),
            arguments: &arguments,
        },
        call.now,
    );
    match declared {
        Ok(_) => created(),
        Err(failure) => refused(&failure),
    }
}

/// Declare the exchange `name`, as `PUT /api/exchanges/<vhost>/<name>` does.
fn declare_exchange(
    broker: &mut MessageBroker,
    call: &Call<'_>,
    name: &str,
) -> ::http::Response<Vec<u8>> {
    let declaration = match submitted(call.body) {
        Ok(document) => document,
        Err(reason) => return bad_request(&reason),
    };
    let Some(kind) = declaration.get("type").and_then(Value::as_str) else {
        return bad_request("Must specify the exchange type");
    };
    let declared = broker.declare_exchange(
        &exchange_named(name),
        kind,
        false,
        flag(&declaration, "durable"),
        flag(&declaration, "auto_delete"),
        flag(&declaration, "internal"),
    );
    match declared {
        Ok(()) => created(),
        Err(failure) => refused(&failure),
    }
}

/// Bind the queue to the exchange, as `POST /api/bindings/<vhost>/e/<exchange>/q/<queue>`
/// does, answering with the address of the binding that leaves ([`binding_location`]).
fn bind(
    broker: &mut MessageBroker,
    call: &Call<'_>,
    exchange: &str,
    queue: &str,
) -> ::http::Response<Vec<u8>> {
    let declaration = match submitted(call.body) {
        Ok(document) => document,
        Err(reason) => return bad_request(&reason),
    };
    let routing_key = declaration
        .get("routing_key")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let bound = broker.bind_queue(
        queue,
        &exchange_named(exchange),
        routing_key,
        &field_table_of(declaration.get("arguments")),
    );
    match bound {
        Ok(()) => {
            let mut answer = created();
            if let Ok(value) =
                ::http::HeaderValue::from_str(&binding_location(exchange, queue, routing_key))
            {
                answer.headers_mut().insert(::http::header::LOCATION, value);
            }
            answer
        }
        Err(failure) => refused(&failure),
    }
}

/// Publish one message to the exchange `name`, as
/// `POST /api/exchanges/<vhost>/<name>/publish` does, and report whether it reached a queue
/// at all — the one thing this call answers.
fn publish(broker: &mut MessageBroker, call: &Call<'_>, name: &str) -> ::http::Response<Vec<u8>> {
    let publication = match submitted(call.body) {
        Ok(document) => document,
        Err(reason) => return bad_request(&reason),
    };
    let Some(routing_key) = publication.get("routing_key").and_then(Value::as_str) else {
        return bad_request("Must specify routing_key");
    };
    let Some(payload) = publication.get("payload").and_then(Value::as_str) else {
        return bad_request("Must specify payload");
    };
    let encoding = publication
        .get("payload_encoding")
        .and_then(Value::as_str)
        .unwrap_or(ENCODING_STRING);
    let body = match encoding {
        ENCODING_STRING => payload.as_bytes().to_vec(),
        ENCODING_BASE64 => match ::aws_smithy_types::base64::decode(payload) {
            Ok(bytes) => bytes,
            Err(_) => return bad_request("payload is not the base64 its encoding states"),
        },
        other => {
            return bad_request(&format!(
                "payload_encoding must be {ENCODING_STRING:?} or {ENCODING_BASE64:?}, got \
                 {other:?}"
            ))
        }
    };
    let routed = broker.publish(
        &exchange_named(name),
        routing_key,
        properties_of(publication.get("properties")),
        body,
        call.now,
    );
    match routed {
        Ok(routed) => reading(&json!({ "routed": routed })),
        Err(failure) => refused(&failure),
    }
}

// ---------------------------------------------------------------------------
// The documents a read answers with
// ---------------------------------------------------------------------------

/// `GET /api/overview`: the broker itself, and how many of each thing it holds.
fn overview(broker: &MessageBroker, call: &Call<'_>) -> Value {
    let queues = broker.queue_reports();
    let connections = broker.connection_reports();
    json!({
        "product_name": PRODUCT_NAME,
        // The engine release this broker RUNS, which is the one the control plane reports
        // for it as well: one broker cannot be two versions.
        "product_version": call.broker.engine_version,
        "rabbitmq_version": call.broker.engine_version,
        "node": node_name(call.broker),
        "cluster_name": call.broker.broker_name,
        "object_totals": {
            "queues": queues.len(),
            "exchanges": broker.exchange_reports().len(),
            "connections": connections.len(),
            "channels": connections
                .iter()
                .map(|connection| connection.channels)
                .sum::<usize>(),
            "consumers": queues.iter().map(|queue| queue.consumers).sum::<usize>(),
        },
    })
}

/// The one virtual host a broker holds. Nothing traces on it: this emulator serves no
/// firehose of a broker's messages.
fn virtual_host() -> Value {
    json!({ "name": VIRTUAL_HOST, "tracing": false })
}

/// One queue, as a management read reports it.
///
/// `messages_ready` is what the queue holds, and `messages` the same count: a delivery a
/// consumer is holding has LEFT the queue and is that session's until it settles it, so a
/// count of unacknowledged messages is not one the broker keeps, and it is left out of the
/// document rather than reported as a zero nothing checked.
fn one_queue(broker: &Broker, report: &QueueReport) -> Value {
    json!({
        "name": report.name,
        "vhost": VIRTUAL_HOST,
        "type": QUEUE_TYPE,
        "state": RUNNING,
        "node": node_name(broker),
        "durable": report.durable,
        "auto_delete": report.auto_delete,
        "exclusive": report.exclusive,
        "arguments": arguments_of(&report.arguments),
        "messages": report.messages,
        "messages_ready": report.messages,
        "consumers": report.consumers,
    })
}

/// One exchange, as a management read reports it. The default exchange keeps its own empty
/// name here: `amq.default` is how a path addresses it, and the name it HAS is the one a
/// message published to it carries.
fn one_exchange(report: &ExchangeReport) -> Value {
    json!({
        "name": report.name,
        "vhost": VIRTUAL_HOST,
        "type": report.kind.as_str(),
        "durable": report.durable,
        "auto_delete": report.auto_delete,
        "internal": report.internal,
    })
}

/// One binding, as a management read reports it, carrying the key a delete of it is
/// addressed by ([`EMPTY_PROPERTIES_KEY`]).
fn one_binding(report: &BindingReport) -> Value {
    json!({
        "source": report.source,
        "vhost": VIRTUAL_HOST,
        "destination": report.queue,
        "destination_type": DESTINATION_QUEUE,
        "routing_key": report.routing_key,
        "arguments": arguments_of(&report.arguments),
        "properties_key": properties_key_of(&report.routing_key),
    })
}

/// One connection open on the broker's wire, as a management read reports it: what its
/// handshake settled, and what it holds now. No peer address is reported, the core owning
/// the socket the connection arrived on.
fn one_connection(report: &ConnectionReport) -> Value {
    json!({
        "user": report.settled.user,
        "vhost": VIRTUAL_HOST,
        "protocol": AMQP_0_9_1,
        "state": RUNNING,
        "channels": report.channels,
        "connected_at": millis_since_epoch(report.opened_at),
        "frame_max": report.settled.frame_max,
        "channel_max": report.settled.channel_max,
        "timeout": report.settled.heartbeat_seconds,
    })
}

/// The node this broker is, as every document naming one reports it: one broker of this
/// emulator is one node, named after the broker it serves.
fn node_name(broker: &Broker) -> String {
    format!("rabbit@{}", broker.broker_id)
}

/// A field table as the JSON object a management document carries it as.
fn arguments_of(arguments: &FieldTable) -> Value {
    let mut written = Map::new();
    for (name, value) in arguments.inner() {
        written.insert(name.to_string(), one_argument(value));
    }
    Value::Object(written)
}

/// One field value as JSON: the text, number, flag, list or table it carries.
fn one_argument(value: &AMQPValue) -> Value {
    match value {
        AMQPValue::Boolean(flag) => json!(flag),
        AMQPValue::ShortShortInt(number) => json!(number),
        AMQPValue::ShortShortUInt(number) => json!(number),
        AMQPValue::ShortInt(number) => json!(number),
        AMQPValue::ShortUInt(number) => json!(number),
        AMQPValue::LongInt(number) => json!(number),
        AMQPValue::LongUInt(number) => json!(number),
        AMQPValue::LongLongInt(number) => json!(number),
        AMQPValue::Timestamp(number) => json!(number),
        AMQPValue::Float(number) => json!(number),
        AMQPValue::Double(number) => json!(number),
        AMQPValue::ShortString(text) => json!(text.as_str()),
        AMQPValue::LongString(text) => {
            json!(String::from_utf8_lossy(text.as_bytes()).into_owned())
        }
        AMQPValue::ByteArray(bytes) => {
            json!(String::from_utf8_lossy(bytes.as_slice()).into_owned())
        }
        AMQPValue::FieldArray(items) => {
            Value::Array(items.as_slice().iter().map(one_argument).collect())
        }
        AMQPValue::FieldTable(table) => arguments_of(table),
        // A scaled decimal is no JSON number: the scale would be lost, so the value is
        // reported as the two fields it is made of.
        AMQPValue::DecimalValue(decimal) => {
            json!({ "scale": decimal.scale, "value": decimal.value })
        }
        AMQPValue::Void => Value::Null,
    }
}

// ---------------------------------------------------------------------------
// Reading one request
// ---------------------------------------------------------------------------

/// The JSON object a write submitted, with an empty body read as an empty object: every
/// member of these documents is optional, and a declare that states nothing takes the
/// defaults.
fn submitted(body: &[u8]) -> Result<Map<String, Value>, String> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match ::serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(document)) => Ok(document),
        Ok(_) => Err("the request body must be a JSON object".to_string()),
        Err(_) => Err("the request body must be JSON".to_string()),
    }
}

/// Whether a submitted document states `name` as true. A flag it does not state at all is
/// false, exactly as a `queue.declare` that leaves one out is.
fn flag(document: &Map<String, Value>, name: &str) -> bool {
    document.get(name).is_some_and(|value| match value {
        // A page submits a flag as the text of a form field as readily as a boolean.
        Value::String(text) => text == "true",
        other => other.as_bool().unwrap_or(false),
    })
}

/// Whether the query states the condition `name`.
fn asked_for(query: &str, name: &str) -> bool {
    query.split('&').any(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, "true"));
        ::service_common::percent_decode_path_label(key) == name && value == "true"
    })
}

/// The exchange a path segment addresses: the default exchange is addressed as
/// [`DEFAULT_EXCHANGE_PATH_NAME`], its own name being the empty one.
fn exchange_named(addressed: &str) -> String {
    match addressed == DEFAULT_EXCHANGE_PATH_NAME {
        true => DEFAULT_EXCHANGE.to_string(),
        false => addressed.to_string(),
    }
}

/// The routing key a `properties_key` segment addresses.
fn routing_key_of(properties_key: &str) -> String {
    match properties_key == EMPTY_PROPERTIES_KEY {
        true => String::new(),
        false => properties_key.to_string(),
    }
}

/// The `properties_key` a binding under `routing_key` is addressed by — see
/// [`routing_key_of`].
fn properties_key_of(routing_key: &str) -> String {
    match routing_key.is_empty() {
        true => EMPTY_PROPERTIES_KEY.to_string(),
        false => routing_key.to_string(),
    }
}

/// Where the binding a `POST` just made is addressed, as that answer reports it.
fn binding_location(exchange: &str, queue: &str, routing_key: &str) -> String {
    format!(
        "{MANAGEMENT_PREFIX}/bindings/{}/e/{}/q/{}/{}",
        encoded(VIRTUAL_HOST),
        encoded(exchange),
        encoded(queue),
        encoded(&properties_key_of(routing_key))
    )
}

/// One path segment, percent-encoded: every character that is not one a segment carries
/// unescaped is written as its escape, so a name carrying a `/` addresses ONE segment.
fn encoded(segment: &str) -> String {
    ::percent_encoding::utf8_percent_encode(segment, ::percent_encoding::NON_ALPHANUMERIC)
        .to_string()
}

/// The message properties a publish submitted, each read under the name this API spells it.
/// A member stated in another form than the one it is carried in is left unset rather than
/// read as something else.
fn properties_of(submitted: Option<&Value>) -> AMQPProperties {
    let mut properties = AMQPProperties::default();
    let Some(document) = submitted.and_then(Value::as_object) else {
        return properties;
    };
    for (member, value) in document {
        properties = match (member.as_str(), value) {
            ("content_type", Value::String(text)) => properties.with_content_type(short(text)),
            ("content_encoding", Value::String(text)) => {
                properties.with_content_encoding(short(text))
            }
            ("correlation_id", Value::String(text)) => properties.with_correlation_id(short(text)),
            ("reply_to", Value::String(text)) => properties.with_reply_to(short(text)),
            ("expiration", Value::String(text)) => properties.with_expiration(short(text)),
            ("message_id", Value::String(text)) => properties.with_message_id(short(text)),
            ("type", Value::String(text)) => properties.with_type(short(text)),
            ("user_id", Value::String(text)) => properties.with_user_id(short(text)),
            ("app_id", Value::String(text)) => properties.with_app_id(short(text)),
            ("cluster_id", Value::String(text)) => properties.with_cluster_id(short(text)),
            ("delivery_mode", Value::Number(number)) => match byte(number) {
                Some(mode) => properties.with_delivery_mode(mode),
                None => properties,
            },
            ("priority", Value::Number(number)) => match byte(number) {
                Some(priority) => properties.with_priority(priority),
                None => properties,
            },
            ("timestamp", Value::Number(number)) => match number.as_u64() {
                Some(seconds) => properties.with_timestamp(seconds),
                None => properties,
            },
            ("headers", Value::Object(_)) => properties.with_headers(field_table_of(Some(value))),
            _ => properties,
        };
    }
    properties
}

/// `text` as the short string a message property carries.
fn short(text: &str) -> ShortString {
    ShortString::from(text)
}

/// The one-byte number a JSON number states, and `None` for a value that is not one.
fn byte(number: &Number) -> Option<u8> {
    number
        .as_u64()
        .and_then(|number| u8::try_from(number).ok())
}

/// The field table a submitted JSON object states, and an empty one for a request stating
/// none.
fn field_table_of(submitted: Option<&Value>) -> FieldTable {
    let mut table = FieldTable::default();
    let Some(document) = submitted.and_then(Value::as_object) else {
        return table;
    };
    for (name, value) in document {
        table.insert(ShortString::from(name.as_str()), field_value_of(value));
    }
    table
}

/// One submitted JSON value as the field value it states.
fn field_value_of(value: &Value) -> AMQPValue {
    match value {
        Value::Null => AMQPValue::Void,
        Value::Bool(flag) => AMQPValue::Boolean(*flag),
        Value::Number(number) => match number.as_i64() {
            Some(whole) => AMQPValue::LongLongInt(whole),
            None => AMQPValue::Double(number.as_f64().unwrap_or_default()),
        },
        Value::String(text) => AMQPValue::LongString(LongString::from(text.as_str())),
        Value::Array(items) => {
            let mut array = FieldArray::default();
            for item in items {
                array.push(field_value_of(item));
            }
            AMQPValue::FieldArray(array)
        }
        Value::Object(_) => AMQPValue::FieldTable(field_table_of(Some(value))),
    }
}

/// `instant` as the milliseconds since the epoch a management document carries an instant
/// as.
fn millis_since_epoch(instant: SystemTime) -> u64 {
    instant
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_millis()).ok())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// The answers
// ---------------------------------------------------------------------------

/// One read's document.
fn reading(body: &Value) -> ::http::Response<Vec<u8>> {
    framed(::http::StatusCode::OK, body.to_string().into_bytes())
}

/// What a declare and a bind answer: the resource is there, at the address the request
/// named.
fn created() -> ::http::Response<Vec<u8>> {
    framed(::http::StatusCode::CREATED, Vec::new())
}

/// What a delete, a purge and an unbind answer: the state the request asked for, and no
/// document at all.
fn emptied(outcome: Result<u32, BrokerError>) -> ::http::Response<Vec<u8>> {
    match outcome {
        Ok(_) => framed(::http::StatusCode::NO_CONTENT, Vec::new()),
        Err(failure) => refused(&failure),
    }
}

/// The answer to a request this API serves only other methods of a resource at.
fn only(methods: &[&str]) -> ::http::Response<Vec<u8>> {
    let served = methods.join(", ");
    let mut answer = refusal(
        ::http::StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        &format!("this resource serves {served}"),
    );
    if let Ok(value) = ::http::HeaderValue::from_str(&served) {
        answer.headers_mut().insert(::http::header::ALLOW, value);
    }
    answer
}

/// The answer to a request for a resource this broker holds nothing at.
fn not_found() -> ::http::Response<Vec<u8>> {
    refusal(
        ::http::StatusCode::NOT_FOUND,
        "Object Not Found",
        "Not Found",
    )
}

/// The answer to a request whose document this API cannot read.
fn bad_request(reason: &str) -> ::http::Response<Vec<u8>> {
    refusal(::http::StatusCode::BAD_REQUEST, "bad_request", reason)
}

/// What the broker refused a request with, as this API reports it: a resource that is not
/// there is a `404`, and every other refusal is the request's own fault — each carrying the
/// broker's own wording as the reason.
fn refused(failure: &BrokerError) -> ::http::Response<Vec<u8>> {
    match failure {
        BrokerError::Channel { code: 404, text } => refusal(
            ::http::StatusCode::NOT_FOUND,
            "Object Not Found",
            text.as_str(),
        ),
        BrokerError::Channel { text, .. } | BrokerError::Connection { text, .. } => {
            bad_request(text.as_str())
        }
    }
}

/// The answer to a request presenting no user of this broker: the challenge naming the
/// scheme and the protection space, and nothing about the broker at all.
fn not_authorised() -> ::http::Response<Vec<u8>> {
    let mut answer = refusal(
        ::http::StatusCode::UNAUTHORIZED,
        "not_authorised",
        "Login failed",
    );
    answer.headers_mut().insert(
        ::http::header::WWW_AUTHENTICATE,
        ::http::HeaderValue::from_static(MANAGEMENT_CHALLENGE),
    );
    answer
}

/// One refusal document: what was refused, and why.
fn refusal(status: ::http::StatusCode, error: &str, reason: &str) -> ::http::Response<Vec<u8>> {
    framed(
        status,
        json!({ "error": error, "reason": reason })
            .to_string()
            .into_bytes(),
    )
}

/// One management answer, framed as this API's media type.
fn framed(status: ::http::StatusCode, body: Vec<u8>) -> ::http::Response<Vec<u8>> {
    let length = body.len();
    ::http::Response::builder()
        .status(status)
        .header(::http::header::CONTENT_TYPE, MANAGEMENT_MEDIA_TYPE)
        .header(::http::header::CONTENT_LENGTH, length.to_string())
        .body(body)
        .unwrap_or_else(|_| ::http::Response::new(Vec::new()))
}
