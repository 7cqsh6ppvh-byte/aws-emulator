// SPDX-License-Identifier: CC0-1.0

//! The per-device downlink message queue, end to end over HTTP.
//!
//! Every case drives the real `restJson1` wire path — `MultiServiceRouter::dispatch` with a
//! signed `http::Request` — so what is asserted is what an SDK client sees, not a handler
//! return value.
//!
//! The rule under test, asserted over a SET of inputs rather than one recorded request:
//! `SendDataToWirelessDevice` appends the frame it carries to the addressed device's downlink
//! queue and answers with the `MessageId` that message is queued under, so `ListQueuedMessages`
//! serves exactly the messages queued for that device — oldest first, at any page size — and
//! `DeleteQueuedMessages` removes the one message it names, or the whole queue when it names
//! the wildcard id. All three resolve what they address against stored state, so a device id
//! the account does not hold, or a message the queue does not hold, is a 404 that changes
//! nothing.
//!
//! The cases vary the device type, the transmit mode across its published range, the payload
//! across its published length bound, which technology record the send's wireless metadata
//! carries, how many messages a queue holds (none, one, several), the
//! page size the queue is walked at, and which message a delete names.
//!
//! The wire harness is the one the destination/device suite already has: `tests/all/*.rs` are
//! modules of ONE test target, so `router`, `call` and `error_code` are shared from there and
//! the seeding helpers from the multicast suite.

use http::{Method, StatusCode};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::destination_and_wireless_device_lifecycle::{call, error_code, router};
use super::multicast_group_device_association::{seed_destination, seed_device};

/// The most messages this emulator keeps in one device's downlink queue — the ceiling the
/// implementation declares, so the suite asserts the bound the service enforces rather than a
/// number copied by hand.
use service_com_amazonaws_iotwireless_iotwireless::state::MAX_QUEUED_DOWNLINK_MESSAGES;

/// AWS's two sentences for a 404 on the downlink-queue path: the one a SEND answers with, and
/// the one the queue's READ and DELETE answer with. Both are wholly fixed text that names no
/// resource, spelled out here so the suite pins each wording rather than whatever the service
/// emits.
const SEND_NOT_FOUND_MESSAGE: &str = "Resource not found.";
const QUEUE_NOT_FOUND_MESSAGE: &str = "resource not found";

/// `TransmitMode`'s published range, and `PayloadData`'s published length bound.
/// Source: `smithy_query(query="operation", operation="SendDataToWirelessDevice")`.
const TRANSMIT_MODE_MIN: i64 = 0;
const TRANSMIT_MODE_MAX: i64 = 1;
const PAYLOAD_DATA_MAX_LEN: usize = 2048;

/// `FPort`'s published range on `LoRaWANSendDataToDevice`, from the same source.
const F_PORT_MIN: i64 = 1;
const F_PORT_MAX: i64 = 223;

/// `MaxResults`' published range on `ListQueuedMessages`.
/// Source: `smithy_query(query="operation", operation="ListQueuedMessages")`.
const MAX_RESULTS_MIN: i64 = 0;
const MAX_RESULTS_MAX: i64 = 250;

/// The `MessageId` that addresses a device's whole queue, as `DeleteQueuedMessages`' own model
/// doc states it ("If message ID is `"*"`, it cleares the entire downlink queue").
const CLEAR_ALL: &str = "*";

/// A `WirelessMetadata` block carrying no technology record.
///
/// A send must carry the block — the service refuses one that omits it, which
/// `downlink_send_metadata_required.rs` is about — so a case that is not about the metadata's
/// CONTENT carries the emptiest block there is and varies what it does test.
fn bare_metadata() -> Value {
    json!({})
}

/// `SendDataToWirelessDevice` over the wire.
async fn send(router: &MultiServiceRouter, device_id: &str, body: Value) -> (StatusCode, Value) {
    call(
        router,
        Method::POST,
        &format!("/wireless-devices/{device_id}/data"),
        Some(body),
    )
    .await
}

/// `ListQueuedMessages` over the wire, with whatever query string the case needs.
async fn list(router: &MultiServiceRouter, device_id: &str, query: &str) -> (StatusCode, Value) {
    call(
        router,
        Method::GET,
        &format!("/wireless-devices/{device_id}/data{query}"),
        None,
    )
    .await
}

/// `DeleteQueuedMessages` over the wire.
async fn delete_queued(
    router: &MultiServiceRouter,
    device_id: &str,
    message_id: &str,
) -> (StatusCode, Value) {
    call(
        router,
        Method::DELETE,
        &format!("/wireless-devices/{device_id}/data?messageId={message_id}"),
        None,
    )
    .await
}

