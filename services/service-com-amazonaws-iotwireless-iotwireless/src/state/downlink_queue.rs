// SPDX-License-Identifier: CC0-1.0

//! The DOWNLINK QUEUE each wireless device holds: the message a send enqueues, the order
//! the queue keeps them in, and the two ways a queued message leaves it.
//!
//! Part of [`crate::state`] — the device record itself lives there, and this module holds
//! what QUEUEING a downlink for one is. Three operations share it: `SendDataToWirelessDevice`
//! appends, `ListQueuedMessages` reads, and `DeleteQueuedMessages` removes one message or
//! the whole queue. `DeleteWirelessDevice` drops the queue with the device.
//!
//! Every queue here is bounded by [`MAX_QUEUED_DOWNLINK_MESSAGES`] (the send refuses once
//! full) and there is at most one queue per stored device, so the store stays bounded by the
//! wireless-device ceiling [`MAX_WIRELESS_DEVICES`] that create enforces. Nothing here can
//! panic on a request value: the one piece of arithmetic is a counter increment that
//! saturates.

use super::*;

/// The most messages this emulator holds in one device's downlink queue.
///
/// A ceiling, not a guess at AWS's published quota: it exists so a send loop cannot grow the
/// emulator's heap without bound. `SendDataToWirelessDevice` models no quota error
/// (`smithy_query(query="operation", operation="SendDataToWirelessDevice")` lists
/// InternalServer / ResourceNotFound / Throttling / Validation), so a full queue refuses with
/// `ValidationException`.
pub const MAX_QUEUED_DOWNLINK_MESSAGES: usize = 100;

/// The `MessageId` that addresses the WHOLE queue rather than one message, as
/// `DeleteQueuedMessages`' own model doc states it ("If message ID is `"*"`, it cleares the
/// entire downlink queue for a given device").
pub const DOWNLINK_QUEUE_CLEAR_ALL: &str = "*";

/// The sentence this service's 404 carries when the wireless device a SEND addresses is not
/// one the account holds: fixed text that names no resource, so the refusal discloses nothing
/// about what does exist.
///
/// RECORDED: a `SendDataToWirelessDevice` addressed to a wireless device id the account does
/// not hold is answered `ResourceNotFoundException` with exactly this sentence. The device
/// reader words the same error class differently
/// ([`WIRELESS_DEVICE_NOT_FOUND_MESSAGE`]), and so do the queue's own read and delete
/// ([`DOWNLINK_QUEUE_NOT_FOUND_MESSAGE`]) — three recorded wordings, so each operation keeps
/// the one AWS answers it with.
pub const DOWNLINK_SEND_NOT_FOUND_MESSAGE: &str = "Resource not found.";

/// The sentence this service's 404 carries when what a downlink-queue READ or DELETE addresses
/// is not there — the device whose queue was asked for, or the message a delete named.
///
/// RECORDED: a `ListQueuedMessages` for a wireless device id the account does not hold, and a
/// `DeleteQueuedMessages` naming a `MessageId` the queue never held, are both answered
/// `ResourceNotFoundException` with exactly this sentence.
pub const DOWNLINK_QUEUE_NOT_FOUND_MESSAGE: &str = "resource not found";

/// The `ResourceNotFoundException` body a send refuses a missing wireless device with.
///
/// The two optional members the model merely permits (`ResourceId`, `ResourceType`) are left
/// unset, which is what a sentence that names no resource kind reports.
pub fn downlink_send_not_found() -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(DOWNLINK_SEND_NOT_FOUND_MESSAGE.to_string()),
        resource_id: None,
        resource_type: None,
    }
}

/// The sentence this service refuses a downlink send that carries NO `WirelessMetadata`
/// block with: one wholly fixed text, interpolating neither the member name, the addressed
/// device nor the payload.
///
/// RECORDED: a `SendDataToWirelessDevice` whose body omits `WirelessMetadata` — a member the
/// model leaves optional (`smithy_query(query="operation",
/// operation="SendDataToWirelessDevice")` marks only `Id`, `TransmitMode` and `PayloadData`
/// required) — is answered 400 `ValidationException` with exactly this sentence, and nothing
/// is queued. The multicast send needs no such sentence: its own `WirelessMetadata` IS
/// `@required`, so the request boundary refuses an absent one before any handler runs.
pub const WIRELESS_METADATA_REQUIRED_MESSAGE: &str = "Please input Wireless Metadata";

/// The `ValidationException` body a send refuses a request with no `WirelessMetadata` with.
pub fn wireless_metadata_required() -> ValidationException {
    ValidationException {
        message: Some(WIRELESS_METADATA_REQUIRED_MESSAGE.to_string()),
    }
}

/// The `ResourceNotFoundException` body a downlink-queue read or delete refuses with.
///
/// One function, so the read and the delete word this error class alike, with the two optional
/// members left unset for the same reason as [`downlink_send_not_found`].
pub fn downlink_queue_not_found() -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(DOWNLINK_QUEUE_NOT_FOUND_MESSAGE.to_string()),
        resource_id: None,
        resource_type: None,
    }
}

