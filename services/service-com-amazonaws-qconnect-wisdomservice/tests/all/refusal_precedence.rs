// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ORDER and the TEXT of two refusals of the Amazon Q in Connect
//! endpoint, driven over HTTP through the same router the production emulator mounts.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one request:
//!
//! * a request-level precondition on a submitted MESSAGE is decided out of the resources the
//!   route addresses and is answered ahead of, and independently of, the resolution of the
//!   data a session answers out of: a `DATA` submit is the payload of an orchestrated turn, so
//!   one whose processing AI agent — the one the submit names through `aiAgentId`, or the one
//!   the session binds for the type — is not of type `ORCHESTRATION` is the modelled
//!   `ValidationException` (HTTP 400) whatever the session's `KNOWLEDGE_BASE` associations are,
//!   while a submit that SATISFIES the precondition is then subject to that association rule
//!   like any other;
//! * a call naming an `uploadId` that is not a live upload pointer of the knowledge base the
//!   route addresses is the modelled `ValidationException` (HTTP 400) worded with this
//!   endpoint's one fixed sentence for the class, which carries nothing of the request:
//!   whatever the supplied pointer's form or size, the sentence is the same and the value is
//!   not interpolated into it.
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

/// The `MessageType` values the model declares
/// (`smithy_query(query="shape",shape="MessageType")`), which is the set a submit's `type`
/// ranges over; `DATA` is the one the precondition under test is about.
const MESSAGE_TYPE_TEXT: &str = "TEXT";
const MESSAGE_TYPE_TOOL_USE_RESULT: &str = "TOOL_USE_RESULT";
const MESSAGE_TYPE_DATA: &str = "DATA";

/// The `AIAgentType` a `DATA` submit is processed by, and one that is NOT it
/// (`smithy_query(query="shape",shape="AIAgentType")`, whose values are MANUAL_SEARCH,
/// ANSWER_RECOMMENDATION, SELF_SERVICE, EMAIL_RESPONSE, EMAIL_OVERVIEW,
/// EMAIL_GENERATIVE_ANSWER, ORCHESTRATION, NOTE_TAKING and CASE_SUMMARIZATION).
const AI_AGENT_TYPE_ORCHESTRATION: &str = "ORCHESTRATION";
const AI_AGENT_TYPE_MANUAL_SEARCH: &str = "MANUAL_SEARCH";

/// The `AssociationType` a session's data comes from
/// (`smithy_query(query="shape",shape="AssociationType")`).
const ASSOCIATION_TYPE_KNOWLEDGE_BASE: &str = "KNOWLEDGE_BASE";

/// The error codes this suite's refusals carry, and the fixed sentences they are worded with —
/// written out here rather than imported from the implementation, so the assertions pin the
/// answer a client reads.
const VALIDATION: &str = "ValidationException";
const NOT_FOUND: &str = "ResourceNotFoundException";
const MESSAGE_DATA_NEEDS_ORCHESTRATION: &str =
    "Cannot send DATA message: this message type is only supported for AI Agents with type \
     ORCHESTRATION.";
const MESSAGE_NO_ASSOCIATION: &str = "Could not find Active Association of type KNOWLEDGE_BASE";
const MESSAGE_INVALID_UPLOAD_ID: &str = "Invalid uploadId";

/// The published bounds of `UploadId`, the target of every `uploadId` member
/// (`smithy_query(query="operation",operation="CreateContent")`: `@length {min:1,max:1200}`),
/// which the pointer table below spans.
const UPLOAD_ID_MIN_LENGTH: usize = 1;
const UPLOAD_ID_MAX_LENGTH: usize = 1200;

/// A UUID no create of this suite ever mints.
const ABSENT_UUID: &str = "ffffffff-ffff-ffff-ffff-ffffffffffff";

/// One media type `StartContentUpload`'s modelled `ContentType` pattern admits
/// (`smithy_query(query="operation",operation="StartContentUpload")`).
const UPLOAD_CONTENT_TYPE: &str = "text/plain";