/// Walk every page of `ListQueuedMessages` at `max_results` and return the messages it
/// served, in the order it served them.
async fn queued(
    router: &MultiServiceRouter,
    device_id: &str,
    max_results: i64,
) -> Vec<Value> {
    let mut messages: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut query = format!("?maxResults={max_results}");
        if let Some(token) = &token {
            query.push_str(&format!("&nextToken={token}"));
        }
        let (status, body) = list(router, device_id, &query).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "case device={device_id} maxResults={max_results}: expected 200, got {status} \
             {body}"
        );
        let page = body["DownlinkQueueMessagesList"]
            .as_array()
            .unwrap_or_else(|| panic!("DownlinkQueueMessagesList must be a list, got {body}"))
            .clone();
        if max_results > 0 {
            assert!(
                page.len() as i64 <= max_results,
                "case device={device_id} maxResults={max_results}: a page served {} entries",
                page.len()
            );
        }
        messages.extend(page);
        token = body["NextToken"].as_str().map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    messages
}

/// The `MessageId`s a device's queue holds, in queue order.
async fn queued_ids(router: &MultiServiceRouter, device_id: &str, max_results: i64) -> Vec<String> {
    queued(router, device_id, max_results)
        .await
        .iter()
        .map(|message| {
            message["MessageId"]
                .as_str()
                .unwrap_or_else(|| panic!("a queued message must report a MessageId: {message}"))
                .to_string()
        })
        .collect()
}

/// One send in the plan: the body it carries, and the members the queue must report back.
struct SendCase {
    case: &'static str,
    body: Value,
    transmit_mode: i64,
    /// The `LoRaWAN` block the queued message must report, or `Value::Null` when the send
    /// carried no LoRaWAN metadata at all.
    lorawan: Value,
}

/// The sends every device in the plan is driven with: both ends of the published
/// `TransmitMode` range, a payload at the empty end and at the published length bound, a send
/// whose metadata block carries no technology record, one with a bare `FPort` at each end of
/// its published range, and one carrying the whole `ParticipatingGateways` block.
fn send_cases() -> Vec<SendCase> {
    vec![
        SendCase {
            case: "unacknowledged, a metadata block with no technology record",
            body: json!({
                "TransmitMode": TRANSMIT_MODE_MIN,
                "PayloadData": "QUJD",
                "WirelessMetadata": bare_metadata(),
            }),
            transmit_mode: TRANSMIT_MODE_MIN,
            lorawan: Value::Null,
        },
        SendCase {
            case: "acknowledged, lowest FPort",
            body: json!({
                "TransmitMode": TRANSMIT_MODE_MAX,
                "PayloadData": "QQ==",
                "WirelessMetadata": { "LoRaWAN": { "FPort": F_PORT_MIN } },
            }),
            transmit_mode: TRANSMIT_MODE_MAX,
            lorawan: json!({ "FPort": F_PORT_MIN }),
        },
        SendCase {
            case: "empty payload, highest FPort",
            body: json!({
                "TransmitMode": TRANSMIT_MODE_MIN,
                "PayloadData": "",
                "WirelessMetadata": { "LoRaWAN": { "FPort": F_PORT_MAX } },
            }),
            transmit_mode: TRANSMIT_MODE_MIN,
            lorawan: json!({ "FPort": F_PORT_MAX }),
        },
        SendCase {
            case: "payload at the published length bound",
            body: json!({
                "TransmitMode": TRANSMIT_MODE_MAX,
                "PayloadData": "A".repeat(PAYLOAD_DATA_MAX_LEN),
                "WirelessMetadata": bare_metadata(),
            }),
            transmit_mode: TRANSMIT_MODE_MAX,
            lorawan: Value::Null,
        },
        SendCase {
            case: "the whole participating-gateways block",
            body: json!({
                "TransmitMode": TRANSMIT_MODE_MIN,
                "PayloadData": "QUJDRA==",
                "WirelessMetadata": {
                    "LoRaWAN": {
                        "FPort": 42,
                        "ParticipatingGateways": {
                            "DownlinkMode": "SEQUENTIAL",
                            "GatewayList": [
                                { "GatewayId": "gw-1", "DownlinkFrequency": 923300000 },
                            ],
                            "TransmissionInterval": 60,
                        },
                    },
                },
            }),
            transmit_mode: TRANSMIT_MODE_MIN,
            lorawan: json!({
                "FPort": 42,
                "ParticipatingGateways": {
                    "DownlinkMode": "SEQUENTIAL",
                    "GatewayList": [{ "GatewayId": "gw-1", "DownlinkFrequency": 923300000 }],
                    "TransmissionInterval": 60,
                },
            }),
        },
        SendCase {
            case: "sidewalk metadata, which the queue reports no member for",
            body: json!({
                "TransmitMode": TRANSMIT_MODE_MIN,
                "PayloadData": "U2lkZQ==",
                "WirelessMetadata": {
                    "Sidewalk": {
                        "Seq": 7,
                        "MessageType": "CUSTOM_COMMAND_ID_NOTIFY",
                        "AckModeRetryDurationSecs": 30,
                    },
                },
            }),
            transmit_mode: TRANSMIT_MODE_MIN,
            lorawan: Value::Null,
        },
    ]
}

