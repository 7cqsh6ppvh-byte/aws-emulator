// SPDX-License-Identifier: CC0-1.0

//! The in-flight MESSAGE PROCESSING a chat's messages are handed to, and what becomes of ONE
//! message once its own processing is over.
//!
//! A chat processes its messages only where that processing was STARTED, which is the Amazon
//! Connect service (`StartContactMediaProcessing` / `StopContactMediaProcessing`): no call
//! this service's API carries starts or stops it, exactly as none creates the chat session
//! itself. So the processor lives on the session that service registers here
//! ([`ChatSession::message_processor`]), and this module is what the operation that SENDS a
//! message does with it — the message is handed to the processor, and what that INVOCATION
//! came to decides whether the message is delivered.
//!
//! The processor is an AWS Lambda function, so it is INVOKED, over the emulator's own
//! in-process transport ([`::smithy_server_runtime::OperationContext::callback`]) and nowhere
//! else: no socket is opened, no name is resolved, and nothing outside this process is
//! reachable from it. The endpoint URL below is addressing for that transport, built from the
//! Region alone — and that Region is a Region LABEL by the time it gets here (the component
//! that publishes the processor reads it), so no text of a request can steer the address.
//!
//! What a message carries afterwards is its OWN invocation's outcome
//! ([`processing_status`]), never the chat's configuration on its own: the chat's
//! [`MessageProcessor::failure_mode`] is consulted only where the processing could not be
//! completed, since that mode says what becomes of an unprocessed message — delivered
//! UNPROCESSED where it says so, and WITHHELD otherwise, which is the message marked with the
//! `FAILED` processing status ([`MESSAGE_PROCESSING_STATUS_FAILED`]), both in the answer to the
//! call that sent it and on its own transcript item ([`ChatSession::mark_processing_status`]),
//! because a status is how a participant's client is told its message reached nobody.

use super::ChatSession;

/// `MessageProcessingStatus$FAILED`, from
/// `smithy_query(query="shape",shape="MessageProcessingStatus")` (`PROCESSING`, `FAILED`,
/// `REJECTED`): the status of a message whose processing could not be completed and which the
/// chat therefore did not deliver, which is what `SendMessage` reports for it in
/// `MessageMetadata` and what its transcript item carries from then on.
pub const MESSAGE_PROCESSING_STATUS_FAILED: &str = "FAILED";

/// `MessageProcessingStatus$REJECTED`, from that same enum: the status of a message the
/// processor RAN for and turned away. The processing of it completed — the verdict is the
/// processor's own answer — so this is what such a message carries whatever the chat's failure
/// mode is.
pub const MESSAGE_PROCESSING_STATUS_REJECTED: &str = "REJECTED";

/// The member of the processor's own answer that carries its verdict on the message it was
/// handed. The answer is the function's document rather than a modelled shape, so the name is
/// the processor contract's.
const PROCESSOR_VERDICT_MEMBER: &str = "status";

/// The verdict a processor turns a message away with ([`PROCESSOR_VERDICT_MEMBER`]), which is
/// the only verdict that keeps a processed message from being delivered: the chat reports such
/// a message with [`MESSAGE_PROCESSING_STATUS_REJECTED`].
const PROCESSOR_VERDICT_REJECTED: &str = "REJECTED";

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

/// What came of handing ONE message to a processor.
///
/// Every variant is about that single invocation, so what one message of a chat came to says
/// nothing about the next one's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Processing {
    /// The processor RAN and returned, stating nothing against the message: it was processed,
    /// so it is delivered.
    Processed,
    /// The processor RAN and returned the verdict that the message is not to be delivered.
    Rejected,
    /// The processing could not be completed: the function was not invocable, or it raised.
    /// What becomes of the message is then the chat's own
    /// [`MessageProcessor::failure_mode`].
    Failed,
    /// Lambda stated nothing about the invocation at all: an emulator with no Lambda mounted
    /// beside this service, a transport that carried nothing, any failure to ask. Evidence of
    /// nothing, so nothing is refused for it and the message is delivered as it was sent.
    Unanswered,
}

