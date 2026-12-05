// SPDX-License-Identifier: CC0-1.0

//! The duplex SESSION `InvokeModelWithBidirectionalStream` carries: the events a
//! client sends on the request stream, the ordering rules they have to arrive in,
//! and the events the service answers with on the response stream.
//!
//! The operation's modelled payload is opaque in both directions — a `chunk` event
//! whose only member is a blob (`smithy_query(query="shape",
//! shape="InvokeModelWithBidirectionalStreamInput")`) — so what those bytes MEAN is
//! the speech-to-speech model's own event protocol rather than anything the Smithy
//! model states: each chunk carries one JSON document `{"event": {<name>: {…}}}`,
//! and a session is the sequence
//!
//! ```text
//! sessionStart
//!   promptStart          (promptName)
//!     contentStart       (promptName, contentName, type, role)
//!       textInput / audioInput
//!     contentEnd
//!   promptEnd
//! sessionEnd
//! ```
//!
//! with the answer to each closed input content arriving as `completionStart`,
//! `contentStart`, `textOutput`, `contentEnd`, `usageEvent` and `completionEnd`
//! events on the response stream. The nesting is the rule: a content is closed
//! before its prompt ends, and a session that ENDS abandons whatever a client left
//! open under it — a client may end a session mid-turn, and nothing is answered for
//! a turn it stopped sending.
//!
//! # What is real here
//!
//! The ORDERING is enforced, the ids the answer names are minted here, and the
//! token accounting is this service's own tokenizer over the text that actually
//! arrived ([`super::count_text_tokens`]) — the same tokenizer every other
//! inference surface of this service counts with. A session's totals therefore only
//! ever grow, because they are the running sum of the turns it served.
//!
//! NO MODEL AND NO SPEECH SYNTHESIZER RUNS IN THIS EMULATOR. The text a turn
//! answers with is the one generation stage every surface of this service answers
//! from ([`super::emulated_completion`]), which says in so many words that no
//! model ran, composed to fit the generation budget the session's own
//! `sessionStart` declared exactly as the unary surfaces fit theirs to
//! `inferenceConfig.maxTokens`; a spoken input turn is answered with that same text
//! as a `TEXT`
//! content and NOTHING is emitted as audio, because synthesized speech would be
//! bytes invented to look like a model's voice. For the same reason a spoken turn
//! contributes no input tokens: an audio payload has no published token cost per
//! byte, and this service counts no tokens it cannot derive rather than inventing a
//! rate (the rule [`super::converse_prompt_pieces`] applies to a media payload).
//!
//! # Wording
//!
//! A session that breaks an ordering rule ends with ONE in-band
//! `validationException` and no event after it. Two of those sentences are Amazon
//! Bedrock's own fixed text, reproduced here:
//! [`FIRST_EVENT_MUST_BE_SESSION_START`], and the `Error(s)` envelope naming the
//! content a client sent input into without opening it
//! ([`Clause::NoOpenContent`]). The envelope is prefixed with the id the session
//! was answered under, which is a per-run value. The remaining clauses are this
//! emulator's own words for the same envelope, written in the form of the one
//! clause above, because no fixed sentence for them is published.

use serde_json::{json, Value};

use super::count_text_tokens;

/// The most request-stream frames one bidirectional call may carry.
///
/// The EMULATOR's bound, not a published quota: the frame count is caller-chosen
/// work, so it is refused before the work is done. It is far above any session a
/// client builds by hand — a turn is a handful of events, and an audio turn's
/// chunks are the only events that repeat.
pub const MAX_SESSION_EVENTS: usize = 4096;

/// Amazon Bedrock's fixed sentence for a session whose FIRST event is not
/// `sessionStart`: nothing can be done with a stream until the session it belongs
/// to is open, so the service states which event has to open it.
pub const FIRST_EVENT_MUST_BE_SESSION_START: &str = "The first event must be a SessionStart event.";

/// The `type` of an input or output content that carries text.
pub const CONTENT_TYPE_TEXT: &str = "TEXT";

/// The `role` the model answers under.
pub const ROLE_ASSISTANT: &str = "ASSISTANT";

/// The `role` an input content carries when it names none: the events a client
/// sends are that client's own turn.
pub const ROLE_USER: &str = "USER";

/// The `stopReason` a content and a completion that ran to its end report.
pub const STOP_REASON_END_TURN: &str = "END_TURN";

/// One event of the session protocol, as a chunk carried it: the member of
/// `{"event": {…}}` it names, and that member's own object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEvent {
    /// The event member's name, e.g. `sessionStart`.
    pub name: String,
    /// That member's object. An event that carries no member of its own is the
    /// empty object.
    pub body: Value,
}

