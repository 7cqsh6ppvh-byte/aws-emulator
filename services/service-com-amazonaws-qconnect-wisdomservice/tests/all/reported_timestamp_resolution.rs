// SPDX-License-Identifier: CC0-1.0

//! The resolution every instant this service reports is carried at.
//!
//! RULE: every timestamp this API reports is the stored instant carried at MILLISECOND
//! resolution — at most three fractional digits — whatever resolution the host clock the
//! record was stamped from reads. The model types each reported instant as `Timestamp`,
//! which `restJson1` puts in a JSON body as an epoch-seconds NUMBER, except for the
//! members the model declares `@timestampFormat("date-time")` on, which reach the wire as
//! RFC 3339 TEXT (`smithy_query(query="shape",shape="KnowledgeBaseData")`:
//! `lastModifiedTime` carries no format, so it is the protocol's epoch-seconds number,
//! while `smithy_query(query="shape",shape="MessageTemplateData")` declares `date-time` on
//! `createdTime` and `lastModifiedTime`); both forms carry the same resolution, so neither
//! leaks the clock's microseconds or nanoseconds.
//!
//! The rows of the table below span what the rule generalises over rather than the one
//! member one recording carried: the resource family (knowledge base, assistant, quick
//! response, content, message template), the plane the instant is reported through (a
//! create, a read, a listing, a locator), and the WIRE FORM the member's declared format
//! puts it in (an epoch-seconds number, RFC 3339 text).
//!
//! A second test pins the other half of the rule: a reported instant is the one the record
//! HOLDS, so repeated reads of an unmodified resource — by id, by ARN, through a listing —
//! all report the value its create reported, rather than a freshly read clock.
//!
//! Every assertion goes over the wire through the same [`MultiServiceRouter`] the
//! production emulator mounts; nothing reaches into the service's state struct.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for.
const REGION: &str = "eu-west-1";

/// The host the emulator is addressed on, so a URL this service hands out is followed the
/// way a client follows it.
const ENDPOINT_HOST: &str = "wisdom.eu-west-1.amazonaws.com";

/// The most fractional digits a reported instant may carry: AWS renders these timestamps
/// at millisecond resolution, so three.
const MAX_FRACTIONAL_DIGITS: usize = 3;

/// One wire answer, reduced to what these assertions read.
#[derive(Debug)]
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    fn field(&self, pointer: &str) -> Option<&Value> {
        self.body.pointer(pointer).filter(|value| !value.is_null())
    }

    fn string(&self, pointer: &str) -> String {
        self.field(pointer)
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!(
                    "expected a string at {pointer}, got body {body}",
                    body = self.body
                )
            })
            .to_string()
    }
}

/// An emulator with just this service mounted on a fresh engine, driven in-process through
/// the production router.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signatures are not what this suite is about; the router still routes by the
        // SigV4 credential scope below, which is also where an ARN's region comes from.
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

    /// Follow a URL this service handed out exactly as a client does.
    async fn follow(&self, method: &str, url: &str, content_type: &str, body: &[u8]) -> Reply {
        let request = http::Request::builder()
            .method(method)
            .uri(url)
            .header("content-type", content_type)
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

    /// Send `method` to `uri` and require the modelled success, so a row of the table
    /// below cannot be silently empty.
    async fn ok(&self, case: &str, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let reply = self.send(method, uri, body).await;
        assert_eq!(
            reply.status, 200,
            "case {case:?}: expected HTTP 200 from {method} {uri}, got {} with body {}",
            reply.status, reply.body
        );
        reply
    }

    /// A knowledge base of type `kind`, as its create reported it.
    async fn knowledge_base(&self, name: &str, kind: &str) -> Reply {
        self.ok(
            name,
            "POST",
            "/knowledgeBases",
            Some(json!({ "name": name, "knowledgeBaseType": kind })),
        )
        .await
    }

    /// Start an upload under `knowledge_base_id` and write the asset through the URL it
    /// hands out, so the `uploadId` a create names holds bytes this store has.
    async fn written_upload(&self, knowledge_base_id: &str, content_type: &str) -> (Reply, String) {
        let reply = self
            .ok(
                "StartContentUpload",
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/upload"),
                Some(json!({ "contentType": content_type })),
            )
            .await;
        let upload_id = reply.string("/uploadId");
        let url = reply.string("/url");
        let put = self
            .follow("PUT", &url, content_type, b"an article body")
            .await;
        assert_eq!(
            put.status, 200,
            "case \"StartContentUpload\": writing the asset must succeed, got HTTP {} with body \
             {}",
            put.status, put.body
        );
        (reply, upload_id)
    }
}