/// One wire answer, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: String,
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

    /// The error code a client branches on: the `x-amzn-errortype` header, falling back to the
    /// body's `__type` for a protocol that carries it only there.
    fn code(&self) -> String {
        if self.error_type.is_empty() {
            self.string("/__type")
        } else {
            self.error_type.clone()
        }
    }

    fn message(&self) -> String {
        self.string("/message")
    }

    /// The whole refusal, as a client reads it.
    fn refusal(&self) -> (u16, String, String) {
        (self.status, self.code(), self.message())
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
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_type,
            body,
        }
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
        created(name, &reply, "/assistant/assistantId")
    }

    /// One `CUSTOM` knowledge base — the one type whose contents this API uploads.
    async fn knowledge_base(&self, name: &str) -> String {
        let reply = self
            .send(
                "POST",
                "/knowledgeBases",
                Some(json!({ "name": name, "knowledgeBaseType": "CUSTOM" })),
            )
            .await;
        created(name, &reply, "/knowledgeBase/knowledgeBaseId")
    }

    /// One `KNOWLEDGE_BASE` association between an assistant and a knowledge base.
    async fn association(&self, assistant_id: &str, knowledge_base_id: &str) {
        let reply = self
            .send(
                "POST",
                &format!("/assistants/{assistant_id}/associations"),
                Some(json!({
                    "associationType": ASSOCIATION_TYPE_KNOWLEDGE_BASE,
                    "association": { "knowledgeBaseId": knowledge_base_id },
                })),
            )
            .await;
        created(
            "association",
            &reply,
            "/assistantAssociation/assistantAssociationId",
        );
    }

    /// One session of `assistant_id`. A session carries its assistant's AI agent bindings and
    /// its associated knowledge bases as they stood when it was created, so every row's
    /// session is opened LAST.
    async fn session(&self, assistant_id: &str, name: &str) -> String {
        let reply = self
            .send(
                "POST",
                &format!("/assistants/{assistant_id}/sessions"),
                Some(json!({ "name": name })),
            )
            .await;
        created(name, &reply, "/session/sessionId")
    }

    /// One AI agent of `agent_type` under `assistant_id`, answering with its minted id.
    async fn ai_agent(&self, assistant_id: &str, agent_type: &str, name: &str) -> String {
        let reply = self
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
        created(name, &reply, "/aiAgent/aiAgentId")
    }

    /// Bind `ai_agent_id` to `agent_type` on `assistant_id` (`UpdateAssistantAIAgent`), which
    /// is what the sessions opened afterwards carry for the type.
    async fn bind_ai_agent(&self, assistant_id: &str, agent_type: &str, ai_agent_id: &str) {
        let reply = self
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
            reply.status, 200,
            "case \"bind {agent_type} to {ai_agent_id}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
    }

    /// `SendMessage` of one message to one session.
    async fn send_message(&self, assistant_id: &str, session_id: &str, body: Value) -> Reply {
        self.send(
            "POST",
            &format!("/assistants/{assistant_id}/sessions/{session_id}/message"),
            Some(body),
        )
        .await
    }

    /// One live upload pointer of `knowledge_base_id`, as `StartContentUpload` minted it.
    async fn upload(&self, knowledge_base_id: &str) -> String {
        let reply = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/upload"),
                Some(json!({ "contentType": UPLOAD_CONTENT_TYPE })),
            )
            .await;
        created("upload", &reply, "/uploadId")
    }

    /// `CreateContent` of one content under `knowledge_base_id`.
    async fn create_content(&self, knowledge_base_id: &str, name: &str, upload_id: &str) -> Reply {
        self.send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base_id}/contents"),
            Some(json!({ "name": name, "uploadId": upload_id })),
        )
        .await
    }

    /// `UpdateContent` of one content of `knowledge_base_id`.
    async fn update_content(
        &self,
        knowledge_base_id: &str,
        content_id: &str,
        upload_id: &str,
    ) -> Reply {
        self.send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base_id}/contents/{content_id}"),
            Some(json!({ "uploadId": upload_id })),
        )
        .await
    }

}

