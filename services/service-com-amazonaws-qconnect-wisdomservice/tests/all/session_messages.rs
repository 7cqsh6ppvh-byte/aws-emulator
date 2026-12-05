// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the MESSAGE plane of the Amazon Q in Connect endpoint —
//! `SendMessage`, `GetNextMessage` and `ListMessages` — driven over HTTP through the same
//! router the production emulator mounts.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one recorded
//! request:
//!
//! * a submit RECORDS a turn on the session: the message as it was submitted (participant
//!   `CUSTOMER`, the `MessageData` the request carried, whatever `MessageType` it was
//!   submitted as) and the answer the assistant gave it (participant `BOT`, text), and the
//!   `nextMessageToken` the submit hands back reads that answer back;
//! * the answer is the document of the knowledge bases the SESSION can read that best
//!   matches the text the message carries: the matched window of the content's own stored
//!   text, citing that content, its knowledge base and the span of the answer it fills — and
//!   a message no stored document carries a term of is answered without a citation;
//! * the reads are reporting operations: a repeated `GetNextMessage` and a repeated
//!   `ListMessages` answer alike, and neither consumes the conversation;
//! * `ListMessages` pages the conversation in the order it happened, each submitted message
//!   ahead of its answer, so the pages of any page size cover every message exactly once;
//!   `filter=TEXT_ONLY` keeps only the messages whose data is text;
//! * a token is only ever one the call that issued it handed back: a `nextToken` of another
//!   listing and a `nextMessageToken` of another session name nothing in this conversation
//!   and are refused rather than read as some position in it;
//! * what a session answers out of is fixed when the session is created: a session created
//!   before its assistant was associated with a knowledge base has nothing to answer a
//!   message out of, and associating one afterwards does not change that;
//! * a submit addressed to an assistant, a session or an AI agent this account does not hold
//!   is the modelled not-found of that resource, and a session of ANOTHER assistant is not
//!   this assistant's; a conversation is recorded on a session a CALLER opened, so a submit
//!   addressed to the session the SERVICE manages is refused as a session the message plane
//!   does not hold, while `GetSession` still reports that record;
//! * a `DATA` message is the payload of an ORCHESTRATED turn, so a submit of that type is
//!   served only where the AI agent that processes it — the one the request names, or the one
//!   the session binds for the type — is of type `ORCHESTRATION`, and is otherwise refused as
//!   a message type that agent does not support;
//! * a replayed `clientToken` answers with the turn it already recorded rather than
//!   submitting the message twice, while the same token carrying a different message is the
//!   modelled idempotency conflict.
//!
//! Everything goes over the wire, so a response that is not computed from persisted state
//! cannot pass.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for; the handlers read it out of the
/// SigV4 credential scope to build ARNs.
const REGION: &str = "us-west-2";

/// The endpoint host those requests address.
const ENDPOINT_HOST: &str = "wisdom.us-west-2.amazonaws.com";

/// A UUID no create ever mints, for the not-found assertions. The all-zero id is NOT one: it
/// names the system-managed session every assistant is provisioned with.
const ABSENT_UUID: &str = "ffffffff-ffff-ffff-ffff-ffffffffffff";

/// The `sessionId` of the session the SERVICE manages for every assistant, which no
/// `CreateSession` opened (`tests/all/service_managed_defaults.rs` states what it reports).
const SYSTEM_SESSION_ID: &str = "00000000-0000-0000-0000-000000000000";

/// Every `MessageType` the model declares
/// (`smithy_query(query="shape",shape="MessageType")`), which is the set a submit's `type`
/// member ranges over.
const MESSAGE_TYPES: [&str; 3] = ["TEXT", "TOOL_USE_RESULT", "DATA"];

/// The `AIAgentType` a `DATA` message is processed by
/// (`smithy_query(query="shape",shape="AIAgentType")`), and the one type the service
/// publishes no built-in agent for: `MessageData$data` is "the payload for a message of type
/// `DATA`", and a submit of that type is only supported for an AI agent of this type, so a
/// session that is to be sent one is created under an assistant bound to one.
const AI_AGENT_TYPE_ORCHESTRATION: &str = "ORCHESTRATION";

/// One `AIAgentType` that is NOT the orchestrating one, which the rows below submit a `DATA`
/// message under to show the rule is about the agent's TYPE
/// (`smithy_query(query="shape",shape="AIAgentType")`).
const AI_AGENT_TYPE_MANUAL_SEARCH: &str = "MANUAL_SEARCH";

/// Every `MessageFilterType` the model declares
/// (`smithy_query(query="shape",shape="MessageFilterType")`).
const FILTER_ALL: &str = "ALL";
const FILTER_TEXT_ONLY: &str = "TEXT_ONLY";

/// The `Participant` values a recorded turn carries
/// (`smithy_query(query="shape",shape="Participant")`, which also declares `AGENT`).
const PARTICIPANT_CUSTOMER: &str = "CUSTOMER";
const PARTICIPANT_BOT: &str = "BOT";

/// The `ConversationStatus` and `ConversationStatusReason` an answered turn is reported in
/// (`smithy_query(query="shape",shape="ConversationStatus,ConversationStatusReason")`).
const STATUS_READY: &str = "READY";
const REASON_SUCCESS: &str = "SUCCESS";

/// The one `ReferenceType` a content of a knowledge base of this service is cited under
/// (`smithy_query(query="shape",shape="ReferenceType")`).
const REFERENCE_TYPE_KNOWLEDGE_BASE: &str = "KNOWLEDGE_BASE";

/// The error codes this suite's refusals carry, and the fixed sentences they are worded with
/// — written out here rather than imported from the implementation, so the assertions pin the
/// answer a client reads.
const VALIDATION: &str = "ValidationException";
const NOT_FOUND: &str = "ResourceNotFoundException";
const CONFLICT: &str = "ConflictException";
const MESSAGE_ASSISTANT_NOT_FOUND: &str = "Assistant does not exist.";
const MESSAGE_SESSION_NOT_FOUND: &str = "Session does not exist.";
/// The sentence a read of a message a session does not hold is refused with: fixed text
/// "Message " and " not found under Session ", completed by the message the request addressed
/// and the `sessionId` of its path.
fn message_message_not_found(message_id: &str, session_id: &str) -> String {
    format!("Message {message_id} not found under Session {session_id}")
}
const MESSAGE_AI_AGENT_NOT_FOUND: &str = "AI Agent does not exist.";
const MESSAGE_NO_ASSOCIATION: &str = "Could not find Active Association of type KNOWLEDGE_BASE";
const MESSAGE_DATA_NEEDS_ORCHESTRATION: &str =
    "Cannot send DATA message: this message type is only supported for AI Agents with type \
     ORCHESTRATION.";

