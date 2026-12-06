// SPDX-License-Identifier: CC0-1.0

//! Engine state for the com-amazonaws-iotdataplane-iotmoonrakerservice service.
//!
//! One store, and every handler computes its whole response from it:
//!
//! * `shadows` — one [`ShadowSlot`] per `(thingName, shadowName)`, with the empty
//!   shadow name standing for the unnamed ("classic") shadow. The slot holds the
//!   shadow's VERSION COUNTER and the stored document, which is the merge of every
//!   `UpdateThingShadow` that has been applied to it; `state.delta` is NOT stored, it is
//!   derived from `desired` vs `reported` whenever a document is rendered. The counter
//!   is the slot's, not the document's, so it survives the document's deletion.
//!
//! The MQTT SESSIONS the connection operations (`GetConnection`, `ListSubscriptions`,
//! `SendDirectMessage`, `DeleteConnection`) report on are not here, and neither are the
//! RETAINED MESSAGES `Publish`, `GetRetainedMessage` and `ListRetainedMessages` read and
//! write: both belong to the BROKER a device connects to, which is neither this service nor
//! the control plane, and live in the shared store both reach
//! ([`::service_common::iot_mqtt_broker`], reached through [`broker`]) — so a message
//! retained over the MQTT wire is the one this plane reports, and one retained here is the
//! one an MQTT SUBSCRIBE is answered with. A client id the broker holds no session for is
//! the connection operations' shared not-found condition.
//!
//! The store is a `BTreeMap` so a list operation walks it in a stable key order and an
//! offset-style `nextToken` keeps meaning across calls.
//!
//! Beside that store, this module holds the service's RESPONSE TEXT: the fixed
//! message it answers each condition with, and the two templates it renders from the
//! request. They live here, not in the handlers, because several operations answer the
//! same condition and a message composed per handler drifts into describing the
//! emulator's internals instead of the service's contract.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub mod shadow_topics;

// The ONE accepted shadow write — the merge, the version a shadow name consumes and the
// two ceilings a stored shadow is held to — lives in `state/shadow_writes.rs`, so the
// client's `UpdateThingShadow` and the write the service performs for a job's package
// version reporting go through one sequence rather than a copy each.
pub mod shadow_writes;

// The document an ACCEPTED update is acknowledged with — the update as the request stated
// it, mirrored in metadata — lives in `state/update_acknowledgement.rs`, beside the merge
// whose result it reports the version and the delta of. It is NOT the stored document
// ([`Shadow::document`]), which is what every later READER answers from.
pub mod update_acknowledgement;

// The write the SERVICE performs into a thing's reserved `$package` named shadow once a
// job that names package versions finishes on it — the package version reporting the IoT
// control plane's package configuration turns on — lives in
// `state/package_version_reporting.rs`, beside the shadow store it writes.
pub mod package_version_reporting;

/// How many `traceId`s this process has minted. Part of what makes the next one
/// unique: two calls in the same clock tick still differ.
static TRACE_IDS_MINTED: AtomicU64 = AtomicU64::new(0);

/// A fresh `traceId` for one response: the per-request correlation id this data plane
/// returns beside `message` in every envelope it writes.
///
/// Minted per CALL and stored nowhere: the id identifies the request, not the
/// resource, so two calls that read the same shadow carry different ids and neither is
/// derived from the request. Unique without a random source — the clock, the process
/// and a monotone per-process counter cannot repeat together — and rendered in the
/// 8-4-4-4-12 hexadecimal form the member carries, which is what the digest of those
/// three is sliced into.
pub fn new_trace_id() -> String {
    let mut digest = Sha256::new();
    digest.update(duration_since_epoch().as_nanos().to_be_bytes());
    digest.update(TRACE_IDS_MINTED.fetch_add(1, Ordering::Relaxed).to_be_bytes());
    digest.update(std::process::id().to_be_bytes());
    let hex = hex::encode(digest.finalize());
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// The service's fixed rejection for a state document over the size limit, which is
/// the one message this service builds from the request: the size of the state the
/// document carries (see [`state_sections_bytes`]) and the limit it exceeded. Rendered
/// exactly as the data plane renders it, two spaces after the period included.
pub fn json_document_too_large(size: usize, max_allowed: usize) -> String {
    format!("Json document too large.  Size is {size}, max allowed: {max_allowed}")
}

/// The size the state-document quota weighs, in bytes: the STATE a document carries —
/// its `desired` and `reported` nodes as canonical JSON.
///
/// What the quota bounds is the state itself, so none of the framing around it counts:
/// not the document's own `state`/`version` keys, not the insignificant whitespace a
/// client spaced the request out with, not the `state.delta` the service DERIVES from
/// the two sections, and not the `metadata` mirror the service maintains beside them.
/// The same measure weighs one request's document and the document a merge would
/// leave stored ([`Shadow::state_bytes`]), so one limit means one thing throughout.
pub fn state_sections_bytes(desired: Option<&Value>, reported: Option<&Value>) -> usize {
    [desired, reported]
        .into_iter()
        .flatten()
        .map(|section| section.to_string().len())
        .sum()
}

/// This emulator's refusal of a request larger than one of its OWN size caps. The
/// service's `Json document too large.  …` template reports the service's published
/// quota, so a cap this emulator chose says it is the emulator's instead of borrowing
/// that text. `subject` reads as the verb phrase after "this emulator".
pub fn emulator_size_cap(subject: &str, size: usize, max_allowed: usize) -> String {
    format!(
        "this emulator {subject} of at most {max_allowed} bytes, and this request would need {size}"
    )
}

/// The most levels of nesting a shadow STATE section may carry.
///
/// Nine, the AWS IoT Core Device Shadow quota "Maximum number of JSON levels of nesting"
/// — a published quota of the service rather than anything the model declares — measured
/// inclusively: a section nesting exactly this many levels is stored verbatim and one
/// level deeper is refused ([`state_nesting_refusal`]).
pub const MAX_SHADOW_STATE_NESTING: usize = 9;

/// The service's fixed rejection of a state document nesting past
/// [`MAX_SHADOW_STATE_NESTING`].
///
/// Fixed text whose one numeral is the published maximum; nothing of the document is in it
/// — not the section at fault, not the depth it reached and not the keys it nested.
pub fn json_too_deeply_nested(max_allowed: usize) -> String {
    format!("Json contains too many levels of nesting. Maximum allowed is {max_allowed}.")
}

/// Why the state a document carries is nested too deeply to store, or `None` when it is
/// inside the quota.
///
/// The quota bounds the STATE, so it is weighed on the sections a writer states — the same
/// thing [`state_sections_bytes`] weighs — and a document whose sections are each inside it
/// is accepted whatever framing the request wrapped them in. A section stated as `null`
/// retracts that section and nests nothing.
pub fn state_nesting_refusal(desired: Option<&Value>, reported: Option<&Value>) -> Option<String> {
    let deepest = [desired, reported]
        .into_iter()
        .flatten()
        .map(|section| nesting_depth(section, MAX_SHADOW_STATE_NESTING))
        .max()
        .unwrap_or(0);
    (deepest > MAX_SHADOW_STATE_NESTING).then(|| json_too_deeply_nested(MAX_SHADOW_STATE_NESTING))
}

/// How many levels of nested CONTAINERS `value` carries: zero for a leaf, one for an empty
/// object or list, and one more per level of objects or lists inside it. Nesting is nesting
/// whichever container forms it, so a list of lists is counted exactly as an object of
/// objects is.
///
/// Counted ITERATIVELY — over an explicit stack rather than by recursion — because the
/// nesting is the CALLER's to choose, so no document can drive this walk into the stack of
/// the thread serving the request. `limit` is where counting stops being useful: the caller
/// refuses anything past it, so the walk returns as soon as one level deeper is seen rather
/// than measuring the whole of a deeply nested document.
fn nesting_depth(value: &Value, limit: usize) -> usize {
    let mut deepest = 0;
    let mut pending: Vec<(&Value, usize)> = vec![(value, 0)];
    while let Some((value, enclosing)) = pending.pop() {
        let level = match value {
            Value::Array(_) | Value::Object(_) => enclosing + 1,
            _ => enclosing,
        };
        deepest = deepest.max(level);
        if level > limit {
            return level;
        }
        match value {
            Value::Array(items) => pending.extend(items.iter().map(|item| (item, level))),
            Value::Object(members) => {
                pending.extend(members.values().map(|member| (member, level)));
            }
            _ => {}
        }
    }
    deepest
}

/// The member of an update document carrying the caller's correlation token, which the
/// accepted reply echoes and the stored document never keeps — see
/// [`reply_with_client_token`].
pub const CLIENT_TOKEN: &str = "clientToken";

/// The largest `clientToken` this service accepts, in BYTES. The AWS IoT Core Device
/// Shadow quota "Maximum client token size" is 64 bytes, measured inclusively: a token of
/// exactly this many bytes is accepted and one byte more is refused
/// ([`INVALID_CLIENT_TOKEN`]).
pub const MAX_CLIENT_TOKEN_BYTES: usize = 64;

/// The service's fixed rejection of a `clientToken` outside [`MAX_CLIENT_TOKEN_BYTES`].
/// Entirely fixed text: it names neither the token the caller sent nor the bound it
/// crossed.
pub const INVALID_CLIENT_TOKEN: &str = "invalid client token";

/// Why the document's [`CLIENT_TOKEN`] is not one this service will correlate a reply
/// with, or `None` when it is.
///
/// The rule is a SIZE bound on the token, so it is weighed the same way whatever JSON form
/// the token takes: a string by its own UTF-8 bytes, any other value by the bytes it
/// occupies in the document. A document that names no token is never refused here — the
/// token is optional, and its absence means "correlate nothing".
pub fn client_token_refusal(client_token: Option<&Value>) -> Option<&'static str> {
    let bytes = match client_token? {
        Value::String(token) => token.len(),
        other => other.to_string().len(),
    };
    (bytes > MAX_CLIENT_TOKEN_BYTES).then_some(INVALID_CLIENT_TOKEN)
}

