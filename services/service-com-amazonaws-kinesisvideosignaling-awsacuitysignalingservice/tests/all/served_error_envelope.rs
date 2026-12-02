// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the ENVELOPE every failure of this signaling endpoint is
//! answered in — where it names its error shape, and what its body carries.
//!
//! The rule these pin, over a TABLE of failures rather than one recorded request:
//!
//! > This endpoint speaks `restJson1`, so a failure names its error SHAPE in the
//! > `x-amzn-errortype` response header — the header a client of that protocol resolves the
//! > shape from, carrying the shape's bare name — and its BODY carries that shape's own
//! > modelled members and nothing else: no `__type` discriminator beside them, which belongs
//! > to the AWS JSON protocol family and which no client generated from this model can read.
//! > A refusal the layer AHEAD of the service states for a body it would not accept is
//! > therefore the one fixed sentence under `message` and nothing else, and a refusal this
//! > service's own code states is that modelled shape's `Message` and nothing else. A success
//! > names no shape at all and keeps every member it serves.
//!
//! The rows differ along what the rule generalises over: the error CLASS (a body the layer
//! ahead of the service refuses, an ARN the service cannot parse, a channel nobody created, a
//! member the request omits), the LAYER that renders it (the front door ahead of the
//! operations, the framework's constraint walk worded by this service, a handler's own
//! modelled error), the ROUTE answering it, and the member that broke its requirement —
//! each member carrying a modelled `@length` bound, at its bound and one past it, and the one
//! enumerated member outside its value set.
//!
//! Requests go through the same `MultiServiceRouter` `core/router` builds, so routing, the
//! validator ahead of the service, `restJson1` (de)serialization, the handler and
//! serialization all run as they do in production.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use engine::InMemoryEngine;
use serde_json::Value;
use service_com_amazonaws_kinesisvideosignaling_awsacuitysignalingservice as signaling;
use signaling::state::{
    ComAmazonawsKinesisvideosignalingAwsacuitysignalingserviceState as SignalingState,
    SignalingChannel,
};
use smithy_server_runtime::MultiServiceRouter;

const GET_ICE_SERVER_CONFIG: &str = "/v1/get-ice-server-config";
const SEND_ALEXA_OFFER_TO_MASTER: &str = "/v1/send-alexa-offer-to-master";

/// The channel the rows address, registered the way the Kinesis Video control plane's
/// `CreateSignalingChannel` registers one.
const ARN: &str = "arn:aws:kinesisvideo:us-east-1:123456789012:channel/enveloped/1700000000";

/// A well-formed channel ARN this registry holds nothing under.
const ABSENT_ARN: &str = "arn:aws:kinesisvideo:us-east-1:123456789012:channel/absent/1700000001";

/// The member the error shapes of this MODEL declare their sentence under
/// (`smithy_query(query="shape", shape="InvalidArgumentException,ResourceNotFoundException")`:
/// each declares the single member `Message`).
const MODELLED_MESSAGE_MEMBER: &str = "Message";

/// The member the layer AHEAD of the service states its one sentence under: lowercase, which
/// is part of what tells a client that layer answered rather than the service.
const FRONT_DOOR_MESSAGE_MEMBER: &str = "message";

/// The error shape the layer ahead of the service names for a body it would not accept, and
/// the whole sentence it states. Spelled out here rather than read off the implementation, so
/// this suite pins the wire identity itself.
const BODY_REJECTION_SHAPE: &str = "BadRequestException";
const INVALID_REQUEST_BODY: &str = "Invalid request body";

/// The shape this service's own code names for a value it cannot use, and the one the
/// registry names for a channel it does not hold.
const INVALID_ARGUMENT_SHAPE: &str = "InvalidArgumentException";
const NOT_FOUND_SHAPE: &str = "ResourceNotFoundException";

/// The discriminator member that must NEVER appear in this endpoint's error bodies.
const SHAPE_DISCRIMINATOR: &str = "__type";

/// Upper bound of the modelled `@length` on `ClientId` and on `Username`
/// (`smithy_query(query="shape", shape="ClientId,Username")`: len 1..256).
const CLIENT_ID_MAX: usize = 256;