/// How long a poll for a content's ingestion may run before the suite gives up. Generous on
/// purpose: the condition it waits for is the clock-owed move to `ACTIVE`, and nothing here
/// asserts how long that took.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll waits between re-reads.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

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

    fn array(&self, pointer: &str) -> Vec<Value> {
        self.body
            .pointer(pointer)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    /// The error code and the message of a refusal, as a client reads them.
    fn refusal(&self) -> (u16, String, String) {
        (
            self.status,
            self.string("/__type"),
            self.string("/message"),
        )
    }
}

/// An emulator with just this service mounted on a fresh engine, driven in-process through
/// the production router.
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
        self.dispatch(request).await
    }

    /// Follow a URL this service handed out exactly as a client does: `method` against the
    /// absolute URL, with NO credential of any kind.
    async fn follow(&self, method: &str, url: &str, body: &[u8]) -> Reply {
        let request = http::Request::builder()
            .method(method)
            .uri(url)
            .header("content-type", "text/plain")
            .body(Bytes::copy_from_slice(body))
            .expect("build request");
        self.dispatch(request).await
    }

    async fn dispatch(&self, request: http::Request<Bytes>) -> Reply {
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

    /// One `CUSTOM` knowledge base — the one type whose contents can be uploaded through this
    /// API ("You can only upload content to a knowledge base of type CUSTOM").
    async fn knowledge_base(&self, name: &str) -> String {
        let reply = self
            .send(
                "POST",
                "/knowledgeBases",
                Some(json!({ "name": name, "knowledgeBaseType": "CUSTOM" })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"knowledge base {name}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        reply.string("/knowledgeBase/knowledgeBaseId")
    }

    /// One content of `knowledge_base_id`, written through the upload URL the service hands
    /// out, so the text an answer is composed of is bytes this store holds.
    async fn content(&self, knowledge_base_id: &str, name: &str, title: &str, asset: &str) -> String {
        let started = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/upload"),
                Some(json!({ "contentType": "text/plain" })),
            )
            .await;
        assert_eq!(
            started.status, 200,
            "case \"upload for {name}\": expected HTTP 200, got {} with {}",
            started.status, started.body
        );
        let written = self
            .follow("PUT", &started.string("/url"), asset.as_bytes())
            .await;
        assert_eq!(
            written.status, 200,
            "case \"asset of {name}\": expected HTTP 200, got {} with {}",
            written.status, written.body
        );
        let created = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/contents"),
                Some(json!({
                    "name": name,
                    "title": title,
                    "uploadId": started.string("/uploadId"),
                })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case \"content {name}\": expected HTTP 200, got {} with {}",
            created.status, created.body
        );
        created.string("/content/contentId")
    }

    /// One `KNOWLEDGE_BASE` association between an assistant and a knowledge base.
    async fn association(&self, assistant_id: &str, knowledge_base_id: &str) -> String {
        let reply = self
            .send(
                "POST",
                &format!("/assistants/{assistant_id}/associations"),
                Some(json!({
                    "associationType": "KNOWLEDGE_BASE",
                    "association": { "knowledgeBaseId": knowledge_base_id },
                })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"association under {assistant_id}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        reply.string("/assistantAssociation/assistantAssociationId")
    }

    /// One session of `assistant_id`.
    async fn session(&self, assistant_id: &str, name: &str) -> String {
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
        reply.string("/session/sessionId")
    }

    /// One AI agent of `agent_type` under `assistant_id`, answering with its minted id.
    ///
    /// The configuration is the union member the type is configured through, with no member
    /// of its own set: a create is refused for a configuration of ANOTHER type, which is
    /// what the pair below keeps in step.
    async fn ai_agent(&self, assistant_id: &str, agent_type: &str, name: &str) -> String {
        let created = self
            .send(
                "POST",
                &format!("/assistants/{assistant_id}/aiagents"),
                Some(json!({
                    "name": name,
                    "type": agent_type,
                    "visibilityStatus": "SAVED",
                    "configuration": { configuration_member(agent_type): {} },
                })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case \"AI agent {name}\": expected HTTP 200, got {} with {}",
            created.status, created.body
        );
        created.string("/aiAgent/aiAgentId")
    }

    /// Bind `ai_agent_id` to `agent_type` on `assistant_id` (`UpdateAssistantAIAgent`), which
    /// is what the sessions created AFTERWARDS carry for the type.
    async fn bind_ai_agent(&self, assistant_id: &str, agent_type: &str, ai_agent_id: &str) {
        let configured = self
            .send(
                "POST",
                &format!("/assistants/{assistant_id}/aiagentConfiguration"),
                Some(json!({
                    "aiAgentType": agent_type,
                    "configuration": { "aiAgentId": ai_agent_id },
                })),
            )
            .await;
        assert_eq!(
            configured.status, 200,
            "case \"bind {agent_type} to {ai_agent_id}\": expected HTTP 200, got {} with {}",
            configured.status, configured.body
        );
    }

    /// One AI agent of type `ORCHESTRATION` under `assistant_id`, bound to the assistant for
    /// that type, so the sessions created afterwards can be sent a `DATA` message: the
    /// service publishes no built-in agent for the type, and a submit of that type is only
    /// supported for an agent of it.
    async fn orchestration_agent(&self, assistant_id: &str, name: &str) -> String {
        let ai_agent_id = self
            .ai_agent(assistant_id, AI_AGENT_TYPE_ORCHESTRATION, name)
            .await;
        self.bind_ai_agent(assistant_id, AI_AGENT_TYPE_ORCHESTRATION, &ai_agent_id)
            .await;
        ai_agent_id
    }

    /// `SendMessage` of one message to one session.
    async fn send_message(&self, assistant: &str, session: &str, body: Value) -> Reply {
        self.send(
            "POST",
            &format!("/assistants/{}/sessions/{}/message", encode(assistant), encode(session)),
            Some(body),
        )
        .await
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

    /// `ListMessages` of one session, with the query members the row names.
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
        self.send(
            "GET",
            &format!(
                "/assistants/{}/sessions/{}/messages{suffix}",
                encode(assistant),
                encode(session)
            ),
            None,
        )
        .await
    }
}

/// The `AIAgentConfiguration` union member one `AIAgentType` is configured through
/// (`smithy_query(query="shape",shape="AIAgentConfiguration")`: one member per type, named
/// after it), for the two types this suite creates an agent of.
fn configuration_member(agent_type: &str) -> &'static str {
    match agent_type {
        AI_AGENT_TYPE_ORCHESTRATION => "orchestrationAIAgentConfiguration",
        AI_AGENT_TYPE_MANUAL_SEARCH => "manualSearchAIAgentConfiguration",
        other => panic!("case {other:?}: this suite creates no agent of that type"),
    }
}

/// A `UuidOrArn` label as it travels in a URL: an ARN's slashes are percent-encoded, which is
/// what the model's "URLs cannot contain the ARN" note is about.
fn encode(label: &str) -> String {
    label.replace('/', "%2F")
}

/// One query-string value, percent-encoded: a `nextToken` is opaque hex here, but nothing in
/// its contract says a token carries only unreserved characters.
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

/// The `message` member of a submit of one `MessageType`: the `MessageData` union member that
/// type's data travels in (`smithy_query(query="shape",shape="MessageData"`).
fn message_of(message_type: &str, text: &str) -> Value {
    match message_type {
        "TEXT" => json!({ "value": { "text": { "value": text } } }),
        "TOOL_USE_RESULT" => json!({
            "value": {
                "toolUseResult": {
                    "toolUseId": "tool-use-1",
                    "toolName": "lookup",
                    "toolResult": { "question": text },
                }
            }
        }),
        _ => json!({ "value": { "data": { "question": text } } }),
    }
}

/// A fixture: one assistant with a knowledge base associated BEFORE the session is created,
/// an AI agent of the type a `DATA` message needs bound to it, one stored document, and one
/// session to submit messages to.
struct Fixture {
    assistant: String,
    knowledge_base: String,
    content: String,
    session: String,
}

/// The document every fixture stores, and a question that finds it: the asset is the only
/// place `escalation` appears, so an answer carrying that window can only have come from this
/// stored content.
const DOCUMENT_NAME: &str = "support-runbook";
const DOCUMENT_TITLE: &str = "Support runbook";
const DOCUMENT_ASSET: &str =
    "An escalation is raised when a contact waits longer than the agreed service level. \
     Collect the contact identifier, the queue and the wait before raising one.";
const MATCHING_QUESTION: &str = "when is an escalation raised?";
const UNMATCHED_QUESTION: &str = "zzqq unrelatedtoken";

impl Fixture {
    /// The fixture, with its document already ingested: a content is `CREATE_IN_PROGRESS`
    /// until the clock makes its ingestion due, so this polls for the CONDITION — the content
    /// reports itself `ACTIVE` — rather than for a span.
    async fn new(emulator: &Emulator, name: &str) -> Self {
        let assistant = emulator.assistant(&format!("{name}-assistant")).await;
        // Bound BEFORE any session is created: a session's AI agent bindings are its
        // assistant's as they stood when it was created, and a `DATA` submit needs the
        // orchestrating one.
        emulator
            .orchestration_agent(&assistant, &format!("{name}-orchestrator"))
            .await;
        let knowledge_base = emulator.knowledge_base(&format!("{name}-knowledge-base")).await;
        let content = emulator
            .content(&knowledge_base, DOCUMENT_NAME, DOCUMENT_TITLE, DOCUMENT_ASSET)
            .await;
        emulator.association(&assistant, &knowledge_base).await;
        // The session is created AFTER the association, so it can read the knowledge base.
        let session = emulator.session(&assistant, &format!("{name}-session")).await;
        let fixture = Self {
            assistant,
            knowledge_base,
            content,
            session,
        };
        fixture.await_ingestion(emulator).await;
        fixture
    }

    /// Poll until the stored document is ingested, which is when an answer can be composed
    /// out of it.
    async fn await_ingestion(&self, emulator: &Emulator) {
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let read = emulator
                .send(
                    "GET",
                    &format!(
                        "/knowledgeBases/{}/contents/{}",
                        self.knowledge_base, self.content
                    ),
                    None,
                )
                .await;
            assert_eq!(
                read.status, 200,
                "case \"poll for ingestion\": expected HTTP 200, got {} with {}",
                read.status, read.body
            );
            if read.string("/content/status") == "ACTIVE" {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case \"poll for ingestion\": expected the stored document to become ACTIVE, \
                 got {}",
                read.body
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// Submit `text` to a session and read the answer back through `GetNextMessage`, asserting
/// both calls succeeded. The answer reply is what the assertions read.
async fn answer_of(emulator: &Emulator, assistant: &str, session: &str, text: &str) -> Reply {
    let submitted = emulator
        .send_message(
            assistant,
            session,
            json!({ "type": "TEXT", "message": message_of("TEXT", text) }),
        )
        .await;
    assert_eq!(
        submitted.status, 200,
        "case \"submit {text:?}\": expected HTTP 200, got {} with {}",
        submitted.status, submitted.body
    );
    let answer = emulator
        .next_message(assistant, session, &submitted.string("/nextMessageToken"))
        .await;
    assert_eq!(
        answer.status, 200,
        "case \"answer of {text:?}\": expected HTTP 200, got {} with {}",
        answer.status, answer.body
    );
    answer
}

/// Whether `value` has the form the model's `Uuid` shape declares
/// (`smithy_query(query="shape",shape="Uuid")`: five lowercase-hex groups of 8, 4, 4, 4 and
/// 12 digits).
fn is_uuid(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&groups)
            .all(|(length, group)| {
                group.len() == *length
                    && group.chars().all(|character| {
                        character.is_ascii_digit() || ('a'..='f').contains(&character)
                    })
            })
}

/// RULE: a submit RECORDS a turn on the session — the message as it was submitted and the
/// answer the assistant gave it — and the token it hands back reads that answer back, for
/// every `MessageType` the model declares.
#[tokio::test]
async fn a_submitted_message_and_its_answer_are_recorded_on_the_session() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator, "recorded").await;

    // The rows span what the rule generalises over: the `MessageType` the message is
    // submitted as, and so the `MessageData` union member its data travels in.
    for message_type in MESSAGE_TYPES {
        let session = emulator
            .session(&fixture.assistant, &format!("session-for-{message_type}"))
            .await;
        let text = format!("what does the runbook say about escalation, as {message_type}?");
        let submitted = emulator
            .send_message(
                &fixture.assistant,
                &session,
                json!({
                    "type": message_type,
                    "message": message_of(message_type, &text),
                    "configuration": { "generateFillerMessage": true },
                }),
            )
            .await;
        assert_eq!(
            submitted.status, 200,
            "case {message_type:?}: expected HTTP 200, got {} with {}",
            submitted.status, submitted.body
        );
        let request_message_id = submitted.string("/requestMessageId");
        assert!(
            is_uuid(&request_message_id),
            "case {message_type:?}: expected a Uuid requestMessageId, got \
             {request_message_id:?}"
        );
        // The configuration the submit carried is the configuration it is answered with.
        assert_eq!(
            submitted.body.pointer("/configuration"),
            Some(&json!({ "generateFillerMessage": true })),
            "case {message_type:?}: expected the submitted configuration back, got {}",
            submitted.body
        );
        let token = submitted.string("/nextMessageToken");
        assert!(
            !token.is_empty(),
            "case {message_type:?}: expected a nextMessageToken, got {}",
            submitted.body
        );

        // The answer that token reads back is the turn's, paired with the message it answers.
        let answer = emulator
            .next_message(&fixture.assistant, &session, &token)
            .await;
        assert_eq!(
            answer.status, 200,
            "case {message_type:?}: expected HTTP 200 from GetNextMessage, got {} with {}",
            answer.status, answer.body
        );
        assert_eq!(
            (
                answer.string("/requestMessageId"),
                answer.string("/type"),
                answer.string("/response/participant"),
                answer.string("/conversationState/status"),
                answer.string("/conversationState/reason"),
            ),
            (
                request_message_id.clone(),
                "TEXT".to_string(),
                PARTICIPANT_BOT.to_string(),
                STATUS_READY.to_string(),
                REASON_SUCCESS.to_string(),
            ),
            "case {message_type:?}: expected the answer of the submitted message, got {}",
            answer.body
        );
        let answer_message_id = answer.string("/response/messageId");
        assert!(
            is_uuid(&answer_message_id) && answer_message_id != request_message_id,
            "case {message_type:?}: expected the answer to be its own Uuid message, got \
             {answer_message_id:?} against {request_message_id:?}"
        );
        assert!(
            !answer.string("/response/value/text/value").is_empty(),
            "case {message_type:?}: expected the answer to carry text, got {}",
            answer.body
        );

        // And the conversation holds both messages, the submitted one first, with the data
        // the submit carried.
        let listed = emulator
            .list_messages(&fixture.assistant, &session, &[])
            .await;
        let messages = listed.array("/messages");
        assert_eq!(
            messages.len(),
            2,
            "case {message_type:?}: expected the submitted message and its answer, got {}",
            listed.body
        );
        let submitted_data = message_of(message_type, &text)["value"].clone();
        assert_eq!(
            (
                messages[0]["messageId"].as_str().unwrap_or_default().to_string(),
                messages[0]["participant"].as_str().unwrap_or_default().to_string(),
                messages[0]["value"].clone(),
            ),
            (
                request_message_id.clone(),
                PARTICIPANT_CUSTOMER.to_string(),
                submitted_data,
            ),
            "case {message_type:?}: expected the message as submitted, got {}",
            messages[0]
        );
        assert_eq!(
            (
                messages[1]["messageId"].as_str().unwrap_or_default(),
                messages[1]["participant"].as_str().unwrap_or_default(),
            ),
            (answer_message_id.as_str(), PARTICIPANT_BOT),
            "case {message_type:?}: expected the answer after the message it answers, got {}",
            messages[1]
        );
        for (index, message) in messages.iter().enumerate() {
            assert!(
                message["timestamp"].is_number(),
                "case {message_type:?}: expected message {index} to report a timestamp, got \
                 {message}"
            );
        }
    }
}

/// RULE: the answer is the document of the knowledge bases the session can read that best
/// matches the text the message carries, citing that document — and a message no stored
/// document carries a term of is answered without a citation.
#[tokio::test]
async fn the_answer_is_the_matching_document_of_the_sessions_knowledge_bases() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator, "cited").await;

    // (case, the question, whether a stored document answers it)
    let rows: [(&str, &str, bool); 4] = [
        ("a question the document answers", MATCHING_QUESTION, true),
        (
            "a question answered by the document's title alone",
            "what runbook is there?",
            true,
        ),
        ("a question no document carries a term of", UNMATCHED_QUESTION, false),
        ("a question with no words at all", "!!! ???", false),
    ];

    for (case, question, cited) in rows {
        let session = emulator
            .session(&fixture.assistant, &format!("session-{case}"))
            .await;
        let answer = answer_of(&emulator, &fixture.assistant, &session, question).await;
        let text = answer.string("/response/value/text/value");
        let citations = answer.array("/response/value/text/citations");
        assert_eq!(
            !citations.is_empty(),
            cited,
            "case {case:?}: expected a citation: {cited}, got {}",
            answer.body
        );
        assert!(
            !text.is_empty(),
            "case {case:?}: expected the answer to carry text, got {}",
            answer.body
        );
        if !cited {
            continue;
        }
        // The answer is a window of the document's own stored text, and the citation names
        // the document it came from and the span of the answer it fills.
        assert!(
            DOCUMENT_ASSET.contains(text.as_str()) || DOCUMENT_TITLE.contains(text.as_str()),
            "case {case:?}: expected a window of the stored document, got {text:?}"
        );
        let citation = &citations[0];
        assert_eq!(
            (
                citation["contentId"].as_str().unwrap_or_default(),
                citation["knowledgeBaseId"].as_str().unwrap_or_default(),
                citation["title"].as_str().unwrap_or_default(),
                citation["referenceType"].as_str().unwrap_or_default(),
                citation["citationSpan"]["beginOffsetInclusive"].as_i64(),
                citation["citationSpan"]["endOffsetExclusive"].as_i64(),
            ),
            (
                fixture.content.as_str(),
                fixture.knowledge_base.as_str(),
                DOCUMENT_TITLE,
                REFERENCE_TYPE_KNOWLEDGE_BASE,
                Some(0),
                Some(text.chars().count() as i64),
            ),
            "case {case:?}: expected the citation of the stored document, got {citation}"
        );
    }
}

/// RULE: the reads are reporting operations — a repeated `GetNextMessage` and a repeated
/// `ListMessages` answer alike, and neither consumes the conversation.
#[tokio::test]
async fn reading_the_conversation_changes_nothing_a_later_caller_sees() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator, "reread").await;

    let submitted = emulator
        .send_message(
            &fixture.assistant,
            &fixture.session,
            json!({ "type": "TEXT", "message": message_of("TEXT", MATCHING_QUESTION) }),
        )
        .await;
    assert_eq!(
        submitted.status, 200,
        "case \"submit\": expected HTTP 200, got {} with {}",
        submitted.status, submitted.body
    );
    let token = submitted.string("/nextMessageToken");

    let first = emulator
        .next_message(&fixture.assistant, &fixture.session, &token)
        .await;
    let again = emulator
        .next_message(&fixture.assistant, &fixture.session, &token)
        .await;
    assert_eq!(
        (first.status, &first.body),
        (again.status, &again.body),
        "case \"GetNextMessage twice\": expected the same answer, got {} then {}",
        first.body,
        again.body
    );

    let listed = emulator
        .list_messages(&fixture.assistant, &fixture.session, &[])
        .await;
    let relisted = emulator
        .list_messages(&fixture.assistant, &fixture.session, &[])
        .await;
    assert_eq!(
        (listed.status, &listed.body),
        (relisted.status, &relisted.body),
        "case \"ListMessages twice\": expected the same page, got {} then {}",
        listed.body,
        relisted.body
    );
}