/// The reply document for an accepted update: the document the merge produced, plus the
/// request's own [`CLIENT_TOKEN`] where it carried one.
///
/// `clientToken` is the caller's correlation key, not shadow state: the acknowledgement
/// carries it back so a client that multiplexes updates can match this reply to the
/// request that produced it, while the STORED document — what [`Shadow::document`]
/// renders for every later reader — never holds it. A request that named no token gets a
/// reply with no `clientToken` member, so the absence still means "you sent none".
pub fn reply_with_client_token(mut document: Value, client_token: Option<&Value>) -> Value {
    if let (Some(token), Some(members)) = (client_token, document.as_object_mut()) {
        members.insert(CLIENT_TOKEN.to_string(), token.clone());
    }
    document
}

/// The service's fixed rejection for a payload that is not a JSON document.
pub const PAYLOAD_INVALID_JSON: &str = "Payload contains invalid json";

/// The service's fixed rejection for a document that names no `state` node — the one
/// node a state document must carry.
pub const MISSING_STATE_NODE: &str = "Missing required node: state";

/// The service's fixed rejection for a `version` that is not a document version.
pub const INVALID_VERSION: &str = "Invalid version";

/// The service's fixed rejection for a node of the state document that must be an
/// object and is not. `node` is the node's name as the service writes it (`State`,
/// `Desired`, `Reported`).
pub fn node_must_be_an_object(node: &str) -> String {
    format!("{node} node must be an object")
}

/// The service's fixed rejection for a node under `state` that the service does not
/// recognise: it merges `desired` and `reported` and derives everything else.
pub fn invalid_state_node(node: &str) -> String {
    format!("State contains an invalid node: '{node}'")
}

/// The service's fixed rejection for an update whose stated `version` is not the
/// version stored. The condition, not the two versions, is what the caller branches
/// on — a conflicted writer re-reads the document rather than parsing this text.
pub const VERSION_CONFLICT: &str = "Version conflict";

/// The service's fixed rejection for a publish topic that is not a single, concrete
/// topic name — an MQTT wildcard makes it a topic FILTER, which only a subscription
/// may be.
pub const INVALID_TOPIC_FILTER: &str = "Invalid topic filter";

/// How many `/`-separated levels one topic name may carry. The IoT Core message-broker
/// quota "Maximum number of slashes in topic and topic filter" is 7, which is 8 levels.
pub const MAX_TOPIC_PARTS: usize = 8;

/// The service's fixed rejection for a topic with more levels than the broker allows.
pub fn too_many_topic_parts(max_parts: usize) -> String {
    format!("Topic can't contain more than {max_parts} parts")
}

/// How many BYTES one topic name may carry, measured on the UTF-8 topic. The IoT Core
/// message-broker quota "Topic size" is 256 bytes, and it is independent of
/// [`MAX_TOPIC_PARTS`]: a topic of legal depth is still refused once its name is longer
/// than this.
pub const MAX_TOPIC_BYTES: usize = 256;

/// The service's fixed rejection for a topic name longer than the broker allows.
pub fn too_many_topic_bytes(max_bytes: usize) -> String {
    format!("Topic can't contain more than {max_bytes} bytes")
}

/// Why `topic` is not one concrete topic at all, or `None` when it names one.
///
/// MQTT keeps the single-level (`+`) and multi-level (`#`) wildcards for topic FILTERS,
/// which only a subscription may be: a string carrying either matches a SET of topics and
/// so identifies none, whatever store or destination the request meant it as. The rule is
/// therefore about a topic's IDENTITY and holds on every path that takes a topic as one
/// topic — the paths that deliver a message to it ([`topic_name_refusal`]) and the ones
/// that resolve it as a key — and it is the only topic rule the latter borrow: the
/// broker's publish-time ceilings below bound what it will CARRY, so a name past them is
/// a name nothing could be stored under rather than no name at all.
pub fn topic_filter_refusal(topic: &str) -> Option<String> {
    if carries_mqtt_wildcard(topic) {
        return Some(INVALID_TOPIC_FILTER.to_string());
    }
    None
}

/// Whether `topic` carries either MQTT subscription wildcard — the single-level `+` or
/// the multi-level `#`. MQTT keeps both for topic FILTERS, so a string carrying one
/// anywhere in it names a SET of topics rather than one topic, whatever the request
/// meant it as. This is the one place that predicate lives; each caller answers it with
/// the message its own condition carries.
#[must_use]
pub fn carries_mqtt_wildcard(topic: &str) -> bool {
    topic.contains('+') || topic.contains('#')
}

/// The service's fixed rejection of a response topic carrying an MQTT wildcard. It
/// interpolates nothing from the request: the condition is the whole of what the caller
/// is told, and the response topic it sent is the one thing it has to change.
pub const INVALID_RESPONSE_TOPIC: &str = "This response topic isn't valid. Response topics must \
                                          not contain MQTT wildcard characters (+ or #)";

