// SPDX-License-Identifier: CC0-1.0

//! The multicast DOWNLINK a group's open session carries: the message a served send
//! records, the log that keeps the most recent of them, and the sentence a send is refused
//! with when the group's lifecycle state does not admit one.
//!
//! Part of [`crate::state`] — the group record itself lives there, and this module holds
//! what sending a multicast downlink to one IS. The log lives ON that record, so it is
//! dropped with the group and the store holds at most [`MAX_MULTICAST_DOWNLINK_LOG`]
//! messages per stored group, which the group ceiling [`MAX_MULTICAST_GROUPS`] bounds in
//! turn. Nothing here allocates from a request value beyond that bounded log, and nothing
//! here can panic on one.

use super::*;

/// The most recent multicast downlinks one group keeps a record of.
///
/// A ceiling on this emulator's own memory rather than an AWS quota: a multicast downlink is
/// a broadcast to the group's session, so no operation drains this log the way
/// `DeleteQueuedMessages` drains a device's queue. The log therefore EVICTS its oldest entry
/// instead of refusing the send, which keeps a send loop bounded without inventing a refusal
/// AWS does not answer.
pub const MAX_MULTICAST_DOWNLINK_LOG: usize = 50;

/// One multicast downlink a group's session carried.
#[derive(Debug, Clone)]
pub struct SentMulticastMessage {
    /// The `MulticastGroupMessageId` the send answered with.
    pub message_id: String,
    /// The base64 frame the send carried.
    pub payload_data: String,
    /// The LoRaWAN port the frame went out on, where the send's wireless metadata named one.
    pub f_port: Option<i32>,
    /// When the service took the frame for transmission.
    pub sent_at: SystemTime,
}

/// The `ValidationException` body this service refuses an operation that the addressed
/// multicast group's CURRENT lifecycle state does not admit with.
///
/// Two parts of the sentence come from the request and the store: the group the request
/// addressed, and the state that group is in as of the refusal
/// ([`MulticastGroup::reported_status`]), so a caller is told which state blocked the call
/// rather than only that one did. The fixed text is the service's own, including its
/// spelling of "sate" — a client matching on the message sees what AWS writes.
pub fn multicast_group_state_not_allowed(id: &str, state: &str) -> ValidationException {
    ValidationException {
        message: Some(format!(
            "operation is not allowed in current sate. ResourceType: \
             {MULTICAST_GROUP_RESOURCE_TYPE}, ResourceId: {id}, state: {state}"
        )),
    }
}

/// The `ResourceType` a multicast group's refusals name.
pub const MULTICAST_GROUP_RESOURCE_TYPE: &str = "MulticastGroup";

impl MulticastGroup {
    /// Record one multicast downlink on this group and return the `MessageId` the send
    /// answers with.
    ///
    /// The id is minted here, in the only code that grows the log, so a served send always
    /// records the message it answered for: a fresh v4 uuid, whose 122 random bits make a
    /// collision with any entry this bounded log holds impossible in practice, so the mint
    /// needs no re-draw and this mutator cannot spin while it holds the store.
    ///
    /// The log keeps the most recent [`MAX_MULTICAST_DOWNLINK_LOG`] messages, oldest first,
    /// evicting from the front once it is full.
    pub fn record_multicast_downlink(
        &mut self,
        payload_data: String,
        f_port: Option<i32>,
        sent_at: SystemTime,
    ) -> String {
        let message_id = ::uuid::Uuid::new_v4().to_string();
        self.sent_downlinks.push_back(SentMulticastMessage {
            message_id: message_id.clone(),
            payload_data,
            f_port,
            sent_at,
        });
        while self.sent_downlinks.len() > MAX_MULTICAST_DOWNLINK_LOG {
            self.sent_downlinks.pop_front();
        }
        message_id
    }

    /// The multicast downlinks this group has carried, oldest first.
    #[must_use]
    pub fn sent_multicast_downlinks(&self) -> &VecDeque<SentMulticastMessage> {
        &self.sent_downlinks
    }
}
