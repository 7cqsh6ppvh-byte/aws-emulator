// SPDX-License-Identifier: CC0-1.0

//! WHAT an Event API's data plane answers a call it does not serve — the status, the class
//! and the sentence of every refusal the HTTP endpoint and the real-time socket word.
//!
//! The rules these cases assert, each one level above the call that showed it:
//!
//! > * A publish or a subscribe the plane does not AUTHORIZE — no material presented,
//! >   material of a provider the API did not configure for that call, or a channel whose
//! >   channel namespace the API does not hold — is refused HTTP 401 (a `subscribe_error`
//! >   frame on the socket) carrying exactly one error that names
//! >   `UnauthorizedException` and states NOTHING else: no sentence, and nothing about
//! >   whether the namespace exists.
//! > * A channel is addressed as a path of at most five segments, each of at most fifty
//! >   characters; one outside that form is refused `BadRequestException` "Invalid Channel
//! >   Format" (HTTP 400 on the publish route, a `subscribe_error` on the socket) before
//! >   anything of the API is resolved, and an answer that refuses the call carries no
//! >   `successful` member at all.
//! > * One publish carries at most five events; one past that is refused with the fixed
//! >   text stating the LIMIT, under the class the endpoint it arrived on words a refusal
//! >   in — the publish route's `BadRequestException`, the real-time protocol's
//! >   `InvalidInputError` — and however many events it carried.
//! > * A value the request carried that is not an event is reported under `failed` at its
//! >   own position, with the error NAME of its class as `code` — never a status — while
//! >   its siblings publish at theirs.
//! > * A refusal of one OPERATION on the real-time socket carries the real-time protocol's
//! >   own vocabulary: an operation id this connection holds no subscription under is
//! >   `UnknownOperationError` naming that id, and an id already in use is
//! >   `DuplicatedOperationError`.
//! > * A connection's material is judged in the PROTOCOL: the opening handshake completes
//! >   whatever it carried, an unauthorized `connection_init` is answered one error frame
//! >   carrying the class, the sentence and the status, and the endpoint then closes the
//! >   socket normally (1000).
//! > * A channel namespace's `onSubscribe` handler runs in a runtime that binds `util`, so
//! >   a handler calling `util.unauthorized()` refuses the subscribe with the denial AppSync
//! >   words for the channel it addressed, and the refusal carries nothing of the emulator's
//! >   own evaluator.
//!
//! The rows span what each rule generalises over: which material a call presents, whether
//! the namespace exists and which modes it overrides, the segment count and segment length
//! of a channel, the number of events a publish carries, which positions of a batch are not
//! events and in which way, which endpoint the call was made on, and both ways a handler
//! reaches `util`.

use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

use futures_util::{SinkExt, StreamExt};

use crate::event_api_data_plane::{
    appsync, auth_subprotocols, connected, connection_acked, create_configured_event_api,
    create_event_api, create_namespace, create_namespace_body, delivered, emulator, exchange,
    handshake, offered_subprotocols, post_with_fields, publish, quiet, ClientSocket, EventApi,
};

/// The class AppSync names an unauthorized call on this plane under; the service's own copy
/// is `service::event_api::UNAUTHORIZED_ERROR_TYPE`.
const UNAUTHORIZED: &str = "UnauthorizedException";

/// The sentence it states where it states one at all — on the real-time connection's own
/// refusal (`service::event_api::UNAUTHORIZED_MESSAGE`).
const UNAUTHORIZED_MESSAGE: &str = "You are not authorized to make this call.";

/// The class a malformed call on this plane earns.
const BAD_REQUEST: &str = "BadRequestException";

/// How a channel outside the form a channel path takes is refused.
const INVALID_CHANNEL_FORMAT: &str = "Invalid Channel Format";

/// How a publish carrying more events than one may is refused: fixed text naming the LIMIT.
/// The real-time protocol words the same refusal in its own terms, under its own class.
const EVENTS_LIMIT: &str = "Input exceeded 5 event limit";
const INVALID_INPUT: &str = "InvalidInputError";
const SOCKET_EVENTS_LIMIT: &str = "input exceeded 5 event limit";

/// How a value that is not an event is reported: the class and the sentence of that
/// failure.
const INVALID_EVENT: &str = "InvalidEventException";
const INVALID_EVENT_MESSAGE: &str = "Event should be a valid JSON string.";

