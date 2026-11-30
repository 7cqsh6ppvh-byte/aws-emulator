// SPDX-License-Identifier: CC0-1.0

//! The in-flight MESSAGE PROCESSING a chat's messages are handed to, and what becomes of a
//! message whose processing could not be completed.
//!
//! A chat processes its messages only where that processing was STARTED, which is the Amazon
//! Connect service (`StartContactMediaProcessing` / `StopContactMediaProcessing`): no call
//! this service's API carries starts or stops it, exactly as none creates the chat session
//! itself. So the processor lives on the session that service registers here
//! ([`ChatSession::message_processor`]), and this module is what the operation that SENDS a
//! message does with it — the message is handed to the processor, and what the processor
//! comes to decides whether the message is delivered.
//!
//! The processor is an AWS Lambda function, so it is INVOKED, over the emulator's own
//! in-process transport ([`::smithy_server_runtime::OperationContext::callback`]) and nowhere
//! else: no socket is opened, no name is resolved, and nothing outside this process is
//! reachable from it. The endpoint URL below is addressing for that transport, built from the
//! Region alone — and that Region is a Region LABEL by the time it gets here (the component
//! that publishes the processor reads it), so no text of a request can steer the address.
//!
//! What becomes of a message whose processing could not be completed is the chat's own
//! [`MessageProcessor::failure_mode`]: it is delivered UNPROCESSED where that mode says so, and
//! WITHHELD otherwise — and a withheld message is the one marked with the `FAILED` processing
//! status ([`MESSAGE_PROCESSING_STATUS_FAILED`]), both in the answer to the call that sent it
//! and on its own transcript item ([`ChatSession::mark_processing_status`]), because a status is
//! how a participant's client is told its message reached nobody.

use super::ChatSession;

/// `MessageProcessingStatus$FAILED`, from
/// `smithy_query(query="shape",shape="MessageProcessingStatus")` (`PROCESSING`, `FAILED`,
/// `REJECTED`): the status of a message whose processing could not be completed and which the
/// chat therefore did not deliver, which is what `SendMessage` reports for it in
/// `MessageMetadata` and what its transcript item carries from then on.
pub const MESSAGE_PROCESSING_STATUS_FAILED: &str = "FAILED";

/// `ContactMediaProcessingFailureMode$DELIVER_UNPROCESSED_MESSAGE`, the member of the Amazon
/// Connect enum that start carried
/// (`smithy_query(query="shape",shape="ContactMediaProcessingFailureMode")`, on that
/// service's model): the mode under which a message whose processing failed is still
/// delivered, unprocessed. The value is read HERE, where a failure happens, so it is spelled
/// here and the component that publishes a processor refers to this.
pub const FAILURE_MODE_DELIVER_UNPROCESSED_MESSAGE: &str = "DELIVER_UNPROCESSED_MESSAGE";

/// The other member of that enum: the mode under which such a message is withheld instead.
pub const FAILURE_MODE_DO_NOT_DELIVER_UNPROCESSED_MESSAGE: &str =
    "DO_NOT_DELIVER_UNPROCESSED_MESSAGE";

/// The processor one chat's messages are processed by, as the component that started that
/// processing published it.
#[derive(Debug, Clone)]
pub struct MessageProcessor {
    /// The ARN of the Lambda function each message is handed to.
    pub processor_arn: String,
    /// What the start asked for when processing fails: a member of
    /// `ContactMediaProcessingFailureMode`.
    pub failure_mode: String,
    /// The Region the processor is invoked in.
    pub region: String,
}

impl MessageProcessor {
    /// Whether a message whose processing FAILED is still delivered.
    ///
    /// Only [`FAILURE_MODE_DELIVER_UNPROCESSED_MESSAGE`] delivers it; every other mode —
    /// [`FAILURE_MODE_DO_NOT_DELIVER_UNPROCESSED_MESSAGE`] included — withholds it, so a mode
    /// this service cannot read leaves the message undelivered rather than delivering one the
    /// chat asked to have processed first.
    #[must_use]
    pub fn delivers_unprocessed(&self) -> bool {
        self.failure_mode == FAILURE_MODE_DELIVER_UNPROCESSED_MESSAGE
    }
}

impl ChatSession {
    /// Mark the item `id` of this session's transcript with the processing status `status`.
    ///
    /// The status lives on the item, so the message a chat could not process is marked where
    /// every later read of the conversation sees it (`Item$MessageMetadata`) rather than only
    /// in the answer to the call that sent it. An item this session does not hold is marked by
    /// nothing.
    pub fn mark_processing_status(&mut self, id: &str, status: &str) {
        if let Some(item) = self.transcript.iter_mut().find(|item| item.id == id) {
            item.processing_status = Some(status.to_string());
        }
    }
}

