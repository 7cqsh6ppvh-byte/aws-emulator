// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for HOW `GetNextMessage` words its refusal of a `nextMessageToken` that
//! names no message of the session the read is addressed to.
//!
//! The rule under test, asserted over a TABLE of tokens rather than one recorded request: the
//! read is refused with the modelled `ResourceNotFoundException` (HTTP 404) whose message names
//! BOTH resources the read resolved — fixed text "Message " and " not found under Session ",
//! completed by the identifier the request addressed the message by and the `sessionId` its
//! path carried, verbatim — while the token itself still travels in the exception's own
//! `resourceName` member.
//!
//! The refusal is per-session and reports nothing: the token that is refused under a sibling
//! session still answers, repeatedly and identically, in the session that issued it, and the
//! refused read grafts neither the request nor the reply into the sibling session's transcript.
//!
//! Everything goes over the wire, so a response that is not computed from persisted state
//! cannot pass.

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for.
const REGION: &str = "us-west-2";

/// The endpoint host those requests address.
const ENDPOINT_HOST: &str = "wisdom.us-west-2.amazonaws.com";

/// The error code every refusal in this suite carries
/// (`smithy_query(query="operation",operation="GetNextMessage")`: `ResourceNotFoundException`,
/// HTTP 404).
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The sentence a read of a message a session does not hold is refused with: the fixed text,
/// completed by the message the request addressed and the `sessionId` of its path.
fn message_message_not_found(message_id: &str, session_id: &str) -> String {
    format!("Message {message_id} not found under Session {session_id}")
}

/// One wire answer, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    fn string(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The status, error code and message of a refusal, as a client reads them.
    fn refusal(&self) -> (u16, String, String) {
        (self.status, self.string("/__type"), self.string("/message"))
    }
}