/// How many events one publish carries, and the form of a channel path — the bounds the
/// rows below are written around (`service::event_api::publish::MAX_EVENTS_PER_PUBLISH`,
/// `state::event_data_plane::CHANNEL_MAX_SEGMENTS` /
/// `…::CHANNEL_SEGMENT_MAX_CHARACTERS`).
const MAX_EVENTS: usize = 5;
const MAX_SEGMENTS: usize = 5;
const MAX_SEGMENT_CHARACTERS: usize = 50;

/// The status a completed opening handshake carries (RFC 6455 §4.1), and the close status
/// of a normal closure (§7.4.1).
const SWITCHING_PROTOCOLS: u16 = 101;
const NORMAL_CLOSURE: u16 = 1000;

/// How long a case waits for one frame: generous for a loaded test machine, and bounded so
/// a case that will never be answered fails instead of hanging.
const FRAME_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// An `eventConfig` set up for BOTH providers, with every default mode `API_KEY`: the seam
/// for a namespace that overrides one of those defaults with `AWS_IAM`, which an auth mode
/// may only name because the API configured that provider.
fn both_providers() -> Value {
    json!({
        "authProviders": [{"authType": "API_KEY"}, {"authType": "AWS_IAM"}],
        "connectionAuthModes": [{"authType": "API_KEY"}],
        "defaultPublishAuthModes": [{"authType": "API_KEY"}],
        "defaultSubscribeAuthModes": [{"authType": "API_KEY"}],
    })
}

/// The error entries one answer or frame carries, in the order it states them.
fn error_entries(case: &str, document: &Value) -> Vec<Value> {
    document["errors"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected an errors list, got {document}"))
}

/// Those entries as the pairs a client dispatches on: the class, and the sentence when the
/// entry carries one at all.
fn errors(case: &str, document: &Value) -> Vec<(String, Option<String>)> {
    error_entries(case, document)
        .iter()
        .map(|entry| {
            (
                entry["errorType"].as_str().unwrap_or_default().to_string(),
                entry
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            )
        })
        .collect()
}

/// Assert `document` is a refusal carrying exactly one `UnauthorizedException` entry and
/// nothing else at all: no sentence on the entry, and no member of the envelope beside the
/// list of errors.
fn assert_bare_unauthorized(case: &str, document: &Value) {
    let entries = error_entries(case, document);
    assert_eq!(
        entries.len(),
        1,
        "case {case:?}: expected exactly one error, got {document}"
    );
    let members: Vec<&String> = entries[0]
        .as_object()
        .map(|entry| entry.keys().collect())
        .unwrap_or_default();
    assert_eq!(
        members,
        vec!["errorType"],
        "case {case:?}: the entry names its class and states nothing else, got {document}"
    );
    assert_eq!(
        entries[0]["errorType"].as_str(),
        Some(UNAUTHORIZED),
        "case {case:?}: expected the class {UNAUTHORIZED:?}, got {document}"
    );
}

/// POST one publish to the HTTP endpoint, carrying `fields` as the material it presents.
async fn publish_body(
    case: &str,
    api: &EventApi,
    body: &Value,
    fields: &[(&str, &str)],
) -> (u16, Value) {
    post_with_fields(case, api, "/event", "POST", body, fields).await
}

/// One event as a publish carries it: "a JSON string".
fn event(payload: &Value) -> Value {
    json!(payload.to_string())
}

#[tokio::test]
async fn every_unauthorized_publish_names_its_class_and_states_nothing_else() {
    let router = emulator();
    let api = create_configured_event_api(&router, "Refusal_bodies", both_providers()).await;
    create_namespace(&router, &api.api_id, "open", None).await;
    // A namespace whose publish modes are AWS_IAM alone: an API key authorizes no publish
    // to its channels, whatever the API's own default says.
    create_namespace_body(
        &router,
        &api.api_id,
        json!({"name": "ironclad", "publishAuthModes": [{"authType": "AWS_IAM"}]}),
    )
    .await;

    let events = vec![event(&json!({"m": "a"}))];
    let key = api.api_key.clone();
    /// One unauthorized publish: the channel it addresses and the material it presents.
    struct Row<'a> {
        case: &'a str,
        channel: &'a str,
        fields: Vec<(&'a str, &'a str)>,
    }
    let rows = vec![
        Row {
            case: "no material at all",
            channel: "/open/room",
            fields: Vec::new(),
        },
        Row {
            case: "an api key this API never minted",
            channel: "/open/room",
            fields: vec![("x-api-key", "da2-nosuchkeyatallnosuchkey")],
        },
        Row {
            case: "a key against a namespace whose publish modes are AWS_IAM only",
            channel: "/ironclad/room",
            fields: vec![("x-api-key", key.as_str())],
        },
        Row {
            case: "a live key on a channel whose namespace was never created",
            channel: "/undeclared/room",
            fields: vec![("x-api-key", key.as_str())],
        },
        Row {
            case: "no material on a channel whose namespace was never created",
            channel: "/undeclared/room",
            fields: Vec::new(),
        },
        Row {
            case: "a live key on a channel naming the namespace alone, undeclared",
            channel: "/undeclared",
            fields: vec![("x-api-key", key.as_str())],
        },
    ];
    for row in rows {
        let case = row.case;
        let (status, body) = publish_body(
            case,
            &api,
            &json!({"channel": row.channel, "events": events.clone()}),
            &row.fields,
        )
        .await;
        assert_eq!(
            status, 401,
            "case {case:?}: an unauthorized publish is refused 401, got {status} {body}"
        );
        assert_bare_unauthorized(case, &body);
        assert!(
            body.get("successful").is_none() && body.get("failed").is_none(),
            "case {case:?}: a refused publish reports no event at all, got {body}"
        );
    }

    // The refusal is the CONFIGURATION's and not a fixed answer: once the namespace states
    // the provider the material belongs to, the very same publish is served.
    let case = "the same key once the namespace's publish modes name API_KEY";
    let updated = appsync(
        &router,
        "POST",
        &format!("/v2/apis/{}/channelNamespaces/ironclad", api.api_id),
        Some(json!({"publishAuthModes": [{"authType": "API_KEY"}]})),
    )
    .await;
    assert_eq!(
        updated.0, 200,
        "case {case:?}: UpdateChannelNamespace must answer 200, got {:?}",
        updated.1
    );
    let (status, body) = publish_body(
        case,
        &api,
        &json!({"channel": "/ironclad/room", "events": events.clone()}),
        &[("x-api-key", key.as_str())],
    )
    .await;
    assert_eq!(
        (status, body["successful"].as_array().map(Vec::len)),
        (200, Some(1)),
        "case {case:?}: expected the publish to be served, got {status} {body}"
    );
}