/// One LoRaWAN and one Sidewalk device, so no case depends on the device's technology.
async fn seed_devices(router: &MultiServiceRouter, destination: &str) -> Vec<(&'static str, String)> {
    let mut devices = Vec::new();
    devices.push((
        "lorawan",
        seed_device(
            router,
            json!({
                "Type": "LoRaWAN",
                "Name": "queue-lorawan",
                "DestinationName": destination,
                "LoRaWAN": { "DevEui": "0000000000000b01" },
            }),
        )
        .await,
    ));
    devices.push((
        "sidewalk",
        seed_device(
            router,
            json!({ "Type": "Sidewalk", "Name": "queue-sidewalk", "DestinationName": destination }),
        )
        .await,
    ));
    devices
}

/// A send appends to the addressed device's queue, and the queue's reader serves exactly the
/// messages sent to that device, oldest first, at every page size.
#[tokio::test]
async fn a_send_queues_the_frame_and_the_queue_serves_it_oldest_first() {
    let router = router();
    seed_destination(&router, "QueueDest").await;
    let devices = seed_devices(&router, "QueueDest").await;
    let cases = send_cases();

    // Before anything is sent, every device's queue is empty and pages to nothing.
    for (device_case, device_id) in &devices {
        assert!(
            queued(&router, device_id, MAX_RESULTS_MIN).await.is_empty(),
            "case {device_case:?}: a device nothing was sent to must hold no queued message"
        );
    }

    let mut sent: Vec<(&str, Vec<String>)> = Vec::new();
    for (device_case, device_id) in &devices {
        let mut ids = Vec::new();
        for case in &cases {
            let (status, answered) = send(&router, device_id, case.body.clone()).await;
            assert_eq!(
                status,
                StatusCode::ACCEPTED,
                "case {device_case:?}/{:?}: expected 202, got {status} {answered}",
                case.case
            );
            let message_id = answered["MessageId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {device_case:?}/{:?}: expected a MessageId, got {answered}",
                        case.case
                    )
                })
                .to_string();
            assert!(
                !message_id.is_empty(),
                "case {device_case:?}/{:?}: the MessageId must not be empty",
                case.case
            );
            assert!(
                !ids.contains(&message_id),
                "case {device_case:?}/{:?}: every send must get its own MessageId, got \
                 {message_id} twice",
                case.case
            );
            ids.push(message_id);
        }
        sent.push((device_case, ids));
    }

    for ((device_case, device_id), (_, ids)) in devices.iter().zip(&sent) {
        // One page size per shape of paging: none, one at a time, two at a time, and the
        // published upper bound, which serves the whole queue in one page.
        for max_results in [MAX_RESULTS_MIN, 1, 2, MAX_RESULTS_MAX] {
            assert_eq!(
                &queued_ids(&router, device_id, max_results).await,
                ids,
                "case {device_case:?} maxResults={max_results}: the queue must serve exactly \
                 the messages sent to this device, oldest first"
            );
        }

        // Each queued message reports the members the model gives `DownlinkQueueMessage`,
        // read off the send that queued it.
        let messages = queued(&router, device_id, MAX_RESULTS_MIN).await;
        let mut previous_received_at = String::new();
        for (case, message) in cases.iter().zip(&messages) {
            assert_eq!(
                message["TransmitMode"].as_i64(),
                Some(case.transmit_mode),
                "case {device_case:?}/{:?}: wrong TransmitMode in {message}",
                case.case
            );
            assert_eq!(
                message["LoRaWAN"], case.lorawan,
                "case {device_case:?}/{:?}: wrong LoRaWAN block in {message}",
                case.case
            );
            let received_at = message["ReceivedAt"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {device_case:?}/{:?}: expected a ReceivedAt, got {message}",
                        case.case
                    )
                })
                .to_string();
            assert!(
                received_at.contains('T') && received_at.ends_with('Z'),
                "case {device_case:?}/{:?}: ReceivedAt must be an ISO date-time, got \
                 {received_at:?}",
                case.case
            );
            assert!(
                received_at >= previous_received_at,
                "case {device_case:?}/{:?}: the queue order must not run backwards in time, \
                 got {received_at:?} after {previous_received_at:?}",
                case.case
            );
            previous_received_at = received_at;
        }
    }

    // The queues are per device: neither device's sends show up in the other's queue.
    let (first, second) = (&sent[0].1, &sent[1].1);
    for id in first {
        assert!(
            !second.contains(id),
            "the two devices must not share a message: {id} is in both"
        );
    }
}

