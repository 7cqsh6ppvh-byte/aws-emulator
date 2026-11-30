// SPDX-License-Identifier: CC0-1.0

//! What a chat ADMITS, across the two services that decide it: Amazon Connect configures the
//! instance and starts the chat, and the Connect Participant Service serves the calls those
//! rules govern.
//!
//! Four rules, each a refusal class the data plane owes a caller:
//!
//! 1. `SendEvent`'s `ContentType` is a CLOSED set — the four event types
//!    `SendEventRequest$ContentType` lists — and a value outside it is refused 400
//!    `ValidationException` naming the member and that set, however well-formed the value is.
//! 2. `SendMessage`'s `ContentType` is one the contact was STARTED with
//!    (`StartChatContact`'s `SupportedMessagingContentTypes`); a message of any other type is
//!    refused 400 `ValidationException` and nothing is appended for it.
//! 3. `StartAttachmentUpload` is held to the instance's attached-files configuration for the
//!    CHAT scope (`UpdateAttachedFilesConfiguration`): a declared size over
//!    `MaximumSizeLimitInBytes`, or a name whose extension is not in
//!    `ExtensionConfiguration.AllowedExtensions`, is refused 400 `ValidationException` and no
//!    upload target is published — and the rule is read from the configuration as it stands,
//!    so raising the limit or allowing the extension makes the identical call succeed.
//! 4. `CompleteAttachmentUpload` confirms an upload that HAPPENED: an attachment whose file
//!    never reached the published target is refused 400 `ValidationException` and never
//!    appears in the transcript, and an attachment already confirmed is refused the same way.
//!
//! Every case drives the whole assembled path over the wire — the Connect control plane, the
//! participant data plane, and the pre-signed `PUT` the upload target publishes — so what is
//! asserted is what a client sees, and no test writes emulator state by hand.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for.
const REGION: &str = "us-east-1";

/// The endpoint host Amazon Connect's own calls address.
const CONNECT_HOST: &str = "connect.us-east-1.amazonaws.com";

/// The signing name Amazon Connect is reached under, which is what the router resolves the
/// target service from.
const CONNECT_SIGNING_NAME: &str = "connect";

/// The endpoint host the participant service's calls address: its published host, whose path
/// space (`/participant/…`) is what that service claims.
const PARTICIPANT_HOST: &str = "participant.connect.us-east-1.amazonaws.com";

/// The signing name an Amazon Connect participant endpoint is reached under — that endpoint
/// is served through API Gateway.
const PARTICIPANT_SIGNING_NAME: &str = "execute-api";

/// The fixed `ValidationException$Message` this data plane refuses a request whose parameters
/// it cannot act on with.
const INVALID_PARAMETERS: &str = "Specified request parameter(s) are invalid.";

/// `text/plain`, the content type `SupportedMessagingContentTypes` documents as one every
/// chat must support ("Content types must always contain text/plain").
const TEXT_PLAIN: &str = "text/plain";

/// The bytes one megabyte holds, the unit an attached-file size limit is stated in.
const MEGABYTE: i64 = 1024 * 1024;

/// One answered request: its status, the error shape it named, and the parsed body.
struct Answered {
    status: u16,
    error: String,
    body: Value,
}

impl Answered {
    /// The text the answer reports under the wire `message` key.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or("<no message>")
    }

    /// `(status, error shape, message)`, the triple a refusal is asserted as.
    fn refusal(&self) -> (u16, &str, &str) {
        (self.status, self.error.as_str(), self.message())
    }
}

/// A router with just the two services this suite drives, on one shared engine: a chat is
/// started on one and served by the other, so both read one store.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_connect_amazonconnectservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_connectparticipant_amazonconnectparticipantservicelambda::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router
}

/// One call to the service whose SigV4 signing name is `signing_name`.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    host: &str,
    method: &str,
    uri: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Answered {
    let payload = body.map_or_else(Bytes::new, |body| Bytes::from(body.to_string()));
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=00"
            ),
        );
    if let Some(bearer) = bearer {
        request = request.header("x-amz-bearer", bearer);
    }
    let request = request.body(payload).expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error = response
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
    Answered {
        status,
        error,
        body,
    }
}