/// Why this service will not carry `response_topic` as the reply topic of the
/// request-response flow, or `None` when it will — including for a request that named
/// none, which asks for no reply topic at all.
///
/// A response topic is the topic NAME a responder is told to publish its reply to ("the
/// topic which the receiver should publish to as part of the request-response flow. The
/// topic must not contain wildcard characters" — `PublishRequest$responseTopic`,
/// `SendDirectMessageRequest$responseTopic`), so a string carrying an MQTT subscription
/// wildcard ([`carries_mqtt_wildcard`]) names no topic a reply could ever be published
/// to and the request is refused before anything is delivered or retained. The rule
/// holds wherever a request carries a response topic; the refusal is its own fixed text,
/// not the publish-topic one ([`INVALID_TOPIC_FILTER`]).
pub fn response_topic_refusal(response_topic: Option<&str>) -> Option<String> {
    let topic = response_topic?;
    carries_mqtt_wildcard(topic).then(|| INVALID_RESPONSE_TOPIC.to_string())
}

/// The first character of the RESERVED topic namespace. AWS IoT Core keeps every topic
/// name that begins with `$` for its own system topics (`$aws/…`, and the MQTT-reserved
/// `$`-space generally) and refuses a client message addressed to one before it reaches
/// the broker. Only the FIRST character is reserved: a `$` later in a topic name
/// (`sensors/$batch`) is an ordinary application topic.
pub const RESERVED_TOPIC_PREFIX: char = '$';

/// The service's fixed refusal of a message addressed to the reserved namespace. Entirely
/// fixed text: the topic the caller sent is not reflected back.
pub const RESERVED_TOPIC_MESSAGE: &str = "Topic can't start with $";

/// Whether `topic` names a topic in the reserved `$` namespace, which a client may not
/// address a message to.
#[must_use]
pub fn is_reserved_topic(topic: &str) -> bool {
    topic.starts_with(RESERVED_TOPIC_PREFIX)
}

/// Why the broker will not carry a message addressed to `topic`, or `None` when the name is
/// one it will.
///
/// The rule is the MQTT topic-NAME rule, which holds wherever a topic names the
/// destination of one message rather than a subscription's filter: a name in the service's
/// own reserved namespace is not a client's to address ([`is_reserved_topic`]), a name
/// carrying a wildcard is a FILTER and not a name at all ([`topic_filter_refusal`]), a name
/// may not carry more levels than [`MAX_TOPIC_PARTS`], and a name may not be longer than
/// [`MAX_TOPIC_BYTES`]. Each condition has its own message naming its own limit, so a
/// caller is told which ceiling it crossed; the limits are independent, so a name of legal
/// depth is still weighed against the byte ceiling.
///
/// This is the rule of the paths that DELIVER a message (`Publish`, `SendDirectMessage`),
/// and it is weighed on the topic the REQUEST carried, before the delivery's destination is
/// resolved: a malformed topic is a malformed request whether or not any client is
/// connected to receive it. A path that only resolves a topic as a store key borrows the
/// IDENTITY rule alone: a name past one of the two ceilings can hold nothing, so a read of
/// it reports absence.
pub fn topic_name_refusal(topic: &str) -> Option<String> {
    // The `$`-prefixed namespace is the service's own, so no message a client addressed to
    // one ever reaches the broker, a session or the retained-message store.
    if is_reserved_topic(topic) {
        return Some(RESERVED_TOPIC_MESSAGE.to_string());
    }
    // A string carrying an MQTT wildcard is a topic filter and not a topic name.
    if let Some(refusal) = topic_filter_refusal(topic) {
        return Some(refusal);
    }
    // A topic name is a path of levels separated by `/`, and the broker bounds how many
    // levels one carries.
    if topic.split('/').count() > MAX_TOPIC_PARTS {
        return Some(too_many_topic_parts(MAX_TOPIC_PARTS));
    }
    // …and, independently, how long the whole name is.
    if topic.len() > MAX_TOPIC_BYTES {
        return Some(too_many_topic_bytes(MAX_TOPIC_BYTES));
    }
    None
}

/// The service's fixed answer when a topic holds no retained message.
pub const RETAINED_MESSAGE_NOT_FOUND: &str = "Retained message not found";

/// The service's fixed answer when the addressed shadow does not exist. `name` is the
/// shadow the request addressed: its `name` query parameter, or — for the unnamed
/// ("classic") shadow, which is addressed by the thing alone — the thing's own name.
pub fn no_shadow_exists(name: &str) -> String {
    format!("No shadow exists with name: '{name}'")
}

/// The shadow a request addresses, as the service names it in a message: the request's
/// `shadowName`, or the thing's own name for the classic shadow.
pub fn addressed_shadow_name<'a>(thing_name: &'a str, shadow_name: Option<&'a str>) -> &'a str {
    match shadow_name {
        Some(name) if name != CLASSIC_SHADOW => name,
        _ => thing_name,
    }
}

/// The first character of the RESERVED shadow-name namespace. This service keeps every
/// shadow name beginning with `$` for its own use, exactly as it keeps the `$` topic
/// namespace ([`RESERVED_TOPIC_PREFIX`]), and refuses a request that
/// addresses one — even though the modelled `shadowName` pattern admits `$` as a
/// character, which makes the namespace the service's rule rather than the model's. Only
/// the FIRST character is reserved: a `$` later in the name (`fleet$a`) is ordinary.
pub const RESERVED_SHADOW_PREFIX: char = '$';

/// The shadow names in the reserved namespace this service SERVES to clients.
///
/// The reserved namespace is the SERVICE's, not an unaddressable one: a name AWS IoT
/// reserves for a feature of its own is read and written through the ordinary shadow
/// API, and only the rest of the namespace — names kept for no served feature — is
/// refused. `$package` is the named shadow AWS IoT reserves for a thing's software
/// package version reporting, which the Software Package Catalog's package
/// configuration (`iot:UpdatePackageConfiguration$versionUpdateByJobsConfig`, "this
/// updates the thing's reserved named shadow that the job targets") names as the
/// shadow a job's version reporting targets, so a client addressing it is addressing a
/// shadow this service keeps for it.
pub const SERVED_RESERVED_SHADOW_NAMES: [&str; 1] = ["$package"];

/// The service's rejection of a shadow name in the reserved namespace, naming the shadow
/// the request addressed — which is the one thing the caller has to change.
pub fn invalid_shadow_name(name: &str) -> String {
    format!("Invalid shadow name : {name}")
}

/// Why this service will not address the shadow `shadow_name`, or `None` when the name is
/// one it will.
///
/// The rule is the shadow-NAME rule, and it holds wherever a request names one shadow —
/// a write and a read alike, so a name the write path refuses is never reported by the
/// read path as a shadow that merely holds nothing: a name in the reserved namespace
/// ([`RESERVED_SHADOW_PREFIX`]) that this service serves no feature of its own under
/// ([`SERVED_RESERVED_SHADOW_NAMES`]) is not a name a client may address. A request that
/// names no shadow addresses the unnamed ("classic") shadow, which is never refused here.
/// Every other bound on the name — its length and its character set — is the MODEL's, and
/// is weighed at this service's front door before a handler runs (see [`BAD_REQUEST`]).
pub fn shadow_name_refusal(shadow_name: Option<&str>) -> Option<String> {
    let name = shadow_name?;
    if name.starts_with(RESERVED_SHADOW_PREFIX) && !SERVED_RESERVED_SHADOW_NAMES.contains(&name) {
        return Some(invalid_shadow_name(name));
    }
    None
}

