// SPDX-License-Identifier: CC0-1.0

//! The in-flight MESSAGE PROCESSING one chat contact runs its messages through: what
//! `StartContactMediaProcessing` records on the contact, and what the Connect Participant
//! Service is handed so the messages of that chat really reach the processor.
//!
//! One concern, so one file. Message processing has the same TWO halves a chat has: it is
//! STARTED here — on the contact, inside the instance that holds it, so it is dropped with
//! the contact — and it ACTS where a message is SENT, which is an operation of the Connect
//! Participant Service (`SendMessage`), whose own API carries no call that starts it. So
//! the processor a contact was started with is PUBLISHED onto the chat session that
//! service serves ([`publish_message_processing`]), the way the instance's attachment
//! configuration is ([`super::publish_chat_attachment_sharing`]), and the two services read
//! one configuration instead of each holding a half-true copy of it.

use std::time::SystemTime;

use ::service_com_amazonaws_connectparticipant_amazonconnectparticipantservicelambda as participant;

use super::integration_target::LAMBDA_VENDOR;
use super::ChatContactRecord;

/// The name a refusal of `StartContactMediaProcessing` spells the processor member by, as the
/// model spells it (`smithy_query(query="operation",operation="StartContactMediaProcessing")` ->
/// `ProcessorArn`).
pub const PROCESSOR_ARN_PARAMETER: &str = "ProcessorArn";

/// The name a missing-parameter refusal spells the FAILURE MODE member by, which is NOT the name
/// the model gives that member (`FailureMode`): the sentence names the service's own parameter —
/// the failure mode OF the processor — rather than the input member, and the recorded refusal of a
/// request that carries the processor and no mode carries `ProcessorFailureMode`. Recorded
/// behaviour, since the model states no text for this refusal at all, so it is spelled once, here,
/// beside the member it belongs to; the member's own name is what every other reader of it uses.
pub const FAILURE_MODE_PARAMETER: &str = "ProcessorFailureMode";

/// The in-flight message processing one chat contact was started with.
///
/// Everything here is what the start was MADE with: the processor it named, the behaviour it
/// asked for when processing fails, and the Region the processor is reached in. Nothing is
/// derived from a message, so a chat that sends none still carries the processing it was
/// started with.
#[derive(Debug, Clone)]
pub struct ContactMediaProcessingRecord {
    /// `ProcessorArn`: "The Amazon Resource Name (ARN) of the Lambda processor", which every
    /// message of this chat is handed to.
    pub processor_arn: String,
    /// `FailureMode`: "The desired behavior for failed message processing", a member of
    /// `ContactMediaProcessingFailureMode` — which is read where a failure happens, in the
    /// service that sends the message
    /// ([`participant::state::MessageProcessor::delivers_unprocessed`]).
    pub failure_mode: String,
    /// The Region the processor is invoked in ([`processor_region`]).
    pub region: String,
    /// When the processing was started.
    pub started_at: SystemTime,
}

impl ChatContactRecord {
    /// The in-flight message processing this contact is running NOW: what a start recorded,
    /// unless a later stop stopped it again.
    ///
    /// Derived from the two records a start and a stop write, so reading it changes nothing a
    /// later caller sees.
    #[must_use]
    pub fn message_processing(&self) -> Option<&ContactMediaProcessingRecord> {
        self.media_processing
            .as_ref()
            .filter(|_| !self.media_processing_stopped)
    }
}

/// The Region the processor `processor_arn` is invoked in: the Region its own ARN names, and
/// the Region the request was signed for when the ARN names none of its own.
///
/// Read through `service_common::arn::region_of`, so a Region field that is not a Region
/// LABEL — one that could re-point or truncate an endpoint's authority — is reported as no
/// Region at all and the request's own Region stands in. No text of a request can therefore
/// steer where a processor is reached.
#[must_use]
pub fn processor_region(processor_arn: &str, request_region: &str) -> String {
    ::service_common::arn::region_of(processor_arn, LAMBDA_VENDOR)
        .unwrap_or(request_region)
        .to_string()
}

/// The processor the Connect Participant Service is handed for one chat.
#[must_use]
pub fn message_processor_for(
    record: &ContactMediaProcessingRecord,
) -> participant::state::MessageProcessor {
    participant::state::MessageProcessor {
        processor_arn: record.processor_arn.clone(),
        failure_mode: record.failure_mode.clone(),
        region: record.region.clone(),
    }
}

/// Publish what `contact` processes its messages with onto the chat session the Connect
/// Participant Service serves for it — the processor it is running now, or none once that
/// processing has been stopped.
///
/// The call that sends a chat message is that service's, while the processing is started and
/// stopped HERE, so what a chat processes its messages with has to reach the session those
/// operations read. Nothing is written for a chat whose session that service no longer holds.
pub fn publish_message_processing(
    contact: &ChatContactRecord,
    sessions: &mut participant::state::ComAmazonawsConnectparticipantAmazonconnectparticipantservicelambdaState,
) {
    if let Some(session) = sessions.sessions.get_mut(&contact.id) {
        session.message_processor = contact.message_processing().map(message_processor_for);
    }
}