/// RULE: `ListMessages` pages the conversation in the order it happened, so the pages of any
/// page size cover every message exactly once, and `filter=TEXT_ONLY` keeps only the messages
/// whose data is text.
#[tokio::test]
async fn the_pages_of_a_listing_cover_the_conversation_without_repeats() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator, "paged").await;

    // Three turns of mixed data, so the conversation holds six messages of which four are
    // text: the two answers and the two text submits.
    let mut submitted: Vec<String> = Vec::new();
    for (index, message_type) in ["TEXT", "DATA", "TEXT"].into_iter().enumerate() {
        let reply = emulator
            .send_message(
                &fixture.assistant,
                &fixture.session,
                json!({
                    "type": message_type,
                    "message": message_of(message_type, &format!("question {index} about escalation")),
                }),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"submit {index}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        submitted.push(reply.string("/requestMessageId"));
    }

    let whole = emulator
        .list_messages(&fixture.assistant, &fixture.session, &[])
        .await;
    let all: Vec<String> = whole
        .array("/messages")
        .iter()
        .map(|message| message["messageId"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        all.len(),
        6,
        "case \"the whole conversation\": expected six messages, got {}",
        whole.body
    );
    // Every submitted message is listed, each ahead of the answer it got.
    for (turn, request_message_id) in submitted.iter().enumerate() {
        assert_eq!(
            all.get(turn * 2),
            Some(request_message_id),
            "case \"turn {turn}\": expected the submitted message at position {}, got {all:?}",
            turn * 2
        );
    }

    // The rows span the page sizes: smaller than, equal to and larger than the conversation,
    // under each filter the model declares.
    for filter in [FILTER_ALL, FILTER_TEXT_ONLY] {
        let expected: Vec<String> = if filter == FILTER_ALL {
            all.clone()
        } else {
            whole
                .array("/messages")
                .iter()
                .filter(|message| message["value"].get("text").is_some())
                .map(|message| message["messageId"].as_str().unwrap_or_default().to_string())
                .collect()
        };
        if filter == FILTER_TEXT_ONLY {
            assert_eq!(
                expected.len(),
                5,
                "case {filter:?}: expected the text messages of the conversation, got {expected:?}"
            );
        }
        for page_size in [1usize, 2, 5, 6, 7] {
            let case = format!("filter {filter} in pages of {page_size}");
            let mut walked: Vec<String> = Vec::new();
            let mut next_token: Option<String> = None;
            for _ in 0..=expected.len() {
                let mut query: Vec<(&str, String)> = vec![
                    ("filter", filter.to_string()),
                    ("maxResults", page_size.to_string()),
                ];
                if let Some(token) = &next_token {
                    query.push(("nextToken", token.clone()));
                }
                let page = emulator
                    .list_messages(&fixture.assistant, &fixture.session, &query)
                    .await;
                assert_eq!(
                    page.status, 200,
                    "case {case:?}: expected HTTP 200, got {} with {}",
                    page.status, page.body
                );
                let listed = page.array("/messages");
                assert!(
                    listed.len() <= page_size,
                    "case {case:?}: expected at most {page_size} messages, got {}",
                    page.body
                );
                walked.extend(
                    listed
                        .iter()
                        .map(|message| message["messageId"].as_str().unwrap_or_default().to_string()),
                );
                next_token = page
                    .body
                    .pointer("/nextToken")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if next_token.is_none() {
                    break;
                }
            }
            assert_eq!(
                next_token, None,
                "case {case:?}: expected the walk to end, got a further token {next_token:?}"
            );
            assert_eq!(
                walked, expected,
                "case {case:?}: expected every message exactly once, got {walked:?}"
            );
        }
    }
}

/// One listing row: the case, the session it is listed under, and the query members it
/// carries.
type ListingRow<'a> = (&'static str, &'a str, Vec<(&'static str, String)>);

