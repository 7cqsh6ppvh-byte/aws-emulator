// SPDX-License-Identifier: CC0-1.0

//! The METADATA a device downlink send must carry, end to end over HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with a
//! signed `http::Request` — so what is asserted is what an SDK client sees, not a handler
//! return value.
//!
//! The rule under test, asserted over a SET of requests rather than one recorded request:
//! `SendDataToWirelessDevice` needs the `WirelessMetadata` block that says how the frame is
//! to be transmitted, so a request that omits the member is refused as bad input — HTTP 400,
//! `ValidationException` in the body and in `x-amzn-errortype`, one fixed sentence — and the
//! refusal is ordered AHEAD of everything the request addresses: no `MessageId` is minted,
//! the addressed device's queue is left exactly as it was, and an id the account does not
//! hold is answered that same 400 rather than the 404 a send that carried metadata would get.
//! A request that DOES carry the block is accepted, whatever is inside it.
//!
//! The cases span what the send varies: both ends of the published `TransmitMode` range,
//! payloads at the empty end, in the middle and at the published length bound, both device
//! technologies, and the three classes of addressed id (a held device, a minted-form id the
//! account does not hold, an id that is not minted-form at all). The accepted rows then span
//! the metadata block's own shapes: empty, the LoRaWAN record, and the Sidewalk record.

use http::{Method, StatusCode};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The wire harness and the seeding this crate's suites already share.
use super::destination_and_wireless_device_lifecycle::{call, error_code, router};
use super::multicast_group_device_association::{seed_destination, seed_device};
use super::multicast_group_update_and_delete::call_with_headers;

/// The sentence this service refuses a send with no `WirelessMetadata` with — the one the
/// implementation publishes, so the suite pins the service's own text rather than a copy.
use service_com_amazonaws_iotwireless_iotwireless::state::WIRELESS_METADATA_REQUIRED_MESSAGE;

/// `TransmitMode`'s published range and `PayloadData`'s published length bound.
/// Source: `smithy_query(query="operation", operation="SendDataToWirelessDevice")`.
const TRANSMIT_MODE_MIN: i64 = 0;
const TRANSMIT_MODE_MAX: i64 = 1;
const PAYLOAD_DATA_MAX_LEN: usize = 2048;

/// The error shape a refused request is answered with, and the member the modelled shape
/// declares its text in.
/// Source: `smithy_query(query="shape", shape="ValidationException")`.
const VALIDATION_EXCEPTION: &str = "ValidationException";
const MODELLED_MESSAGE_MEMBER: &str = "Message";

/// `SendDataToWirelessDevice` over the wire, keeping the headers as well as the body.
async fn send(router: &MultiServiceRouter, device_id: &str, body: Value) -> super::multicast_group_update_and_delete::Answer {
    call_with_headers(
        router,
        Method::POST,
        &format!("/wireless-devices/{device_id}/data"),
        Some(body),
    )
    .await
}

/// `MaxResults`' published ceiling on `ListQueuedMessages`, so one page holds every message
/// a case queues.
/// Source: `smithy_query(query="operation", operation="ListQueuedMessages")`.
const MAX_RESULTS_MAX: i64 = 250;