/// A delete removes the one message it names and leaves the rest of the queue in order; the
/// wildcard id clears the whole queue. Both are idempotent.
#[tokio::test]
async fn a_delete_removes_the_named_message_and_the_wildcard_clears_the_queue() {
    let router = router();
    seed_destination(&router, "QueueDeleteDest").await;
    let devices = seed_devices(&router, "QueueDeleteDest").await;

    for (device_case, device_id) in &devices {
        let mut ids = Vec::new();
        for case in send_cases() {
            let (status, answered) = send(&router, device_id, case.body).await;
            assert_eq!(
                status,
                StatusCode::ACCEPTED,
                "case {device_case:?}/{:?}: seeding the queue failed: {status} {answered}",
                case.case
            );
            ids.push(answered["MessageId"].as_str().unwrap_or_default().to_string());
        }

        // Which message a delete names does not matter: the first, one in the middle and the
        // last each leave the rest of the queue in its order. The three are chosen before
        // any is removed, so each names a message the queue really held.
        let targets = vec![ids[0].clone(), ids[2].clone(), ids[ids.len() - 1].clone()];
        for target in targets {
            let (status, answered) = delete_queued(&router, device_id, &target).await;
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {device_case:?} delete {target}: expected 204, got {status} {answered}"
            );
            ids.remove(ids.iter().position(|id| id == &target).expect("a queued id"));
            assert_eq!(
                &queued_ids(&router, device_id, MAX_RESULTS_MIN).await,
                &ids,
                "case {device_case:?}: deleting {target} must leave the rest of the queue in \
                 order"
            );
            // A resume key still names a position in what is left, so paging the shortened
            // queue serves the same messages.
            assert_eq!(
                &queued_ids(&router, device_id, 1).await,
                &ids,
                "case {device_case:?}: deleting {target} must leave the paged queue in order"
            );
            // The message is gone, so naming it again is refused rather than reporting a
            // removal that did not happen — and the queue is left as it stands.
            let (status, answered) = delete_queued(&router, device_id, &target).await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "case {device_case:?} re-delete {target}: expected 404, got {status} {answered}"
            );
            assert_eq!(
                error_code(&answered),
                "ResourceNotFoundException",
                "case {device_case:?} re-delete {target}: expected ResourceNotFoundException, \
                 got {answered}"
            );
            assert_eq!(
                &queued_ids(&router, device_id, MAX_RESULTS_MIN).await,
                &ids,
                "case {device_case:?}: a refused delete must change nothing"
            );
        }

        // A message id the queue never held is refused the same way, and leaves it exactly as
        // it stands.
        let (status, answered) =
            delete_queued(&router, device_id, "00000000-0000-4000-8000-000000000000").await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "case {device_case:?}: deleting an unqueued message must be 404, got {status} \
             {answered}"
        );
        assert_eq!(
            answered["Message"].as_str(),
            Some(QUEUE_NOT_FOUND_MESSAGE),
            "case {device_case:?}: expected the not-found sentence, got {answered}"
        );
        assert_eq!(
            &queued_ids(&router, device_id, MAX_RESULTS_MIN).await,
            &ids,
            "case {device_case:?}: deleting an unqueued message must change nothing"
        );

        // The wildcard clears what is left, and clearing an empty queue is the same success.
        for attempt in 1..=2 {
            let (status, answered) = delete_queued(&router, device_id, CLEAR_ALL).await;
            assert_eq!(
                status,
                StatusCode::NO_CONTENT,
                "case {device_case:?} wildcard attempt {attempt}: expected 204, got {status} \
                 {answered}"
            );
            assert!(
                queued(&router, device_id, MAX_RESULTS_MIN).await.is_empty(),
                "case {device_case:?} wildcard attempt {attempt}: the queue must be empty"
            );
        }

        // The device still takes sends after its queue was cleared.
        let (status, answered) = send(
            &router,
            device_id,
            json!({
                "TransmitMode": TRANSMIT_MODE_MIN,
                "PayloadData": "QUJD",
                "WirelessMetadata": bare_metadata(),
            }),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::ACCEPTED,
            "case {device_case:?}: a cleared queue must still take a send, got {status} \
             {answered}"
        );
        assert_eq!(
            queued_ids(&router, device_id, MAX_RESULTS_MIN).await.len(),
            1,
            "case {device_case:?}: the cleared queue must now hold exactly the new message"
        );
    }
}