/// The `MessageProcessingStatus` a message carries once its own processing came to
/// `processing`, under the chat's `processor` — and `None` for a message the chat delivered
/// with nothing to report about it.
///
/// The ONE place the two halves are combined, so every reader of a message's status combines
/// them alike:
///
/// * a message the processor PROCESSED carries no status at all, whatever the chat's failure
///   mode is — the mode speaks only for a processing that could not be completed;
/// * a message the processor REJECTED carries [`MESSAGE_PROCESSING_STATUS_REJECTED`]: the
///   verdict is the processor's own, so the failure mode has no say in it;
/// * a message whose processing FAILED is delivered unprocessed where the mode says so,
///   carrying no status, and withheld otherwise, where it carries
///   [`MESSAGE_PROCESSING_STATUS_FAILED`] — the status that tells the participant its message
///   reached nobody;
/// * an invocation Lambda stated nothing about is evidence of nothing, so the message is
///   delivered as it was sent.
#[must_use]
pub fn processing_status(
    processing: Processing,
    processor: &MessageProcessor,
) -> Option<&'static str> {
    match processing {
        Processing::Processed | Processing::Unanswered => None,
        Processing::Rejected => Some(MESSAGE_PROCESSING_STATUS_REJECTED),
        Processing::Failed => (!processor.delivers_unprocessed())
            .then_some(MESSAGE_PROCESSING_STATUS_FAILED),
    }
}

/// What a processor that RETURNED said about the message it was handed.
///
/// The answer is the processor's own document, so it is read for the verdict it states and for
/// nothing else: a verdict of [`PROCESSOR_VERDICT_REJECTED`] is a message the processor turned
/// away, and an answer stating no verdict this service knows — a document it cannot parse
/// included — is a processor that ran to completion and said nothing against the message, which
/// is a message that was processed.
fn verdict_of(answer: Option<&::aws_sdk_lambda::primitives::Blob>) -> Processing {
    let rejected = answer
        .and_then(|blob| ::serde_json::from_slice::<::serde_json::Value>(blob.as_ref()).ok())
        .and_then(|document| {
            document
                .get(PROCESSOR_VERDICT_MEMBER)
                .and_then(::serde_json::Value::as_str)
                .map(str::to_string)
        })
        .is_some_and(|verdict| verdict.eq_ignore_ascii_case(PROCESSOR_VERDICT_REJECTED));
    if rejected {
        Processing::Rejected
    } else {
        Processing::Processed
    }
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

    /// The event document the processor is invoked with: this message, under the member names
    /// the processor contract publishes them under.
    ///
    /// Those names are the contract's own, NOT the names this service's `Item` carries: the
    /// processor is a function the CUSTOMER wrote against the message-processing contract, so
    /// the message reaches it as the `chatContent` document — its `content` and that content's
    /// `contentType` — beside the chat's own identifiers, each spelled as that contract spells
    /// it. A document naming them otherwise is one a processor written for AWS cannot read, and
    /// an invocation that raises on it is reported as a message that could not be processed —
    /// the processor's verdict never reached.
    #[must_use]
    pub fn event(&self) -> String {
        ::serde_json::json!({
            "contactId": self.contact_id,
            "initialContactId": self.initial_contact_id,
            "participantId": self.participant_id,
            "participantRole": self.participant_role,
            "displayName": self.display_name,
            "absoluteTime": self.absolute_time,
            "type": super::CHAT_ITEM_TYPE_MESSAGE,
            "chatContent": {
                "content": self.content,
                "contentType": self.content_type,
            },
        })
        .to_string()
    }
}

/// Hand `message` to `processor` and report what came of THAT invocation.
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
///
/// A run that RETURNED is read for the verdict it answered with ([`verdict_of`]): the outcome
/// belongs to this one invocation, so two messages of one chat handed to one processor can come
/// to two different things.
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
                verdict_of(answer.payload())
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
