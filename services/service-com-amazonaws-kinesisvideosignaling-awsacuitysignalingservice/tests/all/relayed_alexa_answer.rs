// SPDX-License-Identifier: CC0-1.0

//! WHERE the `Answer` of `SendAlexaOfferToMaster` comes from, and what the success document
//! states when it comes from nowhere.
//!
//! The rule these cases assert, one level above the recorded exchange:
//!
//! > `SendAlexaOfferToMaster` "sends the Alexa Session Description Protocol (SDP) offer to
//! > the master peer… This API returns the SDP answer from the connected master. If the
//! > master is not connected to the signaling channel, redelivery requests are made until the
//! > message expires" (`smithy_query(query="doc",shape="SendAlexaOfferToMaster")`). So
//! > `Answer` carries ONLY what a master peer attached to that channel's signaling data plane
//! > sent back for this sender, and the call is accepted either way: an offer no such peer
//! > answered is answered HTTP 200 whose success document STATES the member as JSON null —
//! > the member is present and carries no value — and the channel's record of that offer
//! > holds no answer either. Nothing composes a session description on a peer's behalf.
//!
//! and, on the document that carries it:
//!
//! > A success document of this endpoint states every body member its output shape declares:
//! > the value the service has, or JSON null where it has none. A member a client cannot
//! > distinguish from "absent" is what loses the one fact such a response reports.
//!
//! The rows span what the rule generalises over: what is attached to the channel (nothing, a
//! master that never answers, one that answers another client, one that answers this sender),
//! what such a master sends (the shortest answer the member admits, a session description,
//! one past the member's modelled maximum), the payload forms an offer arrives in, and both
//! of this endpoint's operations for the document rule.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use engine::InMemoryEngine;
use service_com_amazonaws_kinesisvideosignaling_awsacuitysignalingservice as signaling;
use signaling::state::session::PeerConnection;
use signaling::state::{
    ComAmazonawsKinesisvideosignalingAwsacuitysignalingserviceState as SignalingState,
    SignalingChannel, MAX_ANSWER_LEN,
};
use smithy_server_runtime::MultiServiceRouter;

const GET_ICE_SERVER_CONFIG: &str = "/v1/get-ice-server-config";
const SEND_ALEXA_OFFER_TO_MASTER: &str = "/v1/send-alexa-offer-to-master";

/// How long a case waits for a condition the emulator's own clock owes — generous, so a busy
/// host costs a few more looks rather than the case.
const CONDITION_DEADLINE: Duration = Duration::from_secs(30);

/// How long a case sleeps between two looks at such a condition.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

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