/// The `MessageId`s the device's downlink queue holds, in queue order.
async fn queued_ids(router: &MultiServiceRouter, device_id: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        Method::GET,
        &format!("/wireless-devices/{device_id}/data?maxResults={MAX_RESULTS_MAX}"),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "reading the queue of {device_id} expected 200, got {status} {body}"
    );
    body["DownlinkQueueMessagesList"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|message| {
            message["MessageId"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Seed one device of each technology, so no row depends on the device's technology.
async fn seed_devices(router: &MultiServiceRouter) -> Vec<(&'static str, String)> {
    seed_destination(router, "MetadataGateDest").await;
    vec![
        (
            "a LoRaWAN device",
            seed_device(
                router,
                json!({
                    "Type": "LoRaWAN",
                    "Name": "metadata-gate-lorawan",
                    "DestinationName": "MetadataGateDest",
                    "LoRaWAN": { "DevEui": "0000000000000c01" },
                }),
            )
            .await,
        ),
        (
            "a Sidewalk device",
            seed_device(
                router,
                json!({
                    "Type": "Sidewalk",
                    "Name": "metadata-gate-sidewalk",
                    "DestinationName": "MetadataGateDest",
                }),
            )
            .await,
        ),
    ]
}

/// The bodies a send is driven with, each WITHOUT the metadata member: the member's absence
/// is the only thing every row shares.
fn bodies_without_metadata() -> Vec<(&'static str, Value)> {
    vec![
        (
            "unacknowledged, a short payload",
            json!({ "TransmitMode": TRANSMIT_MODE_MIN, "PayloadData": "QUJD" }),
        ),
        (
            "acknowledged, a one-byte payload",
            json!({ "TransmitMode": TRANSMIT_MODE_MAX, "PayloadData": "QQ==" }),
        ),
        (
            "an empty payload",
            json!({ "TransmitMode": TRANSMIT_MODE_MIN, "PayloadData": "" }),
        ),
        (
            "a payload at the published length bound",
            json!({
                "TransmitMode": TRANSMIT_MODE_MAX,
                "PayloadData": "A".repeat(PAYLOAD_DATA_MAX_LEN),
            }),
        ),
    ]
}

/// A send that omits `WirelessMetadata` is refused in the modelled envelope, and queues
/// nothing — for every device, every payload and both transmit modes.
#[tokio::test]
async fn a_send_without_wireless_metadata_is_refused_and_queues_nothing() {
    let router = router();
    let devices = seed_devices(&router).await;

    for (device_case, device_id) in &devices {
        let before = queued_ids(&router, device_id).await;
        for (case, body) in bodies_without_metadata() {
            let answered = send(&router, device_id, body).await;
            assert_eq!(
                answered.status,
                StatusCode::BAD_REQUEST,
                "case {device_case:?}/{case:?}: expected 400, got {} {}",
                answered.status,
                answered.body
            );
            assert_eq!(
                answered.error_type, VALIDATION_EXCEPTION,
                "case {device_case:?}/{case:?}: expected the error shape in \
                 x-amzn-errortype, got {:?}",
                answered.error_type
            );
            assert_eq!(
                error_code(&answered.body),
                VALIDATION_EXCEPTION,
                "case {device_case:?}/{case:?}: expected {VALIDATION_EXCEPTION}, got {}",
                answered.body
            );
            // The whole sentence, in the member the modelled shape declares: a reworded or
            // prefixed message fails too, and nothing of the request is interpolated.
            assert_eq!(
                answered.body[MODELLED_MESSAGE_MEMBER].as_str(),
                Some(WIRELESS_METADATA_REQUIRED_MESSAGE),
                "case {device_case:?}/{case:?}: expected the metadata sentence, got {}",
                answered.body
            );
            assert!(
                answered.body.get("MessageId").is_none(),
                "case {device_case:?}/{case:?}: a refused send must mint no MessageId, got {}",
                answered.body
            );
            assert_eq!(
                queued_ids(&router, device_id).await,
                before,
                "case {device_case:?}/{case:?}: a refused send must leave the queue exactly \
                 as it was"
            );
        }
    }
}

/// The gate is ordered ahead of the device lookup: an id the account does not hold, and one
/// that is not even minted-form, are answered the same 400 when the metadata member is
/// absent — so the refusal cannot have come from resolving the id.
#[tokio::test]
async fn the_metadata_gate_is_refused_before_the_addressed_device_is_resolved() {
    let router = router();
    let devices = seed_devices(&router).await;
    let held = devices[0].1.clone();

    // (case, the addressed id)
    let addressed: Vec<(&str, String)> = vec![
        ("a device the account holds", held.clone()),
        (
            "a minted-form id the account does not hold",
            "11111111-1111-4111-8111-111111111111".to_string(),
        ),
        ("an id that is not minted-form", "not-a-device".to_string()),
        ("the held id in the wrong case", held.to_uppercase()),
    ];

    for (case, id) in &addressed {
        let answered = send(
            &router,
            id,
            json!({ "TransmitMode": TRANSMIT_MODE_MIN, "PayloadData": "QUJD" }),
        )
        .await;
        assert_eq!(
            answered.status,
            StatusCode::BAD_REQUEST,
            "case {case:?}: expected 400 before the id is resolved, got {} {}",
            answered.status,
            answered.body
        );
        assert_eq!(
            answered.body[MODELLED_MESSAGE_MEMBER].as_str(),
            Some(WIRELESS_METADATA_REQUIRED_MESSAGE),
            "case {case:?}: expected the metadata sentence, got {}",
            answered.body
        );
    }

    // And the same send WITH the block reaches the lookup, which is what tells the two
    // refusals apart: the unheld ids are the modelled 404 then.
    for (case, id) in &addressed {
        let answered = send(
            &router,
            id,
            json!({
                "TransmitMode": TRANSMIT_MODE_MIN,
                "PayloadData": "QUJD",
                "WirelessMetadata": {},
            }),
        )
        .await;
        let expected = if id == &held {
            StatusCode::ACCEPTED
        } else {
            StatusCode::NOT_FOUND
        };
        assert_eq!(
            answered.status, expected,
            "case {case:?}: with metadata the send must reach the device lookup, expected \
             {expected}, got {} {}",
            answered.status, answered.body
        );
    }
}

/// A send that carries the block is accepted whatever is inside it — an empty block, the
/// LoRaWAN record, the Sidewalk record — and each accepted send queues exactly one message.
#[tokio::test]
async fn a_send_carrying_the_metadata_block_is_accepted_whatever_it_holds() {
    let router = router();
    let devices = seed_devices(&router).await;

    // (case, the WirelessMetadata block the send carries)
    let metadata: Vec<(&str, Value)> = vec![
        ("a block with no technology record", json!({})),
        (
            "a LoRaWAN record",
            json!({ "LoRaWAN": { "FPort": 1 } }),
        ),
        (
            "a LoRaWAN record with participating gateways",
            json!({
                "LoRaWAN": {
                    "FPort": 223,
                    "ParticipatingGateways": {
                        "DownlinkMode": "SEQUENTIAL",
                        "GatewayList": [
                            { "GatewayId": "gw-1", "DownlinkFrequency": 923_300_000_i64 },
                        ],
                        "TransmissionInterval": 60,
                    },
                },
            }),
        ),
        (
            "a Sidewalk record",
            json!({
                "Sidewalk": {
                    "Seq": 7,
                    "MessageType": "CUSTOM_COMMAND_ID_NOTIFY",
                    "AckModeRetryDurationSecs": 30,
                },
            }),
        ),
    ];

    for (device_case, device_id) in &devices {
        let mut expected_depth = queued_ids(&router, device_id).await.len();
        for (case, block) in &metadata {
            for transmit_mode in [TRANSMIT_MODE_MIN, TRANSMIT_MODE_MAX] {
                let answered = send(
                    &router,
                    device_id,
                    json!({
                        "TransmitMode": transmit_mode,
                        "PayloadData": "QUJD",
                        "WirelessMetadata": block.clone(),
                    }),
                )
                .await;
                assert_eq!(
                    answered.status,
                    StatusCode::ACCEPTED,
                    "case {device_case:?}/{case:?} mode {transmit_mode}: expected 202, got \
                     {} {}",
                    answered.status,
                    answered.body
                );
                let message_id = answered.body["MessageId"].as_str().unwrap_or_default();
                assert!(
                    !message_id.is_empty(),
                    "case {device_case:?}/{case:?} mode {transmit_mode}: expected a \
                     MessageId, got {}",
                    answered.body
                );
                expected_depth += 1;
                let queued = queued_ids(&router, device_id).await;
                assert_eq!(
                    queued.len(),
                    expected_depth,
                    "case {device_case:?}/{case:?} mode {transmit_mode}: the accepted send \
                     must queue exactly one message, got {queued:?}"
                );
                assert_eq!(
                    queued.last().map(String::as_str),
                    Some(message_id),
                    "case {device_case:?}/{case:?} mode {transmit_mode}: the queued message \
                     must be the one the send answered with, got {queued:?}"
                );
            }
        }
    }
}