impl SessionEvent {
    /// The string member `member` of this event's body, or `None` when the event
    /// carries none under that name.
    fn string(&self, member: &str) -> Option<&str> {
        self.body.get(member).and_then(Value::as_str)
    }
}

/// Read the ONE session event a request-stream chunk's payload carries.
///
/// The modelled payload is a structure whose only member is the blob `bytes`
/// (`BidirectionalInputPayloadPart`), so the chunk a client's encoder writes is
/// `{"bytes": "<base64 of the event document>"}` and the event is inside it. A chunk
/// of any other form is not this operation's payload and is refused rather than read:
/// the model declares that one member, so nothing else is a frame the service can take.
///
/// `Err` carries what could not be read, which the caller words as the stream's
/// own refusal.
pub fn read_session_event(payload: &[u8]) -> Result<SessionEvent, String> {
    use base64::Engine as _;

    let document: Value = serde_json::from_slice(payload)
        .map_err(|error| format!("the chunk payload is not a JSON document: {error}"))?;
    let Some(encoded) = document.get("bytes").and_then(Value::as_str) else {
        return Err("the chunk payload carries no bytes member".to_string());
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|error| format!("the chunk's bytes member is not base64: {error}"))?;
    let document: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("the chunk's bytes member is not a JSON document: {error}"))?;
    let Some(event) = document.get("event").and_then(Value::as_object) else {
        return Err("the chunk carries no event member naming the event".to_string());
    };
    // One chunk carries one event, so the arity is settled before the member is read.
    if event.len() != 1 {
        return Err(format!(
            "the chunk's event member names {} events, but one chunk carries one event",
            event.len()
        ));
    }
    let Some((name, body)) = event.iter().next() else {
        return Err("the chunk's event member names no event".to_string());
    };
    Ok(SessionEvent {
        name: name.clone(),
        body: body.clone(),
    })
}

/// Why a session cannot go on, as the clause the refusal's envelope states.
///
/// Only [`Clause::NoOpenContent`] is Amazon Bedrock's own recorded text. The others
/// are this emulator's words, in the form of that clause, for ordering rules whose
/// published sentence is not known here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clause {
    /// Input arrived for a content name no `contentStart` opened, or that a
    /// `contentEnd` had already closed.
    NoOpenContent(String),
    /// An event named a prompt no `promptStart` opened, or that a `promptEnd` had
    /// already closed.
    NoOpenPrompt(String),
    /// An event arrived once the session was over, or before it was open (where it
    /// was not the first event of the stream, which has its own sentence).
    NoOpenSession(String),
    /// `sessionStart` arrived on a session that was already open.
    SessionAlreadyOpen,
    /// `sessionStart` arrived on a session that had already ended: a session is the
    /// whole request, so a closed one does not re-open.
    SessionAlreadyEnded,
    /// `promptStart` named a prompt that was already open.
    PromptAlreadyOpen(String),
    /// `contentStart` named a content that was already open.
    ContentAlreadyOpen(String),
    /// `promptEnd` named a prompt one of whose contents is still open: the protocol
    /// nests a content inside its prompt, so the content is closed first.
    ContentStillOpen(String),
    /// The chunk was not a readable event of this protocol at all.
    Unreadable(String),
}

impl Clause {
    /// This clause as the envelope states it.
    #[must_use]
    pub fn stated(&self) -> String {
        match self {
            Self::NoOpenContent(content_name) => {
                format!("No open content found for content name: {content_name}")
            }
            Self::NoOpenPrompt(prompt_name) => {
                format!("No open prompt found for prompt name: {prompt_name}")
            }
            Self::NoOpenSession(event) => {
                format!("No open session found for event: {event}")
            }
            Self::SessionAlreadyOpen => "The session is already open".to_string(),
            Self::SessionAlreadyEnded => "The session has already ended".to_string(),
            Self::PromptAlreadyOpen(prompt_name) => {
                format!("A prompt is already open for prompt name: {prompt_name}")
            }
            Self::ContentAlreadyOpen(content_name) => {
                format!("A content is already open for content name: {content_name}")
            }
            Self::ContentStillOpen(content_name) => {
                format!("Content is still open for content name: {content_name}")
            }
            Self::Unreadable(detail) => format!("Unreadable event: {detail}"),
        }
    }
}