/// One call: the HTTP status and the parsed JSON body.
///
/// The body is parsed with `serde_json`, which tells a member STATED as null from one the
/// document does not carry at all — the distinction every case below rests on.
async fn call(router: &MultiServiceRouter, path: &str, body: &str) -> (u16, serde_json::Value) {
    let response = router.dispatch(request(path, body)).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed: serde_json::Value = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "a response body must be JSON ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// Base64, the encoding `MessagePayload` and `Answer` carry SDP in: the SDK's own
/// standard-alphabet codec, the one the wire serializer uses for a blob.
fn b64(text: &str) -> String {
    aws_smithy_types::base64::encode(text)
}

/// Put a channel in the registry, the way the Kinesis Video control plane's
/// `CreateSignalingChannel` does.
fn seed_channel(engine: &InMemoryEngine, arn: &str) {
    let channel = SignalingChannel::from_arn(arn)
        .unwrap_or_else(|| panic!("{arn} must parse as a signaling channel ARN"));
    assert!(
        engine
            .state::<SignalingState>()
            .lock()
            .register_channel(channel),
        "case {arn:?}: the registry must accept the seeded channel"
    );
}

/// The offer request body of one call.
fn offer_body(arn: &str, sender: &str, payload: &str) -> String {
    serde_json::json!({
        "ChannelARN": arn,
        "SenderClientId": sender,
        "MessagePayload": payload,
    })
    .to_string()
}

/// What a master peer attached to a channel does with the offers it is delivered.
enum Mastering {
    /// Nothing is attached to the channel's data plane at all.
    Nobody,
    /// A master holds the socket, reads every offer and answers none of them.
    Silent,
    /// A master answers `payload`, addressed to the client `recipient` names — `None`
    /// answering whoever sent the offer.
    Answering {
        recipient: Option<&'static str>,
        payload: String,
    },
}

/// Attach `mastering` to `arn`, and hand back the task that plays the device (nothing for a
/// channel nobody is attached to).
///
/// The peer is driven through the SAME session a real master's socket task drives: its
/// bounded queue is read, the sender of each delivered offer is taken out of the frame, and
/// an answer is handed back through the channel's session. Nothing of the handler is stubbed.
fn attach(
    engine: &InMemoryEngine,
    arn: &str,
    mastering: &Mastering,
) -> Option<tokio::task::JoinHandle<()>> {
    let (answer, recipient) = match mastering {
        Mastering::Nobody => return None,
        Mastering::Silent => (None, None),
        Mastering::Answering { recipient, payload } => (Some(payload.clone()), *recipient),
    };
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
    let recipient = recipient.map(str::to_string);
    Some(tokio::spawn(async move {
        while let Some(frame) = queued.recv().await {
            let parsed: serde_json::Value = serde_json::from_str(&frame).unwrap_or_else(|error| {
                panic!("a delivered frame must be JSON ({error}): {frame}")
            });
            let sender = parsed
                .get("senderClientId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            let Some(answer) = answer.as_deref() else {
                continue;
            };
            let addressed = recipient.clone().unwrap_or(sender);
            let mut store = state.lock();
            if let Ok(channel) = store.resolve_channel_mut(&arn) {
                channel.session.deliver_answer(&addressed, answer);
            }
        }
    }))
}

/// One row: a channel, what is attached to it, the offer sent, and the `Answer` the document
/// must state.
struct Row {
    case: &'static str,
    arn: &'static str,
    sender: &'static str,
    /// The offer the caller sends, in one of the forms the member admits.
    offer: String,
    mastering: Mastering,
    /// What the document's `Answer` must carry: `None` is the JSON null of an offer no peer
    /// answered.
    answer: Option<String>,
}

/// RULE: the `Answer` is what a master peer attached to the channel sent back for this
/// sender, and an offer none answered is answered 200 with the member stated as JSON null —
/// in the response and in the record the channel kept.
#[tokio::test]
async fn an_alexa_answer_is_the_attached_masters_or_is_stated_as_null() {
    // A description a master could really send back, used by the rows that have one answer.
    let described = b64("v=0\r\no=- 2 2 IN IP4 198.51.100.7\r\ns=-\r\nt=0 0\r\na=recvonly\r\n");
    let rows = vec![
        Row {
            case: "nothing is attached to the channel",
            arn: "arn:aws:kinesisvideo:us-east-1:123456789012:channel/nobody-home/1700000001",
            sender: "alexa-1",
            offer: b64("v=0\r\no=- 1 1 IN IP4 203.0.113.1\r\ns=-\r\nt=0 0\r\na=sendrecv\r\n"),
            mastering: Mastering::Nobody,
            answer: None,
        },
        Row {
            case: "a master takes the offer and answers nothing",
            arn: "arn:aws:kinesisvideo:eu-west-1:210987654321:channel/silent.master_1/42",
            sender: "alexa.sender_2-X9",
            // A payload that is not a session description at all: the member is relayed
            // verbatim and nothing reads it.
            offer: "QQQQQQQQ".to_string(),
            mastering: Mastering::Silent,
            answer: None,
        },
        Row {
            case: "a master answers a different client",
            arn: "arn:aws:kinesisvideo:ap-northeast-1:999999999999:channel/wrong-peer/7",
            sender: "alexa-3",
            // Base64 without the padding the modelled class admits but does not mandate.
            offer: b64("a=sendonly").trim_end_matches('=').to_string(),
            mastering: Mastering::Answering {
                recipient: Some("somebody-else"),
                payload: described.clone(),
            },
            answer: None,
        },
        Row {
            case: "a master answers this sender",
            arn: "arn:aws:kinesisvideo:us-west-2:123456789012:channel/relayed/1700000002",
            sender: "a",
            offer: b64("x"),
            mastering: Mastering::Answering {
                recipient: None,
                payload: described.clone(),
            },
            answer: Some(described.clone()),
        },
        Row {
            case: "a master answers with the shortest answer the member admits",
            arn: "arn:aws:kinesisvideo:us-east-2:123456789012:channel/one-character/8",
            sender: "alexa-5",
            offer: b64(&"a=candidate:1 1 udp 2130706431 192.0.2.4 51820 typ host\r\n".repeat(40)),
            mastering: Mastering::Answering {
                recipient: None,
                payload: "x".to_string(),
            },
            answer: Some("x".to_string()),
        },
        Row {
            case: "a master answers past the member's modelled maximum",
            arn: "arn:aws:kinesisvideo:sa-east-1:123456789012:channel/too-long/9",
            sender: "alexa-6",
            offer: b64("v=0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n"),
            mastering: Mastering::Answering {
                recipient: None,
                // One character past the modelled `Answer` `@length`, which the member
                // cannot carry: reported as no answer rather than as a forbidden value.
                payload: "Q".repeat(MAX_ANSWER_LEN + 1),
            },
            answer: None,
        },
    ];

    let (engine, router) = emulator();
    let mut attached = Vec::new();
    for row in &rows {
        seed_channel(&engine, row.arn);
        attached.extend(attach(&engine, row.arn, &row.mastering));
    }

    for row in &rows {
        let case = row.case;
        let (status, body) = call(
            &router,
            SEND_ALEXA_OFFER_TO_MASTER,
            &offer_body(row.arn, row.sender, &row.offer),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with {body}"
        );
        // The document states the shape's one body member, whatever the service has for it.
        let stated = body
            .get("Answer")
            .unwrap_or_else(|| panic!("case {case:?}: the Answer member must be stated, got {body}"));
        match &row.answer {
            None => assert!(
                stated.is_null(),
                "case {case:?}: no peer answered this sender, so Answer must be null, got {stated}"
            ),
            Some(expected) => assert_eq!(
                stated.as_str(),
                Some(expected.as_str()),
                "case {case:?}: Answer must be the attached master's own payload, got {stated}"
            ),
        }
        assert_ne!(
            stated.as_str(),
            Some(row.offer.as_str()),
            "case {case:?}: the Answer must never be the offer echoed back"
        );

        // Read back out of the channel's own record of that offer, which holds exactly what
        // the call answered with.
        let state = engine.state::<SignalingState>();
        let store = state.lock();
        let channel = store
            .resolve_channel(row.arn)
            .unwrap_or_else(|error| panic!("case {case:?}: {error:?}"));
        let logged: Vec<_> = channel.offers_from(row.sender).collect();
        assert_eq!(
            logged.len(),
            1,
            "case {case:?}: the accepted offer must be logged once, got {:?}",
            channel.offers
        );
        let recorded = logged.first().expect("the offer was just logged");
        assert_eq!(
            recorded.message_payload, row.offer,
            "case {case:?}: the log must hold the payload as sent"
        );
        assert_eq!(
            recorded.answer, row.answer,
            "case {case:?}: the record must hold the answer the call reported"
        );
    }
}

/// RULE (the document half): every body member an output shape declares is stated — the value
/// the service has, or JSON null where it has none — so a client can tell "no value" from a
/// member it never saw.
///
/// The rows are this endpoint's two operations: one whose member the service always has a
/// value for, and one whose member it has none for until a peer answers.
#[tokio::test]
async fn a_success_document_states_every_member_its_output_shape_declares() {
    const ARN: &str = "arn:aws:kinesisvideo:us-east-1:123456789012:channel/stated/1700000003";

    let (engine, router) = emulator();
    seed_channel(&engine, ARN);

    // `GetIceServerConfig` always has a value for its one member, so the document states it
    // as that value and nothing is nulled.
    let (status, body) = call(
        &router,
        GET_ICE_SERVER_CONFIG,
        &serde_json::json!({ "ChannelARN": ARN, "ClientId": "viewer-1" }).to_string(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"an issued credential set\": expected HTTP 200, got {status} with {body}"
    );
    let servers = body.get("IceServerList").unwrap_or_else(|| {
        panic!("case \"an issued credential set\": IceServerList must be stated, got {body}")
    });
    assert!(
        servers.as_array().is_some_and(|list| !list.is_empty()),
        "case \"an issued credential set\": the member must carry the issued servers, got \
         {servers}"
    );

    // `SendAlexaOfferToMaster` has none until a peer answers, so the same document states its
    // member as null — and keeps stating it that way for a repeated call.
    for attempt in 1..=2 {
        let (status, body) = call(
            &router,
            SEND_ALEXA_OFFER_TO_MASTER,
            &offer_body(ARN, "alexa-1", &b64("v=0\r\na=sendrecv\r\n")),
        )
        .await;
        assert_eq!(
            status, 200,
            "case \"attempt {attempt}\": expected HTTP 200, got {status} with {body}"
        );
        assert_eq!(
            body,
            serde_json::json!({ "Answer": null }),
            "case \"attempt {attempt}\": the document must state Answer as null and nothing \
             else, got {body}"
        );
    }
}

/// RULE: the member is filled by CONNECTIVITY, not by the channel — the identical call
/// answers null while no peer is answering and the master's payload once one is, on one
/// channel, with one offer.
#[tokio::test]
async fn one_channel_answers_null_until_a_master_answers_and_again_afterwards() {
    const ARN: &str = "arn:aws:kinesisvideo:us-east-1:123456789012:channel/gated/1700000004";
    const SENDER: &str = "alexa-1";

    let (engine, router) = emulator();
    seed_channel(&engine, ARN);
    let offer = b64("v=0\r\no=- 1 1 IN IP4 203.0.113.1\r\ns=-\r\nt=0 0\r\n");
    let answer = b64("v=0\r\no=- 5 5 IN IP4 198.51.100.9\r\ns=-\r\nt=0 0\r\na=sendrecv\r\n");

    // Phase 1 — nobody is attached.
    let (status, body) = call(
        &router,
        SEND_ALEXA_OFFER_TO_MASTER,
        &offer_body(ARN, SENDER, &offer),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"before any master\": expected HTTP 200, got {status} with {body}"
    );
    assert_eq!(
        body.get("Answer"),
        Some(&serde_json::Value::Null),
        "case \"before any master\": expected Answer null, got {body}"
    );

    // Phase 2 — a master attaches and answers this sender.
    let attached = attach(
        &engine,
        ARN,
        &Mastering::Answering {
            recipient: None,
            payload: answer.clone(),
        },
    );
    let (status, body) = call(
        &router,
        SEND_ALEXA_OFFER_TO_MASTER,
        &offer_body(ARN, SENDER, &offer),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"with a master attached\": expected HTTP 200, got {status} with {body}"
    );
    assert_eq!(
        body.get("Answer").and_then(serde_json::Value::as_str),
        Some(answer.as_str()),
        "case \"with a master attached\": expected the master's payload, got {body}"
    );

    // Phase 3 — that master's connection goes away; the identical call is null again. A
    // socket that went away holds the channel's master slot until the channel reads its own
    // session and notices, so the case waits for that CONDITION rather than for a fixed
    // time.
    if let Some(handle) = attached {
        handle.abort();
    }
    let deadline = tokio::time::Instant::now() + CONDITION_DEADLINE;
    loop {
        let (status, body) = call(
            &router,
            SEND_ALEXA_OFFER_TO_MASTER,
            &offer_body(ARN, SENDER, &offer),
        )
        .await;
        assert_eq!(
            status, 200,
            "case \"after the master is gone\": expected HTTP 200, got {status} with {body}"
        );
        if body.get("Answer") == Some(&serde_json::Value::Null) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "case \"after the master is gone\": the call must answer null once no peer \
             answers, got {body}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}