/// One refusal row: the case, the assistant and session labels the submit is addressed to,
/// and the status, error code and message it is refused with.
type RefusalRow<'a> = (
    &'static str,
    &'a str,
    &'a str,
    (u16, &'static str, String),
);

/// RULE: a token is only ever one the call that issued it handed back — a `nextToken` of
/// another listing, and a `nextMessageToken` of another session, name nothing in this
/// conversation and are refused rather than read as some position in it.
#[tokio::test]
async fn a_token_this_conversation_did_not_issue_is_refused() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator, "tokens").await;
    let other_session = emulator.session(&fixture.assistant, "other-session").await;

    // Two turns per session, so each listing really hands a continuation token out.
    // (the session that issued it, the token, the message the token addresses)
    let mut tokens: Vec<(String, String, String)> = Vec::new();
    for session in [&fixture.session, &other_session] {
        for index in 0..2 {
            let reply = emulator
                .send_message(
                    &fixture.assistant,
                    session,
                    json!({
                        "type": "TEXT",
                        "message": message_of("TEXT", &format!("escalation question {index}")),
                    }),
                )
                .await;
            assert_eq!(
                reply.status, 200,
                "case \"submit {index}\": expected HTTP 200, got {} with {}",
                reply.status, reply.body
            );
            tokens.push((
                session.clone(),
                reply.string("/nextMessageToken"),
                reply.string("/requestMessageId"),
            ));
        }
    }
    let own_token = tokens[0].1.clone();
    let other_token = tokens[2].1.clone();
    let other_message = tokens[2].2.clone();

    // A `nextMessageToken` answers under the session that issued it, and nowhere else.
    let own = emulator
        .next_message(&fixture.assistant, &fixture.session, &own_token)
        .await;
    assert_eq!(
        own.status, 200,
        "case \"the session's own token\": expected HTTP 200, got {} with {}",
        own.status, own.body
    );
    // (case, the call, the refusal expected of it)
    let foreign = emulator
        .next_message(&fixture.assistant, &fixture.session, &other_token)
        .await;
    assert_eq!(
        foreign.refusal(),
        (
            404,
            NOT_FOUND.to_string(),
            message_message_not_found(&other_message, &fixture.session),
        ),
        "case \"another session's nextMessageToken\": expected HTTP 404 {NOT_FOUND:?} naming \
         message {other_message:?} under session {:?}, got {}",
        fixture.session,
        foreign.body
    );
    assert_eq!(
        foreign.string("/resourceName"),
        other_token,
        "case \"another session's nextMessageToken\": expected the token to be named, got {}",
        foreign.body
    );
    let unissued = emulator
        .next_message(&fixture.assistant, &fixture.session, "not-a-token-this-service-minted")
        .await;
    assert_eq!(
        unissued.refusal(),
        (
            404,
            NOT_FOUND.to_string(),
            message_message_not_found("not-a-token-this-service-minted", &fixture.session),
        ),
        "case \"a nextMessageToken this service never issued\": expected HTTP 404 \
         {NOT_FOUND:?} naming the token under session {:?}, got {}",
        fixture.session,
        unissued.body
    );

    // A `nextToken` of a listing answers under the listing that issued it, and nowhere else:
    // not under another session, and not under another filter.
    let page = emulator
        .list_messages(
            &fixture.assistant,
            &fixture.session,
            &[("maxResults", "1".to_string())],
        )
        .await;
    let listing_token = page.string("/nextToken");
    assert!(
        !listing_token.is_empty(),
        "case \"a page of one\": expected a continuation token, got {}",
        page.body
    );
    let rows: [ListingRow<'_>; 4] = [
        (
            "the listing's own token",
            fixture.session.as_str(),
            vec![("maxResults", "1".to_string()), ("nextToken", listing_token.clone())],
        ),
        (
            "the same token under another session",
            other_session.as_str(),
            vec![("maxResults", "1".to_string()), ("nextToken", listing_token.clone())],
        ),
        (
            "the same token under another filter",
            fixture.session.as_str(),
            vec![
                ("maxResults", "1".to_string()),
                ("filter", FILTER_TEXT_ONLY.to_string()),
                ("nextToken", listing_token.clone()),
            ],
        ),
        (
            "a token this service never issued",
            fixture.session.as_str(),
            vec![("nextToken", "6e6f742d612d746f6b656e".to_string())],
        ),
    ];
    for (case, session, query) in rows {
        let reply = emulator
            .list_messages(&fixture.assistant, session, &query)
            .await;
        if case == "the listing's own token" {
            assert_eq!(
                reply.status, 200,
                "case {case:?}: expected HTTP 200, got {} with {}",
                reply.status, reply.body
            );
            continue;
        }
        assert_eq!(
            reply.refusal(),
            (400, VALIDATION.to_string(), String::new()),
            "case {case:?}: expected HTTP 400 {VALIDATION:?} with no message, got {}",
            reply.body
        );
    }
}