/// What came of handing one message to a processor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Processing {
    /// The processor RAN and returned: the message was processed, so it is delivered.
    Processed,
    /// The processing could not be completed: the function was not invocable, or it raised.
    /// What becomes of the message is then the chat's own
    /// [`MessageProcessor::failure_mode`].
    Failed,
    /// Lambda stated nothing about the invocation at all: an emulator with no Lambda mounted
    /// beside this service, a transport that carried nothing, any failure to ask. Evidence of
    /// nothing, so nothing is refused for it and the message is delivered as it was sent.
    Unanswered,
}

/// The message a processor is handed: the chat it belongs to, who sent it, and its content.
///
/// Every member is the `Item` member it is named for, so the processor is handed the message
/// as this service's own transcript holds it and nothing is derived for the occasion.
#[derive(Debug, Clone)]
pub struct ProcessedMessage {
    /// `Item$ContactId`: the contact this message was sent on.
    pub contact_id: String,
    /// `GetTranscriptResponse$InitialContactId`: the first contact of the chat session.
    pub initial_contact_id: String,
    /// `Item$ParticipantId`.
    pub participant_id: String,
    /// `Item$ParticipantRole`.
    pub participant_role: String,
    /// `Item$DisplayName`, when the session knows one.
    pub display_name: Option<String>,
    /// `Item$AbsoluteTime`, ISO-8601 `yyyy-MM-ddThh:mm:ss.SSSZ`.
    pub absolute_time: String,
    /// `Item$Content`.
    pub content: String,
    /// `Item$ContentType`.
    pub content_type: String,
}

impl ProcessedMessage {
    /// The message `content` sent on `session` at `absolute_time`, attributed to that
    /// session's participant exactly as a transcript item of it is.
    #[must_use]
    pub fn sent_on(
        session: &ChatSession,
        content: String,
        content_type: String,
        absolute_time: String,
    ) -> Self {
        Self {
            contact_id: session.contact_id.clone(),
            initial_contact_id: session.initial_contact_id.clone(),
            participant_id: session.participant_id.clone(),
            participant_role: session.participant_role.clone(),
            display_name: session.display_name.clone(),
            absolute_time,
            content,
            content_type,
        }
    }

    /// The event document the processor is invoked with: the message's own members, under the
    /// names the chat item carries them under, plus the item type a message is.
    #[must_use]
    pub fn event(&self) -> String {
        ::serde_json::json!({
            "ContactId": self.contact_id,
            "InitialContactId": self.initial_contact_id,
            "ParticipantId": self.participant_id,
            "ParticipantRole": self.participant_role,
            "DisplayName": self.display_name,
            "AbsoluteTime": self.absolute_time,
            "Content": self.content,
            "ContentType": self.content_type,
            "Type": super::CHAT_ITEM_TYPE_MESSAGE,
        })
        .to_string()
    }
}

/// Hand `message` to `processor` and report what came of it.
///
/// Synchronous (`RequestResponse`), because what the processing came to is what decides
/// whether this message is delivered: "Keep the connection open until the function returns a
/// response or times out", so the answer is known before the send is answered.
///
/// "An unhandled error is still HTTP 200" — a run that raised is answered with the
/// `FunctionError` signal rather than a fault — so an invocation that carries that signal is a
/// message the processor could not process. A fault Lambda STATES (no such function, an
/// invocation it refuses) is the same thing: the message was not processed. Anything else is
/// Lambda saying nothing at all ([`Processing::Unanswered`]).
pub async fn process_message(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    processor: &MessageProcessor,
    message: &ProcessedMessage,
) -> Processing {
    let answered = lambda_client(ctx, &processor.region)
        .invoke()
        .function_name(&processor.processor_arn)
        .invocation_type(::aws_sdk_lambda::types::InvocationType::RequestResponse)
        .payload(::aws_sdk_lambda::primitives::Blob::new(
            message.event().into_bytes(),
        ))
        .send()
        .await;
    match answered {
        Ok(answer) => {
            if answer
                .function_error()
                .is_some_and(|signal| !signal.is_empty())
            {
                Processing::Failed
            } else {
                Processing::Processed
            }
        }
        Err(failure) => {
            if failure.as_service_error().is_some() {
                Processing::Failed
            } else {
                ::tracing::warn!(
                    named = ?processor.processor_arn,
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&failure),
                    "the chat's message processor could not be reached, so the message is \
                     delivered as it was sent"
                );
                Processing::Unanswered
            }
        }
    }
}

/// Lambda's client for `region`, over the in-process callback into this same emulator.
///
/// The transport is in-process, so this disables what a network client needs and this one
/// cannot have: retries, timeouts, stalled-stream protection and identity caching each need a
/// sleep implementation the callback transport is not given, and there is nothing to retry
/// behind it anyway. The credentials are the emulator's own, as every in-process hop's are;
/// the chat participant's own connection token is never forwarded.
fn lambda_client(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> ::aws_sdk_lambda::Client {
    let config = ::aws_sdk_lambda::Config::builder()
        .behavior_version(::aws_sdk_lambda::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_lambda::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://lambda.{region}.amazonaws.com"))
        .retry_config(::aws_sdk_lambda::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_lambda::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_lambda::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_lambda::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_lambda::Client::from_conf(config)
}