/// A label that carries `/` — an ARN — put in a path segment, where the slashes must not be
/// read as path structure.
fn path(label: &str) -> String {
    label.replace('/', "%2F")
}

/// The fractional digits the instant at `pointer` carries on the wire, for whichever form
/// its member's declared format puts it in.
///
/// An epoch-seconds NUMBER is read off its shortest round-trip rendering, which is the text
/// a client sees; RFC 3339 TEXT is read off the fraction between its seconds and its zone.
/// A member that reports nothing, or reports something that is neither form, fails here
/// rather than counting zero digits.
fn fractional_digits(case: &str, pointer: &str, reply: &Reply) -> usize {
    let value = reply.field(pointer).unwrap_or_else(|| {
        panic!(
            "case {case:?}: {pointer} must report an instant, got body {}",
            reply.body
        )
    });
    match value {
        Value::Number(_) => {
            let rendered = value.to_string();
            assert!(
                rendered
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'.' || byte == b'-'),
                "case {case:?}: {pointer} must be a plain epoch-seconds number, got {rendered}"
            );
            rendered
                .split_once('.')
                .map_or(0, |(_, fraction)| fraction.len())
        }
        Value::String(text) => {
            assert!(
                text.ends_with('Z'),
                "case {case:?}: {pointer} must be an RFC 3339 instant in UTC, got {text:?}"
            );
            text.split_once('.').map_or(0, |(_, fraction)| {
                fraction.trim_end_matches('Z').len()
            })
        }
        other => panic!(
            "case {case:?}: {pointer} must be an epoch-seconds number or RFC 3339 text, got \
             {other}"
        ),
    }
}

/// Assert the instant at `pointer` carries at most millisecond resolution.
fn assert_millisecond_resolution(case: &str, pointer: &str, reply: &Reply) {
    let digits = fractional_digits(case, pointer, reply);
    assert!(
        digits <= MAX_FRACTIONAL_DIGITS,
        "case {case:?}: {pointer} must carry at most {MAX_FRACTIONAL_DIGITS} fractional digits \
         (millisecond resolution), got {digits} in {}",
        reply
            .field(pointer)
            .map_or_else(|| "nothing".to_string(), Value::to_string)
    );
}