/// The service's fixed refusal of a request its front door will not take at all: a value
/// outside a bound the model declares, or a required member the request left out.
///
/// Terse on purpose. Unlike the conditions a handler reports — each of which names the
/// node, the shadow or the limit at fault — the front-door refusal carries NOTHING of the
/// request: not the member, not the bound it crossed, and not the value the caller sent.
/// It is one sentence a client can match on whichever member of whichever operation was
/// at fault. See `crate::service::EmulatedService::override_refusal`, which is where this
/// service answers such a refusal.
pub const BAD_REQUEST: &str = "Bad Request";

/// The shadow-name key of the unnamed ("classic") shadow — the shadow a request that
/// carries no `name` query parameter addresses. The model constrains `shadowName` to
/// 1..64 characters, so the empty string can never collide with a named shadow.
pub const CLASSIC_SHADOW: &str = "";

/// The largest shadow state document this service accepts, in bytes. The AWS IoT Core
/// Device Shadow service quota "Maximum size of a JSON state document" is 8 KB; it
/// bounds the ACCUMULATED `state` node of a stored shadow, not just one request, so
/// an update whose merged result would exceed it is refused with the operation's
/// modelled `RequestEntityTooLargeException` and changes nothing.
pub const MAX_SHADOW_DOCUMENT_BYTES: usize = 8 * 1024;

// There is deliberately NO emulator-chosen ceiling on the request entity an update may
// carry, weighed before the document is parsed. The size verdict on a state document is
// the SERVICE's, built from the state the document carries and the published quota
// ([`json_document_too_large`]), and a second ceiling of the emulator's own would answer
// a document AWS refuses with that message in the emulator's own words instead — the
// caller would be told the limit is the emulator's ceiling rather than 8 KB. The entity
// is bounded where it is read instead: the transport buffers at most
// `vendor/server`'s `MAX_PRODUCTION_BODY_BYTES` (16 MiB) per request and answers a
// larger one 413 itself, and the payload is already wholly in memory by the time this
// handler runs, so parsing it to weigh its state costs a constant factor of a request
// that is already bounded.

/// The largest stored shadow document this service keeps, in bytes, counting the
/// `metadata` mirror and the version/timestamp alongside the `state` node that
/// [`MAX_SHADOW_DOCUMENT_BYTES`] bounds. Emulator-chosen: the metadata mirror has one
/// `{"timestamp": …}` leaf per state leaf, so it grows in proportion to a state node
/// that is already bounded, and this is the belt-and-braces cap that makes the whole
/// stored record — and therefore a `GetThingShadow` response — bounded outright.
pub const MAX_STORED_SHADOW_BYTES: usize = 64 * 1024;

/// How many shadow SLOTS this emulator keeps, across every thing and shadow name.
/// Emulator-chosen, for the same reason as [`MAX_RETAINED_TOPICS`]: both the thing name
/// and the shadow name come straight from the request, so without a cap a caller could
/// name a new shadow per request forever. An update of a shadow name that already has a
/// slot is never refused by this cap — including one whose document was deleted, since
/// the slot (and with it the version counter) outlives the document, so `DeleteThingShadow`
/// does NOT free a slot.
pub const MAX_SHADOWS: usize = 1024;

/// The largest message payload this service accepts, in bytes. The AWS IoT Core
/// message-broker quota "Maximum size of a message payload" is 128 KB, measured
/// inclusively: a payload of exactly this many bytes is accepted and one byte more is
/// refused with `RequestEntityTooLargeException` (413) — the entity is too large for the
/// service, which is what tells a publisher to split or shrink the message, as against a
/// malformed request. It bounds every message the broker takes: a `Publish` and a
/// `SendDirectMessage` alike.
pub const MAX_PUBLISH_PAYLOAD_BYTES: usize = 128 * 1024;

/// The service's rejection of a message payload over [`MAX_PUBLISH_PAYLOAD_BYTES`]:
/// fixed text naming the CEILING the message crossed and nothing else. The size the
/// request carried is deliberately absent — the broker states the one limit a publisher
/// has to shrink to, not the request it just refused, so the sentence is the same for
/// every over-size message and a caller parsing it reads one number.
pub fn payload_too_large(max_allowed: usize) -> String {
    format!("payload larger than {max_allowed} bytes")
}

/// The service's refusal of a Quality of Service level the broker does not deliver at,
/// naming the LEVEL the request asked for — the one thing the publisher has to change.
///
/// The broker delivers at QoS 0 and QoS 1 (`PublishRequest$qos` carries
/// `range {min: 0, max: 1}`, `smithy_query(query="operation", operation="Publish")`), so a
/// request asking for any other level asks for a delivery guarantee this service does not
/// offer rather than writing a malformed number. Fixed text apart from the level: `QoS `
/// and ` is currently not supported`.
pub fn unsupported_qos(qos: &str) -> String {
    format!("QoS {qos} is currently not supported")
}

/// The service's refusal of a `payloadFormatIndicator` the broker does not recognise.
///
/// The member is modelled as an enum of `UNSPECIFIED_BYTES` and `UTF8_DATA`
/// (`smithy_query(query="operation", operation="Publish")`), and it travels as an HTTP
/// header, so a client writes the value itself: one the enum does not admit announces a
/// payload format the broker cannot carry. Entirely fixed text, naming the indicator and not
/// the value the header carried.
pub const INVALID_PAYLOAD_FORMAT_INDICATOR: &str = "Invalid Payload Format Indicator";

/// The service's fixed refusal of a header documented to carry BASE64 that does not.
///
/// `correlationData` is "The base64-encoded binary data used by the sender of the request
/// message to identify which request the response message is for when it's received"
/// (`PublishRequest$correlationData`, `SendDirectMessageRequest$correlationData`), so a
/// header whose text is no base64 encoding carries no correlation data. Fixed text: neither
/// the member nor the text the caller sent is reflected back.
pub const INVALID_BASE64: &str = "Invalid Base64 string";

/// Why this service will not read the correlation data a request carried, or `None` when it
/// will — including for a request that carries none at all.
///
/// The member travels as the binary MQTT 5 Correlation Data property, which the API carries
/// base64-encoded in a header ([`INVALID_BASE64`]), so text that is no base64 encoding is the
/// malformed request it is rather than a message delivered with the caller's correlation data
/// silently replaced by that text. The rule holds wherever a request carries that member, so
/// both paths that deliver a message weigh it, and it is weighed on the REQUEST, before the
/// destination the message would be delivered to is resolved.
pub fn correlation_data_refusal(correlation_data: Option<&str>) -> Option<String> {
    let header = correlation_data?;
    ::aws_smithy_types::base64::decode(header)
        .err()
        .map(|_unreadable| INVALID_BASE64.to_string())
}

/// The service's fixed refusal of a `messageExpiry` the MQTT 5 property cannot carry.
///
/// "A user-defined integer value that represents the message expiry interval in seconds"
/// (`PublishRequest$messageExpiry`), which travels to a subscriber as MQTT 5's own Message
/// Expiry Interval property — a four-byte unsigned integer — so an interval outside what that
/// property holds is no interval the broker can publish with, rather than one clamped to the
/// widest it can carry. The member is modelled `long`, so the model itself does not bound it.
/// Fixed text: the bound is stated as the property's own width and the value is not named
/// back.
pub const INVALID_MESSAGE_EXPIRY: &str = "Message expiry interval must be an unsigned 4-byte integer";

/// Why this service will not publish with the message expiry interval a request asked for, or
/// `None` when it will — including for the modelled default of 0, which is the interval a
/// request that named none arrives with.
pub fn message_expiry_refusal(message_expiry: i64) -> Option<String> {
    u32::try_from(message_expiry)
        .is_err()
        .then(|| INVALID_MESSAGE_EXPIRY.to_string())
}