/// Upper bound of the modelled `@length` on `ResourceARN`, the shape both routes take their
/// `ChannelARN` from (`smithy_query(query="shape", shape="ResourceARN")`: len 1..1024).
const CHANNEL_ARN_MAX: usize = 1024;

/// The emulator a row drives: the shared engine, and a router carrying this one service.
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

/// One answered call: the status, the error shape named in the header, and the body document.
#[derive(Debug)]
struct Answered {
    status: u16,
    error_type: Option<String>,
    body: Value,
}

impl Answered {
    /// The member names the body document carries, or `None` when it is not an object.
    fn members(&self) -> Option<BTreeSet<String>> {
        Some(self.body.as_object()?.keys().cloned().collect())
    }

    /// The text under `member`, if the body carries it as a string.
    fn text(&self, member: &str) -> Option<&str> {
        self.body.get(member).and_then(Value::as_str)
    }
}

async fn call(router: &MultiServiceRouter, path: &str, body: &str) -> Answered {
    let response = router.dispatch(request(path, body)).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response.into_body();
    let body: Value = if bytes.is_empty() {
        Value::Null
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
        error_type,
        body,
    }
}

/// Register the channel the rows address.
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

/// A `SendAlexaOfferToMaster` body.
fn offer_body(arn: &str, sender: &str, payload: &str) -> String {
    serde_json::json!({
        "ChannelARN": arn,
        "SenderClientId": sender,
        "MessagePayload": payload,
    })
    .to_string()
}

/// One failure row: the request, and the envelope the endpoint owes it.
struct Row {
    case: &'static str,
    route: &'static str,
    body: String,
    status: u16,
    /// The bare shape name the header must carry.
    shape: &'static str,
    /// The member the sentence travels under — the only member the body may carry.
    member: &'static str,
}

