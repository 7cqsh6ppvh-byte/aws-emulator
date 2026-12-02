// SPDX-License-Identifier: CC0-1.0

//! What this signaling plane's REQUEST VALIDATION applies, and what it does not — driven
//! over the wire through the same `MultiServiceRouter` `core/router` builds, so each case
//! covers routing, the validator ahead of the service, the handler and serialization.
//!
//! The rule these cases assert, one level above the recorded exchange:
//!
//! > A member's modelled `@pattern` is a CLIENT-SIDE hint on this surface: a value whose
//! > characters it does not admit is SERVED, on either route and whichever member carries
//! > it, and so is a relayed `MessagePayload` past its modelled MAXIMUM. Every other
//! > modelled requirement IS applied, by the layer AHEAD of the service: a body member
//! > outside its `@length` bounds, or outside an enumerated type's value set, is refused
//! > HTTP 400 under the error code `BadRequestException` — a shape this service's model does
//! > not declare — with the whole body being the fixed sentence
//! > `{"message": "Invalid request body"}`, which names neither the member, nor the limit,
//! > nor the value sent. What the service's own code cannot USE it refuses itself, in its own
//! > modelled wording: a `ChannelARN` it cannot parse is 400 `InvalidArgumentException`
//! > `"Invalid Channel ARN !"`.
//!
//! and, for the route that relays a payload:
//!
//! > `SendAlexaOfferToMaster` answers 200 CARRYING its `Answer` for every offer the channel
//! > accepts and no connected master peer answered: the channel's own answer to that offer,
//! > built from the offer the caller sent, recorded against the channel and read back out of
//! > that record.
//!
//! The rows span what the rule generalises over: the characters a value strays outside its
//! class by, the member carrying it, both routes, each member that declares a `@length`
//! bound, that bound itself and one character past it.

use std::sync::Arc;

use bytes::Bytes;
use engine::InMemoryEngine;
use service_com_amazonaws_kinesisvideosignaling_awsacuitysignalingservice as signaling;
use signaling::state::session::PeerConnection;
use signaling::state::{
    ComAmazonawsKinesisvideosignalingAwsacuitysignalingserviceState as SignalingState,
    SignalingChannel,
};
use smithy_server_runtime::MultiServiceRouter;

const GET_ICE_SERVER_CONFIG: &str = "/v1/get-ice-server-config";
const SEND_ALEXA_OFFER_TO_MASTER: &str = "/v1/send-alexa-offer-to-master";

/// The channel every case addresses, registered the way the Kinesis Video control plane's
/// `CreateSignalingChannel` registers one.
const ARN: &str = "arn:aws:kinesisvideo:us-east-1:123456789012:channel/validated/1700000000";

/// The error code the layer ahead of the service names for a body it refused, and the one
/// sentence it states — the workspace's single copy of both
/// (`service_common::front_door`), which is also where the rule that answers them lives.
const BODY_REJECTION_CODE: &str = service_common::front_door::BAD_REQUEST_EXCEPTION;
const INVALID_REQUEST_BODY: &str = service_common::front_door::INVALID_REQUEST_BODY;

/// Upper bound of the modelled `@length` on `MessagePayload`
/// (`smithy_query(query="operation",operation="SendAlexaOfferToMaster")`: len 1..10000).
const MESSAGE_PAYLOAD_MAX: usize = 10_000;

/// Upper bound of the modelled `@length` on `ClientId`, the shape both
/// `SendAlexaOfferToMaster$SenderClientId` and `GetIceServerConfig$ClientId` target, and on
/// `Username` (`smithy_query(query="shape",shape="ClientId,Username")`: len 1..256).
const CLIENT_ID_MAX: usize = 256;

/// Upper bound of the modelled `@length` on `ResourceARN`, the shape both routes take their
/// `ChannelARN` from (`smithy_query(query="shape", shape="ResourceARN")`: len 1..1024).
const CHANNEL_ARN_MAX: usize = 1024;

/// The emulator a case drives: the shared engine, and a router carrying this one service.
fn emulator() -> (Arc<InMemoryEngine>, MultiServiceRouter) {
    let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(signaling::EmulatedService::new(Arc::clone(&engine)));
    (engine, router)
}

