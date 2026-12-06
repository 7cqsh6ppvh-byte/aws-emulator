// SPDX-License-Identifier: CC0-1.0

//! What an Alexa offer is answered with across a channel's own LIFECYCLE: a channel that was
//! created, deleted, and created again under the same name.
//!
//! The rule these cases assert, one level above the recorded exchange:
//!
//! > A channel on this data plane is identified by its ARN, and the `Answer` of
//! > `SendAlexaOfferToMaster` carries ONLY what a master peer attached to THAT channel sent
//! > back for this sender ("this API returns the SDP answer from the connected master. If the
//! > master is not connected to the signaling channel, redelivery requests are made until the
//! > message expires" — `smithy_query(query="doc",shape="SendAlexaOfferToMaster")`). So an
//! > offer to a registered channel nothing is attached to as master is ACCEPTED with HTTP 200
//! > carrying no answer value, and an ARN the registry does not hold — never created, deleted,
//! > or superseded by a channel created later under the same name — is refused 404
//! > `ResourceNotFoundException` naming the channel by the NAME its own ARN carries.
//!
//! The rows span what the rule generalises over: the channel-name forms an ARN carries, the
//! region, account and creation id each ARN states, the retention the channel was created
//! with (both published bounds of `SingleMasterConfiguration$MessageTtlSeconds` and a value
//! between them), and whether a master is attached to the channel the live ARN names.
//!
//! The channels here are created and deleted through the seams the Kinesis Video CONTROL
//! plane calls (`register_channel_of` / `forget_channel_of`), so each case drives the same
//! registry a `CreateSignalingChannel` / `DeleteSignalingChannel` pair drives.

use std::sync::Arc;

use bytes::Bytes;
use engine::InMemoryEngine;
use service_com_amazonaws_kinesisvideosignaling_awsacuitysignalingservice as signaling;
use signaling::state::session::PeerConnection;
use signaling::state::{
    forget_channel_of, knows_channel_of, register_channel_of, ChannelRegistration,
    ComAmazonawsKinesisvideosignalingAwsacuitysignalingserviceState as SignalingState,
    MAX_MESSAGE_TTL_SECS, MIN_MESSAGE_TTL_SECS,
};
use smithy_server_runtime::MultiServiceRouter;

const SEND_ALEXA_OFFER_TO_MASTER: &str = "/v1/send-alexa-offer-to-master";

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
/// document does not carry at all. The `x-amzn-errortype` header is folded into `__type` so
/// one accessor reads the error shape whichever path refused the request.
async fn call(router: &MultiServiceRouter, path: &str, body: &str) -> (u16, serde_json::Value) {
    let response = router.dispatch(request(path, body)).await;
    let status = response.status().as_u16();
    let errortype = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response.into_body();
    let mut parsed: serde_json::Value = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "a response body must be JSON ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    if let (Some(errortype), Some(object)) = (errortype, parsed.as_object_mut()) {
        object
            .entry("__type".to_string())
            .or_insert(serde_json::Value::String(errortype));
    }
    (status, parsed)
}

/// The modelled error shape a failure answered with.
fn error_code(body: &serde_json::Value) -> String {
    body.get("__type")
        .and_then(serde_json::Value::as_str)
        .map(|code| code.rsplit(['#', '/']).next().unwrap_or(code).to_string())
        .unwrap_or_else(|| format!("no __type in {body}"))
}

