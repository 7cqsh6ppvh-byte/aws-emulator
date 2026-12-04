// SPDX-License-Identifier: CC0-1.0

//! The INFERENCE REQUEST both inference operations serve, and the chat completion they
//! answer it with.
//!
//! `SampleTrainingSession` and `SampleTrainingSessionWithResponseStream` "pass the request
//! body to the model without modification", so the body is the MODEL's to accept or refuse
//! and not this service's: what the session's lifecycle decides is only whether the request
//! reaches the model at all ([`super::SessionAdmission`]). A chat completion request names
//! the model it is for, so a body no `model` can be read from is refused before anything is
//! generated ([`inference_request`]) and everything else the body carries is served.
//!
//! The answer is the one the chat completion protocol defines, which is what
//! `SampleResponseStream` describes for the streaming surface: "Each event is a
//! `data: {JSON}` line containing a chat completion chunk, and the stream is terminated by
//! `data: [DONE]`." So the streaming surface frames the completion as those chunks
//! ([`chat_completion_stream_body`]) and the synchronous one as the single completion object
//! they add up to ([`chat_completion_body`]), from one computed answer
//! ([`chat_completion`]).
//!
//! NO LANGUAGE MODEL RUNS IN THIS EMULATOR, and nothing here pretends otherwise: the text
//! of every completion is [`NO_COMPLETION_MODEL_NOTICE`], a sentence that says in so many
//! words that no model generated it. It is never the request's own content answered back,
//! nor a continuation invented for a vocabulary this emulator does not hold.
//!
//! Everything AROUND that text is real and computed from the request that was served:
//! `prompt_tokens` is the count a real byte-pair encoder gives the prompt the body carried,
//! `completion_tokens` the count of the tokens actually served, the completion is cut to the
//! body's own `max_tokens` and reports `length` exactly when that cut is what ended it, and
//! the deltas of a streamed completion are the pieces those very tokens decode to, so a
//! client that concatenates them reads exactly the text the synchronous surface answers.

use ::std::sync::atomic::{AtomicU64, Ordering};
use ::std::time::{SystemTime, UNIX_EPOCH};

use ::serde_json::{json, Value};

use super::sampled_tokens::{decode_bytes, encode};
use super::{SampleRefusal, STOP_REASON_LENGTH, STOP_REASON_STOP};

/// What every completion this emulator serves says, in the words of the sibling surface's
/// own notice ([`super::NO_LANGUAGE_MODEL_NOTICE`]): no model generated it.
///
/// A token ceiling is a CUT on the completion rather than a target, so this is the whole
/// text and a ceiling below its length is what ends the completion early.
pub const NO_COMPLETION_MODEL_NOTICE: &str =
    "This SageMaker training-session runtime emulator runs no language model, so no text \
     was generated for this inference request.";

/// The member of a chat completion request that names the model to serve it: the one thing
/// the model needs before it can generate anything, and so the one member whose absence is
/// refused rather than served.
pub const MODEL_MEMBER: &str = "model";

/// The member that caps how many tokens may be generated for the request.
const MAX_TOKENS_MEMBER: &str = "max_tokens";

/// `object` of the single completion the synchronous surface answers.
const COMPLETION_OBJECT: &str = "chat.completion";

/// `object` of each chunk the streaming surface frames: "Each event is a `data: {JSON}`
/// line containing a chat completion chunk" — `SampleResponseStream`.
const COMPLETION_CHUNK_OBJECT: &str = "chat.completion.chunk";

/// The role a generated message carries.
const ASSISTANT_ROLE: &str = "assistant";

/// The Server-Sent Events marker that terminates a streamed completion: "the stream is
/// terminated by `data: [DONE]`" — `SampleResponseStream`.
const STREAM_TERMINATOR: &[u8] = b"data: [DONE]\n\n";

/// The prefix of one Server-Sent Event, and the blank line that ends it.
const EVENT_PREFIX: &[u8] = b"data: ";
/// See [`EVENT_PREFIX`].
const EVENT_SEPARATOR: &[u8] = b"\n\n";

/// How a request that names no member the model needs is worded: the member that is
/// missing, then the fixed text.
///
/// The member name is the body field that is absent, so the same sentence states whichever
/// one it is.
pub fn member_is_required(member: &str) -> String {
    format!("{member} is required")
}

/// Why an inference call whose completion could not be encoded is reported as a server
/// error: the vocabulary every served completion is tokenized with could not be built, so
/// this emulator has nothing to serve for the request.
pub fn no_inference_vocabulary() -> String {
    "This SageMaker training-session runtime emulator could not build the vocabulary an \
     inference completion is tokenized with, so no completion was served."
        .to_string()
}

/// One inference request, as the model reads it off the body that arrived.
#[derive(Debug, Clone)]
pub struct InferenceRequest {
    /// The model the body named ([`MODEL_MEMBER`]).
    pub model: String,
    /// How many tokens the prompt the body carried encodes to, which is what the prefill
    /// phase of a completion is given.
    pub prompt_tokens: i32,
    /// The ceiling the body put on how many tokens may be generated, and `None` for a body
    /// that named none.
    pub max_tokens: Option<i32>,
}