/// A request addressed to this service the way an AWS SDK addresses it.
fn request(path: &str, body: &str) -> http::Request<Bytes> {
    http::Request::builder()
        .method("POST")
        .uri(format!("https://kinesisvideo.us-east-1.amazonaws.com{path}"))
        .header("host", "kinesisvideo.us-east-1.amazonaws.com")
        .header("content-type", "application/json")
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEXAMPLE/20260101/us-east-1/kinesisvideo/aws4_request, \
             SignedHeaders=host, Signature=00",
        )
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed")
}

/// One answered call: the status, the `x-amzn-errortype` header, and the parsed body.
struct Answered {
    status: u16,
    errortype: Option<String>,
    body: serde_json::Value,
}

impl Answered {
    /// The sentence the answer states, under either casing of the member.
    fn message(&self) -> Option<&str> {
        self.body
            .get("Message")
            .or_else(|| self.body.get("message"))
            .and_then(serde_json::Value::as_str)
    }

    /// The error shape the answer names, as the header `restJson1` resolves one from carries
    /// it, or as the body's own discriminator does.
    fn code(&self) -> Option<String> {
        self.errortype.clone().or_else(|| {
            self.body
                .get("__type")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
    }
}

async fn call(router: &MultiServiceRouter, path: &str, body: &str) -> Answered {
    let response = router.dispatch(request(path, body)).await;
    let status = response.status().as_u16();
    let errortype = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response.into_body();
    let body: serde_json::Value = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "response body is not JSON ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answered {
        status,
        errortype,
        body,
    }
}

/// Register the channel every case addresses.
fn seed(engine: &InMemoryEngine, arn: &str) {
    let channel = SignalingChannel::from_arn(arn)
        .unwrap_or_else(|| panic!("{arn} must parse as a signaling channel ARN"));
    assert!(
        engine
            .state::<SignalingState>()
            .lock()
            .register_channel(channel),
        "the registry must accept the seeded channel"
    );
}

/// The answer the scripted master below gives every offer it is delivered: base64 of a
/// minimal session description, well inside the modelled `Answer` length.
const MASTER_ANSWER: &str = "dj0wDQphPXJlY3Zvbmx5DQo=";

/// Attach a MASTER peer to `arn` that answers whatever offer reaches it with
/// [`MASTER_ANSWER`].
///
/// This is the device at the other end of the channel's WebSocket data plane, driven through
/// the SAME session a real master's socket task drives. A case that is not about WHO answers
/// attaches one so each call is answered as soon as the offer is delivered, rather than
/// waiting out the channel's own retention window.
fn attach_answering_master(engine: &InMemoryEngine, arn: &str) -> tokio::task::JoinHandle<()> {
    let (peer, mut queued) = PeerConnection::new();
    let state = engine.state::<SignalingState>();
    {
        let mut store = state.lock();
        let channel = store
            .resolve_channel_mut(arn)
            .unwrap_or_else(|error| panic!("case {arn:?}: {error:?}"));
        assert!(
            channel.session.attach_master(peer).is_some(),
            "case {arn:?}: the channel must take a master"
        );
    }
    let arn = arn.to_string();
    tokio::spawn(async move {
        while let Some(frame) = queued.recv().await {
            let parsed: serde_json::Value = serde_json::from_str(&frame)
                .unwrap_or_else(|error| panic!("a delivered frame must be JSON ({error})"));
            let sender = parsed
                .get("senderClientId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            let mut store = state.lock();
            if let Ok(channel) = store.resolve_channel_mut(&arn) {
                channel.session.deliver_answer(&sender, MASTER_ANSWER);
            }
        }
    })
}

/// A `SendAlexaOfferToMaster` body.
fn offer_body(arn: &str, sender: &str, payload: &str) -> String {
    serde_json::json!({
        "ChannelARN": arn,
        "SenderClientId": sender,
        "MessagePayload": payload,
    })
    .to_string()
}

/// RULE: a value whose characters its member's modelled `@pattern` does not admit is SERVED.
///
/// The rows span the ways a value strays outside its class — the whitespace and line breaks
/// an SDP blob carries, the padding and URL-safe alphabet of another base64 dialect, text
/// that is not base64 at all, and the separators a client id or a user label is written with
/// — and the three members that carry such a class beside the channel ARN.
#[tokio::test]
async fn a_value_outside_its_members_character_class_is_served() {
    let (engine, router) = emulator();
    seed(&engine, ARN);
    // These rows are about WHETHER the value is served, not about who answers, so a master
    // answers every offer at once instead of each call waiting out the channel's window.
    let _master = attach_answering_master(&engine, ARN);

    // The payloads a client sends that `^[a-zA-Z0-9+/=]+$` does not admit. Each is relayed
    // verbatim: this plane never parses one.
    let payloads: &[(&str, String)] = &[
        (
            "an SDP blob with line breaks inside it",
            "v=0\r\no=- 1 1 IN IP4 203.0.113.1\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\n".to_string(),
        ),
        (
            "base64 broken across lines, as a PEM-style encoder writes it",
            "dj0wDQphPXJlY3Zvbmx5DQo=\ndj0wDQo=".to_string(),
        ),
        (
            "the URL-safe base64 alphabet",
            "dj0w_a-b1234".to_string(),
        ),
        ("a payload with spaces in it", "not base64 !".to_string()),
        (
            "a payload of one character past a whole quantum",
            "AAAAA".to_string(),
        ),
        (
            "a payload at the member's own modelled maximum",
            "Q".repeat(MESSAGE_PAYLOAD_MAX),
        ),
    ];
    for (case, payload) in payloads {
        let answered = call(
            &router,
            SEND_ALEXA_OFFER_TO_MASTER,
            &offer_body(ARN, "alexa-1", payload),
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {}",
            answered.status, answered.body
        );
        let state = engine.state::<SignalingState>();
        let store = state.lock();
        let channel = store
            .resolve_channel(ARN)
            .unwrap_or_else(|error| panic!("case {case:?}: {error:?}"));
        assert!(
            channel
                .offers
                .iter()
                .any(|offer| offer.message_payload == *payload),
            "case {case:?}: the served offer must be recorded against the channel as sent"
        );
    }

    // The client ids and user labels `^[a-zA-Z0-9_.-]+$` does not admit, on the member of
    // each route that carries that class.
    let identifiers: &[(&str, &str)] = &[
        ("a client id with a space", "alexa client 1"),
        ("a client id written as an email address", "sender@example"),
        ("a client id with a colon in it", "sender:1"),
        ("a client id with a slash in it", "alexa/sender"),
        ("a client id that is not ASCII", "lecteur-vidéo"),
        ("a client id with a plus sign", "viewer+1"),
    ];
    for (case, identifier) in identifiers {
        let offered = call(
            &router,
            SEND_ALEXA_OFFER_TO_MASTER,
            &offer_body(ARN, identifier, "eA=="),
        )
        .await;
        assert_eq!(
            offered.status, 200,
            "case {case:?} as SenderClientId: expected HTTP 200, got {} with {}",
            offered.status, offered.body
        );
        let state = engine.state::<SignalingState>();
        let logged = state
            .lock()
            .resolve_channel(ARN)
            .map(|channel| channel.offers_from(identifier).count())
            .unwrap_or_default();
        assert_eq!(
            logged, 1,
            "case {case:?} as SenderClientId: the offer must be logged under the id as sent, \
             got {logged}"
        );

        for member in ["ClientId", "Username"] {
            let body = serde_json::json!({ "ChannelARN": ARN, member: identifier }).to_string();
            let answered = call(&router, GET_ICE_SERVER_CONFIG, &body).await;
            assert_eq!(
                answered.status, 200,
                "case {case:?} as {member}: expected HTTP 200, got {} with {}",
                answered.status, answered.body
            );
            assert!(
                answered.body.get("IceServerList").is_some(),
                "case {case:?} as {member}: a served call must issue credentials, got {}",
                answered.body
            );
        }
    }
}

/// One request-validation row: the route, the body, and whether the request is served.
struct LengthCase {
    case: &'static str,
    route: &'static str,
    body: String,
    within: bool,
}

/// RULE: a body member outside its modelled `@length`, or outside an enumerated type's value
/// set, is refused by the layer ahead of the service — 400 `BadRequestException`
/// `{"message": "Invalid request body"}` — while the same member AT its bound is served. The
/// one exception is the MAXIMUM of the payload this plane RELAYS, which it does not apply.
///
/// Every member of either route that declares a bound has a row at the bound and a row one
/// character past it, plus the empty value its `min` refuses; the enumerated member has a row
/// inside its value set and one outside it.
#[tokio::test]
async fn a_body_member_outside_its_modelled_length_is_refused_as_an_invalid_body() {
    let (engine, router) = emulator();
    seed(&engine, ARN);
    // As above: a master answers at once, so a row inside its bound is served without
    // waiting out the channel's retention window.
    let _master = attach_answering_master(&engine, ARN);

    // A channel ARN of exactly the modelled maximum, and one character past it: the name
    // segment carries the length, so each still satisfies the ARN expression.
    let arn_prefix = "arn:aws:kinesisvideo:us-east-1:123456789012:channel/";
    let arn_suffix = "/1700000000";
    let arn_name_len = CHANNEL_ARN_MAX - arn_prefix.len() - arn_suffix.len();
    let arn_at_max = format!("{arn_prefix}{}{arn_suffix}", "n".repeat(arn_name_len));
    let arn_past_max = format!("{arn_prefix}{}{arn_suffix}", "n".repeat(arn_name_len + 1));
    assert_eq!(
        arn_at_max.len(),
        CHANNEL_ARN_MAX,
        "the row at the bound must be exactly {CHANNEL_ARN_MAX} characters"
    );

    let cases = vec![
        LengthCase {
            case: "a MessagePayload at its modelled maximum",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body(ARN, "alexa-1", &"Q".repeat(MESSAGE_PAYLOAD_MAX)),
            within: true,
        },
        LengthCase {
            // The one modelled MAXIMUM this plane does not apply: the payload is relayed,
            // and a longer one is recorded served.
            case: "a MessagePayload one character past its modelled maximum",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body(ARN, "alexa-1", &"Q".repeat(MESSAGE_PAYLOAD_MAX + 1)),
            within: true,
        },
        LengthCase {
            case: "a MessagePayload far past its modelled maximum",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body(
                ARN,
                "alexa-1",
                &"Q".repeat(MESSAGE_PAYLOAD_MAX + MESSAGE_PAYLOAD_MAX / 2),
            ),
            within: true,
        },
        LengthCase {
            case: "an empty MessagePayload",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body(ARN, "alexa-1", ""),
            within: false,
        },
        LengthCase {
            case: "a SenderClientId at its modelled maximum",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body(ARN, &"s".repeat(CLIENT_ID_MAX), "eA=="),
            within: true,
        },
        LengthCase {
            case: "a SenderClientId one character past its modelled maximum",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body(ARN, &"s".repeat(CLIENT_ID_MAX + 1), "eA=="),
            within: false,
        },
        LengthCase {
            case: "an empty SenderClientId",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body(ARN, "", "eA=="),
            within: false,
        },
        LengthCase {
            case: "a ClientId at its modelled maximum",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({ "ChannelARN": ARN, "ClientId": "c".repeat(CLIENT_ID_MAX) })
                .to_string(),
            within: true,
        },
        LengthCase {
            case: "a ClientId one character past its modelled maximum",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({
                "ChannelARN": ARN,
                "ClientId": "c".repeat(CLIENT_ID_MAX + 1),
            })
            .to_string(),
            within: false,
        },
        LengthCase {
            case: "a Username at its modelled maximum",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({ "ChannelARN": ARN, "Username": "u".repeat(CLIENT_ID_MAX) })
                .to_string(),
            within: true,
        },
        LengthCase {
            case: "a Username one character past its modelled maximum",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({
                "ChannelARN": ARN,
                "Username": "u".repeat(CLIENT_ID_MAX + 1),
            })
            .to_string(),
            within: false,
        },
        LengthCase {
            case: "an empty Username",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({ "ChannelARN": ARN, "Username": "" }).to_string(),
            within: false,
        },
        LengthCase {
            // Past the bound, so the body validator ahead of the service answers before the
            // service's own code reads the ARN: the sentence names no member and no ARN.
            case: "a ChannelARN one character past its modelled maximum",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({ "ChannelARN": arn_past_max, "ClientId": "viewer-1" })
                .to_string(),
            within: false,
        },
        LengthCase {
            // The same layer answers a value outside an enumerated type's value set: the
            // modelled `Service` enumeration admits `TURN` alone
            // (`smithy_query(query="shape", shape="Service")`).
            case: "a Service outside the modelled value set",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({
                "ChannelARN": ARN,
                "ClientId": "viewer-1",
                "Service": "STUN",
            })
            .to_string(),
            within: false,
        },
        LengthCase {
            case: "the one Service the modelled value set admits",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({
                "ChannelARN": ARN,
                "ClientId": "viewer-1",
                "Service": "TURN",
            })
            .to_string(),
            within: true,
        },
    ];

    for case in &cases {
        let answered = call(&router, case.route, &case.body).await;
        if case.within {
            assert_eq!(
                answered.status, 200,
                "case {:?}: a value at its bound must be served, got {} with {}",
                case.case, answered.status, answered.body
            );
            continue;
        }
        assert_eq!(
            answered.status, 400,
            "case {:?}: expected HTTP 400, got {} with {}",
            case.case, answered.status, answered.body
        );
        assert_eq!(
            answered.errortype.as_deref(),
            Some(BODY_REJECTION_CODE),
            "case {:?}: expected the refusing layer's own code in the header restJson1 \
             resolves a shape from, got {:?} with {}",
            case.case,
            answered.errortype,
            answered.body
        );
        assert_eq!(
            answered.code().as_deref(),
            Some(BODY_REJECTION_CODE),
            "case {:?}: expected that layer's own code, got {:?} with {}",
            case.case,
            answered.code(),
            answered.body
        );
        let message = answered
            .message()
            .unwrap_or_else(|| panic!("case {:?}: no message in {}", case.case, answered.body));
        assert_eq!(
            message, INVALID_REQUEST_BODY,
            "case {:?}: expected the fixed sentence, got {message:?}",
            case.case
        );
    }

    // A ChannelARN AT the bound is inside every modelled requirement, so it reaches the
    // service's own code — which answers for the channel nobody registered under it, by its
    // name alone.
    let answered = call(
        &router,
        GET_ICE_SERVER_CONFIG,
        &serde_json::json!({ "ChannelARN": arn_at_max, "ClientId": "viewer-1" }).to_string(),
    )
    .await;
    assert_eq!(
        answered.status, 404,
        "case \"a ChannelARN at its modelled maximum\": expected HTTP 404, got {} with {}",
        answered.status, answered.body
    );

    // A refused request writes nothing to the channel it named: only the two rows at their
    // own bound reached the log.
    let served_rows = cases
        .iter()
        .filter(|case| case.within && case.route == SEND_ALEXA_OFFER_TO_MASTER)
        .count();
    let state = engine.state::<SignalingState>();
    let store = state.lock();
    let channel = store
        .resolve_channel(ARN)
        .expect("the seeded channel is registered");
    assert_eq!(
        channel.offers.len(),
        served_rows,
        "only the {served_rows} served offer(s) may be logged, got {:?}",
        channel.offers
    );
}

/// RULE: a `ChannelARN` the service's own code cannot parse is ITS refusal, in its own
/// modelled wording — not the body validator's sentence, because no modelled `@pattern` is
/// applied to a request here.
///
/// The rows span the ways a value is not a signaling-channel ARN while being inside every
/// bound the model states.
#[tokio::test]
async fn a_channel_arn_the_service_cannot_parse_keeps_the_services_own_wording() {
    let (engine, router) = emulator();
    seed(&engine, ARN);

    let malformed: &[(&str, &str)] = &[
        ("not an ARN at all", "not-an-arn"),
        (
            "a channel ARN with one character appended",
            "arn:aws:kinesisvideo:us-east-1:123456789012:channel/validated/1700000000x",
        ),
        (
            "an ARN of another AWS service",
            "arn:aws:kinesis:us-east-1:123456789012:stream/demo/1",
        ),
        (
            "a channel ARN in another partition",
            "arn:aws-cn:kinesisvideo:cn-north-1:123456789012:channel/demo/1700000000",
        ),
        ("a single character", "x"),
    ];
    for (case, channel_arn) in malformed {
        for (route, body) in [
            (
                GET_ICE_SERVER_CONFIG,
                serde_json::json!({ "ChannelARN": channel_arn, "ClientId": "viewer-1" })
                    .to_string(),
            ),
            (
                SEND_ALEXA_OFFER_TO_MASTER,
                offer_body(channel_arn, "alexa-1", "eA=="),
            ),
        ] {
            let answered = call(&router, route, &body).await;
            assert_eq!(
                answered.status, 400,
                "case {case:?} on {route}: expected HTTP 400, got {} with {}",
                answered.status, answered.body
            );
            assert_eq!(
                answered.code().as_deref(),
                Some("InvalidArgumentException"),
                "case {case:?} on {route}: expected the service's own code, got {:?}",
                answered.code()
            );
            assert_eq!(
                answered.message(),
                Some("Invalid Channel ARN !"),
                "case {case:?} on {route}: expected the service's own sentence, got {}",
                answered.body
            );
        }
    }
}

/// RULE: every offer the channel accepts and no connected master peer answered is answered
/// 200 CARRYING the `Answer` the channel's own master of record built for it, recorded
/// against the channel and read back out of that record.
///
/// The rows span the payload forms a caller sends: a readable session description, one
/// carrying both media kinds, one that is not a description at all, and one whose characters
/// the modelled class does not admit.
#[tokio::test]
async fn an_offer_no_master_peer_answers_is_answered_by_the_channel() {
    let (engine, router) = emulator();
    seed(&engine, ARN);

    let payloads: &[(&str, String)] = &[
        (
            "a session description offering audio",
            aws_smithy_types::base64::encode(
                "v=0\r\no=- 1 1 IN IP4 203.0.113.1\r\ns=-\r\nt=0 0\r\n\
                 m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=sendrecv\r\n",
            ),
        ),
        (
            "a JSEP offer envelope carrying audio and video",
            aws_smithy_types::base64::encode(
                serde_json::json!({
                    "type": "offer",
                    "sdp": "v=0\r\no=- 2 2 IN IP4 203.0.113.2\r\ns=-\r\nt=0 0\r\n\
                            m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=sendonly\r\n\
                            m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=sendonly\r\n",
                })
                .to_string(),
            ),
        ),
        (
            "a payload that is not a session description",
            "QQQQQQQQ".to_string(),
        ),
        (
            "a payload outside the modelled character class",
            "v=0\r\na=recvonly\r\n".to_string(),
        ),
    ];

    for (index, (case, payload)) in payloads.iter().enumerate() {
        let sender = format!("alexa-{index}");
        let answered = call(
            &router,
            SEND_ALEXA_OFFER_TO_MASTER,
            &offer_body(ARN, &sender, payload),
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {}",
            answered.status, answered.body
        );
        let served = answered
            .body
            .get("Answer")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected an Answer member, got {}", answered.body)
            });
        assert!(
            (1..=MESSAGE_PAYLOAD_MAX).contains(&served.len()),
            "case {case:?}: Answer length {} is outside the modelled 1..{MESSAGE_PAYLOAD_MAX}",
            served.len()
        );
        assert_ne!(
            served, payload,
            "case {case:?}: the Answer must not be the offer echoed back"
        );
        // It is the STORED record the response is read out of: the channel holds the offer
        // and the answer it was served.
        let state = engine.state::<SignalingState>();
        let store = state.lock();
        let channel = store
            .resolve_channel(ARN)
            .unwrap_or_else(|error| panic!("case {case:?}: {error:?}"));
        let logged: Vec<_> = channel.offers_from(&sender).collect();
        assert_eq!(
            logged.len(),
            1,
            "case {case:?}: the offer must be logged once, got {:?}",
            channel.offers
        );
        let recorded = logged.first().expect("the offer was just logged");
        assert_eq!(
            recorded.message_payload, *payload,
            "case {case:?}: the log must hold the payload as sent"
        );
        assert_eq!(
            recorded.answer.as_deref(),
            Some(served),
            "case {case:?}: the answer served must be the answer recorded"
        );
    }
}