/// One call to Amazon Connect.
async fn connect(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Answered {
    call(
        router,
        CONNECT_SIGNING_NAME,
        CONNECT_HOST,
        method,
        uri,
        None,
        body,
    )
    .await
}

/// One call of the Connect Participant Service, authenticated by `bearer`.
async fn participant(
    router: &MultiServiceRouter,
    uri: &str,
    bearer: &str,
    body: Value,
) -> Answered {
    call(
        router,
        PARTICIPANT_SIGNING_NAME,
        PARTICIPANT_HOST,
        "POST",
        uri,
        Some(bearer),
        Some(body),
    )
    .await
}

/// Follow a URL this emulator published, exactly as a client holding it would: the address as
/// signed, carrying no `Authorization` header of its own, plus the headers that were reported
/// for it.
async fn follow(
    router: &MultiServiceRouter,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Vec<u8>,
) -> u16 {
    let mut request = http::Request::builder().method(method).uri(url);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let request = request
        .body(Bytes::from(body))
        .expect("a well-formed request to the published URL");
    router.dispatch(request).await.status().as_u16()
}

/// A live Amazon Connect instance and the inbound flow a chat of it is started on.
async fn instance_with_a_flow(router: &MultiServiceRouter, alias: &str) -> (String, String) {
    let created = connect(
        router,
        "PUT",
        "/instance",
        Some(json!({
            "IdentityManagementType": "CONNECT_MANAGED",
            "InstanceAlias": alias,
            "InboundCallsEnabled": true,
            "OutboundCallsEnabled": true,
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "setup: CreateInstance got {} {}",
        created.status, created.body
    );
    let instance_id = created.body["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateInstance answers an Id, got {}", created.body))
        .to_string();
    let flows = connect(
        router,
        "GET",
        &format!("/contact-flows-summary/{instance_id}?contactFlowTypes=CONTACT_FLOW"),
        None,
    )
    .await;
    assert_eq!(
        flows.status, 200,
        "setup: ListContactFlows got {} {}",
        flows.status, flows.body
    );
    let flow_id = flows.body["ContactFlowSummaryList"][0]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: the instance has a flow, got {}", flows.body))
        .to_string();
    (instance_id, flow_id)
}

/// Associate the storage an attached file is kept in, which is what lets this instance's
/// chats share files at all.
async fn associate_attachment_storage(router: &MultiServiceRouter, instance_id: &str) {
    let associated = connect(
        router,
        "PUT",
        &format!("/instance/{instance_id}/storage-config"),
        Some(json!({
            "ResourceType": "ATTACHMENTS",
            "StorageConfig": {
                "StorageType": "S3",
                "S3Config": {"BucketName": "chat-attachments", "BucketPrefix": "chat/"},
            },
        })),
    )
    .await;
    assert_eq!(
        associated.status, 200,
        "setup: AssociateInstanceStorageConfig got {} {}",
        associated.status, associated.body
    );
}

/// `UpdateAttachedFilesConfiguration` for the CHAT scope: the size ceiling and the extensions
/// this instance allows a chat to attach.
async fn configure_chat_files(
    router: &MultiServiceRouter,
    instance_id: &str,
    maximum_size_in_bytes: i64,
    allowed_extensions: &[&str],
) {
    let configured = connect(
        router,
        "POST",
        &format!("/attached-files-configurations/{instance_id}/CHAT"),
        Some(json!({
            "MaximumSizeLimitInBytes": maximum_size_in_bytes,
            "ExtensionConfiguration": {
                "AllowedExtensions": allowed_extensions
                    .iter()
                    .map(|extension| json!({"Extension": extension}))
                    .collect::<Vec<Value>>(),
            },
        })),
    )
    .await;
    assert_eq!(
        configured.status, 200,
        "setup: UpdateAttachedFilesConfiguration got {} {}",
        configured.status, configured.body
    );
}

/// Start a chat of `instance_id` carrying `supported_content_types`, and answer the
/// `ConnectionToken` its participant calls with.
async fn start_chat(
    router: &MultiServiceRouter,
    instance_id: &str,
    flow_id: &str,
    supported_content_types: &[&str],
) -> String {
    let mut body = json!({
        "InstanceId": instance_id,
        "ContactFlowId": flow_id,
        "ParticipantDetails": {"DisplayName": "Customer Pat"},
    });
    if !supported_content_types.is_empty() {
        body["SupportedMessagingContentTypes"] = json!(supported_content_types);
    }
    let started = connect(router, "PUT", "/contact/chat", Some(body)).await;
    assert_eq!(
        started.status, 200,
        "setup: StartChatContact got {} {}",
        started.status, started.body
    );
    let participant_token = started.body["ParticipantToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "setup: StartChatContact answers a ParticipantToken, got {}",
                started.body
            )
        })
        .to_string();
    let connected = participant(
        router,
        "/participant/connection",
        &participant_token,
        json!({"Type": ["CONNECTION_CREDENTIALS"]}),
    )
    .await;
    assert_eq!(
        connected.status, 200,
        "setup: CreateParticipantConnection got {} {}",
        connected.status, connected.body
    );
    connected.body["ConnectionCredentials"]["ConnectionToken"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: no ConnectionToken, got {}", connected.body))
        .to_string()
}

/// `SendEvent` with one content type, and the content the event carries.
async fn send_event(
    router: &MultiServiceRouter,
    connection_token: &str,
    content_type: &str,
    content: Option<&str>,
) -> Answered {
    let mut body = json!({"ContentType": content_type});
    if let Some(content) = content {
        body["Content"] = json!(content);
    }
    participant(router, "/participant/event", connection_token, body).await
}

/// `SendMessage` with one content type.
async fn send_message(
    router: &MultiServiceRouter,
    connection_token: &str,
    content_type: &str,
    content: &str,
) -> Answered {
    participant(
        router,
        "/participant/message",
        connection_token,
        json!({"ContentType": content_type, "Content": content}),
    )
    .await
}

/// `StartAttachmentUpload` for one declared file.
async fn start_upload(
    router: &MultiServiceRouter,
    connection_token: &str,
    name: &str,
    content_type: &str,
    size_in_bytes: i64,
    client_token: &str,
) -> Answered {
    participant(
        router,
        "/participant/start-attachment-upload",
        connection_token,
        json!({
            "AttachmentName": name,
            "AttachmentSizeInBytes": size_in_bytes,
            "ContentType": content_type,
            "ClientToken": client_token,
        }),
    )
    .await
}

/// `CompleteAttachmentUpload` for one attachment.
async fn complete_upload(
    router: &MultiServiceRouter,
    connection_token: &str,
    attachment_id: &str,
    client_token: &str,
) -> Answered {
    participant(
        router,
        "/participant/complete-attachment-upload",
        connection_token,
        json!({"AttachmentIds": [attachment_id], "ClientToken": client_token}),
    )
    .await
}

/// Every item the chat's transcript holds, as a chat client reads it.
async fn transcript(router: &MultiServiceRouter, connection_token: &str) -> Vec<Value> {
    let read = participant(
        router,
        "/participant/transcript",
        connection_token,
        json!({"MaxResults": 100}),
    )
    .await;
    assert_eq!(
        read.status, 200,
        "GetTranscript got {} {}",
        read.status, read.body
    );
    read.body["Transcript"]
        .as_array()
        .unwrap_or_else(|| panic!("GetTranscript answers a Transcript, got {}", read.body))
        .clone()
}

/// The upload target one `StartAttachmentUpload` published: its id, its URL and the headers
/// the upload must carry.
struct Target {
    attachment_id: String,
    url: String,
    headers: Vec<(String, String)>,
}

/// Read the published target out of a served `StartAttachmentUpload`.
fn target_of(case: &str, answered: &Answered) -> Target {
    assert_eq!(
        answered.status, 200,
        "case {case:?}: StartAttachmentUpload got {} {}",
        answered.status, answered.body
    );
    Target {
        attachment_id: answered.body["AttachmentId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no AttachmentId in {}", answered.body))
            .to_string(),
        url: answered.body["UploadMetadata"]["Url"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no UploadMetadata.Url in {}", answered.body))
            .to_string(),
        headers: answered.body["UploadMetadata"]["HeadersToInclude"]
            .as_object()
            .unwrap_or_else(|| panic!("case {case:?}: no HeadersToInclude in {}", answered.body))
            .iter()
            .map(|(name, value)| {
                (
                    name.clone(),
                    value.as_str().unwrap_or_default().to_string(),
                )
            })
            .collect(),
    }
}

/// The four `ContentType` values `SendEventRequest$ContentType` lists as supported, in the
/// order the operation's own refusal enumerates them (the member's documentation:
/// `smithy_query(query="doc",shape="SendEventRequest",member="ContentType")`).
const SUPPORTED_EVENT_CONTENT_TYPES: &[&str] = &[
    "application/vnd.amazonaws.connect.event.typing",
    "application/vnd.amazonaws.connect.event.connection.acknowledged",
    "application/vnd.amazonaws.connect.event.message.read",
    "application/vnd.amazonaws.connect.event.message.delivered",
];

/// RULE 1: `SendEvent` serves the four event content types its input documents and no others.
#[tokio::test]
async fn send_event_serves_only_the_event_content_types_it_documents() {
    let router = router();
    let (instance_id, flow_id) = instance_with_a_flow(&router, "chat-event-content-types").await;
    let connection_token = start_chat(&router, &instance_id, &flow_id, &[]).await;

    // A message the receipt rows can name, so a receipt is acknowledged for a real item
    // rather than refused for naming none.
    let sent = send_message(&router, &connection_token, TEXT_PLAIN, "hello").await;
    assert_eq!(
        sent.status, 200,
        "setup: SendMessage got {} {}",
        sent.status, sent.body
    );
    let message_id = sent.body["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: SendMessage answers an Id, got {}", sent.body))
        .to_string();
    let receipt_content = format!("{{\"messageId\":\"{message_id}\"}}");

    // Each documented type is served, whether or not it carries content a receipt needs.
    for content_type in SUPPORTED_EVENT_CONTENT_TYPES {
        let answered = send_event(
            &router,
            &connection_token,
            content_type,
            Some(&receipt_content),
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {content_type:?}: expected the documented event type to be served, got {} {}",
            answered.status, answered.body
        );
        assert!(
            answered.body["Id"].as_str().is_some_and(|id| !id.is_empty()),
            "case {content_type:?}: expected the event to be acknowledged with an Id, got {}",
            answered.body
        );
    }

    // And anything else is refused, naming the member and the set this operation serves.
    // The rows differ along HOW the value is outside that set: a message content type that
    // belongs to `SendMessage`, an invented event under the same vendor prefix, a documented
    // type misspelled, one differing only in case, and one not a media type at all.
    let expected = format!(
        "Unsupported value for field: [ContentType] specified, supported value(s) [{}]",
        SUPPORTED_EVENT_CONTENT_TYPES.join(",")
    );
    for content_type in [
        TEXT_PLAIN,
        "text/markdown",
        "application/vnd.amazonaws.connect.event.customer.waved",
        "application/vnd.amazonaws.connect.event.typin",
        "application/vnd.amazonaws.connect.event.TYPING",
        "application/vnd.amazonaws.connect.message.interactive.response",
        "not-a-media-type",
    ] {
        let answered = send_event(&router, &connection_token, content_type, Some("x")).await;
        assert_eq!(
            answered.refusal(),
            (400, "ValidationException", expected.as_str()),
            "case {content_type:?}: expected the unsupported event type to be refused, got {}",
            answered.body
        );
    }

    // Nothing was manufactured for the refused events: the transcript holds the one message.
    let held = transcript(&router, &connection_token).await;
    assert_eq!(
        held.len(),
        1,
        "expected the refused events to leave the transcript at its one message, got {held:?}"
    );

    // And the caller is authenticated first, whatever else its request carried: a token that
    // authenticates nobody carrying an unsupported event type is told only that access was
    // denied, as every operation of this service answers such a token.
    let denied = send_event(
        &router,
        "not-a-connection-token",
        "application/vnd.amazonaws.connect.event.customer.waved",
        Some("x"),
    )
    .await;
    assert_eq!(
        (denied.status, denied.error.as_str()),
        (403, "AccessDeniedException"),
        "case \"an unsupported event type on a token that authenticates nobody\": got {}",
        denied.body
    );
}

/// RULE 2: a message is sent with one of the content types its contact was started with.
#[tokio::test]
async fn send_message_serves_only_the_content_types_the_contact_was_started_with() {
    let router = router();
    let (instance_id, flow_id) = instance_with_a_flow(&router, "chat-message-content-types").await;

    // The content types `StartChatContactRequest$SupportedMessagingContentTypes` documents
    // ("Supported types are text/plain, text/markdown, application/json,
    // application/vnd.amazonaws.connect.message.interactive, and
    // application/vnd.amazonaws.connect.message.interactive.response."), each sent into every
    // chat below.
    let sent_types = [
        TEXT_PLAIN,
        "text/markdown",
        "application/json",
        "application/vnd.amazonaws.connect.message.interactive.response",
    ];

    // The rows differ in the set the chat was STARTED with: the default (the member absent),
    // one added type, several, and a chat carrying every documented type.
    let chats: [(&str, &[&str]); 4] = [
        ("the default set", &[]),
        ("text/plain and text/markdown", &[TEXT_PLAIN, "text/markdown"]),
        (
            "text/plain and application/json",
            &[TEXT_PLAIN, "application/json"],
        ),
        (
            "every documented type",
            &[
                TEXT_PLAIN,
                "text/markdown",
                "application/json",
                "application/vnd.amazonaws.connect.message.interactive",
                "application/vnd.amazonaws.connect.message.interactive.response",
            ],
        ),
    ];

    for (chat_case, started_with) in chats {
        let connection_token = start_chat(&router, &instance_id, &flow_id, started_with).await;
        // A chat that named no set carries the one type every chat must support.
        let carried: Vec<&str> = if started_with.is_empty() {
            vec![TEXT_PLAIN]
        } else {
            started_with.to_vec()
        };
        let mut delivered = 0usize;

        for content_type in sent_types {
            let case = format!("{chat_case} / {content_type}");
            let answered = send_message(&router, &connection_token, content_type, "hello").await;
            if carried.contains(&content_type) {
                assert_eq!(
                    answered.status, 200,
                    "case {case:?}: expected a content type the contact carries to be served, \
                     got {} {}",
                    answered.status, answered.body
                );
                delivered += 1;
            } else {
                assert_eq!(
                    answered.refusal(),
                    (400, "ValidationException", INVALID_PARAMETERS),
                    "case {case:?}: expected a content type the contact does not carry to be \
                     refused, got {}",
                    answered.body
                );
            }
        }

        // A refused message is not stored: the transcript holds exactly the ones that were
        // served, each under the content type it was sent with.
        let held = transcript(&router, &connection_token).await;
        assert_eq!(
            held.len(),
            delivered,
            "case {chat_case:?}: expected {delivered} stored message(s), got {held:?}"
        );
        for item in &held {
            let stored = item["ContentType"].as_str().unwrap_or_default();
            assert!(
                carried.contains(&stored),
                "case {chat_case:?}: the transcript carries {stored:?}, which this contact was \
                 not started with"
            );
        }
    }
}

/// RULE 3: an upload is held to the size ceiling the instance is configured with, in the
/// megabytes that ceiling is stated in.
#[tokio::test]
async fn an_upload_is_held_to_the_configured_size_limit() {
    let router = router();
    let (instance_id, flow_id) = instance_with_a_flow(&router, "chat-attachment-size").await;
    associate_attachment_storage(&router, &instance_id).await;

    // The rows differ in the configured ceiling, each a whole number of megabytes as the
    // console configures one; the sizes are read against it.
    for megabytes in [1_i64, 2, 5] {
        let limit = megabytes * MEGABYTE;
        configure_chat_files(&router, &instance_id, limit, &["txt"]).await;
        let connection_token = start_chat(&router, &instance_id, &flow_id, &[]).await;
        let expected = format!("Files cannot exceed {megabytes} MB.");

        // One byte, the ceiling itself, and one byte past it: the first two are inside what
        // the instance allows and the third is not.
        for (case, size, served) in [
            ("one byte", 1, true),
            ("at the configured ceiling", limit, true),
            ("one byte past the ceiling", limit + 1, false),
            ("far past the ceiling", limit * 4, false),
        ] {
            let case = format!("{megabytes} MB / {case}");
            let answered = start_upload(
                &router,
                &connection_token,
                "report.txt",
                TEXT_PLAIN,
                size,
                &format!("size-{megabytes}-{size}"),
            )
            .await;
            if served {
                assert_eq!(
                    answered.status, 200,
                    "case {case:?}: expected a file inside the ceiling to be served, got {} {}",
                    answered.status, answered.body
                );
            } else {
                assert_eq!(
                    answered.refusal(),
                    (400, "ValidationException", expected.as_str()),
                    "case {case:?}: expected a file over the ceiling to be refused, got {}",
                    answered.body
                );
                assert_eq!(
                    answered.body["UploadMetadata"],
                    Value::Null,
                    "case {case:?}: a refused upload publishes no target, got {}",
                    answered.body
                );
            }
        }
    }

    // A ceiling need not be a whole number of megabytes — `MaximumSizeLimitInBytes` is
    // modelled `range 1..104857600` and nothing holds it to one — so a limit that is not
    // states the megabytes it really is rather than the whole ones it covers.
    for (configured, stated) in [
        (MEGABYTE + MEGABYTE / 2, "1.5"),
        (MEGABYTE / 2, "0.5"),
        (MEGABYTE / 4, "0.25"),
    ] {
        configure_chat_files(&router, &instance_id, configured, &["txt"]).await;
        let connection_token = start_chat(&router, &instance_id, &flow_id, &[]).await;
        let expected = format!("Files cannot exceed {stated} MB.");
        let answered = start_upload(
            &router,
            &connection_token,
            "report.txt",
            TEXT_PLAIN,
            configured + 1,
            &format!("fraction-{configured}"),
        )
        .await;
        assert_eq!(
            answered.refusal(),
            (400, "ValidationException", expected.as_str()),
            "case \"a ceiling of {configured} bytes\": expected the stated ceiling {stated} MB, \
             got {}",
            answered.body
        );
        let served = start_upload(
            &router,
            &connection_token,
            "report.txt",
            TEXT_PLAIN,
            configured,
            &format!("fraction-at-{configured}"),
        )
        .await;
        assert_eq!(
            served.status, 200,
            "case \"a ceiling of {configured} bytes\": expected the ceiling itself to be served, \
             got {} {}",
            served.status, served.body
        );
    }

    // And the ceiling is read as it STANDS: the identical request a 1 MB instance refused is
    // served once the limit is raised, on the chat that was already running.
    configure_chat_files(&router, &instance_id, MEGABYTE, &["txt"]).await;
    let connection_token = start_chat(&router, &instance_id, &flow_id, &[]).await;
    let over = MEGABYTE + 1;
    let refused = start_upload(
        &router,
        &connection_token,
        "over-limit.txt",
        TEXT_PLAIN,
        over,
        "raise-limit",
    )
    .await;
    assert_eq!(
        refused.refusal(),
        (400, "ValidationException", "Files cannot exceed 1 MB."),
        "case \"before the limit is raised\": got {}",
        refused.body
    );
    configure_chat_files(&router, &instance_id, 2 * MEGABYTE, &["txt"]).await;
    let served = start_upload(
        &router,
        &connection_token,
        "over-limit.txt",
        TEXT_PLAIN,
        over,
        "raise-limit",
    )
    .await;
    assert_eq!(
        served.status, 200,
        "case \"after the limit is raised\": expected the identical call to be served, got {} {}",
        served.status, served.body
    );
}

/// RULE 3, the other half: an upload is held to the extensions the instance allows.
#[tokio::test]
async fn an_upload_is_held_to_the_configured_extensions() {
    let router = router();
    let (instance_id, flow_id) = instance_with_a_flow(&router, "chat-attachment-extensions").await;
    associate_attachment_storage(&router, &instance_id).await;

    // The rows differ in the configured set, and each file's name in the extension it
    // carries: one allowed, one not, one in another case (an extension names a file TYPE),
    // one with several dots, and one carrying no extension at all.
    let files: [(&str, &str, &str); 5] = [
        ("an allowed extension", "report.txt", TEXT_PLAIN),
        ("an extension outside the set", "invoice.pdf", "application/pdf"),
        ("the allowed extension in upper case", "REPORT.TXT", TEXT_PLAIN),
        ("a name with several dots", "report.2026.pdf", "application/pdf"),
        ("a name carrying no extension", "report", TEXT_PLAIN),
    ];
    let sets: [(&str, &[&str]); 2] = [
        ("txt alone", &["txt"]),
        ("txt and pdf", &["txt", "pdf"]),
    ];

    for (set_case, allowed) in sets {
        configure_chat_files(&router, &instance_id, 8 * MEGABYTE, allowed).await;
        let connection_token = start_chat(&router, &instance_id, &flow_id, &[]).await;

        for (file_case, name, content_type) in files {
            let case = format!("{set_case} / {file_case}");
            // The extension the name carries: the text after its last dot, and none at all
            // for a name without one.
            let extension = name
                .rsplit_once('.')
                .map_or("", |(stem, extension)| if stem.is_empty() { "" } else { extension });
            let served = allowed
                .iter()
                .any(|value| value.eq_ignore_ascii_case(extension));
            let answered = start_upload(
                &router,
                &connection_token,
                name,
                content_type,
                64,
                &format!("extension-{set_case}-{name}"),
            )
            .await;
            if served {
                assert_eq!(
                    answered.status, 200,
                    "case {case:?}: expected an allowed extension to be served, got {} {}",
                    answered.status, answered.body
                );
            } else {
                let expected = format!("The file extension .{extension} is not supported.");
                assert_eq!(
                    answered.refusal(),
                    (400, "ValidationException", expected.as_str()),
                    "case {case:?}: expected an extension outside the set to be refused, got {}",
                    answered.body
                );
            }
        }
    }
}

/// RULE 4: a confirmation is of an upload that happened.
#[tokio::test]
async fn a_confirmation_requires_the_file_to_have_reached_its_target() {
    let router = router();
    let (instance_id, flow_id) = instance_with_a_flow(&router, "chat-attachment-confirmation").await;
    associate_attachment_storage(&router, &instance_id).await;
    configure_chat_files(&router, &instance_id, MEGABYTE, &["txt"]).await;
    let connection_token = start_chat(&router, &instance_id, &flow_id, &[]).await;

    // An upload whose file never arrives at the published target.
    let unsent = target_of(
        "the unsent upload",
        &start_upload(
            &router,
            &connection_token,
            "unsent.txt",
            TEXT_PLAIN,
            11,
            "confirm-unsent-start",
        )
        .await,
    );
    let refused = complete_upload(
        &router,
        &connection_token,
        &unsent.attachment_id,
        "confirm-unsent",
    )
    .await;
    assert_eq!(
        refused.refusal(),
        (400, "ValidationException", INVALID_PARAMETERS),
        "case \"a confirmation with no upload behind it\": got {}",
        refused.body
    );

    // The control: the same sequence with the bytes sent is served, and the attachment joins
    // the conversation exactly once.
    let sent = target_of(
        "the uploaded file",
        &start_upload(
            &router,
            &connection_token,
            "sent.txt",
            TEXT_PLAIN,
            11,
            "confirm-sent-start",
        )
        .await,
    );
    let stored = follow(
        &router,
        "PUT",
        &sent.url,
        &sent.headers,
        b"hello world".to_vec(),
    )
    .await;
    assert_eq!(
        stored, 200,
        "case \"the upload to the published target\": got HTTP {stored}"
    );
    let confirmed = complete_upload(
        &router,
        &connection_token,
        &sent.attachment_id,
        "confirm-sent",
    )
    .await;
    assert_eq!(
        confirmed.status, 200,
        "case \"a confirmation of an upload that happened\": got {} {}",
        confirmed.status, confirmed.body
    );

    // Confirming it a second time, as its own request, is refused the same way: one upload is
    // confirmed once.
    let again = complete_upload(
        &router,
        &connection_token,
        &sent.attachment_id,
        "confirm-sent-again",
    )
    .await;
    assert_eq!(
        again.refusal(),
        (400, "ValidationException", INVALID_PARAMETERS),
        "case \"a second confirmation of the same attachment\": got {}",
        again.body
    );

    // What the chat holds: the uploaded attachment, once and APPROVED, and nothing for the
    // upload that never happened.
    let held = transcript(&router, &connection_token).await;
    let attachments: Vec<(String, String)> = held
        .iter()
        .flat_map(|item| item["Attachments"].as_array().cloned().unwrap_or_default())
        .map(|attachment| {
            (
                attachment["AttachmentId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                attachment["Status"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(
        attachments,
        vec![(sent.attachment_id.clone(), "APPROVED".to_string())],
        "expected exactly the uploaded attachment, APPROVED, in {held:?}"
    );
}