/// The message a refusal carries.
fn error_message(body: &serde_json::Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Base64, the encoding `MessagePayload` and `Answer` carry SDP in: the SDK's own
/// standard-alphabet codec, the one the wire serializer uses for a blob.
fn b64(text: &str) -> String {
    aws_smithy_types::base64::encode(text)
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

/// Attach a MASTER peer to `arn` that answers every offer delivered to it with `answer`,
/// addressed to whoever sent the offer.
///
/// The peer is driven through the SAME session a real master's socket task drives: its
/// bounded queue is read, the sender of each delivered offer is taken out of the frame, and
/// the answer is handed back through the channel's session, so an `Answer` a call reports is
/// one this device supplied.
fn attach_master(engine: &InMemoryEngine, arn: &str, answer: &str) -> tokio::task::JoinHandle<()> {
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
    let answer = answer.to_string();
    let arn = arn.to_string();
    tokio::spawn(async move {
        while let Some(frame) = queued.recv().await {
            let parsed: serde_json::Value = serde_json::from_str(&frame).unwrap_or_else(|error| {
                panic!("a delivered frame must be JSON ({error}): {frame}")
            });
            let sender = parsed
                .get("senderClientId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            let mut store = state.lock();
            if let Ok(channel) = store.resolve_channel_mut(&arn) {
                channel.session.deliver_answer(&sender, &answer);
            }
        }
    })
}

/// One row: a channel name, the ARNs of its first and its recreated incarnation, the
/// retention it is created with, and what (if anything) masters the recreated channel.
struct Row {
    case: &'static str,
    /// The channel name both ARNs carry — the name a refusal has to report.
    name: &'static str,
    /// The ARN of the channel that is created and then deleted.
    stale_arn: &'static str,
    /// The ARN of the channel created afterwards under the same name, with its own
    /// creation id.
    live_arn: &'static str,
    /// `SingleMasterConfiguration$MessageTtlSeconds` the live channel is created with.
    message_ttl_secs: i32,
    /// The answer a master attached to the live channel sends, if one is attached at all.
    master_answer: Option<String>,
}

/// RULE: a channel is its ARN. An offer to a registered channel with no master attached is
/// accepted with no answer value; an ARN the registry does not hold is 404
/// `ResourceNotFoundException` named by the channel name out of that very ARN, even once a
/// channel of the same name exists again.
#[tokio::test]
async fn an_offer_answers_the_arn_the_registry_holds_and_refuses_the_one_it_does_not() {
    let sdp_answer = b64("v=0\r\no=- 7 7 IN IP4 198.51.100.21\r\ns=-\r\nt=0 0\r\na=recvonly\r\n");
    let rows = vec![
        Row {
            case: "a plain channel name, recreated with a later creation id",
            name: "demo-channel",
            stale_arn: "arn:aws:kinesisvideo:us-east-1:123456789012:channel/demo-channel/1700000001",
            live_arn: "arn:aws:kinesisvideo:us-east-1:123456789012:channel/demo-channel/1700000002",
            // The lowest retention the control plane's own member admits.
            message_ttl_secs: MIN_MESSAGE_TTL_SECS,
            master_answer: Some(sdp_answer.clone()),
        },
        Row {
            case: "a name carrying every character the name pattern admits",
            name: "a.b_c-D9",
            stale_arn: "arn:aws:kinesisvideo:eu-west-1:210987654321:channel/a.b_c-D9/42",
            live_arn: "arn:aws:kinesisvideo:eu-west-1:210987654321:channel/a.b_c-D9/43",
            message_ttl_secs: 30,
            master_answer: None,
        },
        Row {
            case: "a one-character name at the highest retention",
            name: "a",
            stale_arn: "arn:aws:kinesisvideo:ap-northeast-1:999999999999:channel/a/1",
            live_arn: "arn:aws:kinesisvideo:ap-northeast-1:999999999999:channel/a/2",
            // The highest retention that member admits.
            message_ttl_secs: MAX_MESSAGE_TTL_SECS,
            master_answer: Some("x".to_string()),
        },
    ];

    let (engine, router) = emulator();

    for row in &rows {
        let case = row.case;
        let sender = "alexa-1";
        let offer = b64("v=0\r\no=- 1 1 IN IP4 203.0.113.1\r\ns=-\r\nt=0 0\r\na=sendrecv\r\n");
        let expected_message = format!("{} channel does not exist !", row.name);

        // The first incarnation is created and then deleted, the way the control plane
        // creates and deletes one.
        assert_eq!(
            register_channel_of(&*engine, row.stale_arn, row.message_ttl_secs),
            ChannelRegistration::Registered,
            "case {case:?}: the first incarnation must be registered"
        );
        assert!(
            forget_channel_of(&*engine, row.stale_arn),
            "case {case:?}: the first incarnation must have been deleted"
        );

        // An offer to the deleted channel's ARN is refused, named by the channel name that
        // ARN carries.
        let (status, body) = call(
            &router,
            SEND_ALEXA_OFFER_TO_MASTER,
            &offer_body(row.stale_arn, sender, &offer),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: a deleted channel's ARN must be refused 404, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected ResourceNotFoundException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            expected_message,
            "case {case:?}: expected {expected_message:?}, got {body}"
        );

        // A channel of the SAME NAME is created again, with its own creation id.
        assert_eq!(
            register_channel_of(&*engine, row.live_arn, row.message_ttl_secs),
            ChannelRegistration::Registered,
            "case {case:?}: the recreated channel must be registered"
        );
        assert!(
            knows_channel_of(&*engine, row.live_arn),
            "case {case:?}: the recreated channel's ARN must resolve"
        );
        assert!(
            !knows_channel_of(&*engine, row.stale_arn),
            "case {case:?}: the deleted channel's ARN must not resolve again"
        );

        // The recreated channel is live and has no master: the offer is ACCEPTED and carries
        // no answer, because no peer described a session for it.
        let (status, body) = call(
            &router,
            SEND_ALEXA_OFFER_TO_MASTER,
            &offer_body(row.live_arn, sender, &offer),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: an offer to the live channel must be accepted, got {status} with \
             {body}"
        );
        let stated = body.get("Answer").unwrap_or_else(|| {
            panic!("case {case:?}: the Answer member must be stated, got {body}")
        });
        assert!(
            stated.is_null(),
            "case {case:?}: no master is attached, so Answer must carry no value, got {stated}"
        );
        // The channel's own record of that offer holds no answer either, so the response is
        // what the data plane kept and not a value composed for the reply.
        {
            let state = engine.state::<SignalingState>();
            let store = state.lock();
            let channel = store
                .resolve_channel(row.live_arn)
                .unwrap_or_else(|error| panic!("case {case:?}: {error:?}"));
            let logged: Vec<_> = channel.offers_from(sender).collect();
            assert_eq!(
                logged.len(),
                1,
                "case {case:?}: the accepted offer must be logged once, got {:?}",
                channel.offers
            );
            assert_eq!(
                logged.first().and_then(|offer| offer.answer.as_deref()),
                None,
                "case {case:?}: the logged offer must record no answer, got {:?}",
                channel.offers
            );
        }

        // The stale ARN keeps being refused the same way now a channel of that name exists.
        let (status, body) = call(
            &router,
            SEND_ALEXA_OFFER_TO_MASTER,
            &offer_body(row.stale_arn, sender, &offer),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: the stale ARN must still be refused once the name exists again, \
             got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            expected_message,
            "case {case:?}: expected {expected_message:?}, got {body}"
        );

        // Positive control: a master attached to the recreated channel answers this sender,
        // and that peer's own payload is what the member carries.
        if let Some(answer) = &row.master_answer {
            let _attached = attach_master(&engine, row.live_arn, answer);
            let (status, body) = call(
                &router,
                SEND_ALEXA_OFFER_TO_MASTER,
                &offer_body(row.live_arn, "alexa-2", &offer),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: an answered offer must be 200, got {status} with {body}"
            );
            assert_eq!(
                body.get("Answer").and_then(serde_json::Value::as_str),
                Some(answer.as_str()),
                "case {case:?}: Answer must be the attached master's own payload, got {body}"
            );
        }
    }
}