/// The inference request `body` carries, or the refusal the model answers it with.
///
/// A chat completion request is served FOR a model, so a body the model cannot be read off
/// is refused with the modelled `ValidationException` — a body that is absent, one that is
/// not a JSON object and one that names no `model` are all bodies no model can be read
/// from, and each is refused with the same sentence
/// ([`member_is_required`]). Nothing else about the body is judged here: the body is the
/// model's to interpret and this service passes it on "without modification".
pub fn inference_request(body: Option<&[u8]>) -> Result<InferenceRequest, SampleRefusal> {
    let document = body
        .and_then(|bytes| ::serde_json::from_slice::<Value>(bytes).ok())
        .unwrap_or(Value::Null);
    let model = document
        .get(MODEL_MEMBER)
        .and_then(Value::as_str)
        .filter(|model| !model.is_empty());
    let Some(model) = model else {
        return Err(SampleRefusal::Validation(member_is_required(MODEL_MEMBER)));
    };
    Ok(InferenceRequest {
        model: model.to_string(),
        prompt_tokens: prompt_token_count(&document),
        max_tokens: document
            .get(MAX_TOKENS_MEMBER)
            .and_then(Value::as_i64)
            .and_then(|cap| i32::try_from(cap).ok()),
    })
}

/// The text the prompt of a chat completion request carries: the content of every message,
/// in order, and the plain `prompt` member a completion request carries instead.
///
/// A message's content is either one string or the ordered parts of a multi-part message,
/// whose text parts are the text of it.
fn prompt_text(document: &Value) -> String {
    let mut text = String::new();
    let mut push = |piece: &str| {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(piece);
    };
    if let Some(prompt) = document.get("prompt").and_then(Value::as_str) {
        push(prompt);
    }
    let messages = document
        .get("messages")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    for message in messages {
        match message.get("content") {
            Some(Value::String(content)) => push(content),
            Some(Value::Array(parts)) => {
                for part in parts {
                    if let Some(piece) = part.get("text").and_then(Value::as_str) {
                        push(piece);
                    }
                }
            }
            _ => {}
        }
    }
    text
}

/// How many tokens the prompt of `document` encodes to, counted with the same byte-pair
/// encoder every token this service serves is drawn from, and `0` for a request that
/// carried no prompt text at all.
fn prompt_token_count(document: &Value) -> i32 {
    let text = prompt_text(document);
    if text.is_empty() {
        return 0;
    }
    encode(&text).map_or(0, |tokens| {
        i32::try_from(tokens.len()).unwrap_or(i32::MAX)
    })
}

/// One computed completion: what was generated, how it ended, and the tokens it accounts
/// for.
#[derive(Debug, Clone)]
pub struct ChatCompletion {
    /// The completion's own id, minted per answer.
    pub id: String,
    /// `created`: the instant the completion was served, in whole seconds since the epoch,
    /// as the chat completion protocol carries it.
    pub created: i64,
    /// The model that SERVED the request: the checkpoint the call resolved to, or the base
    /// model of the session when it holds no checkpoint yet.
    pub model: String,
    /// The pieces the generated tokens decode to, in order — the deltas a streamed
    /// completion carries, and the text of the completion when joined.
    pub deltas: Vec<String>,
    /// `finish_reason`: [`STOP_REASON_STOP`] for a completion that finished inside its
    /// token ceiling, [`STOP_REASON_LENGTH`] for one that ceiling cut.
    pub finish_reason: &'static str,
    /// `usage.prompt_tokens`: the tokens the prompt was prefilled with.
    pub prompt_tokens: i32,
    /// `usage.completion_tokens`: the tokens that were generated.
    pub completion_tokens: i32,
}

impl ChatCompletion {
    /// The whole generated text: the deltas in the order they were served.
    #[must_use]
    pub fn text(&self) -> String {
        self.deltas.concat()
    }

    /// `usage`, as both surfaces report it.
    fn usage(&self) -> Value {
        json!({
            "prompt_tokens": self.prompt_tokens,
            "completion_tokens": self.completion_tokens,
            "total_tokens": i64::from(self.prompt_tokens) + i64::from(self.completion_tokens),
        })
    }

    /// One chunk of the streamed completion, carrying `delta` and `finish_reason`.
    fn chunk(&self, delta: Value, finish_reason: Option<&str>) -> Value {
        json!({
            "id": self.id,
            "object": COMPLETION_CHUNK_OBJECT,
            "created": self.created,
            "model": self.model,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish_reason}],
        })
    }
}

