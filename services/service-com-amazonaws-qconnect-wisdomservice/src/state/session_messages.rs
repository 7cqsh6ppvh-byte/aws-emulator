// SPDX-License-Identifier: CC0-1.0

//! The CONVERSATION one session holds: the messages submitted to it, the answers the
//! assistant gave them, and the token one answer is addressed by.
//!
//! A message is reachable only through its session — every modelled route of the message
//! plane is `/assistants/{assistantId}/sessions/{sessionId}/…` — so the transcript lives ON
//! the session record and is reclaimed with it. `SendMessage` records a turn here,
//! `GetNextMessage` reports the answer of the turn a token names and `ListMessages` pages the
//! transcript, all out of these records: what one call wrote is what the next call reads.

use super::*;

use crate::ops::types::{MessageConfiguration, MessageData, MessageOutput};

/// The `MessageType` values the model declares
/// (`smithy_query(query="shape",shape="MessageType")`, which also declares
/// `TOOL_USE_RESULT`): the text of a turn, and the structured payload of an orchestrated
/// one — "the payload for a message of type `DATA`" (`MessageData$data`).
pub const MESSAGE_TYPE_TEXT: &str = "TEXT";
pub const MESSAGE_TYPE_DATA: &str = "DATA";

/// The `Participant` values the model declares
/// (`smithy_query(query="shape",shape="Participant")`, which also declares `AGENT`): a
/// message submitted to a session is the customer's turn, and the assistant answers it as the
/// bot.
pub const PARTICIPANT_CUSTOMER: &str = "CUSTOMER";
pub const PARTICIPANT_BOT: &str = "BOT";

/// The `MessageFilterType` values the model declares
/// (`smithy_query(query="shape",shape="MessageFilterType")`): every message of the session, or
/// only the ones whose data is text.
pub const MESSAGE_FILTER_ALL: &str = "ALL";
pub const MESSAGE_FILTER_TEXT_ONLY: &str = "TEXT_ONLY";

/// The `ConversationStatus` and `ConversationStatusReason` an answered turn is reported in
/// (`smithy_query(query="shape",shape="ConversationStatus,ConversationStatusReason")`, whose
/// other values name a conversation still being processed, one that is closed, and the failed
/// and rejected reasons).
///
/// A turn is recorded with the answer the assistant gave it, so a turn a token names has been
/// answered and the conversation is ready for the next message.
pub const CONVERSATION_STATUS_READY: &str = "READY";
pub const CONVERSATION_STATUS_REASON_SUCCESS: &str = "SUCCESS";

/// The most turns one session's transcript keeps at a time.
///
/// A resource guard this emulator owns, NOT an AWS-published quota: a turn is released by
/// nothing — no modelled operation deletes a message — so without the bound one session could
/// grow this process's heap without limit. Recording past it forgets the OLDEST turn, the way
/// [`RecommendationFeed`] drops what nobody collected, so a submit is never refused for a
/// bound AWS does not publish.
pub const MAX_TURNS_PER_SESSION: usize = 200;

/// The operation a session's `nextMessageToken`s are issued for, which is the operation that
/// reads one back.
const NEXT_MESSAGE_TOKEN_OPERATION: &str = "GetNextMessage";

/// One message of a session's conversation, as this emulator persists it.
#[derive(Debug, Clone)]
pub struct SessionMessage {
    pub message_id: String,
    /// Who the message is from: the customer who submitted it, or the bot that answered.
    pub participant: String,
    /// The `MessageType` this message's data is of.
    pub r#type: String,
    /// The message data itself — the modelled `MessageData` union — stored as it will be
    /// reported, so every read of the message answers alike.
    pub value: MessageData,
    pub at: SystemTime,
}

impl SessionMessage {
    /// The `MessageOutput` every operation that reports this message answers with.
    pub fn to_message_output(&self) -> MessageOutput {
        MessageOutput {
            value: self.value.clone(),
            message_id: self.message_id.clone(),
            participant: self.participant.clone(),
            timestamp: reported_instant(self.at),
        }
    }

    /// Whether this message's data is TEXT, which is what the `TEXT_ONLY` listing filter
    /// keeps.
    pub fn carries_text(&self) -> bool {
        matches!(self.value, MessageData::Text(_))
    }
}

/// One TURN of a session's conversation: the message submitted to the session, and the answer
/// the assistant gave that message.
///
/// The two are kept together because that is what pairs them: the answer of a turn is what
/// `GetNextMessage` reports for the `requestMessageId` the turn's submitted message carries.
#[derive(Debug, Clone)]
pub struct MessageTurn {
    pub request: SessionMessage,
    pub response: SessionMessage,
    /// The `MessageConfiguration` the submit carried, which is the configuration the submit is
    /// answered with.
    pub configuration: Option<MessageConfiguration>,
}