/// How many topics may hold a retained message at once, re-exported from the BROKER's own
/// retain store, which is where a retained message lives.
pub use ::service_common::iot_mqtt_broker::MAX_RETAINED_TOPICS;

/// The page size `ListSubscriptions` uses when the caller names no `maxResults`.
///
/// Source: `ListSubscriptionsRequest$maxResults`'s own documentation — "By default, this
/// is set to 20" (`smithy_query(query="operation", operation="ListSubscriptions")` gives
/// its modelled `range {min: 1, max: 200}`, which bounds what a caller may ask for).
pub const DEFAULT_SUBSCRIPTION_PAGE_SIZE: usize = 20;

/// The largest page `ListSubscriptions` answers with: the top of `maxResults`' modelled
/// range, so a caller cannot ask for more than the model allows.
pub const MAX_SUBSCRIPTION_PAGE_SIZE: usize = 200;

/// The page size `ListNamedShadowsForThing` uses when the caller gives no `pageSize`,
/// so one unparameterised request cannot return a page that grows with the number of
/// stored shadows. It is the top of the modelled `pageSize` range (1..100).
pub const DEFAULT_SHADOW_PAGE_SIZE: usize = 100;

/// The service's refusal of a page size the named-shadow listing will not page by, naming
/// the page size the request asked for — the one thing the caller has to change.
///
/// The bound is the model's own on that member (`range 1..100`,
/// `smithy_query(query="operation", operation="ListNamedShadowsForThing")`), and the listing
/// weighs the value it is given rather than addressing a resource by it, so the sentence
/// names the value instead of withholding it. Fixed text apart from the value:
/// `Invalid pageSize: `.
pub fn invalid_page_size(page_size: &str) -> String {
    format!("Invalid pageSize: {page_size}")
}

/// The service's refusal of a `pageSize` the named-shadow listing could not read as a page
/// size AT ALL — a query value that is not a value of the member's modelled `integer` type.
///
/// Entirely fixed text, and deliberately shorter than [`invalid_page_size`]: a value the
/// listing READ and then found outside the modelled range is named back to the caller,
/// while text that is no page size at all is answered with the member alone.
pub const UNREADABLE_PAGE_SIZE: &str = "Invalid pageSize";

/// The service's refusal of a `maxResults` the RETAINED-MESSAGE listing will not page by.
///
/// `detail` is what that listing says about the value: [`MAX_RESULTS_OUT_OF_RANGE`] for one
/// outside the member's modelled range (`range 1..200`,
/// `smithy_query(query="operation", operation="ListRetainedMessages")`), and the query value
/// itself for text that is no `maxResults` at all. Fixed text apart from that detail:
/// `Invalid maxResults value: `.
pub fn invalid_max_results(detail: &str) -> String {
    format!("Invalid maxResults value: {detail}")
}

/// What the retained-message listing says about a `maxResults` it read and found outside the
/// modelled range: a fixed phrase, carrying nothing of the request — the value is not named
/// back, only the parameter that was wrong.
pub const MAX_RESULTS_OUT_OF_RANGE: &str = "Invalid max results parameter";

/// The service's refusal of a `maxResults` the SUBSCRIPTION listing will not page by.
///
/// That listing's wording is its own and has no variable part at all — neither the value nor
/// a detail phrase — so one sentence states a `maxResults` outside the member's modelled
/// range (`range 1..200`,
/// `smithy_query(query="operation", operation="ListSubscriptions")`) and text that is no
/// `maxResults` at all alike. The trailing period is the sentence's.
pub const INVALID_SUBSCRIPTION_MAX_RESULTS: &str = "Invalid maxResults value.";

/// The service's refusal of a page token the named-shadow listing or the subscription
/// listing did not issue.
///
/// `nextToken` carries no bound the model can state — it is a listing's own opaque cursor
/// into its ordered keys (a thing's shadow names, a session's topic filters) — so each
/// listing weighs it itself and refuses one it cannot read as a cursor it issued. Entirely
/// fixed text: the token the caller sent is the caller's own opaque value and is not
/// reflected back, so no refusal states a cursor's contents. The retained-message listing
/// words the same condition in its own sentence ([`UNKNOWN_NEXT_TOKEN`]).
pub const INVALID_NEXT_TOKEN: &str = "Invalid nextToken";

/// The service's refusal of a page token the RETAINED-MESSAGE listing did not issue, which is
/// the one word `unknown`.
///
/// That listing's cursor is opaque too, and its sentence for one it cannot read is its own:
/// one word, naming neither the member nor the token nor a bound. Its wording is not
/// [`INVALID_NEXT_TOKEN`]'s, so this listing does not share a sentence with the others any
/// more than it shares one for its page size.
pub const UNKNOWN_NEXT_TOKEN: &str = "unknown";


/// The largest page `ListRetainedMessages` answers with, which is also the page size it
/// uses when a request names no `maxResults`: the top of that member's modelled range.
///
/// Source: `smithy_query(query="operation", operation="ListRetainedMessages")` — its
/// `maxResults` carries `range {min: 1, max: 200}`. Reusing the modelled ceiling as the
/// default is what keeps one unparameterised request from returning a page that grows
/// with the number of retained topics.
pub const MAX_RETAINED_MESSAGE_PAGE_SIZE: usize = 200;

/// One section (`desired` or `reported`) of a shadow document: the merged state and
/// the metadata mirror that carries each leaf's last-written timestamp.
#[derive(Debug, Clone, Default)]
pub struct ShadowSection {
    /// The section's state, always a JSON object.
    pub state: Map<String, Value>,
    /// The same tree with every leaf replaced by `{"timestamp": <epoch seconds>}`.
    pub metadata: Map<String, Value>,
}

/// A stored shadow document. A section is `None` while the shadow has never carried
/// it — that is what makes `state.desired` absent from the rendered document rather
/// than present and empty.
///
/// The document carries no version of its own: the version is the SLOT's
/// ([`ShadowSlot::version`]), because the counter outlives the document, and
/// [`Shadow::document`] is handed the version the slot stands at.
#[derive(Debug, Clone, Default)]
pub struct Shadow {
    pub desired: Option<ShadowSection>,
    pub reported: Option<ShadowSection>,
    /// When the document was last accepted, in epoch SECONDS — the unit shadow
    /// documents use for `timestamp` and for every metadata leaf.
    pub timestamp_secs: i64,
}

/// One shadow slot: everything the service keeps for a `(thingName, shadowName)`.
///
/// The slot exists from the first update of that shadow name and is never dropped: the
/// VERSION COUNTER lives here, so it survives `DeleteThingShadow`, which takes the
/// document away and consumes a version of its own. That is what makes the counter
/// monotone per shadow name — a device holding a version from before a delete is still
/// refused with `ConflictException` afterwards, and a recreated document resumes above
/// the deleted one instead of starting again at 1.
#[derive(Debug, Clone, Default)]
pub struct ShadowSlot {
    /// The highest version this shadow name has consumed: 0 before anything has, 1
    /// after the first accepted update, and one more for every accepted update and
    /// every delete.
    pub version: i64,
    /// The stored document, or `None` once it has been deleted.
    pub document: Option<Shadow>,
}

impl ShadowSlot {
    /// Consume the next version of this shadow name and answer it. The ONE place the
    /// counter moves, so no caller can move it by a different step.
    pub fn consume_version(&mut self) -> i64 {
        self.version += 1;
        self.version
    }
}