/// RULE: what a session answers out of is fixed when the session is created — a session
/// created before its assistant was associated with a knowledge base has nothing to answer a
/// message out of, and associating one afterwards does not change that — and a submit
/// addressed to a resource this account does not hold is the modelled not-found of that
/// resource.
#[tokio::test]
async fn a_submit_is_refused_for_what_the_session_cannot_answer_out_of() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator, "refusals").await;

    // A second assistant with no association, and a session created before its association:
    // neither session has a knowledge base to answer out of.
    let bare = emulator.assistant("bare-assistant").await;
    let before = emulator.session(&bare, "session-before-the-association").await;
    let knowledge_base = emulator.knowledge_base("late-knowledge-base").await;
    emulator.association(&bare, &knowledge_base).await;
    let after = emulator.session(&bare, "session-after-the-association").await;

    let text = json!({ "type": "TEXT", "message": message_of("TEXT", MATCHING_QUESTION) });

    // (case, assistant label, session label, the refusal expected of the submit)
    let rows: [RefusalRow<'_>; 5] = [
        (
            "a session created before the assistant was associated with a knowledge base",
            bare.as_str(),
            before.as_str(),
            (404, NOT_FOUND, MESSAGE_NO_ASSOCIATION.to_string()),
        ),
        (
            // A conversation is recorded on a session a CALLER opened, and the service's own
            // session is not one of those: the message plane holds none to record a turn on,
            // so the submit is refused as the session it cannot find — while `GetSession`
            // still reports the control-plane record (`tests/all/service_managed_defaults.rs`).
            "the system-managed session, which the assistant was provisioned with",
            bare.as_str(),
            SYSTEM_SESSION_ID,
            (404, NOT_FOUND, MESSAGE_SESSION_NOT_FOUND.to_string()),
        ),
        (
            "an assistant this account holds none under",
            ABSENT_UUID,
            fixture.session.as_str(),
            (404, NOT_FOUND, MESSAGE_ASSISTANT_NOT_FOUND.to_string()),
        ),
        (
            "a session the named assistant does not hold",
            bare.as_str(),
            fixture.session.as_str(),
            (404, NOT_FOUND, MESSAGE_SESSION_NOT_FOUND.to_string()),
        ),
        (
            "a session this account holds none under",
            fixture.assistant.as_str(),
            ABSENT_UUID,
            (404, NOT_FOUND, MESSAGE_SESSION_NOT_FOUND.to_string()),
        ),
    ];
    for (case, assistant, session, (status, code, message)) in rows {
        let reply = emulator.send_message(assistant, session, text.clone()).await;
        assert_eq!(
            reply.refusal(),
            (status, code.to_string(), message.clone()),
            "case {case:?}: expected HTTP {status} {code:?} {message:?}, got {}",
            reply.body
        );
    }

    // The session created AFTER the association answers, which is what makes the row above a
    // statement about WHEN the session was created rather than about the assistant.
    let answered = emulator.send_message(&bare, &after, text.clone()).await;
    assert_eq!(
        answered.status, 200,
        "case \"a session created after the association\": expected HTTP 200, got {} with {}",
        answered.status, answered.body
    );

    // The service-managed session is refused by the SUBMIT above, not gone: its
    // control-plane record still reads back, which is what makes that row a statement about
    // the conversation plane rather than about the session's existence.
    let system_session = emulator
        .send("GET", &format!("/assistants/{bare}/sessions/{SYSTEM_SESSION_ID}"), None)
        .await;
    assert_eq!(
        (system_session.status, system_session.string("/session/sessionId")),
        (200, SYSTEM_SESSION_ID.to_string()),
        "case \"the system-managed session reads back\": expected HTTP 200 naming \
         {SYSTEM_SESSION_ID}, got {}",
        system_session.body
    );

    // An AI agent the addressed assistant does not hold names nothing either.
    let unknown_agent = emulator
        .send_message(
            &fixture.assistant,
            &fixture.session,
            json!({
                "type": "TEXT",
                "message": message_of("TEXT", MATCHING_QUESTION),
                "aiAgentId": ABSENT_UUID,
            }),
        )
        .await;
    assert_eq!(
        unknown_agent.refusal(),
        (404, NOT_FOUND.to_string(), MESSAGE_AI_AGENT_NOT_FOUND.to_string()),
        "case \"an aiAgentId the assistant does not hold\": expected HTTP 404 {NOT_FOUND:?}, \
         got {}",
        unknown_agent.body
    );

    // And the reads of a conversation refuse the same resources the submit does.
    for (case, assistant, session) in [
        ("an assistant this account holds none under", ABSENT_UUID, fixture.session.as_str()),
        ("a session the named assistant does not hold", bare.as_str(), fixture.session.as_str()),
    ] {
        let listed = emulator.list_messages(assistant, session, &[]).await;
        assert_eq!(
            (listed.status, listed.string("/__type")),
            (404, NOT_FOUND.to_string()),
            "case {case:?}: expected ListMessages to answer HTTP 404 {NOT_FOUND:?}, got {}",
            listed.body
        );
        let answer = emulator.next_message(assistant, session, "0a0b").await;
        assert_eq!(
            (answer.status, answer.string("/__type")),
            (404, NOT_FOUND.to_string()),
            "case {case:?}: expected GetNextMessage to answer HTTP 404 {NOT_FOUND:?}, got {}",
            answer.body
        );
    }
}