/// RULE: the bytes this plane takes for the relayed payload are bounded by what it can
/// relay — the ceiling the channel's own socket reads one signaling message under — and an
/// offer past it is refused in the service's own modelled wording, naming the ceiling and
/// nothing of the request.
///
/// The rows are the sizes around that ceiling: at it, one byte past it, and far past it;
/// every one of them is already past the member's modelled maximum, which this plane serves.
#[tokio::test]
async fn an_offer_larger_than_this_plane_relays_is_refused() {
    let (engine, router) = emulator();
    seed(&engine, ARN);
    let _master = attach_answering_master(&engine, ARN);

    let ceiling = signaling::ops::send_alexa_offer_to_master::MAX_RELAYED_PAYLOAD_BYTES;
    for (case, size, served) in [
        ("at the bytes this plane relays", ceiling, true),
        ("one byte past them", ceiling + 1, false),
        ("far past them", ceiling * 4, false),
    ] {
        let answered = call(
            &router,
            SEND_ALEXA_OFFER_TO_MASTER,
            &offer_body(ARN, "alexa-1", &"Q".repeat(size)),
        )
        .await;
        if served {
            assert_eq!(
                answered.status, 200,
                "case {case:?}: expected HTTP 200, got {} with {}",
                answered.status, answered.body
            );
            continue;
        }
        assert_eq!(
            answered.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {}",
            answered.status, answered.body
        );
        assert_eq!(
            answered.code().as_deref(),
            Some("InvalidArgumentException"),
            "case {case:?}: expected the service's own code, got {:?}",
            answered.code()
        );
        let message = answered
            .message()
            .unwrap_or_else(|| panic!("case {case:?}: no message in {}", answered.body));
        assert!(
            message.contains(&ceiling.to_string()) && !message.contains('Q'),
            "case {case:?}: the sentence must name the ceiling and nothing of the request, \
             got {message:?}"
        );
        // Nothing of a refused offer is kept.
        let state = engine.state::<SignalingState>();
        let store = state.lock();
        let channel = store
            .resolve_channel(ARN)
            .unwrap_or_else(|error| panic!("case {case:?}: {error:?}"));
        assert!(
            channel
                .offers
                .iter()
                .all(|offer| offer.message_payload.len() <= ceiling),
            "case {case:?}: a refused offer must not be logged"
        );
    }
}