/// The id a successful setup call answered with, asserting the call succeeded.
fn created(case: &str, reply: &Reply, pointer: &str) -> String {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected HTTP 200 from the setup call, got {} with {}",
        reply.status, reply.body
    );
    let id = reply.string(pointer);
    assert!(
        !id.is_empty(),
        "case {case:?}: expected an id at {pointer}, got {}",
        reply.body
    );
    id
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

/// The `message` member of a submit of one `MessageType`: the `MessageData` union member that
/// type's data travels in (`smithy_query(query="shape",shape="MessageData")`, whose `data`
/// member is "the payload for a message of type DATA").
fn message_of(message_type: &str) -> Value {
    match message_type {
        MESSAGE_TYPE_TEXT => json!({ "value": { "text": { "value": "when is an escalation raised?" } } }),
        MESSAGE_TYPE_TOOL_USE_RESULT => json!({
            "value": {
                "toolUseResult": {
                    "toolUseId": "tool-use-1",
                    "toolName": "lookup",
                    "toolResult": { "question": "when is an escalation raised?" },
                }
            }
        }),
        _ => json!({ "value": { "data": { "question": "when is an escalation raised?" } } }),
    }
}

/// One assistant and one session of it, set up with the two things the rules below
/// generalise over: whether the assistant binds an agent of the orchestrating type, and
/// whether it is associated with a knowledge base, both decided BEFORE the session is opened.
struct Submitter {
    assistant: String,
    session: String,
    /// One agent of the orchestrating type under this assistant that is NOT bound to it, so a
    /// submit can name it through `aiAgentId`.
    unbound_orchestrator: String,
    /// One agent of another type under this assistant, likewise nameable.
    other_agent: String,
}

impl Submitter {
    async fn new(
        emulator: &Emulator,
        name: &str,
        orchestrated: bool,
        associated: bool,
    ) -> Self {
        let assistant = emulator.assistant(&format!("{name}-assistant")).await;
        let unbound_orchestrator = emulator
            .ai_agent(
                &assistant,
                AI_AGENT_TYPE_ORCHESTRATION,
                &format!("{name}-unbound-orchestrator"),
            )
            .await;
        let other_agent = emulator
            .ai_agent(
                &assistant,
                AI_AGENT_TYPE_MANUAL_SEARCH,
                &format!("{name}-searcher"),
            )
            .await;
        if orchestrated {
            let bound = emulator
                .ai_agent(
                    &assistant,
                    AI_AGENT_TYPE_ORCHESTRATION,
                    &format!("{name}-bound-orchestrator"),
                )
                .await;
            emulator
                .bind_ai_agent(&assistant, AI_AGENT_TYPE_ORCHESTRATION, &bound)
                .await;
        }
        if associated {
            let knowledge_base = emulator.knowledge_base(&format!("{name}-knowledge-base")).await;
            emulator.association(&assistant, &knowledge_base).await;
        }
        // Opened last: what a session binds and what it can read are fixed when it is created.
        let session = emulator.session(&assistant, &format!("{name}-session")).await;
        Self {
            assistant,
            session,
            unbound_orchestrator,
            other_agent,
        }
    }
}

