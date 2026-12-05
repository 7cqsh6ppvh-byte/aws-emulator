// SPDX-License-Identifier: CC0-1.0

//! The ADMISSION of a direct-message send: which requests this service takes, which it
//! refuses, and what it says about each — end to end over HTTP.
//!
//! Every case drives the real restJson1 wire through the `MultiServiceRouter` the
//! production front door uses, so routing, the body reader, the input walk, the handler
//! and the HTTP status are all exercised, and the bodies are sent as TEXT so that what a
//! caller wrote — including the whitespace it wrote between the tokens — is what the
//! service reads.
//!
//! The rules under test, each asserted over a SET of inputs rather than one request:
//!
//! * a send states its destinations in ONE of the two maps a message request carries them
//!   in, so a request stating destinations in both is refused with the class's fixed text
//!   and nothing is resolved;
//! * a destination named by an ADDRESS states the channel to deliver over, so an entry of
//!   that map stating none names no destination — and a send whose maps hold no
//!   destination at all is refused with the no-destination text;
//! * the message configuration is not a member this service requires: a send stating none
//!   is served, and every destination's outcome is still computed from the application's
//!   state;
//! * a token no enumerated type of the model accepts is a READING failure, answered as the
//!   modelled client-error class with the reader's own sentence — the type, the token, the
//!   members that type accepts and where in the submitted document the reading stopped —
//!   and not as a constraint-framework refusal;
//! * a request whose method and URI name no operation of the model is refused by the layer
//!   that could not place it, with that layer's own status and sentence.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every case in this suite signs for; the suite asserts admission, not ARNs.
const REGION: &str = "us-east-1";

/// The modelled client-error class this service refuses a request it will not serve with.
const BAD_REQUEST: &str = "BadRequestException";

/// The text this service refuses a send stating destinations in both maps with, written
/// out here independently of the code under test.
const ONE_DESTINATION_MAP: &str = "Specify one map of addresses or endpoints. Not both.";

/// The text it refuses a send naming no destination with, written out the same way.
const NO_DESTINATIONS: &str = "No Addresses or Endpoints to send to";

/// The text the layer in front of this service refuses a request it cannot place on an
/// operation with, written out the same way.
const UNAUTHORIZABLE_REQUEST: &str = "Unable to determine service/operation name to be authorized";

/// The members of `ChannelType` in the order the reader's own lookup lists them, as the
/// crate's unit test pins that walk over the type's value set
/// (`smithy_query(query="shape",shape="ChannelType")` lists the set itself).
const CHANNEL_TYPE_AS_LISTED: &str = "IN_APP, ADM, APNS_VOIP, GCM, VOICE, APNS_VOIP_SANDBOX, APNS, SMS, PUSH, BAIDU, EMAIL, CUSTOM, APNS_SANDBOX";

/// The same listing for `Action` (`smithy_query(query="shape",shape="Action")`).
const ACTION_AS_LISTED: &str = "OPEN_APP, DEEP_LINK, URL";

/// And for `MessageType` (`smithy_query(query="shape",shape="MessageType")`).
const MESSAGE_TYPE_AS_LISTED: &str = "TRANSACTIONAL, PROMOTIONAL";

/// What one request was answered with.
struct Reply {
    status: u16,
    /// The error class the wire names, for a failure that names one.
    error_type: Option<String>,
    body: Value,
}

impl Reply {
    /// The text the body carries under the member this service's modelled failures use,
    /// or under the one the layer ahead of it writes.
    fn message(&self) -> Option<&str> {
        self.body["Message"]
            .as_str()
            .or_else(|| self.body["message"].as_str())
    }
}