impl Shadow {
    /// Merge one update's `state.desired` / `state.reported` into this shadow, the way
    /// the Device Shadow service merges an update: objects merge key by key, a `null`
    /// leaf deletes that key, a `null` SECTION deletes the whole section, and any other
    /// value replaces what was there. Every leaf the patch writes takes `timestamp_secs`
    /// as its metadata timestamp; untouched leaves keep the timestamp they already had.
    pub fn apply(
        &mut self,
        desired: Option<&Value>,
        reported: Option<&Value>,
        timestamp_secs: i64,
    ) {
        for (patch, section) in [
            (desired, &mut self.desired),
            (reported, &mut self.reported),
        ] {
            let Some(patch) = patch else { continue };
            let target = section.get_or_insert_with(ShadowSection::default);
            match patch {
                Value::Object(patch) => merge_object(
                    &mut target.state,
                    &mut target.metadata,
                    patch,
                    timestamp_secs,
                ),
                // `null` written at the section itself retracts the WHOLE section, the
                // same rule one level up from a `null` leaf retracting one key: nothing
                // of it is left to merge into, and the empty section is dropped below.
                // No other non-object patch reaches here — the handler refuses it before
                // calling in — so this arm is the section-level retraction.
                _ => {
                    target.state.clear();
                    target.metadata.clear();
                }
            }
            // A patch that deleted every key leaves the section empty, and an empty
            // section is not part of the document.
            if target.state.is_empty() {
                *section = None;
            }
        }
    }

    /// The size of the state this shadow STORES, in bytes, as
    /// [`state_sections_bytes`] measures it: its `desired` and `reported` sections as
    /// canonical JSON, with the derived `delta` and the `metadata` mirror excluded.
    ///
    /// Serializing each section's map directly measures the same bytes
    /// `state_sections_bytes` would, without copying the section to wrap it in a
    /// `Value` first.
    pub fn state_bytes(&self) -> usize {
        [self.desired.as_ref(), self.reported.as_ref()]
            .into_iter()
            .flatten()
            .map(|section| {
                serde_json::to_string(&section.state)
                    .expect("a state section serializes to JSON")
                    .len()
            })
            .sum()
    }

    /// The shadow document as a client reads it: `state` (with `delta` derived now),
    /// `metadata`, `version` and `timestamp`. `version` is the slot's counter, which
    /// the caller passes in.
    pub fn document(&self, version: i64) -> Value {
        let mut state = Map::new();
        let mut metadata = Map::new();
        if let Some(desired) = &self.desired {
            state.insert("desired".to_string(), Value::Object(desired.state.clone()));
            metadata.insert(
                "desired".to_string(),
                Value::Object(desired.metadata.clone()),
            );
        }
        if let Some(reported) = &self.reported {
            state.insert("reported".to_string(), Value::Object(reported.state.clone()));
            metadata.insert(
                "reported".to_string(),
                Value::Object(reported.metadata.clone()),
            );
        }
        if let Some(delta) = self.delta() {
            state.insert("delta".to_string(), delta);
        }
        let mut document = Map::new();
        document.insert("state".to_string(), Value::Object(state));
        document.insert("metadata".to_string(), Value::Object(metadata));
        document.insert("version".to_string(), Value::from(version));
        document.insert("timestamp".to_string(), Value::from(self.timestamp_secs));
        Value::Object(document)
    }

    /// The desired state that `reported` does not already match — the `state.delta`
    /// node. `None` when there is nothing desired, or when everything desired is
    /// already reported.
    pub fn delta(&self) -> Option<Value> {
        let desired = Value::Object(self.desired.as_ref()?.state.clone());
        match &self.reported {
            // Nothing has been reported, so the whole desired state is outstanding.
            None => Some(desired),
            Some(reported) => delta(&desired, &Value::Object(reported.state.clone())),
        }
    }
}

/// The part of `desired` that `reported` does not match, compared leaf by leaf.
fn delta(desired: &Value, reported: &Value) -> Option<Value> {
    if desired == reported {
        return None;
    }
    match (desired, reported) {
        (Value::Object(desired), Value::Object(reported)) => {
            let mut out = Map::new();
            for (key, wanted) in desired {
                match reported.get(key) {
                    // Not reported at all: the whole desired subtree is outstanding.
                    None => {
                        out.insert(key.clone(), wanted.clone());
                    }
                    Some(have) => {
                        if let Some(difference) = delta(wanted, have) {
                            out.insert(key.clone(), difference);
                        }
                    }
                }
            }
            if out.is_empty() {
                None
            } else {
                Some(Value::Object(out))
            }
        }
        // Keys reported but not desired are never part of the delta, and a non-object
        // mismatch is outstanding as a whole.
        _ => Some(desired.clone()),
    }
}

/// Merge `patch` into `target`, keeping `meta` a mirror of `target` whose leaves are
/// `{"timestamp": timestamp_secs}`.
fn merge_object(
    target: &mut Map<String, Value>,
    meta: &mut Map<String, Value>,
    patch: &Map<String, Value>,
    timestamp_secs: i64,
) {
    for (key, value) in patch {
        match value {
            // A null leaf deletes the key, and its metadata with it.
            Value::Null => {
                target.remove(key);
                meta.remove(key);
            }
            Value::Object(sub) => {
                // An object patch merges into an object node, so a node that is
                // absent or holds a non-object becomes a fresh object first —
                // writing `{"a": {"b": 1}}` over `{"a": 7}` replaces the scalar, and
                // its metadata leaf goes with it rather than surviving beside the
                // new sub-tree.
                let branch = target
                    .entry(key.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                let replaced = !branch.is_object();
                if replaced {
                    *branch = Value::Object(Map::new());
                }
                let branch_meta = meta
                    .entry(key.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                if replaced || !branch_meta.is_object() {
                    *branch_meta = Value::Object(Map::new());
                }
                let emptied = {
                    let state = target
                        .get_mut(key)
                        .and_then(Value::as_object_mut)
                        .expect("the branch was just made an object");
                    let state_meta = meta
                        .get_mut(key)
                        .and_then(Value::as_object_mut)
                        .expect("the branch metadata was just made an object");
                    merge_object(state, state_meta, sub, timestamp_secs);
                    state.is_empty()
                };
                if emptied {
                    // Every key under this node was deleted, so the node goes too.
                    target.remove(key);
                    meta.remove(key);
                }
            }
            other => {
                target.insert(key.clone(), other.clone());
                meta.insert(key.clone(), metadata_for(other, timestamp_secs));
            }
        }
    }
}

/// The metadata mirror of one written value: the same shape, with each leaf replaced
/// by its write timestamp.
///
/// Every leaf is mirrored, a `null` one included: a leaf the caller wrote `null` is a
/// write of its own — the retraction of that key — and carries the instant it was
/// written like any other. What a `null` removes from the STORED state is decided by the
/// merge ([`merge_object`]) before it ever reaches here, so the mirror of a value always
/// has exactly that value's shape.
fn metadata_for(value: &Value, timestamp_secs: i64) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, member)| (key.clone(), metadata_for(member, timestamp_secs)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| metadata_for(item, timestamp_secs))
                .collect(),
        ),
        _ => {
            let mut leaf = Map::new();
            leaf.insert("timestamp".to_string(), Value::from(timestamp_secs));
            Value::Object(leaf)
        }
    }
}

/// The service's fixed answer when the addressed MQTT client has no session the broker
/// holds — the one condition every connection operation shares. The requirement is the
/// 404 and the `ResourceNotFoundException` identity; this is the service's constant
/// wording for it, which carries no request data.
pub const CLIENT_NOT_FOUND: &str =
    "The client ID is not found. Verify that the client is connected and try again";