/// Every queue operation resolves the device against stored state: an id the account does not
/// hold is a 404 worded as that operation words the refusal, and it queues nothing.
#[tokio::test]
async fn an_unknown_wireless_device_is_refused_by_every_queue_operation() {
    let router = router();
    seed_destination(&router, "QueueMissingDest").await;
    let device_id = seed_device(
        &router,
        json!({ "Type": "LoRaWAN", "DestinationName": "QueueMissingDest" }),
    )
    .await;

    let unknown: Vec<(&str, String)> = vec![
        ("a uuid nothing holds", "11111111-1111-4111-8111-111111111111".to_string()),
        ("a real id in the wrong case", device_id.to_uppercase()),
        ("an id that is not a uuid", "not-a-device".to_string()),
    ];

    for (case, missing) in &unknown {
        let answers = [
            (
                "send",
                SEND_NOT_FOUND_MESSAGE,
                send(
                    &router,
                    missing,
                    json!({
                        "TransmitMode": TRANSMIT_MODE_MIN,
                        "PayloadData": "QUJD",
                        "WirelessMetadata": bare_metadata(),
                    }),
                )
                .await,
            ),
            ("list", QUEUE_NOT_FOUND_MESSAGE, list(&router, missing, "").await),
            (
                "delete one",
                QUEUE_NOT_FOUND_MESSAGE,
                delete_queued(&router, missing, "some-message").await,
            ),
            (
                "delete all",
                QUEUE_NOT_FOUND_MESSAGE,
                delete_queued(&router, missing, CLEAR_ALL).await,
            ),
        ];
        for (operation, expected_message, (status, answered)) in answers {
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "case {case:?} {operation}: expected 404, got {status} {answered}"
            );
            assert_eq!(
                error_code(&answered),
                "ResourceNotFoundException",
                "case {case:?} {operation}: expected ResourceNotFoundException, got {answered}"
            );
            // The refusal is the whole sentence the operation refuses a missing resource
            // with — a reworded or prefixed message fails too — and each names no resource
            // kind, so neither optional member is reported.
            assert_eq!(
                answered["Message"].as_str(),
                Some(expected_message),
                "case {case:?} {operation}: expected the not-found sentence, got {answered}"
            );
            assert!(
                answered.get("ResourceType").is_none(),
                "case {case:?} {operation}: expected no ResourceType, got {answered}"
            );
            assert!(
                answered.get("ResourceId").is_none(),
                "case {case:?} {operation}: expected no ResourceId, got {answered}"
            );
        }
        assert!(
            queued(&router, &device_id, MAX_RESULTS_MIN).await.is_empty(),
            "case {case:?}: a refused call must queue nothing on the real device"
        );
    }

    // The real device still takes a send after every refusal.
    let (status, answered) = send(
        &router,
        &device_id,
        json!({
            "TransmitMode": TRANSMIT_MODE_MAX,
            "PayloadData": "QUJD",
            "WirelessMetadata": bare_metadata(),
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::ACCEPTED,
        "the real device must still take a send, got {status} {answered}"
    );
    assert_eq!(
        queued_ids(&router, &device_id, MAX_RESULTS_MIN).await.len(),
        1,
        "the real device's queue must now hold exactly that message"
    );
}

/// A send outside a published input bound is refused and queues nothing, and so is a page
/// size outside the one `ListQueuedMessages` publishes.
#[tokio::test]
async fn a_value_outside_a_published_bound_is_refused() {
    let router = router();
    seed_destination(&router, "QueueBoundDest").await;
    let device_id = seed_device(
        &router,
        json!({ "Type": "LoRaWAN", "DestinationName": "QueueBoundDest" }),
    )
    .await;

    // One case per published bound crossed: each end of `TransmitMode`'s range and one past
    // `PayloadData`'s length bound. Every body carries the wireless metadata the service
    // requires, so each case is refused for the bound it crosses and nothing else.
    let refused = [
        (
            "transmit mode one above the range",
            json!({
                "TransmitMode": TRANSMIT_MODE_MAX + 1,
                "PayloadData": "QUJD",
                "WirelessMetadata": bare_metadata(),
            }),
        ),
        (
            "transmit mode one below the range",
            json!({
                "TransmitMode": TRANSMIT_MODE_MIN - 1,
                "PayloadData": "QUJD",
                "WirelessMetadata": bare_metadata(),
            }),
        ),
        (
            "payload one past the length bound",
            json!({
                "TransmitMode": TRANSMIT_MODE_MIN,
                "PayloadData": "A".repeat(PAYLOAD_DATA_MAX_LEN + 1),
                "WirelessMetadata": bare_metadata(),
            }),
        ),
        (
            "payload that is not base64",
            json!({
                "TransmitMode": TRANSMIT_MODE_MIN,
                "PayloadData": "not base64!",
                "WirelessMetadata": bare_metadata(),
            }),
        ),
    ];
    for (case, body) in refused {
        let (status, answered) = send(&router, &device_id, body).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "case {case:?}: expected 400, got {status} {answered}"
        );
        assert!(
            queued(&router, &device_id, MAX_RESULTS_MIN).await.is_empty(),
            "case {case:?}: a refused send must queue nothing"
        );
    }

    for bad in [MAX_RESULTS_MAX + 1, MAX_RESULTS_MIN - 1, 1_000] {
        let (status, answered) = list(&router, &device_id, &format!("?maxResults={bad}")).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "case maxResults={bad}: expected 400, got {status} {answered}"
        );
    }

    // A `NextToken` this service did not issue is refused rather than silently restarting the
    // queue.
    let (status, answered) = list(&router, &device_id, "?nextToken=not-a-token").await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a made-up NextToken must be refused, got {status} {answered}"
    );
}