/// RULE: a replayed `clientToken` answers with the turn it already recorded rather than
/// submitting the message twice, while the same token carrying a different message is the
/// modelled idempotency conflict.
#[tokio::test]
async fn a_replayed_client_token_answers_with_the_turn_it_recorded() {
    let emulator = Emulator::new();
    let fixture = Fixture::new(&emulator, "idempotent").await;

    // The rows span what the rule generalises over: the kind of data the submitted message
    // carries, including the MULTI-KEY document payloads whose members no order belongs to —
    // a replay of one of those is the same request, so it must fingerprint as the same
    // request however the map holding it happens to be iterated.
    let payloads: [(&str, Value, Value); 4] = [
        (
            "a TEXT message",
            message_of("TEXT", MATCHING_QUESTION),
            message_of("TEXT", "a different question about escalation"),
        ),
        (
            "a DATA message of several keys",
            json!({ "value": { "data": {
                "question": MATCHING_QUESTION,
                "queue": "support",
                "turn": 3,
                "escalated": false,
                "attachments": ["one", "two"],
                "contact": { "channel": "CHAT", "locale": "en_US" },
            } } }),
            json!({ "value": { "data": {
                "question": MATCHING_QUESTION,
                "queue": "support",
                "turn": 4,
                "escalated": false,
                "attachments": ["one", "two"],
                "contact": { "channel": "CHAT", "locale": "en_US" },
            } } }),
        ),
        (
            "a TOOL_USE_RESULT message of several keys",
            json!({ "value": { "toolUseResult": {
                "toolUseId": "tool-use-7",
                "toolName": "lookup",
                "toolResult": {
                    "question": MATCHING_QUESTION,
                    "queue": "support",
                    "hits": 2,
                    "found": true,
                    "ids": ["a", "b"],
                    "detail": { "source": "runbook", "section": "escalation" },
                },
            } } }),
            json!({ "value": { "toolUseResult": {
                "toolUseId": "tool-use-7",
                "toolName": "lookup",
                "toolResult": {
                    "question": MATCHING_QUESTION,
                    "queue": "support",
                    "hits": 3,
                    "found": true,
                    "ids": ["a", "b"],
                    "detail": { "source": "runbook", "section": "escalation" },
                },
            } } }),
        ),
        (
            "a DATA message whose keys are the same in another order",
            json!({ "value": { "data": {
                "alpha": "one",
                "beta": "two",
                "gamma": "three",
                "delta": "four",
                "epsilon": "five",
                "zeta": "six",
            } } }),
            json!({ "value": { "data": {
                "alpha": "one",
                "beta": "two",
                "gamma": "three",
                "delta": "four",
                "epsilon": "five",
                "zeta": "SIX",
            } } }),
        ),
    ];

    for (case, message, different) in payloads {
        let message_type = if message["value"].get("text").is_some() {
            "TEXT"
        } else if message["value"].get("toolUseResult").is_some() {
            "TOOL_USE_RESULT"
        } else {
            "DATA"
        };
        let session = emulator
            .session(&fixture.assistant, &format!("session-for-{case}"))
            .await;
        let token = format!("a-token-of-{case}");
        let submit = json!({
            "type": message_type,
            "message": message,
            "clientToken": token,
        });
        let first = emulator
            .send_message(&fixture.assistant, &session, submit.clone())
            .await;
        assert_eq!(
            first.status, 200,
            "case {case:?}: expected HTTP 200 for the first submit, got {} with {}",
            first.status, first.body
        );
        // Replayed several times, because what the old rendering depended on was the
        // iteration order one map instance chose: a second deserialization of the same bytes
        // is a second instance.
        for attempt in 1..=4 {
            let replayed = emulator
                .send_message(&fixture.assistant, &session, submit.clone())
                .await;
            assert_eq!(
                (replayed.status, &replayed.body),
                (first.status, &first.body),
                "case {case:?} attempt {attempt}: expected the recorded turn, got {} against \
                 {}",
                replayed.body,
                first.body
            );
        }
        let listed = emulator
            .list_messages(&fixture.assistant, &session, &[])
            .await;
        assert_eq!(
            listed.array("/messages").len(),
            2,
            "case {case:?}: expected one recorded turn, got {}",
            listed.body
        );

        // The same token carrying a DIFFERENT message is the modelled conflict.
        let conflicting = emulator
            .send_message(
                &fixture.assistant,
                &session,
                json!({
                    "type": message_type,
                    "message": different,
                    "clientToken": token,
                }),
            )
            .await;
        assert_eq!(
            (conflicting.status, conflicting.string("/__type")),
            (409, CONFLICT.to_string()),
            "case {case:?}: expected HTTP 409 {CONFLICT:?} for a different message under the \
             same token, got {}",
            conflicting.body
        );
    }
}