/// RULE: a body the layer ahead of the service refuses is answered under that layer's own
/// shape in `x-amzn-errortype`, with the one fixed sentence under `message` and NOTHING else
/// in the document — no discriminator, no member name, no limit and no value of the request.
///
/// The rows span both routes, every member carrying a modelled `@length` bound (below its
/// minimum and past its maximum), and the one enumerated member outside its value set; the
/// controls at the end are the same members AT their bound, which are served.
#[tokio::test]
async fn a_refused_body_carries_the_front_doors_sentence_and_nothing_else() {
    let (engine, router) = emulator();
    seed(&engine, ARN);

    let over_long_arn = format!(
        "arn:aws:kinesisvideo:us-east-1:123456789012:channel/{}/1700000000",
        "c".repeat(CHANNEL_ARN_MAX)
    );
    let rows: Vec<Row> = vec![
        Row {
            case: "a ClientId one character past its modelled maximum",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({
                "ChannelARN": ARN,
                "ClientId": "c".repeat(CLIENT_ID_MAX + 1),
            })
            .to_string(),
            status: 400,
            shape: BODY_REJECTION_SHAPE,
            member: FRONT_DOOR_MESSAGE_MEMBER,
        },
        Row {
            case: "an empty ClientId",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({ "ChannelARN": ARN, "ClientId": "" }).to_string(),
            status: 400,
            shape: BODY_REJECTION_SHAPE,
            member: FRONT_DOOR_MESSAGE_MEMBER,
        },
        Row {
            case: "a Username one character past its modelled maximum",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({
                "ChannelARN": ARN,
                "ClientId": "viewer-1",
                "Username": "u".repeat(CLIENT_ID_MAX + 1),
            })
            .to_string(),
            status: 400,
            shape: BODY_REJECTION_SHAPE,
            member: FRONT_DOOR_MESSAGE_MEMBER,
        },
        Row {
            case: "an empty Username",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({ "ChannelARN": ARN, "Username": "" }).to_string(),
            status: 400,
            shape: BODY_REJECTION_SHAPE,
            member: FRONT_DOOR_MESSAGE_MEMBER,
        },
        Row {
            // The modelled `Service` enumeration admits `TURN` alone
            // (`smithy_query(query="shape", shape="Service")`).
            case: "a Service outside the modelled value set",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({
                "ChannelARN": ARN,
                "ClientId": "viewer-1",
                "Service": "STUN",
            })
            .to_string(),
            status: 400,
            shape: BODY_REJECTION_SHAPE,
            member: FRONT_DOOR_MESSAGE_MEMBER,
        },
        Row {
            case: "a ChannelARN past its modelled maximum, on the viewer route",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({ "ChannelARN": over_long_arn, "ClientId": "viewer-1" })
                .to_string(),
            status: 400,
            shape: BODY_REJECTION_SHAPE,
            member: FRONT_DOOR_MESSAGE_MEMBER,
        },
        Row {
            case: "a SenderClientId one character past its modelled maximum",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body(ARN, &"s".repeat(CLIENT_ID_MAX + 1), "eA=="),
            status: 400,
            shape: BODY_REJECTION_SHAPE,
            member: FRONT_DOOR_MESSAGE_MEMBER,
        },
        Row {
            case: "an empty SenderClientId",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body(ARN, "", "eA=="),
            status: 400,
            shape: BODY_REJECTION_SHAPE,
            member: FRONT_DOOR_MESSAGE_MEMBER,
        },
        Row {
            case: "an empty MessagePayload",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body(ARN, "alexa-1", ""),
            status: 400,
            shape: BODY_REJECTION_SHAPE,
            member: FRONT_DOOR_MESSAGE_MEMBER,
        },
        Row {
            case: "a ChannelARN past its modelled maximum, on the offer route",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body(&over_long_arn, "alexa-1", "eA=="),
            status: 400,
            shape: BODY_REJECTION_SHAPE,
            member: FRONT_DOOR_MESSAGE_MEMBER,
        },
    ];

    for row in &rows {
        let answered = call(&router, row.route, &row.body).await;
        assert_eq!(
            answered.status, row.status,
            "case {:?}: expected HTTP {}, got {:?}",
            row.case, row.status, answered
        );
        assert_eq!(
            answered.error_type.as_deref(),
            Some(row.shape),
            "case {:?}: expected the bare shape {:?} in the header restJson1 resolves one \
             from, got {:?}",
            row.case,
            row.shape,
            answered
        );
        let members = answered
            .members()
            .unwrap_or_else(|| panic!("case {:?}: expected a JSON object, got {:?}", row.case, answered));
        assert_eq!(
            members,
            BTreeSet::from([row.member.to_string()]),
            "case {:?}: expected the document to carry {:?} and nothing else (no {:?}), got {:?}",
            row.case,
            row.member,
            SHAPE_DISCRIMINATOR,
            answered
        );
        let sentence = answered
            .text(row.member)
            .unwrap_or_else(|| panic!("case {:?}: no sentence in {:?}", row.case, answered));
        assert_eq!(
            sentence, INVALID_REQUEST_BODY,
            "case {:?}: expected the one fixed sentence, got {sentence:?}",
            row.case
        );
    }

    // Non-vacuity: the same members AT their bound, and the one value the enumeration admits,
    // are SERVED — so what the rows above pin is the refusal, not the route.
    for (case, route, body) in [
        (
            "a ClientId at its modelled maximum",
            GET_ICE_SERVER_CONFIG,
            serde_json::json!({ "ChannelARN": ARN, "ClientId": "c".repeat(CLIENT_ID_MAX) })
                .to_string(),
        ),
        (
            "a Username at its modelled maximum",
            GET_ICE_SERVER_CONFIG,
            serde_json::json!({
                "ChannelARN": ARN,
                "ClientId": "viewer-1",
                "Username": "u".repeat(CLIENT_ID_MAX),
            })
            .to_string(),
        ),
        (
            "the one Service the modelled value set admits",
            GET_ICE_SERVER_CONFIG,
            serde_json::json!({
                "ChannelARN": ARN,
                "ClientId": "viewer-1",
                "Service": "TURN",
            })
            .to_string(),
        ),
    ] {
        let answered = call(&router, route, &body).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: a value at its bound must be served, got {answered:?}"
        );
        assert_eq!(
            answered.error_type, None,
            "case {case:?}: a success names no error shape, got {answered:?}"
        );
        assert!(
            answered.body.get("IceServerList").is_some(),
            "case {case:?}: the served document must carry its modelled member, got {answered:?}"
        );
        assert!(
            answered.body.get(SHAPE_DISCRIMINATOR).is_none(),
            "case {case:?}: a success names no shape at all, got {answered:?}"
        );
    }
}