/// RULE: every instant this service reports carries at most millisecond resolution, in
/// whichever wire form its member's declared format puts it in.
#[tokio::test]
async fn every_reported_instant_carries_at_most_millisecond_resolution() {
    let emulator = Emulator::new();

    // The knowledge-base family: a create, a read by id, a read by ARN and a listing all
    // report the record's own instant.
    let custom = emulator.knowledge_base("ts-custom-kb", "CUSTOM").await;
    let custom_id = custom.string("/knowledgeBase/knowledgeBaseId");
    let custom_arn = custom.string("/knowledgeBase/knowledgeBaseArn");
    let read_by_id = emulator
        .ok(
            "GetKnowledgeBase by id",
            "GET",
            &format!("/knowledgeBases/{custom_id}"),
            None,
        )
        .await;
    let read_by_arn = emulator
        .ok(
            "GetKnowledgeBase by ARN",
            "GET",
            &format!("/knowledgeBases/{}", path(&custom_arn)),
            None,
        )
        .await;
    let listed = emulator
        .ok("ListKnowledgeBases", "GET", "/knowledgeBases", None)
        .await;

    // The assistant family, whose records are stamped by the same clock and reported
    // through their own plane.
    let assistant = emulator
        .ok(
            "CreateAssistant",
            "POST",
            "/assistants",
            Some(json!({ "name": "ts-assistant", "type": "AGENT" })),
        )
        .await;
    let assistant_id = assistant.string("/assistant/assistantId");
    let read_assistant = emulator
        .ok(
            "GetAssistant",
            "GET",
            &format!("/assistants/{assistant_id}"),
            None,
        )
        .await;

    // A quick response, whose two instants the model declares `epoch-seconds` on
    // explicitly, inside a knowledge base of the type that holds them.
    let quick_responses_kb = emulator
        .knowledge_base("ts-quick-responses-kb", "QUICK_RESPONSES")
        .await;
    let quick_responses_kb_id = quick_responses_kb.string("/knowledgeBase/knowledgeBaseId");
    let quick_response = emulator
        .ok(
            "CreateQuickResponse",
            "POST",
            &format!("/knowledgeBases/{quick_responses_kb_id}/quickResponses"),
            Some(json!({
                "name": "ts-quick-response",
                "content": { "content": "Your order is on its way." },
                "contentType": "application/x.quickresponse;format=plain",
            })),
        )
        .await;
    let quick_response_id = quick_response.string("/quickResponse/quickResponseId");
    let read_quick_response = emulator
        .ok(
            "GetQuickResponse",
            "GET",
            &format!(
                "/knowledgeBases/{quick_responses_kb_id}/quickResponses/{quick_response_id}"
            ),
            None,
        )
        .await;

    // A content, which reports both the instant it was last written at and the expiry of
    // the asset locator it hands out.
    let (upload, upload_id) = emulator.written_upload(&custom_id, "text/plain").await;
    let content = emulator
        .ok(
            "CreateContent",
            "POST",
            &format!("/knowledgeBases/{custom_id}/contents"),
            Some(json!({ "name": "ts-content", "uploadId": upload_id })),
        )
        .await;
    let content_id = content.string("/content/contentId");
    let read_content = emulator
        .ok(
            "GetContent",
            "GET",
            &format!("/knowledgeBases/{custom_id}/contents/{content_id}"),
            None,
        )
        .await;

    // The knowledge base now holds content, so its read also reports when that content was
    // last written — an instant of another record projected through this one.
    let read_with_content = emulator
        .ok(
            "GetKnowledgeBase holding content",
            "GET",
            &format!("/knowledgeBases/{custom_id}"),
            None,
        )
        .await;

    // A message template, whose instants the model declares `date-time` on, so they reach
    // the wire as RFC 3339 text rather than as a number.
    let templates_kb = emulator
        .knowledge_base("ts-message-templates-kb", "MESSAGE_TEMPLATES")
        .await;
    let templates_kb_id = templates_kb.string("/knowledgeBase/knowledgeBaseId");
    let template = emulator
        .ok(
            "CreateMessageTemplate",
            "POST",
            &format!("/knowledgeBases/{templates_kb_id}/messageTemplates"),
            Some(json!({
                "name": "ts-message-template",
                "channelSubtype": "SMS",
                "content": { "sms": { "body": { "plainText": { "content": "On its way." } } } },
            })),
        )
        .await;
    let template_id = template.string("/messageTemplate/messageTemplateId");
    let read_template = emulator
        .ok(
            "GetMessageTemplate",
            "GET",
            &format!("/knowledgeBases/{templates_kb_id}/messageTemplates/{template_id}"),
            None,
        )
        .await;

    // The table: one row per (operation, member) the rule covers, spanning the resource
    // families, the planes an instant is reported through, and both wire forms.
    let rows: Vec<(&str, &str, &Reply)> = vec![
        (
            "CreateKnowledgeBase",
            "/knowledgeBase/lastModifiedTime",
            &custom,
        ),
        (
            "GetKnowledgeBase by id",
            "/knowledgeBase/lastModifiedTime",
            &read_by_id,
        ),
        (
            "GetKnowledgeBase by ARN",
            "/knowledgeBase/lastModifiedTime",
            &read_by_arn,
        ),
        (
            "ListKnowledgeBases",
            "/knowledgeBaseSummaries/0/lastModifiedTime",
            &listed,
        ),
        ("CreateAssistant", "/assistant/lastModifiedTime", &assistant),
        (
            "GetAssistant",
            "/assistant/lastModifiedTime",
            &read_assistant,
        ),
        (
            "CreateQuickResponse createdTime",
            "/quickResponse/createdTime",
            &quick_response,
        ),
        (
            "CreateQuickResponse lastModifiedTime",
            "/quickResponse/lastModifiedTime",
            &quick_response,
        ),
        (
            "GetQuickResponse createdTime",
            "/quickResponse/createdTime",
            &read_quick_response,
        ),
        (
            "GetQuickResponse lastModifiedTime",
            "/quickResponse/lastModifiedTime",
            &read_quick_response,
        ),
        ("StartContentUpload urlExpiry", "/urlExpiry", &upload),
        (
            "CreateContent lastModifiedTime",
            "/content/lastModifiedTime",
            &content,
        ),
        ("CreateContent urlExpiry", "/content/urlExpiry", &content),
        (
            "GetContent lastModifiedTime",
            "/content/lastModifiedTime",
            &read_content,
        ),
        ("GetContent urlExpiry", "/content/urlExpiry", &read_content),
        (
            "GetKnowledgeBase lastContentModificationTime",
            "/knowledgeBase/lastContentModificationTime",
            &read_with_content,
        ),
        (
            "GetKnowledgeBase lastModifiedTime, holding content",
            "/knowledgeBase/lastModifiedTime",
            &read_with_content,
        ),
        (
            "CreateMessageTemplate createdTime",
            "/messageTemplate/createdTime",
            &template,
        ),
        (
            "CreateMessageTemplate lastModifiedTime",
            "/messageTemplate/lastModifiedTime",
            &template,
        ),
        (
            "GetMessageTemplate createdTime",
            "/messageTemplate/createdTime",
            &read_template,
        ),
        (
            "GetMessageTemplate lastModifiedTime",
            "/messageTemplate/lastModifiedTime",
            &read_template,
        ),
    ];
    for (case, pointer, reply) in rows {
        assert_millisecond_resolution(case, pointer, reply);
    }
}