/// The message a session's in-band `validationException` carries for `clause`.
///
/// The envelope is Amazon Bedrock's: the errors of the event that broke the
/// session, numbered from one, behind the id the session was answered under — the
/// one value of the sentence that is per-run rather than part of it.
#[must_use]
pub fn stream_refusal_message(session_id: &str, clause: &Clause) -> String {
    format!(
        "RequestId={session_id} : Error(s):\nError 1 : {}",
        clause.stated()
    )
}

/// What serving a session produced: the events to frame on the response stream,
/// the refusal that ended it (where one did), and the tokens the session counted.
#[derive(Debug, Clone, Default)]
pub struct ServedSession {
    /// The response-stream events, in the order they are framed.
    pub events: Vec<Value>,
    /// The message of the one in-band `validationException` the session ends with,
    /// or `None` for a session every event of which was in order. No event is
    /// produced after it.
    pub refusal: Option<String>,
    /// The input tokens the session counted over the text it carried.
    pub input_tokens: u32,
    /// The output tokens the session counted over the text it answered with.
    pub output_tokens: u32,
    /// How many turns the session answered.
    pub completions: u32,
}

/// One input content a client opened, while it is open.
#[derive(Debug, Clone)]
struct OpenContent {
    /// `contentName`, as the request spelled it.
    name: String,
    /// `role`, which decides whether the model answers this content when it closes.
    role: String,
    /// The text this content carried, in arrival order.
    text: String,
    /// Whether any input at all arrived on it, which is what makes a closed
    /// content a turn to answer.
    carried_input: bool,
}

/// One prompt a client opened, while it is open.
#[derive(Debug, Clone)]
struct OpenPrompt {
    /// `promptName`, as the request spelled it.
    name: String,
    /// The contents open under it.
    contents: Vec<OpenContent>,
}

/// Serve one session: apply the ordering rules to `events` in arrival order and
/// answer each closed input turn.
///
/// `session_id` is the id this call is answered under, which every event the
/// service sends names; `model_id` is the model the request resolved to, which the
/// generation stage states in its text.
#[must_use]
pub fn serve_session(session_id: &str, model_id: &str, events: &[SessionEvent]) -> ServedSession {
    let mut served = ServedSession::default();
    let mut open = false;
    let mut ended = false;
    let mut max_output_tokens = u32::MAX;
    let mut prompts: Vec<OpenPrompt> = Vec::new();

    for (index, event) in events.iter().enumerate() {
        // Nothing can reach the session protocol until the session is open, and
        // the service states which event has to open it.
        if index == 0 && event.name != "sessionStart" {
            served.refusal = Some(FIRST_EVENT_MUST_BE_SESSION_START.to_string());
            return served;
        }
        let refusal = match event.name.as_str() {
            "sessionStart" => {
                if ended {
                    Some(Clause::SessionAlreadyEnded)
                } else if open {
                    Some(Clause::SessionAlreadyOpen)
                } else {
                    // The generation budget the session declares, which bounds every
                    // turn it goes on to ask for exactly as the unary surfaces'
                    // `inferenceConfig.maxTokens` bounds theirs.
                    max_output_tokens = declared_max_tokens(event);
                    open = true;
                    None
                }
            }
            _ if !open => Some(Clause::NoOpenSession(event.name.clone())),
            "promptStart" => {
                let prompt_name = event.string("promptName").unwrap_or_default().to_string();
                if prompts.iter().any(|prompt| prompt.name == prompt_name) {
                    Some(Clause::PromptAlreadyOpen(prompt_name))
                } else {
                    prompts.push(OpenPrompt {
                        name: prompt_name,
                        contents: Vec::new(),
                    });
                    None
                }
            }
            "contentStart" => {
                let prompt_name = event.string("promptName").unwrap_or_default().to_string();
                let content_name = event.string("contentName").unwrap_or_default().to_string();
                let role = event.string("role").unwrap_or(ROLE_USER).to_string();
                match prompts
                    .iter_mut()
                    .find(|prompt| prompt.name == prompt_name)
                {
                    None => Some(Clause::NoOpenPrompt(prompt_name)),
                    Some(prompt) => {
                        if prompt
                            .contents
                            .iter()
                            .any(|content| content.name == content_name)
                        {
                            Some(Clause::ContentAlreadyOpen(content_name))
                        } else {
                            prompt.contents.push(OpenContent {
                                name: content_name,
                                role,
                                text: String::new(),
                                carried_input: false,
                            });
                            None
                        }
                    }
                }
            }
            // Input only ever reaches a content a `contentStart` opened. Text is
            // the text it carried; an audio chunk carries no text to count, so it
            // marks the content as having carried input and nothing else.
            "textInput" | "audioInput" => {
                let prompt_name = event.string("promptName").unwrap_or_default().to_string();
                let content_name = event.string("contentName").unwrap_or_default().to_string();
                match open_content(&mut prompts, &prompt_name, &content_name) {
                    None => Some(Clause::NoOpenContent(content_name)),
                    Some(content) => {
                        if event.name == "textInput" {
                            content.text.push_str(event.string("content").unwrap_or_default());
                        }
                        content.carried_input = true;
                        None
                    }
                }
            }
            "contentEnd" => {
                let prompt_name = event.string("promptName").unwrap_or_default().to_string();
                let content_name = event.string("contentName").unwrap_or_default().to_string();
                match close_content(&mut prompts, &prompt_name, &content_name) {
                    None => Some(Clause::NoOpenContent(content_name)),
                    Some(content) => {
                        // A client's own turn is what the model answers; a content
                        // carrying the conversation's history (the `ASSISTANT` and
                        // `SYSTEM` roles a client replays) is context, not a turn.
                        if content.carried_input && content.role.eq_ignore_ascii_case(ROLE_USER) {
                            answer_turn(
                                &mut served,
                                session_id,
                                model_id,
                                &prompt_name,
                                &content.text,
                                max_output_tokens,
                            );
                        }
                        None
                    }
                }
            }
            "promptEnd" => {
                let prompt_name = event.string("promptName").unwrap_or_default().to_string();
                match prompts.iter().position(|prompt| prompt.name == prompt_name) {
                    None => Some(Clause::NoOpenPrompt(prompt_name)),
                    // A content is nested inside its prompt, so a prompt whose content
                    // the client has not closed yet is not a prompt that can end: the
                    // turn that content carries is still being sent.
                    Some(at) => match prompts.get(at).and_then(|prompt| prompt.contents.first()) {
                        Some(open) => Some(Clause::ContentStillOpen(open.name.clone())),
                        None => {
                            prompts.remove(at);
                            None
                        }
                    },
                }
            }
            // The session is over: what a client left open is abandoned with it, which is
            // what ending a session means — a client may end one mid-turn, and nothing is
            // answered for a turn it stopped sending.
            "sessionEnd" => {
                open = false;
                ended = true;
                prompts.clear();
                None
            }
            // Every other member is one this protocol does not carry on the
            // request stream.
            other => Some(Clause::Unreadable(other.to_string())),
        };
        // One refusal ends the session: the exception is the last frame, and no
        // event of a later turn follows it.
        if let Some(clause) = refusal {
            served.refusal = Some(stream_refusal_message(session_id, &clause));
            return served;
        }
    }
    served
}