/// One message waiting in a device's downlink queue.
///
/// `sequence` is the store-wide stamp that fixes the queue's order: a queue is served oldest
/// first, and a page token names a position in that order, so the order has to be a VALUE
/// rather than the accident of where a message sits in a vector. `payload_data` and
/// `sidewalk` are the rest of the frame as it was submitted — the queue holds the whole
/// message, while `DownlinkQueueMessage` (the shape the reader projects) reports only the
/// members the model gives it.
#[derive(Debug, Clone)]
pub struct QueuedDownlinkMessage {
    /// This message's position in the queue, ascending; see [`downlink_queue_position`] for
    /// the resume key a paginated read of the queue derives from it.
    pub sequence: u64,
    /// The `MessageId` the send answered with, and the one `DeleteQueuedMessages` removes
    /// this message by.
    pub message_id: String,
    /// `TransmitMode`: 0 for unacknowledged mode, 1 for acknowledged mode.
    pub transmit_mode: i32,
    /// The base64 frame the send carried.
    pub payload_data: String,
    /// When the service took the message onto the queue, reported as the message's
    /// `ReceivedAt`.
    pub received_at: SystemTime,
    /// The LoRaWAN send parameters the request carried, reported back by the queue's reader.
    pub lorawan: Option<LoRaWANSendDataToDevice>,
    /// The Sidewalk send parameters the request carried. Held because the queue holds the
    /// whole message; `DownlinkQueueMessage` models no Sidewalk member, so no reader reports
    /// it.
    pub sidewalk: Option<SidewalkSendDataToDevice>,
}

/// A queued message's position as the key a paginated read resumes after.
///
/// Zero-padded to the widest `u64`, so comparing two keys as STRINGS orders them the way the
/// sequence numbers order them — which is what the shared paginator's resume key
/// ([`page_of`]) compares.
pub fn downlink_queue_position(sequence: u64) -> String {
    format!("{sequence:020}")
}

/// No message at all: the queue of a device nothing has been sent to.
const EMPTY_QUEUE: &[QueuedDownlinkMessage] = &[];

impl ComAmazonawsIotwirelessIotwirelessState {
    /// The messages `device_id` holds in its downlink queue, oldest first.
    ///
    /// A device nothing has been sent to holds an empty queue rather than nothing: a queue
    /// exists for every device, and the store simply has no entry until the first send.
    #[must_use]
    pub fn downlink_queue(&self, device_id: &str) -> &[QueuedDownlinkMessage] {
        self.downlink_queues
            .get(device_id)
            .map_or(EMPTY_QUEUE, |queue| queue.as_slice())
    }

    /// Append one message to `device_id`'s downlink queue and return the `MessageId` the
    /// send answers with, or `None` when that queue is already full.
    ///
    /// The ceiling is enforced HERE, in the only code that grows a queue, so no caller can
    /// append past [`MAX_QUEUED_DOWNLINK_MESSAGES`]: a `None` is the store refusing the
    /// append, which the send turns into the `ValidationException` naming the ceiling.
    ///
    /// The id and the order stamp are minted here too, so a queued message carries both
    /// however it was sent: the id is a fresh v4 uuid, and the stamp is the next value of one
    /// store-wide counter, so the order a queue is served in is the order the sends arrived
    /// in.
    pub fn enqueue_downlink_message(
        &mut self,
        device_id: &str,
        transmit_mode: i32,
        payload_data: String,
        metadata: Option<&WirelessMetadata>,
    ) -> Option<String> {
        if self.downlink_queue(device_id).len() >= MAX_QUEUED_DOWNLINK_MESSAGES {
            return None;
        }
        // A v4 uuid, drawn once: 122 random bits make a collision with any of the at most
        // [`MAX_QUEUED_DOWNLINK_MESSAGES`] ids this queue holds impossible in practice, so the
        // mint needs no re-draw and this mutator cannot spin while it holds the store.
        let message_id = ::uuid::Uuid::new_v4().to_string();
        // Saturating, so the counter cannot wrap round onto a position already taken; it
        // cannot be reached in practice, because every send also appends to a bounded queue.
        self.next_downlink_sequence = self.next_downlink_sequence.saturating_add(1);
        let sequence = self.next_downlink_sequence;
        self.downlink_queues
            .entry(device_id.to_string())
            .or_default()
            .push(QueuedDownlinkMessage {
                sequence,
                message_id: message_id.clone(),
                transmit_mode,
                payload_data,
                received_at: creation_instant(),
                lorawan: metadata.and_then(|metadata| metadata.lo_ra_wan.clone()),
                sidewalk: metadata.and_then(|metadata| metadata.sidewalk.clone()),
            });
        Some(message_id)
    }

    /// Remove the message `message_id` from `device_id`'s queue, reporting whether one was
    /// there to remove.
    ///
    /// The messages behind it keep their order stamps, so a read that had already resumed
    /// past them is unaffected by a removal ahead of it.
    pub fn remove_queued_message(&mut self, device_id: &str, message_id: &str) -> bool {
        let Some(queue) = self.downlink_queues.get_mut(device_id) else {
            return false;
        };
        let before = queue.len();
        queue.retain(|queued| queued.message_id != message_id);
        let removed = queue.len() != before;
        // An emptied queue leaves no entry behind, so the store holds one only for a device
        // that actually has messages waiting.
        if queue.is_empty() {
            self.downlink_queues.remove(device_id);
        }
        removed
    }

    /// Drop every message waiting for `device_id`.
    ///
    /// Idempotent: a device with an empty queue is left with one rather than refused. Called
    /// both by the wildcard delete and by `DeleteWirelessDevice`, so a queue never outlives
    /// the device it belongs to.
    pub fn clear_downlink_queue(&mut self, device_id: &str) {
        self.downlink_queues.remove(device_id);
    }
}