/// RULE: a reported instant is the one the record HOLDS, so every read of an unmodified
/// resource reports the value its create reported, through every plane and every label
/// form.
#[tokio::test]
async fn a_read_reports_the_stored_instant_rather_than_a_fresh_clock() {
    let emulator = Emulator::new();

    let created = emulator.knowledge_base("ts-stable-kb", "CUSTOM").await;
    let knowledge_base_id = created.string("/knowledgeBase/knowledgeBaseId");
    let knowledge_base_arn = created.string("/knowledgeBase/knowledgeBaseArn");
    let expected = created
        .field("/knowledgeBase/lastModifiedTime")
        .expect("the create must report a lastModifiedTime")
        .clone();

    // Each row reads the same unmodified record through a different plane or label form;
    // two reads by id are included, so a value recomputed per response is caught even
    // where only one plane serves it.
    let reads = [
        (
            "GetKnowledgeBase by id",
            format!("/knowledgeBases/{knowledge_base_id}"),
            "/knowledgeBase/lastModifiedTime",
        ),
        (
            "GetKnowledgeBase by id, again",
            format!("/knowledgeBases/{knowledge_base_id}"),
            "/knowledgeBase/lastModifiedTime",
        ),
        (
            "GetKnowledgeBase by ARN",
            format!("/knowledgeBases/{}", path(&knowledge_base_arn)),
            "/knowledgeBase/lastModifiedTime",
        ),
        (
            "ListKnowledgeBases",
            "/knowledgeBases".to_string(),
            "/knowledgeBaseSummaries/0/lastModifiedTime",
        ),
    ];
    for (case, uri, pointer) in reads {
        let reply = emulator.ok(case, "GET", &uri, None).await;
        let reported = reply.field(pointer).cloned().unwrap_or(Value::Null);
        assert_eq!(
            reported, expected,
            "case {case:?}: an unmodified knowledge base must report the stored instant \
             {expected}, got {reported}"
        );
    }
}