/// RULE: a `DATA` message is the payload of an ORCHESTRATED turn, so a submit of that type is
/// served only where the AI agent that processes it is of type `ORCHESTRATION` — the one the
/// request names, or the one the session binds for the type — and is otherwise refused 400
/// `ValidationException` with the sentence that names the type it needs. Every other
/// `MessageType` is served whatever agent the session binds.
#[tokio::test]
async fn a_data_message_is_served_only_for_an_orchestrating_agent() {
    let emulator = Emulator::new();
    // The fixture's assistant binds an orchestrating agent; this one binds none, so its
    // sessions carry no binding for the type.
    let orchestrated = Fixture::new(&emulator, "orchestrated").await;
    let plain_assistant = emulator.assistant("unorchestrated-assistant").await;
    emulator
        .association(&plain_assistant, &orchestrated.knowledge_base)
        .await;
    let plain_session = emulator
        .session(&plain_assistant, "unorchestrated-session")
        .await;
    let search_agent = emulator
        .ai_agent(&plain_assistant, AI_AGENT_TYPE_MANUAL_SEARCH, "searcher")
        .await;
    let orchestrator = emulator
        .ai_agent(&plain_assistant, AI_AGENT_TYPE_ORCHESTRATION, "orchestrator")
        .await;

    // The rows differ along what the rule generalises over: the `MessageType` submitted, how
    // the agent that would process it is chosen (the session's binding, or an `aiAgentId` the
    // submit names), and that agent's own type.
    let rows: Vec<(&str, &str, &str, Option<&str>, bool)> = vec![
        (
            "a DATA message to a session binding an orchestrating agent",
            orchestrated.session.as_str(),
            "DATA",
            None,
            true,
        ),
        (
            "a DATA message to a session binding none",
            plain_session.as_str(),
            "DATA",
            None,
            false,
        ),
        (
            "a DATA message naming an orchestrating agent, to a session binding none",
            plain_session.as_str(),
            "DATA",
            Some(orchestrator.as_str()),
            true,
        ),
        (
            "a DATA message naming an agent of another type",
            plain_session.as_str(),
            "DATA",
            Some(search_agent.as_str()),
            false,
        ),
        (
            "a TEXT message to a session binding no orchestrating agent",
            plain_session.as_str(),
            "TEXT",
            None,
            true,
        ),
        (
            "a TOOL_USE_RESULT message to a session binding no orchestrating agent",
            plain_session.as_str(),
            "TOOL_USE_RESULT",
            None,
            true,
        ),
        (
            "a TEXT message naming an agent of another type",
            plain_session.as_str(),
            "TEXT",
            Some(search_agent.as_str()),
            true,
        ),
    ];

    for (case, session, message_type, ai_agent_id, served) in rows {
        let assistant = if session == orchestrated.session.as_str() {
            orchestrated.assistant.as_str()
        } else {
            plain_assistant.as_str()
        };
        let mut body = json!({
            "type": message_type,
            "message": message_of(message_type, MATCHING_QUESTION),
        });
        if let Some(ai_agent_id) = ai_agent_id {
            body["aiAgentId"] = json!(ai_agent_id);
        }
        let reply = emulator.send_message(assistant, session, body).await;
        if served {
            assert_eq!(
                reply.status, 200,
                "case {case:?}: expected HTTP 200, got {} with {}",
                reply.status, reply.body
            );
            continue;
        }
        assert_eq!(
            reply.refusal(),
            (
                400,
                VALIDATION.to_string(),
                MESSAGE_DATA_NEEDS_ORCHESTRATION.to_string()
            ),
            "case {case:?}: expected HTTP 400 {VALIDATION:?} \
             {MESSAGE_DATA_NEEDS_ORCHESTRATION:?}, got {}",
            reply.body
        );
    }
}