/// An emulator with just this service mounted on a fresh engine, driven in-process through the
/// production router.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: std::sync::Arc<engine::InMemoryEngine> =
            std::sync::Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signatures are not what this suite is about; the router still routes by the SigV4
        // credential scope below, which is also where an ARN's region comes from.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/wisdom/aws4_request, \
             SignedHeaders=host, Signature=not-verified-in-this-suite"
        );
        let builder = http::Request::builder()
            .method(method)
            .uri(format!("https://{ENDPOINT_HOST}{uri}"))
            .header("host", ENDPOINT_HOST)
            .header("authorization", authorization);
        let request = match &body {
            Some(value) => builder
                .header("content-type", "application/json")
                .body(Bytes::from(
                    serde_json::to_vec(value).expect("serialize body"),
                ))
                .expect("build request"),
            None => builder.body(Bytes::new()).expect("build request"),
        };
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply { status, body }
    }

    /// One assistant, as its create persisted it.
    async fn assistant(&self, name: &str) -> String {
        let reply = self
            .send(
                "POST",
                "/assistants",
                Some(json!({ "name": name, "type": "AGENT" })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"assistant {name}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        reply.string("/assistant/assistantId")
    }

    /// One `CUSTOM` knowledge base, associated with `assistant_id`: a session answers a
    /// message out of the knowledge bases its assistant was associated with when it was
    /// created, so a submit needs one.
    async fn associated_knowledge_base(&self, assistant_id: &str, name: &str) {
        let created = self
            .send(
                "POST",
                "/knowledgeBases",
                Some(json!({ "name": name, "knowledgeBaseType": "CUSTOM" })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case \"knowledge base {name}\": expected HTTP 200, got {} with {}",
            created.status, created.body
        );
        let associated = self
            .send(
                "POST",
                &format!("/assistants/{assistant_id}/associations"),
                Some(json!({
                    "associationType": "KNOWLEDGE_BASE",
                    "association": {
                        "knowledgeBaseId": created.string("/knowledgeBase/knowledgeBaseId"),
                    },
                })),
            )
            .await;
        assert_eq!(
            associated.status, 200,
            "case \"association of {name}\": expected HTTP 200, got {} with {}",
            associated.status, associated.body
        );
    }

    /// One session of `assistant_id`, as its `sessionId` and its `sessionArn` — the two forms
    /// the `UuidOrArn` label of the route admits.
    async fn session(&self, assistant_id: &str, name: &str) -> (String, String) {
        let reply = self
            .send(
                "POST",
                &format!("/assistants/{assistant_id}/sessions"),
                Some(json!({ "name": name })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"session {name}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        (
            reply.string("/session/sessionId"),
            reply.string("/session/sessionArn"),
        )
    }

    /// `SendMessage` of one text message, answering with the token it handed back and the
    /// `requestMessageId` of the turn it recorded.
    async fn submit(&self, assistant: &str, session: &str, text: &str) -> (String, String) {
        let reply = self
            .send(
                "POST",
                &format!(
                    "/assistants/{}/sessions/{}/message",
                    encode(assistant),
                    encode(session)
                ),
                Some(json!({
                    "type": "TEXT",
                    "message": { "value": { "text": { "value": text } } },
                })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"submit {text:?}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        (
            reply.string("/nextMessageToken"),
            reply.string("/requestMessageId"),
        )
    }

    /// `GetNextMessage` of one token.
    async fn next_message(&self, assistant: &str, session: &str, token: &str) -> Reply {
        self.send(
            "GET",
            &format!(
                "/assistants/{}/sessions/{}/messages/next?nextMessageToken={}",
                encode(assistant),
                encode(session),
                urlencode(token)
            ),
            None,
        )
        .await
    }

    /// `ListMessages` of one session, with the query members the caller names.
    async fn list_messages(&self, assistant: &str, session: &str, query: &[(&str, String)]) -> Reply {
        let suffix = if query.is_empty() {
            String::new()
        } else {
            format!(
                "?{}",
                query
                    .iter()
                    .map(|(name, value)| format!("{name}={}", urlencode(value)))
                    .collect::<Vec<String>>()
                    .join("&")
            )
        };
        let reply = self
            .send(
                "GET",
                &format!(
                    "/assistants/{}/sessions/{}/messages{suffix}",
                    encode(assistant),
                    encode(session)
                ),
                None,
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"listing of {session}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        reply
    }

    /// Every `messageId` one session's transcript holds, in the order the conversation
    /// happened.
    async fn transcript(&self, assistant: &str, session: &str) -> Vec<String> {
        let listed = self.list_messages(assistant, session, &[]).await;
        listed
            .body
            .pointer("/messages")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|message| {
                message["messageId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }
}

/// A `UuidOrArn` label as it travels in a URL: an ARN's slashes are percent-encoded, which is
/// what the model's "URLs cannot contain the ARN" note is about.
fn encode(label: &str) -> String {
    label.replace('/', "%2F")
}

/// One query-string value, percent-encoded: a token is opaque, and nothing in its contract
/// says it carries only unreserved characters.
fn urlencode(value: &str) -> String {
    value
        .chars()
        .map(|character| match character {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => character.to_string(),
            other => other
                .to_string()
                .into_bytes()
                .iter()
                .map(|byte| format!("%{byte:02X}"))
                .collect(),
        })
        .collect()
}

/// One refusal row: the case, the `sessionId` the read is addressed under as the path carries
/// it, the token it carries, and the message identifier the refusal must name.
type RefusalRow = (&'static str, String, String, String);

/// RULE: `GetNextMessage` refuses a `nextMessageToken` that names no message of the addressed
/// session with `ResourceNotFoundException` (HTTP 404) whose message names the message the
/// request addressed and the `sessionId` its path carried — "Message <messageId> not found
/// under Session <sessionId>" — and names the token in `resourceName`.
#[tokio::test]
async fn a_token_naming_no_message_of_the_session_is_refused_naming_message_and_session() {
    let emulator = Emulator::new();
    let assistant = emulator.assistant("wording-assistant").await;
    emulator
        .associated_knowledge_base(&assistant, "wording-knowledge-base")
        .await;
    let (talking, _) = emulator.session(&assistant, "talking").await;
    let (sibling, sibling_arn) = emulator.session(&assistant, "sibling").await;
    let (third, _) = emulator.session(&assistant, "third").await;

    let (talking_token, talking_message) = emulator
        .submit(&assistant, &talking, "Is gift wrapping available?")
        .await;
    let (third_token, third_message) = emulator
        .submit(&assistant, &third, "How long does delivery take?")
        .await;
    // Two turns on the sibling session, so a page of one really hands a continuation token
    // out — a token of ANOTHER sequence that still addresses a message.
    emulator
        .submit(&assistant, &sibling, "Which sizes are in stock?")
        .await;
    emulator
        .submit(&assistant, &sibling, "Can I change the address?")
        .await;
    let sibling_transcript = emulator.transcript(&assistant, &sibling).await;
    let page = emulator
        .list_messages(&assistant, &sibling, &[("maxResults", "1".to_string())])
        .await;
    let listing_token = page.string("/nextToken");
    assert!(
        !listing_token.is_empty(),
        "case \"a page of one\": expected a continuation token, got {}",
        page.body
    );
    // The listing's cursor opens the NEXT page at the second message of the transcript, which
    // is the identifier that token addresses.
    let listed_next = sibling_transcript
        .get(1)
        .cloned()
        .unwrap_or_else(|| panic!("case \"a page of one\": expected a second message, got {sibling_transcript:?}"));

    // The forms a value that is no token of this service takes: plain text, hex that decodes
    // to bytes this service never scoped, and the longest `NextToken` the model admits
    // (`smithy_query(query="shape",shape="NextToken")`: length 1..2048). None addresses a
    // message, so the only identifier the request carried for one is the value itself.
    let unissued_plain = "not-a-token-this-service-minted".to_string();
    let unissued_hex = "6e6f742d612d746f6b656e".to_string();
    let unissued_longest = "z".repeat(2048);

    let rows: [RefusalRow; 7] = [
        (
            "the talking session's token replayed on a sibling session",
            sibling.clone(),
            talking_token.clone(),
            talking_message.clone(),
        ),
        (
            "a third session's token replayed on the sibling session",
            sibling.clone(),
            third_token.clone(),
            third_message.clone(),
        ),
        (
            "the talking session's token replayed on the sibling session, addressed by ARN",
            sibling_arn.clone(),
            talking_token.clone(),
            talking_message.clone(),
        ),
        (
            "a listing cursor of the addressed session, which is a token of another sequence",
            sibling.clone(),
            listing_token.clone(),
            listed_next.clone(),
        ),
        (
            "a value this service never issued as a token",
            sibling.clone(),
            unissued_plain.clone(),
            unissued_plain.clone(),
        ),
        (
            "hex this service never scoped as a token",
            sibling.clone(),
            unissued_hex.clone(),
            unissued_hex.clone(),
        ),
        (
            "the longest token the model admits, which this service never issued",
            sibling.clone(),
            unissued_longest.clone(),
            unissued_longest.clone(),
        ),
    ];
    for (case, session, token, message_id) in rows {
        let reply = emulator.next_message(&assistant, &session, &token).await;
        assert_eq!(
            reply.refusal(),
            (
                404,
                NOT_FOUND.to_string(),
                message_message_not_found(&message_id, &session),
            ),
            "case {case:?}: expected HTTP 404 {NOT_FOUND:?} naming message {message_id:?} \
             under session {session:?}, got {}",
            reply.body
        );
        assert_eq!(
            reply.string("/resourceName"),
            token,
            "case {case:?}: expected the token to be named, got {}",
            reply.body
        );
    }
}

/// RULE: the refusal is per-session and reports nothing — a token refused under a sibling
/// session still answers, identically, in the session that issued it, and the refused read
/// writes nothing into the sibling session's transcript.
#[tokio::test]
async fn a_refused_cross_session_read_leaves_both_conversations_as_they_were() {
    let emulator = Emulator::new();
    let assistant = emulator.assistant("isolation-assistant").await;
    emulator
        .associated_knowledge_base(&assistant, "isolation-knowledge-base")
        .await;
    let (talking, _) = emulator.session(&assistant, "talking").await;
    let (sibling, _) = emulator.session(&assistant, "sibling").await;
    let (token, _) = emulator
        .submit(&assistant, &talking, "Is gift wrapping available?")
        .await;

    let before = emulator.next_message(&assistant, &talking, &token).await;
    assert_eq!(
        before.status, 200,
        "case \"the issuing session, before the refusal\": expected HTTP 200, got {} with {}",
        before.status, before.body
    );
    let sibling_before = emulator.transcript(&assistant, &sibling).await;

    for attempt in 0..2 {
        let refused = emulator.next_message(&assistant, &sibling, &token).await;
        assert_eq!(
            refused.status, 404,
            "case \"the sibling session, attempt {attempt}\": expected HTTP 404, got {} with {}",
            refused.status, refused.body
        );
    }

    let after = emulator.next_message(&assistant, &talking, &token).await;
    assert_eq!(
        (after.status, &after.body),
        (200, &before.body),
        "case \"the issuing session, after the refusal\": expected the same answer as {}, got {}",
        before.body,
        after.body
    );
    let sibling_after = emulator.transcript(&assistant, &sibling).await;
    assert_eq!(
        sibling_after, sibling_before,
        "case \"the sibling session's transcript\": expected it unchanged at \
         {sibling_before:?}, got {sibling_after:?}"
    );
}