/// A mounted emulator holding one shared engine, exactly as the router builds it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The suite signs nothing: it asserts service behaviour, not SigV4.
        router.set_request_authentication(false);
        router.register_service(service_com_amazonaws_pinpoint_pinpoint::EmulatedService::new(
            engine,
        ));
        Self { router }
    }

    /// Dispatch one request whose body is sent exactly as written.
    async fn call(&self, method: &str, uri: &str, body: Option<&str>) -> Reply {
        let payload = body.map_or_else(Bytes::new, |text| Bytes::from(text.to_string()));
        let request = ::http::Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            // The routing key: Pinpoint's sigv4 signing name is `mobiletargeting`.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/mobiletargeting/aws4_request, SignedHeaders=host, Signature=0000"
                ),
            )
            .body(payload)
            .expect("a well-formed test request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string);
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_type,
            body,
        }
    }

    /// Create one application and return its minted id.
    async fn create_app(&self, name: &str) -> String {
        let reply = self
            .call("POST", "/v1/apps", Some(&json!({"Name": name}).to_string()))
            .await;
        assert_eq!(
            reply.status, 201,
            "CreateApp must answer 201, got {:?}",
            reply.body
        );
        reply.body["Id"]
            .as_str()
            .expect("CreateApp answers with the minted Id")
            .to_string()
    }

    /// One direct send, with the body sent exactly as written.
    async fn send(&self, app: &str, body: &str) -> Reply {
        self.call("POST", &format!("/v1/apps/{app}/messages"), Some(body))
            .await
    }
}

/// The text this service answers with for a channel `channel_type` that `app` has not
/// enabled, written out here independently of the code under test.
fn expected_channel_not_found(channel_type: &str, app: &str) -> String {
    format!(
        "{channel_type} channel not found. Please enable the {channel_type} channel for this application {app}."
    )
}

/// The whole sentence the reader states for `token` at `type_name`, with `accepted` as it
/// lists that type's members and the position it stopped at.
fn expected_unreadable_token(
    type_name: &str,
    token: &str,
    accepted: &str,
    line: usize,
    column: usize,
) -> String {
    format!(
        "Cannot deserialize value of type `{type_name}` from String \"{token}\": not one of \
         the values accepted for Enum class: [{accepted}]\nLine {line}, column {column}"
    )
}

/// RULE: a send states its destinations in ONE of the two maps, so a request stating
/// destinations in both is refused with the class's fixed text — whatever the maps hold.
/// The rows differ in how many destinations each map states, which map states which
/// channel, and whether the endpoints named exist.
#[tokio::test]
async fn a_send_stating_destinations_in_both_maps_is_refused() {
    let emulator = Emulator::new();
    let app = emulator.create_app("both-maps").await;
    let reply = emulator
        .call(
            "PUT",
            &format!("/v1/apps/{app}/endpoints/known"),
            Some(&json!({"Address": "token-known", "ChannelType": "BAIDU"}).to_string()),
        )
        .await;
    assert_eq!(
        reply.status, 202,
        "UpdateEndpoint must answer 202, got {:?}",
        reply.body
    );

    let rows: &[(&str, Value)] = &[
        (
            "one address and one endpoint that exists",
            json!({
                "Addresses": {"token-a": {"ChannelType": "GCM"}},
                "Endpoints": {"known": {}},
                "MessageConfiguration": {"GCMMessage": {"Body": "b"}},
            }),
        ),
        (
            "one address and one endpoint that does not",
            json!({
                "Addresses": {"token-a": {"ChannelType": "SMS"}},
                "Endpoints": {"never-written": {}},
                "MessageConfiguration": {"DefaultMessage": {"Body": "b"}},
            }),
        ),
        (
            "several of each",
            json!({
                "Addresses": {
                    "token-a": {"ChannelType": "GCM"},
                    "token-b": {"ChannelType": "EMAIL"},
                },
                "Endpoints": {"known": {}, "never-written": {}},
                "MessageConfiguration": {"DefaultMessage": {"Body": "b"}},
            }),
        ),
        (
            "both maps and no message configuration at all",
            json!({
                "Addresses": {"token-a": {"ChannelType": "VOICE"}},
                "Endpoints": {"known": {}},
            }),
        ),
    ];

    for (case, request) in rows {
        let reply = emulator.send(&app, &request.to_string()).await;
        assert_eq!(
            (reply.status, reply.error_type.as_deref(), reply.message()),
            (400, Some(BAD_REQUEST), Some(ONE_DESTINATION_MAP)),
            "case {case:?}: expected the one-map refusal, got {} {:?} {:?}",
            reply.status,
            reply.error_type,
            reply.body
        );
    }

    // The rule is about the maps that STATE destinations: a map stating none beside one
    // that does is not two sets of destinations, so that send is served.
    let reply = emulator
        .send(
            &app,
            &json!({
                "Addresses": {},
                "Endpoints": {"known": {}},
                "MessageConfiguration": {"BaiduMessage": {"Body": "b"}},
            })
            .to_string(),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "an empty map beside a stated one is one set of destinations, got {} {:?}",
        reply.status, reply.body
    );
}