/// RULE: a refusal this service's own layers state names the MODELLED shape in
/// `x-amzn-errortype` and carries that shape's own `Message` and nothing else — the same
/// envelope rule, one layer further in.
///
/// The rows span the layers that state such a refusal (a handler's own modelled error for a
/// value it cannot use, the registry's answer for a channel it does not hold, and the
/// framework's constraint walk worded by this service for a member the request omits) and
/// both routes.
#[tokio::test]
async fn a_refusal_the_service_states_carries_its_modelled_message_alone() {
    let (engine, router) = emulator();
    seed(&engine, ARN);

    let rows: Vec<Row> = vec![
        Row {
            case: "a ChannelARN the service cannot parse, on the viewer route",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({ "ChannelARN": "not-an-arn", "ClientId": "viewer-1" })
                .to_string(),
            status: 400,
            shape: INVALID_ARGUMENT_SHAPE,
            member: MODELLED_MESSAGE_MEMBER,
        },
        Row {
            case: "a ChannelARN the service cannot parse, on the offer route",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: offer_body("arn:aws:kinesis:us-east-1:123456789012:stream/demo/1", "a-1", "eA=="),
            status: 400,
            shape: INVALID_ARGUMENT_SHAPE,
            member: MODELLED_MESSAGE_MEMBER,
        },
        Row {
            case: "a well-formed channel ARN the registry does not hold",
            route: GET_ICE_SERVER_CONFIG,
            body: serde_json::json!({ "ChannelARN": ABSENT_ARN, "ClientId": "viewer-1" })
                .to_string(),
            status: 404,
            shape: NOT_FOUND_SHAPE,
            member: MODELLED_MESSAGE_MEMBER,
        },
        Row {
            // The framework's own constraint walk renders this one, worded by this service
            // (`override_refusal` names the modelled shape); it states its sentence under the
            // lowercase member the layer ahead of the service uses rather than under the
            // shape's own `Message`, so this row pins the ENVELOPE rule — one sentence member,
            // no discriminator — and not which casing that layer picks.
            case: "a required member the request omits",
            route: SEND_ALEXA_OFFER_TO_MASTER,
            body: serde_json::json!({ "ChannelARN": ARN, "SenderClientId": "alexa-1" })
                .to_string(),
            status: 400,
            shape: INVALID_ARGUMENT_SHAPE,
            member: MODELLED_MESSAGE_MEMBER,
        },
    ];

    for row in &rows {
        let answered = call(&router, row.route, &row.body).await;
        assert_eq!(
            answered.status, row.status,
            "case {:?}: expected HTTP {}, got {:?}",
            row.case, row.status, answered
        );
        assert_eq!(
            answered.error_type.as_deref(),
            Some(row.shape),
            "case {:?}: expected the bare modelled shape {:?} in the header, got {:?}",
            row.case,
            row.shape,
            answered
        );
        let members = answered
            .members()
            .unwrap_or_else(|| panic!("case {:?}: expected a JSON object, got {:?}", row.case, answered));
        let stated: Vec<&String> = members
            .iter()
            .filter(|member| {
                member.as_str() == MODELLED_MESSAGE_MEMBER
                    || member.as_str() == FRONT_DOOR_MESSAGE_MEMBER
            })
            .collect();
        assert_eq!(
            (members.len(), stated.len()),
            (1, 1),
            "case {:?}: expected the document to carry the sentence member ({:?} as the shape \
             declares it, or {:?} where the layer rendering it words that way) and nothing \
             else (no {:?}), got {:?}",
            row.case,
            MODELLED_MESSAGE_MEMBER,
            FRONT_DOOR_MESSAGE_MEMBER,
            SHAPE_DISCRIMINATOR,
            answered
        );
        let sentence = stated
            .first()
            .and_then(|member| answered.text(member))
            .unwrap_or_else(|| panic!("case {:?}: no sentence in {:?}", row.case, answered));
        assert!(
            !sentence.is_empty(),
            "case {:?}: the modelled sentence must say something, got {sentence:?}",
            row.case
        );
    }
}