/// The queue is bounded: the send that would push it past the declared ceiling is refused,
/// naming the ceiling, and the queue is unchanged until a message leaves it.
#[tokio::test]
async fn a_full_queue_refuses_the_next_send() {
    let router = router();
    seed_destination(&router, "QueueFullDest").await;
    let device_id = seed_device(
        &router,
        json!({ "Type": "LoRaWAN", "DestinationName": "QueueFullDest" }),
    )
    .await;

    let body = json!({
        "TransmitMode": TRANSMIT_MODE_MIN,
        "PayloadData": "QUJD",
        "WirelessMetadata": bare_metadata(),
    });
    let mut ids = Vec::new();
    for index in 0..MAX_QUEUED_DOWNLINK_MESSAGES {
        let (status, answered) = send(&router, &device_id, body.clone()).await;
        assert_eq!(
            status,
            StatusCode::ACCEPTED,
            "case message {index}: expected 202, got {status} {answered}"
        );
        ids.push(answered["MessageId"].as_str().unwrap_or_default().to_string());
    }

    let (status, answered) = send(&router, &device_id, body.clone()).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the send past the ceiling must be refused, got {status} {answered}"
    );
    assert_eq!(
        error_code(&answered),
        "ValidationException",
        "expected ValidationException, got {answered}"
    );
    assert!(
        answered["Message"]
            .as_str()
            .unwrap_or_default()
            .contains(&MAX_QUEUED_DOWNLINK_MESSAGES.to_string()),
        "the refusal must name the ceiling it hit, got {answered}"
    );
    assert_eq!(
        queued_ids(&router, &device_id, MAX_RESULTS_MAX).await,
        ids,
        "the refused send must leave the full queue exactly as it stands"
    );

    // Room for one more opens as soon as a message leaves the queue.
    let (status, answered) = delete_queued(&router, &device_id, &ids[0]).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "making room must succeed, got {status} {answered}"
    );
    let (status, answered) = send(&router, &device_id, body).await;
    assert_eq!(
        status,
        StatusCode::ACCEPTED,
        "a queue with room must take the send again, got {status} {answered}"
    );
    assert_eq!(
        queued_ids(&router, &device_id, MAX_RESULTS_MAX).await.len(),
        MAX_QUEUED_DOWNLINK_MESSAGES,
        "the queue must hold the ceiling's worth of messages again"
    );
}