/// RULE: a send whose maps hold no destination at all is refused with the no-destination
/// text. The rows span the ways a request can state none: neither map, a map stating
/// nothing, and an addresses map whose entries name no channel to deliver over.
#[tokio::test]
async fn a_send_naming_no_destination_is_refused() {
    let emulator = Emulator::new();
    let app = emulator.create_app("no-destination").await;

    let rows: &[(&str, Value)] = &[
        (
            "neither map",
            json!({"MessageConfiguration": {"DefaultMessage": {"Body": "b"}}}),
        ),
        (
            "both maps stating nothing",
            json!({
                "Addresses": {},
                "Endpoints": {},
                "MessageConfiguration": {"DefaultMessage": {"Body": "b"}},
            }),
        ),
        (
            "the addresses map alone, stating nothing",
            json!({"Addresses": {}, "MessageConfiguration": {"DefaultMessage": {"Body": "b"}}}),
        ),
        (
            "the endpoints map alone, stating nothing",
            json!({"Endpoints": {}, "MessageConfiguration": {"DefaultMessage": {"Body": "b"}}}),
        ),
        (
            "one address naming no channel",
            json!({
                "Addresses": {"token-a": {}},
                "MessageConfiguration": {"DefaultMessage": {"Body": "b"}},
            }),
        ),
        (
            "several addresses, none naming a channel",
            json!({
                "Addresses": {"token-a": {}, "token-b": {"BodyOverride": "b"}},
                "MessageConfiguration": {"DefaultMessage": {"Body": "b"}},
            }),
        ),
        (
            "no body member at all",
            json!({}),
        ),
    ];

    for (case, request) in rows {
        let reply = emulator.send(&app, &request.to_string()).await;
        assert_eq!(
            (reply.status, reply.error_type.as_deref(), reply.message()),
            (400, Some(BAD_REQUEST), Some(NO_DESTINATIONS)),
            "case {case:?}: expected the no-destination refusal, got {} {:?} {:?}",
            reply.status,
            reply.error_type,
            reply.body
        );
    }
}

/// RULE: a destination named by an address states the channel to deliver over — one
/// stating none names no destination, so it is no part of the send and nothing is
/// reported for it, while the ones that state a channel are each answered. The rows are
/// several channels, each beside an address that names none.
#[tokio::test]
async fn a_destination_named_by_address_states_the_channel_to_deliver_over() {
    let emulator = Emulator::new();
    let app = emulator.create_app("addressed-destinations").await;

    for channel in ["GCM", "SMS", "EMAIL", "CUSTOM"] {
        let stated = format!("states-{channel}");
        let unstated = format!("unstated-{channel}");
        let reply = emulator
            .send(
                &app,
                &json!({
                    "Addresses": {
                        stated.clone(): {"ChannelType": channel},
                        unstated.clone(): {"BodyOverride": "no channel here"},
                    },
                    "MessageConfiguration": {"DefaultMessage": {"Body": "b"}},
                })
                .to_string(),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {channel}: a send with one stated destination is served, got {} {:?}",
            reply.status, reply.body
        );
        assert!(
            reply.body["Result"][&stated].is_object(),
            "case {channel}: the destination stating a channel is answered, got {:?}",
            reply.body
        );
        assert!(
            reply.body["Result"][&unstated].is_null(),
            "case {channel}: the address stating no channel names no destination, got {:?}",
            reply.body
        );
    }
}