/// RULE: what one channel RETAINS is bounded whatever a caller sends — the modelled maximum
/// on the relayed payload is not applied to a request, so the log is held to a record count
/// and to a byte budget, oldest first, and the offer just taken is always readable back.
///
/// The rows are the sizes that reach each bound: offers well inside it, and offers each large
/// enough that a handful of them pass the byte budget.
#[tokio::test]
async fn what_a_channel_retains_is_bounded_whatever_the_offers_carry() {
    let (engine, router) = emulator();
    seed(&engine, ARN);
    // A master answers at once, so no call waits out the channel's retention window.
    let _master = attach_answering_master(&engine, ARN);

    // Each of these is near the bytes this plane relays at all, so a couple of dozen pass
    // the channel's own byte budget.
    let large = "Q".repeat(signaling::ops::send_alexa_offer_to_master::MAX_RELAYED_PAYLOAD_BYTES);
    let small = "Q".repeat(64);
    for (case, payload, calls) in [
        ("offers well inside the byte budget", &small, 8_usize),
        ("offers that together pass it", &large, 24),
    ] {
        for call_index in 0..calls {
            let sender = format!("alexa-{call_index}");
            let answered = call(
                &router,
                SEND_ALEXA_OFFER_TO_MASTER,
                &offer_body(ARN, &sender, payload),
            )
            .await;
            assert_eq!(
                answered.status, 200,
                "case {case:?} call {call_index}: expected HTTP 200, got {} with {}",
                answered.status, answered.body
            );
        }
        let state = engine.state::<SignalingState>();
        let store = state.lock();
        let channel = store
            .resolve_channel(ARN)
            .unwrap_or_else(|error| panic!("case {case:?}: {error:?}"));
        assert!(
            channel.offers.len() <= signaling::state::MAX_OFFERS_PER_CHANNEL,
            "case {case:?}: the log must hold at most {} records, got {}",
            signaling::state::MAX_OFFERS_PER_CHANNEL,
            channel.offers.len()
        );
        assert!(
            channel.logged_bytes() <= signaling::state::MAX_OFFER_LOG_BYTES
                || channel.offers.len() == 1,
            "case {case:?}: the log must hold at most {} bytes, got {}",
            signaling::state::MAX_OFFER_LOG_BYTES,
            channel.logged_bytes()
        );
        // Whatever was dropped, the offer the last call sent is the one it reads back.
        let last = channel
            .offers
            .last()
            .unwrap_or_else(|| panic!("case {case:?}: the log must hold the last offer"));
        assert_eq!(
            last.message_payload, *payload,
            "case {case:?}: the last offer must be held as sent"
        );
    }
}