/// The service's fixed refusal of a client id it will not address: the two rules a client
/// id has to satisfy, and what the caller must do about it.
///
/// Those rules are the ones the model declares on the `ClientId` shape the connection
/// operations bind as their `@httpLabel` — `length 1..128` and `pattern ^[^$]`, which
/// admits every character but a leading `$`
/// (`smithy_query(query="shape", shape="ClientId")`) — so one sentence covers a client id
/// that is too long and one in the reserved `$` namespace alike. Entirely fixed text: it
/// names neither the value the caller sent, nor the member it sat at, nor the expression
/// the member had to match.
pub const CLIENT_ID_NOT_VALID: &str = "This client ID isn't valid. Client IDs must not \
     exceed 128 characters and can't start with a dollar sign ($). Enter a different \
     client ID";

/// The service's fixed answer when a request names a thing this plane cannot resolve a
/// thing name from at all — one outside the bounds the model declares on `ThingName`
/// (`length 1..128`, `pattern ^[a-zA-Z0-9:_-]+$`,
/// `smithy_query(query="shape", shape="ThingName")`).
///
/// A SHADOW DOCUMENT request resolves the thing before it looks at the shadow, so a name
/// that resolves to no thing is reported as the ABSENT resource it addresses rather than as
/// a malformed request — see `crate::service::input_validation`. Fixed text: nothing of the
/// request is in it.
pub const INVALID_THING_NAME: &str = "Invalid thing name specified in request";

/// The service's refusal of a thing name on the route that weighs the NAME ITSELF before it
/// addresses anything — the named-shadow listing — naming the thing name the request
/// carried, which is the one thing the caller has to change.
///
/// The bounds are the model's own on `ThingName` (`length 1..128`,
/// `pattern ^[a-zA-Z0-9:_-]+$`, `smithy_query(query="shape", shape="ThingName")`), and a
/// name outside any of them is the malformed request it is rather than an absent thing, so
/// this sentence names the name instead of withholding it. Fixed text apart from the name:
/// `Invalid ThingName: ` and the double quotes around it.
pub fn malformed_thing_name(thing_name: &str) -> String {
    format!("Invalid ThingName: \"{thing_name}\"")
}

/// The service's fixed refusal of a `userProperties` header that carries no user-property
/// document. Fixed text: nothing of the header the caller sent is reflected back.
pub const INVALID_USER_PROPERTIES: &str = "Invalid JSON string for User Properties";

/// The service's fixed refusal of a user-property ENTRY that carries more than one property.
///
/// One entry of the document is one property: "A JSON string that contains an array of JSON
/// objects. … The following example userProperties parameter is a JSON string which
/// represents two User Properties: `[{"deviceName": "alpha"}, {"deviceCnt": "45"}]`"
/// (`PublishRequest$userProperties`) — two properties are two objects, each carrying one
/// name and value, so an object carrying several names spells no entry the service reads.
/// Fixed text: neither the entry, nor the names it carried, nor how many there were is
/// reflected back.
pub const ONLY_ONE_USER_PROPERTY: &str = "Only one User Property is allowed in single JSONObject";

/// Why this service will not read the user properties a request carried, or `None` when it
/// will — including for a request that carries none at all.
///
/// The member is a `@mediaType("application/json")` string bound to a header and documented
/// as "A JSON string that contains an array of JSON objects … you must encode the JSON string
/// to base64 format before adding it to the HTTP header" (`PublishRequest$userProperties`,
/// `SendDirectMessageRequest$userProperties`), so a header value that spells no such array
/// carries no user property and is the malformed request it is, rather than a message
/// delivered with the caller's properties silently dropped. ONE ENTRY of that array is ONE
/// property ([`ONLY_ONE_USER_PROPERTY`]), so an entry carrying several names is refused too:
/// taking the first, or all of them, would deliver properties the document does not spell.
/// The document the message would carry is read out of the header by the broker's own reader
/// of it ([`iot_mqtt_broker::wire::protocol::user_properties_of_header`], which is where the
/// two forms — the document itself and base64 of it — are told apart), and only what that
/// reader hands back is weighed here. The rule holds wherever a request carries that member,
/// so both paths that deliver a message weigh it, and it is weighed on the REQUEST, before
/// the destination the message would be delivered to is resolved.
pub fn user_properties_refusal(user_properties: Option<&str>) -> Option<String> {
    let header = user_properties?;
    let document = iot_mqtt_broker::wire::protocol::user_properties_of_header(header);
    let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(&document) else {
        return Some(INVALID_USER_PROPERTIES.to_string());
    };
    entries
        .iter()
        .any(|entry| entry.as_object().is_some_and(|names| names.len() > 1))
        .then(|| ONLY_ONE_USER_PROPERTY.to_string())
}

/// The service's answer when a `SendDirectMessage` asked for delivery confirmation and the
/// addressed client holds no connection that could give one.
///
/// `confirmation=true` means the service delivers at QoS 1 and answers only once the
/// RECEIVING CLIENT has sent a PUBACK. A client whose session the broker holds but whose
/// connection is closed has no transport to acknowledge over — the message waits on its
/// persistent session for the client's return — so the modelled 504 is the honest answer
/// rather than a 200 that claims a confirmation nothing produced.
pub const NO_DELIVERY_CONFIRMATION: &str =
    "this emulator holds the client's session but serves no MQTT connection it could \
     acknowledge the delivery over, so no delivery confirmation can be received";

/// The service's answer when the message WAS written to the client's connection and the
/// client did not acknowledge it in time: the condition the modelled
/// `GatewayTimeoutException` states — "The delivery confirmation was not received from the
/// client within the specified timeout period"
/// (`smithy_query(query="operation", operation="SendDirectMessage")`).
pub const DELIVERY_NOT_CONFIRMED: &str =
    "The delivery confirmation was not received from the client within the specified \
     timeout period.";

/// How long a `SendDirectMessage` asking for delivery confirmation waits for the client's
/// PUBACK, for the `timeout` the request carried.
///
/// Source: `SendDirectMessageRequest$timeout`'s own documentation — "the maximum time, in
/// seconds, to wait for a delivery confirmation (PUBACK) from the receiving client …
/// Valid range: 1 to 15 seconds. Default value: 5 seconds"
/// (`smithy_query(query="doc", shape="SendDirectMessageRequest", member="timeout")`). A
/// request that carries no timeout of its own carries the member's modelled default of 0,
/// which names no wait, so it waits the documented default.
pub fn confirmation_timeout(requested_seconds: i32) -> std::time::Duration {
    let seconds = if requested_seconds < MIN_CONFIRMATION_TIMEOUT_SECONDS {
        DEFAULT_CONFIRMATION_TIMEOUT_SECONDS
    } else {
        requested_seconds.min(MAX_CONFIRMATION_TIMEOUT_SECONDS)
    };
    std::time::Duration::from_secs(seconds as u64)
}

/// The bounds and the default of that wait, as the member documents them (see
/// [`confirmation_timeout`]).
pub const MIN_CONFIRMATION_TIMEOUT_SECONDS: i32 = 1;
/// See [`MIN_CONFIRMATION_TIMEOUT_SECONDS`].
pub const MAX_CONFIRMATION_TIMEOUT_SECONDS: i32 = 15;
/// See [`MIN_CONFIRMATION_TIMEOUT_SECONDS`].
pub const DEFAULT_CONFIRMATION_TIMEOUT_SECONDS: i32 = 5;