/// The completion served for `request` by the model `served_model`, at `now`.
///
/// `None` when the vocabulary the completion is tokenized with could not be built: there is
/// then nothing to serve, and the call reports that ([`no_inference_vocabulary`]) rather
/// than an empty completion dressed as a generated one.
pub fn chat_completion(
    request: &InferenceRequest,
    served_model: &str,
    now: SystemTime,
) -> Option<ChatCompletion> {
    let mut tokens = encode(NO_COMPLETION_MODEL_NOTICE)?;
    // A ceiling the body set is a CUT on what is generated, and that cut is what ended the
    // completion; a body that named none is served whole. A ceiling below zero allows no
    // token, which is the same cut.
    let finish_reason = match request.max_tokens {
        Some(cap) if tokens.len() > usize::try_from(cap).unwrap_or(0) => {
            tokens.truncate(usize::try_from(cap).unwrap_or(0));
            STOP_REASON_LENGTH
        }
        _ => STOP_REASON_STOP,
    };
    let completion_tokens = i32::try_from(tokens.len()).unwrap_or(i32::MAX);
    let created = now
        .duration_since(UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    Some(ChatCompletion {
        id: completion_id(served_model, now),
        created,
        model: served_model.to_string(),
        deltas: token_deltas(&tokens),
        finish_reason,
        prompt_tokens: request.prompt_tokens,
        completion_tokens,
    })
}

/// The text pieces `tokens` decode to, in order, as the deltas of a streamed completion.
///
/// A vocabulary token is a sequence of BYTES, so one token need not be whole text on its
/// own: bytes are accumulated until they are text, which is what makes the deltas join back
/// into exactly the text the tokens encode.
fn token_deltas(tokens: &[i32]) -> Vec<String> {
    let mut deltas = Vec::with_capacity(tokens.len());
    let mut pending: Vec<u8> = Vec::new();
    for token in tokens {
        match decode_bytes(&[*token]) {
            Some(bytes) => pending.extend_from_slice(&bytes),
            None => continue,
        }
        match String::from_utf8(::std::mem::take(&mut pending)) {
            Ok(text) => deltas.push(text),
            // Not text yet: the next token's bytes finish it.
            Err(incomplete) => pending = incomplete.into_bytes(),
        }
    }
    if !pending.is_empty() {
        deltas.push(String::from_utf8_lossy(&pending).into_owned());
    }
    deltas
}

/// The id one completion is served under, in the `chatcmpl-` form the chat completion
/// protocol uses.
///
/// Minted per answer from the serving instant and a process counter, so no two completions
/// share an id and the id is not a guessable sequence; nothing of the caller's request goes
/// into it.
fn completion_id(served_model: &str, now: SystemTime) -> String {
    use ::sha2::{Digest, Sha256};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let millis = now
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or(0);
    let seed = format!(
        "{served_model}:{millis}:{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let digest = Sha256::digest(seed.as_bytes());
    format!("chatcmpl-{}", &::hex::encode(digest)[..24])
}

/// The body the SYNCHRONOUS inference surface answers: the one completion object the
/// chunks below add up to.
pub fn chat_completion_body(completion: &ChatCompletion) -> Vec<u8> {
    let body = json!({
        "id": completion.id,
        "object": COMPLETION_OBJECT,
        "created": completion.created,
        "model": completion.model,
        "choices": [{
            "index": 0,
            "message": {"role": ASSISTANT_ROLE, "content": completion.text()},
            "finish_reason": completion.finish_reason,
        }],
        "usage": completion.usage(),
    });
    ::serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec())
}

/// The body the STREAMING inference surface answers: the completion as Server-Sent Events.
///
/// The order is the order a chat completion is streamed in — the role the generated message
/// carries, then one event per piece of generated text, then the event that states why
/// generation finished, then the one that accounts the tokens — and the stream is terminated
/// by `data: [DONE]`, as `SampleResponseStream` documents.
pub fn chat_completion_stream_body(completion: &ChatCompletion) -> Vec<u8> {
    let mut body = Vec::new();
    push_event(
        &mut body,
        &completion.chunk(json!({"role": ASSISTANT_ROLE, "content": ""}), None),
    );
    for delta in &completion.deltas {
        push_event(&mut body, &completion.chunk(json!({"content": delta}), None));
    }
    push_event(
        &mut body,
        &completion.chunk(json!({}), Some(completion.finish_reason)),
    );
    // The accounting chunk carries no choice of its own: it reports the usage of the
    // completion that was just served.
    push_event(
        &mut body,
        &json!({
            "id": completion.id,
            "object": COMPLETION_CHUNK_OBJECT,
            "created": completion.created,
            "model": completion.model,
            "choices": [],
            "usage": completion.usage(),
        }),
    );
    body.extend_from_slice(STREAM_TERMINATOR);
    body
}

/// Frame one `data: {JSON}` event onto `body`.
fn push_event(body: &mut Vec<u8>, event: &Value) {
    body.extend_from_slice(EVENT_PREFIX);
    match ::serde_json::to_vec(event) {
        Ok(json) => body.extend_from_slice(&json),
        Err(_) => body.extend_from_slice(b"{}"),
    }
    body.extend_from_slice(EVENT_SEPARATOR);
}