/// RULE: the message-type precondition is a request-level one, decided out of the resources
/// the route addresses and answered AHEAD OF and INDEPENDENTLY OF the resolution of the data
/// the session answers out of. A `DATA` submit whose processing AI agent is not of type
/// `ORCHESTRATION` is therefore the modelled `ValidationException` (HTTP 400) with this
/// endpoint's fixed sentence for the class, whatever the session's `KNOWLEDGE_BASE`
/// associations are — and a submit that satisfies the precondition is then subject to that
/// association rule exactly as every other submit is.
#[tokio::test]
async fn the_data_message_precondition_is_answered_before_the_association_is_resolved() {
    let emulator = Emulator::new();
    // The four setups the rows draw on: both ways of deciding whether the agent that would
    // process the turn is an orchestrating one, crossed with both ways the session's data can
    // stand.
    let ready = Submitter::new(&emulator, "ready", true, true).await;
    let orchestrated_only = Submitter::new(&emulator, "orchestrated-only", true, false).await;
    let associated_only = Submitter::new(&emulator, "associated-only", false, true).await;
    let bare = Submitter::new(&emulator, "bare", false, false).await;

    // Each row: the case, the submitter, the `MessageType`, the `aiAgentId` the submit names,
    // and the answer a client must read — `None` where the submit is served.
    type Row<'a> = (
        &'a str,
        &'a Submitter,
        &'a str,
        Option<&'a str>,
        Option<(u16, &'a str, &'a str)>,
    );
    let rows: Vec<Row<'_>> = vec![
        (
            "a DATA submit to a session that binds no orchestrating agent and can read nothing",
            &bare,
            MESSAGE_TYPE_DATA,
            None,
            Some((400, VALIDATION, MESSAGE_DATA_NEEDS_ORCHESTRATION)),
        ),
        (
            "a DATA submit to a session that binds no orchestrating agent but can read a \
             knowledge base",
            &associated_only,
            MESSAGE_TYPE_DATA,
            None,
            Some((400, VALIDATION, MESSAGE_DATA_NEEDS_ORCHESTRATION)),
        ),
        (
            "a DATA submit naming an agent of another type, to a session that can read nothing",
            &bare,
            MESSAGE_TYPE_DATA,
            Some(bare.other_agent.as_str()),
            Some((400, VALIDATION, MESSAGE_DATA_NEEDS_ORCHESTRATION)),
        ),
        (
            "a DATA submit naming an orchestrating agent, to a session that can read nothing",
            &bare,
            MESSAGE_TYPE_DATA,
            Some(bare.unbound_orchestrator.as_str()),
            Some((404, NOT_FOUND, MESSAGE_NO_ASSOCIATION)),
        ),
        (
            "a DATA submit to a session that binds an orchestrating agent but can read nothing",
            &orchestrated_only,
            MESSAGE_TYPE_DATA,
            None,
            Some((404, NOT_FOUND, MESSAGE_NO_ASSOCIATION)),
        ),
        (
            "a TEXT submit to a session that can read nothing",
            &bare,
            MESSAGE_TYPE_TEXT,
            None,
            Some((404, NOT_FOUND, MESSAGE_NO_ASSOCIATION)),
        ),
        (
            "a TOOL_USE_RESULT submit to a session that can read nothing",
            &bare,
            MESSAGE_TYPE_TOOL_USE_RESULT,
            None,
            Some((404, NOT_FOUND, MESSAGE_NO_ASSOCIATION)),
        ),
        (
            "a TEXT submit naming an agent of another type, to a session that can read a \
             knowledge base",
            &associated_only,
            MESSAGE_TYPE_TEXT,
            Some(associated_only.other_agent.as_str()),
            None,
        ),
        (
            "a DATA submit to a session that binds an orchestrating agent and can read a \
             knowledge base",
            &ready,
            MESSAGE_TYPE_DATA,
            None,
            None,
        ),
        (
            "a DATA submit naming an orchestrating agent, to a session that can read a \
             knowledge base",
            &associated_only,
            MESSAGE_TYPE_DATA,
            Some(associated_only.unbound_orchestrator.as_str()),
            None,
        ),
    ];

    for (case, submitter, message_type, ai_agent_id, expected) in rows {
        let mut body = json!({
            "type": message_type,
            "message": message_of(message_type),
        });
        if let Some(ai_agent_id) = ai_agent_id {
            body["aiAgentId"] = json!(ai_agent_id);
        }
        let reply = emulator
            .send_message(&submitter.assistant, &submitter.session, body)
            .await;
        match expected {
            None => {
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: expected HTTP 200, got {} with {}",
                    reply.status, reply.body
                );
                assert!(
                    !reply.string("/nextMessageToken").is_empty(),
                    "case {case:?}: expected a nextMessageToken, got {}",
                    reply.body
                );
            }
            Some((status, code, message)) => {
                assert_eq!(
                    reply.refusal(),
                    (status, code.to_string(), message.to_string()),
                    "case {case:?}: expected HTTP {status} {code:?} {message:?}, got {}",
                    reply.body
                );
            }
        }
    }
}