/// The service's refusal of a `timeout` it will not wait for a delivery confirmation for.
///
/// The bound is the one the member DOCUMENTS rather than one the model declares — "Valid
/// range: 1 to 15 seconds" (`SendDirectMessageRequest$timeout`) carries no `@range` trait —
/// so it is weighed by the operation that reads the request rather than at the front door,
/// and the sentence states the two limits it is weighed against. Fixed text apart from
/// those: the value the caller sent is not named back, and one sentence covers a value
/// outside the range and text that is no integer at all, since both break the one rule the
/// member states.
pub fn invalid_timeout(min_seconds: i32, max_seconds: i32) -> String {
    format!("Invalid timeout value. Must be an integer between {min_seconds} and {max_seconds}")
}

/// Why this service will not wait the `timeout` a request carried, or `None` when it will —
/// including for a request that carries none, which asks for the documented default
/// ([`confirmation_timeout`]).
///
/// `requested` is the text the request BOUND to the member, which is what tells a timeout the
/// caller asked for from one it left out: the member carries a modelled default of 0, so a
/// deserialized 0 is both "no timeout" and "a timeout of zero seconds", and only the request
/// line says which. A value outside the documented range, and text that is no value of the
/// member's modelled `integer` type, break the same rule and are refused in the same
/// sentence; the member's own modelled default
/// ([`UNSPECIFIED_CONFIRMATION_TIMEOUT_SECONDS`]) names no wait at all, so it is the request
/// that asks for the documented default rather than one outside the range.
pub fn timeout_refusal(requested: Option<&str>) -> Option<String> {
    let requested = requested?;
    let within = requested.parse::<i32>().is_ok_and(|seconds| {
        seconds == UNSPECIFIED_CONFIRMATION_TIMEOUT_SECONDS
            || (MIN_CONFIRMATION_TIMEOUT_SECONDS..=MAX_CONFIRMATION_TIMEOUT_SECONDS)
                .contains(&seconds)
    });
    (!within).then(|| {
        invalid_timeout(
            MIN_CONFIRMATION_TIMEOUT_SECONDS,
            MAX_CONFIRMATION_TIMEOUT_SECONDS,
        )
    })
}

/// The value the `timeout` member carries when a request asks for no wait of its own: the
/// member's modelled default (`default: 0`,
/// `smithy_query(query="operation", operation="SendDirectMessage")`).
///
/// It names no wait at all rather than a wait of zero seconds, which is why a request
/// carrying it asks for the documented default ([`DEFAULT_CONFIRMATION_TIMEOUT_SECONDS`])
/// and is not refused against the documented range.
pub const UNSPECIFIED_CONFIRMATION_TIMEOUT_SECONDS: i32 = 0;

/// The lifecycle disconnect reason a disconnect the SERVICE performed carries — which is
/// what `DeleteConnection` is, as against a client closing its own connection
/// (`CLIENT_INITIATED_DISCONNECT`). One of the reasons AWS IoT Core's lifecycle-event
/// `disconnectReason` takes, read from the broker's own vocabulary so the record and the
/// disconnect event report the same reason.
pub use ::service_common::iot_mqtt_broker::lifecycle::SERVER_INITIATED_DISCONNECT;

/// The MQTT session a client id is held under, the message one carries and the live
/// connection one holds, together with how long a disconnected client's connection
/// information is reported and how many messages a session queues: all of them facts about
/// the BROKER's sessions, which live in the shared store
/// ([`::service_common::iot_mqtt_broker`]) because the broker that holds them is neither
/// this service nor the control plane.
pub use ::service_common::iot_mqtt_broker::{
    DirectMessage, LiveConnection, MqttSession, DISCONNECT_INFORMATION_RETENTION_MILLIS,
    MAX_QUEUED_SESSION_MESSAGES,
};
/// The broker itself, re-exported: the store this service's connection operations read and
/// write, and the MQTT wire a client of it speaks — so a test of this emulator reaches
/// both through the service whose operations report on them.
pub use ::service_common::iot_mqtt_broker;

/// Per-service state for com-amazonaws-iotdataplane-iotmoonrakerservice. A handler reaches it through [`service_state`].
#[derive(Debug, Default)]
pub struct ComAmazonawsIotdataplaneIotmoonrakerserviceState {
    /// Shadow slots keyed by `(thingName, shadowName)`; [`CLASSIC_SHADOW`] is the
    /// unnamed shadow's key.
    pub shadows: BTreeMap<(String, String), ShadowSlot>,
}

impl ComAmazonawsIotdataplaneIotmoonrakerserviceState {
    /// The NAMED shadows of `thing_name` that hold a document, in stable key order. The
    /// classic shadow is not a named shadow, so it is never listed.
    pub fn named_shadows_for_thing(&self, thing_name: &str) -> Vec<String> {
        self.shadows
            .iter()
            .filter(|((thing, name), slot)| {
                thing == thing_name && name != CLASSIC_SHADOW && slot.document.is_some()
            })
            .map(|((_, name), _)| name.clone())
            .collect()
    }

    /// The document stored under `key` and the version its slot stands at, or `None`
    /// when no document is stored there — whether the shadow never existed or its
    /// document was deleted.
    pub fn stored_shadow(&self, key: &(String, String)) -> Option<(&Shadow, i64)> {
        let slot = self.shadows.get(key)?;
        slot.document.as_ref().map(|document| (document, slot.version))
    }

    /// The version `key` stands at: the last version it consumed, which is what a
    /// conditional update must state and 0 for a shadow name nothing has written yet.
    /// A delete consumes one too, so this does not fall back after a delete.
    pub fn shadow_version(&self, key: &(String, String)) -> i64 {
        self.shadows.get(key).map_or(0, |slot| slot.version)
    }
}

/// The shadow-name key a request addresses: the request's `name`, or
/// [`CLASSIC_SHADOW`] when it names none.
pub fn shadow_key(thing_name: &str, shadow_name: Option<&str>) -> (String, String) {
    (
        thing_name.to_string(),
        shadow_name.unwrap_or(CLASSIC_SHADOW).to_string(),
    )
}

/// Now, in epoch seconds — the unit a shadow document's `timestamp` carries.
pub fn now_secs() -> i64 {
    duration_since_epoch().as_secs() as i64
}

/// Now, in epoch milliseconds — the unit `lastModifiedTime` carries.
pub fn now_millis() -> i64 {
    duration_since_epoch().as_millis() as i64
}

fn duration_since_epoch() -> std::time::Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// This service's store in the shared engine: call it with a handler's `&*self.engine`.
///
/// Answer `None` with a modelled server error, never with a fresh engine.
pub fn service_state<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<ComAmazonawsIotdataplaneIotmoonrakerserviceState>> {
    (engine as &dyn ::std::any::Any)
        .downcast_ref::<::engine::InMemoryEngine>()
        .map(::engine::InMemoryEngine::state::<ComAmazonawsIotdataplaneIotmoonrakerserviceState>)
}

/// The BROKER's store in the shared engine: the sessions the connection operations report
/// on, which an MQTT CONNECT on the published endpoint opens and this service's
/// `DeleteConnection` closes.
///
/// It is not this service's own store, and not the control plane's: the broker holds the
/// sessions, the control plane publishes the address a device opens one at, and this plane
/// reports on them, so the three read ONE store
/// ([`::service_common::iot_mqtt_broker`]). Answer `None` with a modelled server error,
/// never with a store of this handler's own.
pub fn broker<Eng: Send + Sync + 'static>(
    engine: &Eng,
) -> Option<::engine::ServiceState<::service_common::iot_mqtt_broker::MqttBrokerState>> {
    ::service_common::iot_mqtt_broker::broker_state(engine)
}