/// The conversation one session holds, oldest turn first.
#[derive(Debug, Clone, Default)]
pub struct MessageTranscript {
    turns: VecDeque<MessageTurn>,
}

impl MessageTranscript {
    /// Record one answered turn, bounded by [`MAX_TURNS_PER_SESSION`].
    pub fn record(&mut self, turn: MessageTurn) {
        self.turns.push_back(turn);
        while self.turns.len() > MAX_TURNS_PER_SESSION {
            self.turns.pop_front();
        }
    }

    /// The turn whose submitted message is `request_message_id`, or `None` when this session
    /// holds none — including a turn it has forgotten.
    pub fn turn(&self, request_message_id: &str) -> Option<&MessageTurn> {
        self.turns
            .iter()
            .find(|turn| turn.request.message_id == request_message_id)
    }

    /// Every message this transcript holds, in the order the conversation happened: each
    /// turn's submitted message ahead of the answer it got, oldest turn first.
    pub fn messages(&self) -> Vec<&SessionMessage> {
        self.turns
            .iter()
            .flat_map(|turn| [&turn.request, &turn.response])
            .collect()
    }

    /// A `messageId` no message of this transcript holds, with the same contract as
    /// [`Session::mint_session_id`].
    pub fn mint_message_id(&self, seq: u64) -> Option<String> {
        (0..MINT_ATTEMPTS as u64)
            .map(|attempt| mint_candidate(seq, attempt))
            .find(|candidate| !self.holds(candidate))
    }

    /// Whether any message of this transcript already carries `message_id`.
    fn holds(&self, message_id: &str) -> bool {
        self.turns.iter().any(|turn| {
            turn.request.message_id == message_id || turn.response.message_id == message_id
        })
    }
}

/// The identity of the ONE sequence of `nextMessageToken`s a session issues: the operation
/// that reads one back, and the session of the assistant it belongs to.
///
/// A token names a message of one session, so a token issued by another session — or by any
/// other paginated read of this endpoint — names nothing here and is refused rather than read
/// as a position in this conversation.
fn next_message_sequence(assistant_id: &str, session_id: &str) -> String {
    cursor_sequence(&[NEXT_MESSAGE_TOKEN_OPERATION, assistant_id, session_id])
}

/// The `nextMessageToken` a submit of `request_message_id` to this session hands back, which
/// is what `GetNextMessage` reads the turn's answer under.
pub fn next_message_token(
    assistant_id: &str,
    session_id: &str,
    request_message_id: &str,
) -> String {
    encode_cursor_in(
        &next_message_sequence(assistant_id, session_id),
        request_message_id,
    )
}

/// The `requestMessageId` a `nextMessageToken` of this session names, or `None` for any other
/// value: a token this service did not mint, and one it minted for another session.
///
/// The one reader of the form [`next_message_token`] writes, so the mint and the read cannot
/// disagree about which token names which message.
pub fn next_message_request_id(
    assistant_id: &str,
    session_id: &str,
    token: &str,
) -> Option<String> {
    decode_cursor_in(&next_message_sequence(assistant_id, session_id), token)
}

/// The `messageId` a `nextMessageToken` ADDRESSES, whatever session issued it, or `None` for
/// a value this service never issued as a token at all.
///
/// A token addresses one message of one session: it is READ back only in the session that
/// issued it ([`next_message_request_id`]), and this is only the identifier a refusal names
/// the message the caller asked for by.
pub fn next_message_addressed_id(token: &str) -> Option<String> {
    cursor_addressed_id(token)
}

/// The text a read addressed to a message its named session does not hold is refused with:
/// which message was asked for, and which session it was not found under.
///
/// Unlike this service's resource-level not-found sentences, which are fixed
/// ([`MESSAGE_SESSION_NOT_FOUND`]), the recorded wire answer of this read names BOTH resources
/// it resolved: the message the request addressed and the session it was addressed under, so a
/// caller fanning one assistant out over many sessions can tell which message and which
/// session a refusal is about. The fixed text is "Message " and " not found under Session ";
/// the variable parts come from the request — the identifier it addressed the message by and
/// the `sessionId` of its path, verbatim.
pub fn message_message_not_found(message_id: &str, session_id: &str) -> String {
    format!("Message {message_id} not found under Session {session_id}")
}