/// RULE: a call naming an `uploadId` that is not a live upload pointer of the knowledge base
/// the route addresses is the modelled `ValidationException` (HTTP 400), worded with this
/// endpoint's ONE fixed sentence for the class — which carries nothing of the request, so the
/// supplied pointer is not interpolated into it whatever its form or its size, and a pointer
/// the endpoint CAN work from is served.
#[tokio::test]
async fn an_upload_pointer_the_endpoint_cannot_work_from_is_refused_with_its_fixed_sentence() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("pointer-knowledge-base").await;
    let elsewhere = emulator.knowledge_base("pointer-other-knowledge-base").await;

    // A live pointer of THIS knowledge base is served, so the refusals below are about the
    // pointer rather than about the plane: the content it creates is what `UpdateContent` is
    // then addressed to.
    let live = emulator.upload(&knowledge_base).await;
    let created = emulator
        .create_content(&knowledge_base, "pointer-content", &live)
        .await;
    assert_eq!(
        created.status, 200,
        "case \"a live pointer of this knowledge base\": expected HTTP 200, got {} with {}",
        created.status, created.body
    );
    let content = created.string("/content/contentId");

    // A pointer of ANOTHER knowledge base: live, but not one this route may work from.
    let foreign = emulator.upload(&elsewhere).await;

    // Each row: the case and the `uploadId` it names. The rows differ along what the rule
    // generalises over — the pointer's size, at each published bound of `UploadId`, and its
    // form, including a real id of another kind this store does hold.
    let rows: Vec<(&str, String)> = vec![
        (
            "a pointer of the member's minimum length",
            "u".repeat(UPLOAD_ID_MIN_LENGTH),
        ),
        (
            "a pointer of the member's maximum length",
            "u".repeat(UPLOAD_ID_MAX_LENGTH),
        ),
        (
            "a UUID-shaped pointer no upload ever minted",
            ABSENT_UUID.to_string(),
        ),
        (
            "the contentId of a content this knowledge base holds",
            content.clone(),
        ),
        (
            "the knowledgeBaseId of the addressed knowledge base",
            knowledge_base.clone(),
        ),
        ("a live pointer of another knowledge base", foreign),
    ];

    for (index, (case, upload_id)) in rows.into_iter().enumerate() {
        // The same pointer through both content-plane calls that take one, so the sentence is
        // the operation's answer for the class rather than one handler's literal.
        let refusals = [
            (
                "CreateContent",
                emulator
                    .create_content(&knowledge_base, &format!("pointer-row-{index}"), &upload_id)
                    .await,
            ),
            (
                "UpdateContent",
                emulator
                    .update_content(&knowledge_base, &content, &upload_id)
                    .await,
            ),
        ];
        for (operation, refused) in refusals {
            assert_eq!(
                refused.refusal(),
                (
                    400,
                    VALIDATION.to_string(),
                    MESSAGE_INVALID_UPLOAD_ID.to_string()
                ),
                "case {case:?} through {operation}: expected HTTP 400 {VALIDATION:?} \
                 {MESSAGE_INVALID_UPLOAD_ID:?}, got {}",
                refused.body
            );
            assert!(
                upload_id.len() < 8 || !refused.message().contains(&upload_id),
                "case {case:?} through {operation}: expected the sentence to carry nothing of \
                 the request, got {:?}",
                refused.message()
            );
        }
    }

    // Nothing the refused rows named was stored: the knowledge base still holds just the one
    // content the live pointer created.
    let listed = emulator
        .send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base}/contents"),
            None,
        )
        .await;
    assert_eq!(
        listed.status, 200,
        "case \"read the knowledge base back\": expected HTTP 200, got {} with {}",
        listed.status, listed.body
    );
    let summaries = listed
        .body
        .pointer("/contentSummaries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        summaries.len(),
        1,
        "case \"read the knowledge base back\": expected only the content the live pointer \
         created, got {}",
        listed.body
    );
}