/// The open content named by `prompt_name` / `content_name`, or `None` when no
/// open prompt holds one.
fn open_content<'p>(
    prompts: &'p mut [OpenPrompt],
    prompt_name: &str,
    content_name: &str,
) -> Option<&'p mut OpenContent> {
    prompts
        .iter_mut()
        .find(|prompt| prompt.name == prompt_name)?
        .contents
        .iter_mut()
        .find(|content| content.name == content_name)
}

/// Close and hand back the content named by `prompt_name` / `content_name`, or
/// `None` when no open prompt holds one.
fn close_content(
    prompts: &mut [OpenPrompt],
    prompt_name: &str,
    content_name: &str,
) -> Option<OpenContent> {
    let prompt = prompts
        .iter_mut()
        .find(|prompt| prompt.name == prompt_name)?;
    let at = prompt
        .contents
        .iter()
        .position(|content| content.name == content_name)?;
    Some(prompt.contents.remove(at))
}

/// The generation budget a `sessionStart` declares, or [`u32::MAX`] where it declares
/// none — a ceiling on what a turn generates, so a session that names no budget is
/// bounded by the completion itself.
///
/// `inferenceConfiguration.maxTokens` is the member the session protocol carries it in,
/// and it means what `inferenceConfig.maxTokens` means on the unary surfaces.
fn declared_max_tokens(event: &SessionEvent) -> u32 {
    event
        .body
        .get("inferenceConfiguration")
        .and_then(|configuration| configuration.get("maxTokens"))
        .and_then(Value::as_u64)
        .and_then(|tokens| u32::try_from(tokens).ok())
        .unwrap_or(u32::MAX)
}