#[tokio::test]
async fn a_subscribe_the_plane_does_not_authorize_is_refused_the_same_way() {
    let router = emulator();
    let api = create_configured_event_api(&router, "Refusal_subscribes", both_providers()).await;
    create_namespace(&router, &api.api_id, "open", None).await;
    // The same override, on the SUBSCRIBE modes this time.
    create_namespace_body(
        &router,
        &api.api_id,
        json!({"name": "ironclad", "subscribeAuthModes": [{"authType": "AWS_IAM"}]}),
    )
    .await;

    // The rows span what the refusal generalises over: a namespace that was never created,
    // one created with modes the connection's material does not belong to, and the channel
    // that IS authorized — which must still be admitted.
    let rows: &[(&str, &str, bool)] = &[
        ("a channel of a namespace that was never created", "/undeclared/room", false),
        ("the namespace segment alone, undeclared", "/undeclared", false),
        (
            "a channel whose namespace subscribes only AWS_IAM callers",
            "/ironclad/room",
            false,
        ),
        ("a channel of a namespace that takes the API's default", "/open/room", true),
    ];
    let mut socket = connected("the suite's subscriber", &api).await;
    for (case, channel, admitted) in rows {
        let frame = exchange(
            case,
            &mut socket,
            &json!({"type": "subscribe", "id": format!("sub-{channel}"), "channel": channel}),
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: a subscribe must be answered"));
        if *admitted {
            assert_eq!(
                frame["type"].as_str(),
                Some("subscribe_success"),
                "case {case:?}: the authorized channel must be subscribed, got {frame}"
            );
            continue;
        }
        assert_eq!(
            frame["type"].as_str(),
            Some("subscribe_error"),
            "case {case:?}: an unauthorized subscribe is refused, got {frame}"
        );
        assert_bare_unauthorized(case, &frame);
    }
}

#[tokio::test]
async fn a_channel_outside_the_form_a_path_takes_is_refused_on_both_endpoints() {
    let router = emulator();
    let api = create_event_api(&router, "Channel_forms").await;
    create_namespace(&router, &api.api_id, "open", None).await;

    let longest = "s".repeat(MAX_SEGMENT_CHARACTERS);
    let over_long = "s".repeat(MAX_SEGMENT_CHARACTERS + 1);
    // The rows span the segment COUNT up to the bound, at it and past it, and the segment
    // LENGTH at one under the bound, at it and past it — on the namespace's own segment as
    // much as on a later one.
    let rows: Vec<(String, String, bool)> = vec![
        ("the namespace alone".to_string(), "/open".to_string(), true),
        ("two segments".to_string(), "/open/a".to_string(), true),
        (
            format!("{MAX_SEGMENTS} segments, the most a path carries"),
            "/open/a/b/c/d".to_string(),
            true,
        ),
        (
            format!("{} segments, one past the most", MAX_SEGMENTS + 1),
            "/open/a/b/c/d/e".to_string(),
            false,
        ),
        (
            format!("{} segments", MAX_SEGMENTS + 2),
            "/open/a/b/c/d/e/f".to_string(),
            false,
        ),
        (
            format!("a segment of {} characters", MAX_SEGMENT_CHARACTERS - 1),
            format!("/open/{}", "s".repeat(MAX_SEGMENT_CHARACTERS - 1)),
            true,
        ),
        (
            format!("a segment of {MAX_SEGMENT_CHARACTERS} characters, the longest one"),
            format!("/open/{longest}"),
            true,
        ),
        (
            format!("a segment of {} characters", MAX_SEGMENT_CHARACTERS + 1),
            format!("/open/{over_long}"),
            false,
        ),
        (
            "a namespace segment one character too long".to_string(),
            format!("/{over_long}/a"),
            false,
        ),
    ];

    for (case, channel, served) in &rows {
        let case = case.as_str();
        let (status, body) = publish(
            case,
            &api,
            channel,
            &[json!({"m": "a"})],
            Some(&api.api_key),
        )
        .await;
        if *served {
            assert_eq!(
                (status, body["successful"].as_array().map(Vec::len)),
                (200, Some(1)),
                "case {case:?} ({channel:?}): a channel of this form is served, got {status} \
                 {body}"
            );
            continue;
        }
        assert_eq!(
            (status, errors(case, &body)),
            (
                400,
                vec![(BAD_REQUEST.to_string(), Some(INVALID_CHANNEL_FORMAT.to_string()))]
            ),
            "case {case:?} ({channel:?}): expected the form refusal, got {status} {body}"
        );
        assert!(
            body.get("successful").is_none(),
            "case {case:?} ({channel:?}): a refused publish reports no accepted event, got \
             {body}"
        );
    }

    // The same channels over the real-time socket: the publish a client makes on its own
    // socket and the subscribe it asks for are refused by the same reading of the form.
    let mut socket = connected("the suite's own socket", &api).await;
    for (case, channel, served) in &rows {
        let case = case.as_str();
        let published = exchange(
            case,
            &mut socket,
            &json!({
                "type": "publish",
                "id": "pub-1",
                "channel": channel,
                "events": [event(&json!({"m": "a"}))],
            }),
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: a publish must be answered"));
        let subscribed = exchange(
            case,
            &mut socket,
            &json!({"type": "subscribe", "id": format!("sub-{case}"), "channel": channel}),
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: a subscribe must be answered"));
        if *served {
            assert_eq!(
                (published["type"].as_str(), subscribed["type"].as_str()),
                (Some("publish_success"), Some("subscribe_success")),
                "case {case:?} ({channel:?}): a channel of this form is served on the socket, \
                 got {published} and {subscribed}"
            );
            continue;
        }
        assert_eq!(
            (
                published["type"].as_str(),
                errors(case, &published),
                subscribed["type"].as_str(),
                errors(case, &subscribed),
            ),
            (
                Some("error"),
                vec![(BAD_REQUEST.to_string(), Some(INVALID_CHANNEL_FORMAT.to_string()))],
                Some("subscribe_error"),
                vec![(BAD_REQUEST.to_string(), Some(INVALID_CHANNEL_FORMAT.to_string()))],
            ),
            "case {case:?} ({channel:?}): expected the form refusal on both messages, got \
             {published} and {subscribed}"
        );
    }
}

#[tokio::test]
async fn a_publish_past_the_event_limit_is_refused_in_the_fixed_text_of_that_limit() {
    let router = emulator();
    let api = create_event_api(&router, "Event_limits").await;
    create_namespace(&router, &api.api_id, "open", None).await;
    let channel = "/open/room";

    // The rows span the count up to the limit, at it, one past it and far past it: the
    // sentence is the same fixed text whichever of them was sent.
    for count in [1_usize, 3, MAX_EVENTS, MAX_EVENTS + 1, MAX_EVENTS + 2, 10] {
        let case = format!("a publish carrying {count} events");
        let case = case.as_str();
        let events: Vec<Value> = (0..count).map(|turn| json!({"turn": turn})).collect();
        let (status, body) = publish(case, &api, channel, &events, Some(&api.api_key)).await;
        if count <= MAX_EVENTS {
            assert_eq!(
                (status, body["successful"].as_array().map(Vec::len)),
                (200, Some(count)),
                "case {case:?}: a publish within the limit reports every event, got {status} \
                 {body}"
            );
            continue;
        }
        assert_eq!(
            (status, errors(case, &body)),
            (
                400,
                vec![(BAD_REQUEST.to_string(), Some(EVENTS_LIMIT.to_string()))]
            ),
            "case {case:?}: expected the limit refusal, got {status} {body}"
        );
        assert!(
            body.get("successful").is_none(),
            "case {case:?}: a refused publish reports no accepted event, got {body}"
        );
        assert!(
            !body.to_string().contains(&count.to_string()),
            "case {case:?}: the sentence states the limit and not what the request carried, \
             got {body}"
        );
    }

    // The same limit over the socket, answered on the publish's own frame.
    let mut socket = connected("a publish over the socket", &api).await;
    for count in [MAX_EVENTS, MAX_EVENTS + 1] {
        let case = format!("a publish of {count} events over the socket");
        let case = case.as_str();
        let events: Vec<Value> = (0..count)
            .map(|turn| event(&json!({"turn": turn})))
            .collect();
        let frame = exchange(
            case,
            &mut socket,
            &json!({"type": "publish", "id": "pub-1", "channel": channel, "events": events}),
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: a publish must be answered"));
        if count <= MAX_EVENTS {
            assert_eq!(
                frame["type"].as_str(),
                Some("publish_success"),
                "case {case:?}: a publish within the limit is served, got {frame}"
            );
            continue;
        }
        assert_eq!(
            (frame["type"].as_str(), errors(case, &frame)),
            (
                Some("error"),
                vec![(
                    INVALID_INPUT.to_string(),
                    Some(SOCKET_EVENTS_LIMIT.to_string())
                )]
            ),
            "case {case:?}: expected the limit refusal on the frame, got {frame}"
        );
    }
}

/// One batch of a publish: which values it carries, which positions are no event at all,
/// and what a subscriber on the channel must receive.
struct EventRow {
    case: &'static str,
    /// The values the request's `events` list carries, in order.
    events: Vec<Value>,
    /// The 0-based positions the answer must report under `failed`.
    failed_at: Vec<u64>,
    /// The payloads the subscription must receive, in order.
    published: Vec<Value>,
}

#[tokio::test]
async fn a_value_that_is_not_an_event_fails_under_its_class_while_its_siblings_publish() {
    let router = emulator();
    let api = create_event_api(&router, "Event_values").await;
    create_namespace(&router, &api.api_id, "open", None).await;
    let channel = "/open/room";
    let mut socket = connected("the suite's subscriber", &api).await;
    let subscribed = exchange(
        "the suite's subscriber",
        &mut socket,
        &json!({"type": "subscribe", "id": "sub-1", "channel": channel}),
    )
    .await;
    assert_eq!(
        subscribed.as_ref().map(|frame| frame["type"].clone()),
        Some(json!("subscribe_success")),
        "the subscriber must be subscribed, got {subscribed:?}"
    );

    // The rows span WHICH positions of a batch are not events, in WHICH way a value fails
    // to be one — a string that is not a document, a value that is not a string at all —
    // and the batch that carries no such value.
    let rows: Vec<EventRow> = vec![
        EventRow {
            case: "the recorded case: a malformed event between two valid siblings",
            events: vec![
                event(&json!({"turn": 0})),
                json!("{not json at all"),
                event(&json!({"turn": 2})),
            ],
            failed_at: vec![1],
            published: vec![json!({"turn": 0}), json!({"turn": 2})],
        },
        EventRow {
            case: "a value that is not a string at all, first in the batch",
            events: vec![json!(7), event(&json!({"turn": 1}))],
            failed_at: vec![0],
            published: vec![json!({"turn": 1})],
        },
        EventRow {
            case: "both ends of a full batch",
            events: vec![
                json!("{"),
                event(&json!({"turn": 1})),
                event(&json!({"turn": 2})),
                event(&json!({"turn": 3})),
                json!({"turn": 4}),
            ],
            failed_at: vec![0, 4],
            published: vec![json!({"turn": 1}), json!({"turn": 2}), json!({"turn": 3})],
        },
        EventRow {
            case: "a batch every value of which is an event",
            events: vec![event(&json!({"turn": 0}))],
            failed_at: Vec::new(),
            published: vec![json!({"turn": 0})],
        },
    ];
    for row in rows {
        let (case, failed_at, delivered_payloads) = (row.case, row.failed_at, row.published);
        let (status, body) = publish_body(
            case,
            &api,
            &json!({"channel": channel, "events": row.events}),
            &[("x-api-key", api.api_key.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a batch one of whose values is no event is still served, got \
             {status} {body}"
        );
        let failed = body["failed"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            failed
                .iter()
                .map(|entry| entry["index"].as_u64().unwrap_or(u64::MAX))
                .collect::<Vec<u64>>(),
            failed_at,
            "case {case:?}: expected failures at {failed_at:?}, got {body}"
        );
        for entry in &failed {
            assert_eq!(
                (
                    entry["code"].as_str(),
                    entry["message"].as_str(),
                    entry["identifier"].as_str().map(str::len),
                ),
                (Some(INVALID_EVENT), Some(INVALID_EVENT_MESSAGE), Some(36)),
                "case {case:?}: a failed entry names its class as a NAME and states the \
                 sentence of that class, got {entry}"
            );
        }
        let successful = body["successful"].as_array().cloned().unwrap_or_default();
        let positions: Vec<u64> = successful
            .iter()
            .map(|entry| entry["index"].as_u64().unwrap_or(u64::MAX))
            .collect();
        assert!(
            positions.iter().all(|index| !failed_at.contains(index)),
            "case {case:?}: an event that failed is not also reported accepted, got {body}"
        );
        let received = delivered(case, &mut socket, delivered_payloads.len()).await;
        assert_eq!(
            received, delivered_payloads,
            "case {case:?}: expected {delivered_payloads:?} delivered, got {received:?}"
        );
        quiet(case, "no event the publish could not read", &mut socket).await;
    }
}

#[tokio::test]
async fn the_realtime_socket_refuses_an_operation_id_in_the_protocols_own_vocabulary() {
    let router = emulator();
    let api = create_event_api(&router, "Operation_ids").await;
    create_namespace(&router, &api.api_id, "open", None).await;
    let case = "the connection's own subscriptions";
    let mut socket = connected(case, &api).await;

    // One subscription this connection really holds, and one id whose subscribe was
    // REFUSED — an unsubscribe for either of the latter is an unknown operation.
    let held = exchange(
        case,
        &mut socket,
        &json!({"type": "subscribe", "id": "held", "channel": "/open/room"}),
    )
    .await;
    assert_eq!(
        held.as_ref().map(|frame| frame["type"].clone()),
        Some(json!("subscribe_success")),
        "the held subscription must be recorded, got {held:?}"
    );
    let refused = exchange(
        case,
        &mut socket,
        &json!({"type": "subscribe", "id": "never-held", "channel": "/undeclared/room"}),
    )
    .await;
    assert_eq!(
        refused.as_ref().map(|frame| frame["type"].clone()),
        Some(json!("subscribe_error")),
        "the subscribe to an undeclared namespace must be refused, got {refused:?}"
    );

    // The rows span what the refusal generalises over: an id never subscribed at all, one
    // whose subscribe was refused, and one the connection held and has already given up.
    let unsubscribed = exchange(
        case,
        &mut socket,
        &json!({"type": "unsubscribe", "id": "held"}),
    )
    .await;
    assert_eq!(
        unsubscribed.as_ref().map(|frame| frame["type"].clone()),
        Some(json!("unsubscribe_success")),
        "the held subscription must be given up, got {unsubscribed:?}"
    );
    for id in ["never-subscribed", "never-held", "held", "another-id"] {
        let case = format!("an unsubscribe naming {id:?}");
        let case = case.as_str();
        let frame = exchange(
            case,
            &mut socket,
            &json!({"type": "unsubscribe", "id": id}),
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: an unsubscribe must be answered"));
        assert_eq!(
            (frame["type"].as_str(), errors(case, &frame)),
            (
                Some("unsubscribe_error"),
                vec![(
                    "UnknownOperationError".to_string(),
                    Some(format!("Unknown operation id {id}")),
                )]
            ),
            "case {case:?}: expected the protocol's own unknown-operation refusal, got {frame}"
        );
        assert_eq!(
            frame["id"].as_str(),
            Some(id),
            "case {case:?}: the refusal names the operation the client asked about, got {frame}"
        );
    }

    // An id already in use: the second subscribe under one id is refused, and the first
    // subscription stands.
    for id in ["twice", "again"] {
        let case = format!("a second subscribe under the id {id:?}");
        let case = case.as_str();
        let first = exchange(
            case,
            &mut socket,
            &json!({"type": "subscribe", "id": id, "channel": "/open/room"}),
        )
        .await;
        assert_eq!(
            first.as_ref().map(|frame| frame["type"].clone()),
            Some(json!("subscribe_success")),
            "case {case:?}: the first subscribe under that id must be recorded, got {first:?}"
        );
        let second = exchange(
            case,
            &mut socket,
            &json!({"type": "subscribe", "id": id, "channel": "/open/other"}),
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: a subscribe must be answered"));
        assert_eq!(
            (
                second["type"].as_str(),
                errors(case, &second)
                    .into_iter()
                    .map(|(class, _)| class)
                    .collect::<Vec<String>>(),
            ),
            (
                Some("subscribe_error"),
                vec!["DuplicatedOperationError".to_string()]
            ),
            "case {case:?}: expected the protocol's own duplicated-operation refusal, got \
             {second}"
        );
    }
}

#[tokio::test]
async fn an_unauthorized_connection_is_refused_in_the_protocol_and_then_closed() {
    let router = emulator();
    let api = create_event_api(&router, "Connection_refusals").await;
    let other = create_event_api(&router, "Connection_other").await;
    create_namespace(&router, &api.api_id, "open", None).await;

    // The rows span what the connection's judgement generalises over: no material at all,
    // a key this API never minted, a live key of ANOTHER API, and material of a provider
    // this API configured for no connection.
    let signature = "AWS4-HMAC-SHA256 Credential=AKIAEMULATOR/20260101/us-west-2/appsync/\
                     aws4_request, SignedHeaders=host, Signature=0000";
    let rows: Vec<(&str, String)> = vec![
        ("no material at all", offered_subprotocols(&api.http, None)),
        (
            "a key this API never minted",
            offered_subprotocols(&api.http, Some("da2-nosuchkeyatallnosuchkey")),
        ),
        (
            "a live key of another API",
            offered_subprotocols(&api.http, Some(&other.api_key)),
        ),
        (
            "material of a provider configured for no connection",
            auth_subprotocols(&json!({"host": api.http, "Authorization": signature})),
        ),
    ];
    for (case, subprotocols) in &rows {
        let case = *case;
        let mut socket = handshake(case, &api, "/event/realtime", subprotocols)
            .await
            .unwrap_or_else(|status| {
                panic!(
                    "case {case:?}: the opening handshake is completed whatever the material, \
                     got {status} rather than {SWITCHING_PROTOCOLS}"
                )
            });
        let refusal = send_and_read(case, &mut socket, &json!({"type": "connection_init"})).await;
        assert_eq!(
            refusal,
            json!({"type": "connection_error", "errors": [{
                "errorType": UNAUTHORIZED,
                "message": UNAUTHORIZED_MESSAGE,
                "errorCode": 401,
            }]}),
            "case {case:?}: expected the refusal frame an unauthorized connection_init earns, \
             got {refusal}"
        );
        assert_eq!(
            close_status(case, &mut socket).await,
            Some(NORMAL_CLOSURE),
            "case {case:?}: the endpoint closes the socket normally once the refusal is written"
        );
    }

    // The material the API DID configure is acked on the very same endpoint, so what the
    // rows above show is the judgement and not a refusal of every connection.
    let case = "a live key of this API";
    assert!(
        connection_acked(
            case,
            &api,
            &offered_subprotocols(&api.http, Some(&api.api_key))
        )
        .await,
        "case {case:?}: the configured provider's material must be acked"
    );
}

#[tokio::test]
async fn a_handler_that_calls_util_unauthorized_refuses_the_subscribe_it_decided_on() {
    let router = emulator();
    let api = create_event_api(&router, "Handler_denials").await;
    // The rows span both ways a handler reaches the runtime's `util` — the bare name the
    // runtime binds and the module import — plus the handler that ADMITS a subscribe, so
    // what the denial shows is the handler's decision and not a namespace that refuses
    // everything.
    let rows: &[(&str, &str, &str, bool)] = &[
        (
            "a handler denying through the name the runtime binds",
            "guarded",
            "export function onSubscribe(ctx) { util.unauthorized() }",
            false,
        ),
        (
            "a handler denying through the module import",
            "imported",
            "import { util } from '@aws-appsync/utils';\n\
             export function onSubscribe(ctx) { util.unauthorized() }",
            false,
        ),
        (
            "a handler denying only the channel it was given",
            "selective",
            "export function onSubscribe(ctx) { \
               if (ctx.info.channel.path.endsWith('/shut')) { util.unauthorized() } \
             }",
            false,
        ),
        (
            "a handler that admits the subscribe",
            "admitting",
            "export function onSubscribe(ctx) { }",
            true,
        ),
    ];
    for (_case, namespace, code, _admitted) in rows {
        create_namespace(&router, &api.api_id, namespace, Some(code)).await;
    }
    let mut socket = connected("the suite's subscriber", &api).await;
    for (case, namespace, _code, admitted) in rows {
        let case = *case;
        let channel = format!("/{namespace}/shut");
        let frame = exchange(
            case,
            &mut socket,
            &json!({"type": "subscribe", "id": *namespace, "channel": channel}),
        )
        .await
        .unwrap_or_else(|| panic!("case {case:?}: a subscribe must be answered"));
        if *admitted {
            assert_eq!(
                frame["type"].as_str(),
                Some("subscribe_success"),
                "case {case:?}: a handler that admits the subscribe records it, got {frame}"
            );
            continue;
        }
        assert_eq!(
            (frame["type"].as_str(), errors(case, &frame)),
            (
                Some("subscribe_error"),
                vec![(
                    "Unauthorized".to_string(),
                    Some(format!("Not authorized to access channel {channel}")),
                )]
            ),
            "case {case:?}: expected the denial the handler decided, got {frame}"
        );
        let stated = frame.to_string();
        for leak in ["util is not defined", "channel-namespace-handlers", "ReferenceError"] {
            assert!(
                !stated.contains(leak),
                "case {case:?}: the refusal carries nothing of the evaluator ({leak:?}), got \
                 {frame}"
            );
        }
    }

    // The channel a selective handler does NOT deny is subscribed on the same namespace.
    let case = "the channel the selective handler admits";
    let frame = exchange(
        case,
        &mut socket,
        &json!({"type": "subscribe", "id": "open-channel", "channel": "/selective/open"}),
    )
    .await
    .unwrap_or_else(|| panic!("case {case:?}: a subscribe must be answered"));
    assert_eq!(
        frame["type"].as_str(),
        Some("subscribe_success"),
        "case {case:?}: the handler denied another channel, not this one, got {frame}"
    );
}

/// Send one message and read the next TEXT frame, under this suite's own deadline.
async fn send_and_read(case: &str, socket: &mut ClientSocket, message: &Value) -> Value {
    socket
        .send(Message::Text(message.to_string().into()))
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the message must be sent, got {error}"));
    match tokio::time::timeout(FRAME_DEADLINE, socket.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => serde_json::from_str(text.as_str())
            .unwrap_or_else(|error| panic!("case {case:?}: a frame must be a document: {error}")),
        other => panic!("case {case:?}: expected one text frame, got {other:?}"),
    }
}

/// The close status the endpoint ended the socket with, or `None` when it ended it some
/// other way.
async fn close_status(case: &str, socket: &mut ClientSocket) -> Option<u16> {
    match tokio::time::timeout(FRAME_DEADLINE, socket.next()).await {
        Ok(Some(Ok(Message::Close(frame)))) => frame.map(|frame| u16::from(frame.code)),
        Ok(other) => panic!("case {case:?}: expected a close frame, got {other:?}"),
        Err(_elapsed) => panic!("case {case:?}: the endpoint must close the socket"),
    }
}