/// RULE: the message configuration is not a member this service requires — a send stating
/// none is served, and each destination's outcome is still computed from the application's
/// state. The rows are the channels the API configures as a channel of the application,
/// none of which this application has enabled, plus one channel that has no channel
/// resource at all to enable.
#[tokio::test]
async fn a_send_stating_no_message_configuration_is_served() {
    let emulator = Emulator::new();
    let app = emulator.create_app("no-configuration").await;

    // (channel, the destination's delivery status, its downstream status code)
    let rows: &[(&str, &str, i64)] = &[
        ("GCM", "PERMANENT_FAILURE", 404),
        ("APNS", "PERMANENT_FAILURE", 404),
        ("BAIDU", "PERMANENT_FAILURE", 404),
        ("SMS", "PERMANENT_FAILURE", 404),
        ("VOICE", "PERMANENT_FAILURE", 404),
        ("EMAIL", "PERMANENT_FAILURE", 404),
        // No channel resource to enable, so the send is not gated on one: what it lacks
        // is a message for the destination's channel.
        ("CUSTOM", "PERMANENT_FAILURE", 400),
    ];

    for (channel, delivery_status, status_code) in rows {
        let address = format!("token-{channel}");
        let reply = emulator
            .send(
                &app,
                &json!({"Addresses": {address.clone(): {"ChannelType": channel}}}).to_string(),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {channel}: a send stating no message configuration is served, got {} {:?}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.body["ApplicationId"].as_str(),
            Some(app.as_str()),
            "case {channel}: the response names the application of the request path, got {:?}",
            reply.body
        );
        assert!(
            reply.body["RequestId"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "case {channel}: the response names the request it answers, got {:?}",
            reply.body
        );
        let outcome = reply.body["Result"][&address].clone();
        assert_eq!(
            (
                outcome["DeliveryStatus"].as_str(),
                outcome["StatusCode"].as_i64()
            ),
            (Some(*delivery_status), Some(*status_code)),
            "case {channel}: expected {delivery_status}/{status_code}, got {outcome:?}"
        );
        if *status_code == 404 {
            assert_eq!(
                outcome["StatusMessage"].as_str(),
                Some(expected_channel_not_found(channel, &app).as_str()),
                "case {channel}: expected the channel-not-found text, got {outcome:?}"
            );
        }
    }
}

/// RULE: a token no enumerated type of the model accepts is a reading failure: the
/// modelled client-error class, with the reader's own sentence naming the type, the token,
/// the members that type accepts and where in the document it read the token begins —
/// never the constraint framework's clause nor a class the operation does not model.
///
/// The rows span what the rule generalises over: three enumerated types at three depths of
/// one payload, and one document written three ways — compact, with blanks after the
/// punctuation, and over several lines — which the reader reports one position for,
/// because the whitespace between tokens is no part of any of them. The columns are
/// counted by hand over each document as read.
#[tokio::test]
async fn an_unreadable_enum_token_is_refused_as_the_reader_reports_it() {
    let emulator = Emulator::new();
    let app = emulator.create_app("unreadable-tokens").await;

    // (case, the body as written, the type, the token, the accepted members, the column)
    let rows: &[(&str, &str, &str, &str, &str, usize)] = &[
        (
            "a channel type, compact",
            r#"{"Addresses":{"a":{"ChannelType":"TELEGRAPH"}},"MessageConfiguration":{}}"#,
            "ChannelType",
            "TELEGRAPH",
            CHANNEL_TYPE_AS_LISTED,
            34,
        ),
        (
            "the same document with blanks after its punctuation",
            r#"{"Addresses": {"a": {"ChannelType": "TELEGRAPH"}}, "MessageConfiguration": {}}"#,
            "ChannelType",
            "TELEGRAPH",
            CHANNEL_TYPE_AS_LISTED,
            34,
        ),
        (
            "the same document over several lines",
            "{\n  \"Addresses\": {\n    \"a\": {\"ChannelType\": \"TELEGRAPH\"}\n  },\n  \"MessageConfiguration\": {}\n}",
            "ChannelType",
            "TELEGRAPH",
            CHANNEL_TYPE_AS_LISTED,
            34,
        ),
        (
            "a push notification's tap action",
            r#"{"Addresses":{"a":{"ChannelType":"APNS"}},"MessageConfiguration":{"APNSMessage":{"Action":"SHAKE_DEVICE"}}}"#,
            "Action",
            "SHAKE_DEVICE",
            ACTION_AS_LISTED,
            91,
        ),
        (
            "a text message's type",
            r#"{"Addresses":{"a":{"ChannelType":"SMS"}},"MessageConfiguration":{"SMSMessage":{"MessageType":"URGENT"}}}"#,
            "MessageType",
            "URGENT",
            MESSAGE_TYPE_AS_LISTED,
            94,
        ),
    ];

    for (case, body, type_name, token, accepted, column) in rows {
        let reply = emulator.send(&app, body).await;
        let expected = expected_unreadable_token(type_name, token, accepted, 1, *column);
        assert_eq!(
            (reply.status, reply.error_type.as_deref(), reply.message()),
            (400, Some(BAD_REQUEST), Some(expected.as_str())),
            "case {case:?}: expected the reader's own refusal, got {} {:?} {:?}",
            reply.status,
            reply.error_type,
            reply.body
        );
    }

    // A token the type DOES accept is read, so the same document is served.
    let reply = emulator
        .send(
            &app,
            r#"{"Addresses":{"a":{"ChannelType":"GCM"}},"MessageConfiguration":{}}"#,
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "a token the type accepts is read, got {} {:?}",
        reply.status, reply.body
    );
}

/// RULE: a request whose method and URI name no operation of the model is refused by the
/// layer that derives the action to authorize from that pair: it can name no action, so
/// the answer is that layer's authorization failure with its own fixed sentence — not a
/// report that this emulator has yet to build something. The rows are several methods no
/// operation binds the messages path under, and paths the model binds no operation to at
/// all.
#[tokio::test]
async fn a_request_naming_no_operation_is_refused_by_the_layer_that_could_not_place_it() {
    let emulator = Emulator::new();
    let app = emulator.create_app("unrouted").await;
    let messages = format!("/v1/apps/{app}/messages");

    let rows: &[(&str, &str, &str)] = &[
        ("a method no operation binds the send path under", "PUT", &messages),
        ("another such method", "DELETE", &messages),
        ("a third such method", "PATCH", &messages),
        ("reading the send path", "GET", &messages),
        ("a path the model binds nothing to", "POST", "/v1/not-a-modelled-resource"),
        ("reading such a path", "GET", "/v1/apps/not/a/resource/of/this/model"),
    ];

    for (case, method, uri) in rows {
        let reply = emulator.call(method, uri, Some("{}")).await;
        assert_eq!(
            (reply.status, reply.message()),
            (403, Some(UNAUTHORIZABLE_REQUEST)),
            "case {case:?}: expected the authorization layer's refusal, got {} {:?}",
            reply.status,
            reply.body
        );
        assert!(
            reply
                .error_type
                .as_deref()
                .is_some_and(|class| !class.is_empty()),
            "case {case:?}: that refusal names its class on the wire, got {:?}",
            reply.error_type
        );
    }

    // The method the model DOES bind that path under is served by the operation.
    let reply = emulator
        .send(
            &app,
            &json!({
                "Addresses": {"token-a": {"ChannelType": "CUSTOM"}},
                "MessageConfiguration": {"DefaultMessage": {"Body": "b"}},
            })
            .to_string(),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "the bound method is served, got {} {:?}",
        reply.status, reply.body
    );
}