/// Answer one closed input turn: the events the model's completion arrives as,
/// and the session's running token totals.
fn answer_turn(
    served: &mut ServedSession,
    session_id: &str,
    model_id: &str,
    prompt_name: &str,
    input_text: &str,
    max_output_tokens: u32,
) {
    served.completions = served.completions.saturating_add(1);
    let completion_id = derived_identifier(session_id, "completion", served.completions);
    let content_id = derived_identifier(session_id, "content", served.completions);

    // The tokens THIS turn carried, counted with the tokenizer every surface of
    // this service counts with, and the text the one generation stage serves, composed
    // to fit the budget the session declared.
    let turn_input_tokens = count_text_tokens(input_text);
    let text = super::emulated_completion(
        model_id,
        served.completions,
        turn_input_tokens,
        max_output_tokens,
        &[],
    )
    .text;
    let turn_output_tokens = count_text_tokens(&text);
    served.input_tokens = served.input_tokens.saturating_add(turn_input_tokens);
    served.output_tokens = served.output_tokens.saturating_add(turn_output_tokens);

    let named = json!({
        "sessionId": session_id,
        "promptName": prompt_name,
        "completionId": completion_id,
    });
    let with = |members: Value| {
        let mut event = named.clone();
        if let (Some(event), Some(members)) = (event.as_object_mut(), members.as_object()) {
            for (name, value) in members {
                event.insert(name.clone(), value.clone());
            }
        }
        event
    };

    served.events.push(json!({"completionStart": named.clone()}));
    served.events.push(json!({"contentStart": with(json!({
        "contentId": content_id,
        "type": CONTENT_TYPE_TEXT,
        "role": ROLE_ASSISTANT,
    }))}));
    served.events.push(json!({"textOutput": with(json!({
        "contentId": content_id,
        "role": ROLE_ASSISTANT,
        "content": text,
    }))}));
    served.events.push(json!({"contentEnd": with(json!({
        "contentId": content_id,
        "type": CONTENT_TYPE_TEXT,
        "stopReason": STOP_REASON_END_TURN,
    }))}));
    served.events.push(json!({"usageEvent": with(json!({
        "details": {
            "delta": {
                "input": token_detail(turn_input_tokens),
                "output": token_detail(turn_output_tokens),
            },
            "total": {
                "input": token_detail(served.input_tokens),
                "output": token_detail(served.output_tokens),
            },
        },
        "totalInputTokens": served.input_tokens,
        "totalOutputTokens": served.output_tokens,
        "totalTokens": served.input_tokens.saturating_add(served.output_tokens),
    }))}));
    served.events.push(json!({"completionEnd": with(json!({
        "stopReason": STOP_REASON_END_TURN,
    }))}));
}

/// One side of a usage report: the tokens that side carried, split the way the
/// session protocol splits them.
///
/// Every token this emulator counts is TEXT: no speech is transcribed and none is
/// synthesized here, so the speech side of a report is zero rather than a rate
/// applied to a payload (see the module docs).
fn token_detail(tokens: u32) -> Value {
    json!({ "speechTokens": 0, "textTokens": tokens })
}

/// An id the service mints for one part of a session, in the hyphenated form the
/// session protocol's own ids take.
///
/// Derived from the id the session was answered under plus what the id is OF, so
/// two parts of one session never collide and no id is a guessable sequence — the
/// rule every other id this service mints follows
/// ([`super::ComAmazonawsBedrockruntimeAmazonbedrockfrontendserviceState::mint_invocation_id`]).
#[must_use]
pub fn derived_identifier(session_id: &str, of: &str, ordinal: u32) -> String {
    identifier_of(&format!("{session_id}:{of}:{ordinal}"))
}

/// One id of the session protocol's own form, derived from `seed`.
///
/// The form is the hyphenated 8-4-4-4-12 one, written by the shared renderer every
/// service of this workspace mints such an id through
/// (`service_common::uuid_from_random_bytes`), so the version and variant bits are the
/// ones that form carries rather than bit masks spelled out again here. The 16 bytes
/// handed to it are this module's own: the digest of `seed`, which is what keeps one
/// session's ids derived from that session alone.
fn identifier_of(seed: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(seed.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    ::service_common::uuid_from_random_bytes(bytes)
}

impl super::ComAmazonawsBedrockruntimeAmazonbedrockfrontendserviceState {
    /// The id ONE bidirectional session is answered under: the value every event
    /// the service sends names as its `sessionId`, and the one the in-band refusal
    /// envelope reports the request under.
    ///
    /// Derived from the state counter plus the request's own values, exactly as
    /// every other id this service mints is ([`Self::mint_invocation_id`]), so two
    /// sessions never collide and the id is not a guessable sequence.
    pub fn mint_session_identifier(&mut self, model_id: &str, at_millis: i64) -> String {
        self.next_id += 1;
        identifier_of(&format!("{}:{model_id}:{at_millis}", self.next_id))
    }
}
