// SPDX-License-Identifier: CC0-1.0

//! How this endpoint refuses a CONTENT request whose BODY breaks a modelled `@length`, and
//! which knowledge-base types take an upload of which media type.
//!
//! Every assertion goes over the wire: a request is built and dispatched through the same
//! [`MultiServiceRouter`] the production emulator mounts.
//!
//! The rules under test, each over a TABLE of inputs rather than one recorded request:
//!
//! * a value a `CreateContent` or `UpdateContent` carries in its BODY that is outside the
//!   `@length` its member declares is refused with HTTP 400 and the error code those
//!   operations declare for input they will not accept — `ValidationException`
//!   (`smithy_query(query="operation",operation="CreateContent,UpdateContent")` lists it and
//!   no other code for a constraint failure) — carrying AWS's constraint-violation sentence:
//!   how many of the request's values failed, then one clause per failure naming the value
//!   that was rejected, the member path it sat at and the requirement it broke. A collection
//!   is quoted as the entries it held, which is what the member carried;
//! * the bounds themselves are the model's: `title` targets `ContentTitle` (`len 1..255`) and
//!   `metadata` targets `ContentMetadata` (a map, `len 0..10`), so a request AT either bound
//!   is accepted and one past it is refused;
//! * a refused request writes nothing: the content keeps the title, the metadata and the
//!   revision it had, and a refused create mints none;
//! * what an upload may be started for follows from what the knowledge base HOLDS: a `CUSTOM`
//!   knowledge base holds the documents a caller uploads, so it takes the DOCUMENT media
//!   types the published `contentType` pattern admits and not the media types of the planes
//!   that produce their own assets; a `QUICK_RESPONSES` one holds quick responses, which
//!   are imported from a CSV file, so it takes `text/csv` and nothing else; and the
//!   other modelled types take none.
//!
//! The harness below is this suite's own and is shared with the sibling suites that need a
//! knowledge base, an upload and a content (`knowledge_base_ingestion_status`,
//! `page_token_sequences`, `signature_signing_window`).

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for, and the endpoint host it
/// addresses.
pub(crate) const REGION: &str = "eu-west-1";
pub(crate) const ENDPOINT_HOST: &str = "wisdom.eu-west-1.amazonaws.com";

/// The error code every operation of this model declares for input it will not accept.
pub(crate) const VALIDATION: &str = "ValidationException";

/// The published bounds this suite's rows sit on, each read off the model
/// (`smithy_query(query="operation",operation="CreateContent,UpdateContent")`:
/// `title` -> `ContentTitle` `len 1..255`, `metadata` -> `ContentMetadata` `len 0..10`).
const TITLE_MIN: usize = 1;
const TITLE_MAX: usize = 255;
const METADATA_MAX: usize = 10;

/// The media type the assets in this suite are uploaded under, and the one a quick-response
/// import file carries (both admitted by the modelled `contentType` pattern).
pub(crate) const CONTENT_TYPE_PLAIN: &str = "text/plain";
pub(crate) const CONTENT_TYPE_CSV: &str = "text/csv";

/// Every value the `contentType` pattern this endpoint publishes admits
/// (`smithy_query(query="shape",shape="ContentType",model_path="services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/local-additions.json")`:
/// `^(application/json\+guide)|(text/(plain|html|csv))|(application/(pdf|vnd\.openxmlformats-officedocument\.wordprocessingml\.document))|(application/x\.wisdom-json;source=(salesforce|servicenow|zendesk))$`),
/// so the upload table spans the whole catalog rather than the one type a recording used.
const UPLOAD_CONTENT_TYPES: [&str; 9] = [
    "application/json+guide",
    "text/plain",
    "text/html",
    "text/csv",
    "application/pdf",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/x.wisdom-json;source=salesforce",
    "application/x.wisdom-json;source=servicenow",
    "application/x.wisdom-json;source=zendesk",
];

/// The DOCUMENT media types of that catalog: the ones a knowledge base that HOLDS documents
/// takes an upload of. Each other family belongs to the plane that produces it — a guide is
/// authored through its own surface, an external source's JSON is ingested from the source
/// it names, and the comma-separated file is the quick-response import file.
const DOCUMENT_CONTENT_TYPES: [&str; 4] = [
    "text/plain",
    "text/html",
    "application/pdf",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
];

/// Every value of the modelled `KnowledgeBaseType` enum
/// (`smithy_query(query="shape",shape="KnowledgeBaseType")`), so the upload table spans the
/// whole catalog of types.
const KNOWLEDGE_BASE_TYPES: [&str; 5] = [
    "CUSTOM",
    "QUICK_RESPONSES",
    "EXTERNAL",
    "MESSAGE_TEMPLATES",
    "MANAGED",
];

/// One wire answer, reduced to what a client branches on.
#[derive(Debug)]
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) error_type: String,
    pub(crate) body: Value,
}

impl Reply {
    pub(crate) fn string(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The error code a client branches on: the `x-amzn-errortype` header, falling back to
    /// the body's `__type`.
    pub(crate) fn code(&self) -> String {
        if self.error_type.is_empty() {
            self.string("/__type")
        } else {
            self.error_type.clone()
        }
    }

    pub(crate) fn message(&self) -> String {
        self.string("/message")
    }
}

/// An emulator with just this service mounted on a fresh engine, driven in-process through
/// the production router.
pub(crate) struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    pub(crate) fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signatures are not what these suites are about; the router still routes by the
        // SigV4 credential scope below, which is also where an ARN's region comes from.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// The engine this emulator's one service was built from, for the few assertions that
    /// have to put the store in a state no implemented operation reaches.
    pub(crate) fn engine(&self) -> &Arc<engine::InMemoryEngine> {
        &self.engine
    }

    /// One modelled request, signed the way an SDK client of this endpoint signs it.
    pub(crate) async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        self.send_with(method, uri, body, &[]).await
    }

    /// One modelled request carrying `headers` beside the ones every request carries.
    pub(crate) async fn send_with(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        headers: &[(&str, String)],
    ) -> Reply {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/wisdom/aws4_request, \
             SignedHeaders=host, Signature=not-verified-in-this-suite"
        );
        let mut builder = http::Request::builder()
            .method(method)
            .uri(format!("https://{ENDPOINT_HOST}{uri}"))
            .header("host", ENDPOINT_HOST)
            .header("authorization", authorization);
        for (name, value) in headers {
            builder = builder.header(*name, value.as_str());
        }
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
    /// absolute URL with the headers the start call published, and no credential of its own.
    pub(crate) async fn follow(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Reply {
        let mut builder = http::Request::builder().method(method).uri(url);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder
            .body(Bytes::copy_from_slice(body))
            .expect("build request");
        self.dispatch(request).await
    }

    async fn dispatch(&self, request: http::Request<Bytes>) -> Reply {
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

    /// A knowledge base of `kind` this account holds, by id.
    pub(crate) async fn knowledge_base(&self, name: &str, kind: &str) -> String {
        let reply = self
            .send(
                "POST",
                "/knowledgeBases",
                Some(json!({ "name": name, "knowledgeBaseType": kind })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"a {kind} knowledge base {name}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        reply.string("/knowledgeBase/knowledgeBaseId")
    }

    /// Start an upload under `knowledge_base_id` and write `asset` through the URL it hands
    /// out, so the `uploadId` it answers names bytes this store holds.
    pub(crate) async fn written_upload(&self, knowledge_base_id: &str, asset: &[u8]) -> String {
        let reply = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/upload"),
                Some(json!({ "contentType": CONTENT_TYPE_PLAIN })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"an upload under {knowledge_base_id}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        let url = reply.string("/url");
        let put = self
            .follow("PUT", &url, &[("content-type", CONTENT_TYPE_PLAIN)], asset)
            .await;
        assert_eq!(
            put.status, 200,
            "case \"the PUT of an upload under {knowledge_base_id}\": expected HTTP 200, got {} \
             with {}",
            put.status, put.body
        );
        reply.string("/uploadId")
    }

    /// A content of `knowledge_base_id` holding `asset`, by id, created with `body`'s own
    /// members beside the `uploadId` and the name.
    pub(crate) async fn content(&self, knowledge_base_id: &str, name: &str, asset: &[u8]) -> String {
        let upload_id = self.written_upload(knowledge_base_id, asset).await;
        let reply = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/contents"),
                Some(json!({ "name": name, "uploadId": upload_id })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"a content {name}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        reply.string("/content/contentId")
    }
}

/// AWS's constraint-violation sentence for ONE failure that quotes the value it rejected.
fn one_violation(value: &str, member: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: {requirement}"
    )
}

/// The requirement clause for a value past a declared maximum, and for one below a declared
/// minimum — the framework's own words for the two classes, written out here so the
/// assertions pin the sentence a client reads.
fn at_most(bound: usize) -> String {
    format!("Member must have length less than or equal to {bound}")
}

fn at_least(bound: usize) -> String {
    format!("Member must have length greater than or equal to {bound}")
}

/// The entries a clause quoted, as a SET: `{<key>=<value>, …}` read back out of `message`.
///
/// A set, because the ORDER a refused map's entries are stated in is a property of the table
/// the layer refusing it holds them in and not of the value the request sent, so these rows
/// assert WHICH entries were quoted and the fixed text around them.
fn quoted_entries(message: &str) -> BTreeSet<String> {
    let opening = message.find('{');
    let closing = message.rfind('}');
    match (opening, closing) {
        (Some(opening), Some(closing)) if opening < closing => message[opening + 1..closing]
            .split(", ")
            .map(str::to_string)
            .collect(),
        _ => BTreeSet::new(),
    }
}

/// A metadata map of `entries` entries, keyed so no two rows share a key set.
fn metadata(prefix: &str, entries: usize) -> Value {
    let mut map = serde_json::Map::new();
    for index in 0..entries {
        map.insert(
            format!("{prefix}{index:02}"),
            Value::String(format!("value{index}")),
        );
    }
    Value::Object(map)
}

/// The entries of a metadata map as a clause quotes them: `<key>=<value>` per entry.
fn rendered_entries(metadata: &Value) -> BTreeSet<String> {
    metadata
        .as_object()
        .map(|map| {
            map.iter()
                .map(|(key, value)| format!("{key}={}", value.as_str().unwrap_or_default()))
                .collect()
        })
        .unwrap_or_default()
}

/// A `metadata` map past its modelled maximum is refused by the operation's own modelled
/// `ValidationException`, carrying AWS's constraint-violation sentence with the member, the
/// requirement and the entries the member held — on the create and on the update alike,
/// while a map AT the maximum is accepted.
#[tokio::test]
async fn an_over_long_metadata_map_is_refused_with_the_modelled_constraint_sentence() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("kb-metadata", "CUSTOM").await;
    let content = emulator
        .content(&knowledge_base, "content-metadata", b"a passage")
        .await;

    // The rows differ along the operation refusing, how far past the bound the map is, and
    // the FORM of the keys (two prefixes, so neither row's key set is the other's).
    let rows: Vec<(&str, String, Value)> = vec![
        (
            "a create with one entry past the maximum",
            format!("/knowledgeBases/{knowledge_base}/contents"),
            metadata("attr", METADATA_MAX + 1),
        ),
        (
            "a create with twice the maximum",
            format!("/knowledgeBases/{knowledge_base}/contents"),
            metadata("key", METADATA_MAX * 2),
        ),
        (
            "an update with one entry past the maximum",
            format!("/knowledgeBases/{knowledge_base}/contents/{content}"),
            metadata("attr", METADATA_MAX + 1),
        ),
        (
            "an update with twice the maximum",
            format!("/knowledgeBases/{knowledge_base}/contents/{content}"),
            metadata("key", METADATA_MAX * 2),
        ),
    ];

    for (case, uri, map) in rows {
        let upload_id = emulator.written_upload(&knowledge_base, b"a passage").await;
        let reply = emulator
            .send(
                "POST",
                &uri,
                Some(json!({
                    "name": format!("name-{case}"),
                    "uploadId": upload_id,
                    "metadata": map,
                })),
            )
            .await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.code(),
            VALIDATION,
            "case {case:?}: expected the modelled {VALIDATION}, got {:?} with {}",
            reply.code(),
            reply.body
        );
        let message = reply.message();
        assert!(
            message.starts_with("1 validation error detected: Value '{"),
            "case {case:?}: expected one clause quoting the map, got {message:?}"
        );
        assert!(
            message.ends_with(&format!(
                "}}' at 'metadata' failed to satisfy constraint: {}",
                at_most(METADATA_MAX)
            )),
            "case {case:?}: expected the clause to name 'metadata' and the modelled maximum, \
             got {message:?}"
        );
        assert_eq!(
            quoted_entries(&message),
            rendered_entries(&map),
            "case {case:?}: expected the clause to quote the entries the request sent, got \
             {message:?}"
        );
    }

    // The map AT the maximum is accepted, on both operations, and comes back out of the
    // stored record.
    let accepted = metadata("ok", METADATA_MAX);
    let upload_id = emulator.written_upload(&knowledge_base, b"a passage").await;
    let created = emulator
        .send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base}/contents"),
            Some(json!({
                "name": "metadata-at-the-bound",
                "uploadId": upload_id,
                "metadata": accepted,
            })),
        )
        .await;
    assert_eq!(
        created.status, 200,
        "case \"a create with the maximum entries\": expected HTTP 200, got {} with {}",
        created.status, created.body
    );
    assert_eq!(
        created.body.pointer("/content/metadata"),
        Some(&accepted),
        "case \"a create with the maximum entries\": expected the stored map back, got {}",
        created.body
    );
    let updated = emulator
        .send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base}/contents/{content}"),
            Some(json!({ "metadata": accepted })),
        )
        .await;
    assert_eq!(
        updated.status, 200,
        "case \"an update with the maximum entries\": expected HTTP 200, got {} with {}",
        updated.status, updated.body
    );
    assert_eq!(
        updated.body.pointer("/content/metadata"),
        Some(&accepted),
        "case \"an update with the maximum entries\": expected the stored map back, got {}",
        updated.body
    );
}

/// A `title` outside its modelled `@length` is refused the same way, at BOTH bounds of that
/// length and with the rejected value quoted, while a title at either bound is accepted.
#[tokio::test]
async fn a_title_outside_its_modelled_length_is_refused_with_the_rejected_value() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("kb-title", "CUSTOM").await;
    let content = emulator
        .content(&knowledge_base, "content-title", b"a passage")
        .await;

    let over = "R".repeat(TITLE_MAX + 1);
    let far_over = "R".repeat(TITLE_MAX * 3);
    let under = String::new();
    // The rows differ along the operation refusing, which bound the value broke, how far
    // past it the value is, and the form of the value (a long run, and the empty string).
    // `expected` is the whole sentence where the clause quotes the value as sent, and `None`
    // for a value longer than one clause carries, where the clause still names the member
    // and the requirement.
    let rows: Vec<(&str, String, &str, Option<String>)> = vec![
        (
            "a create one character past the maximum",
            format!("/knowledgeBases/{knowledge_base}/contents"),
            over.as_str(),
            Some(one_violation(&over, "title", &at_most(TITLE_MAX))),
        ),
        (
            "an update one character past the maximum",
            format!("/knowledgeBases/{knowledge_base}/contents/{content}"),
            over.as_str(),
            Some(one_violation(&over, "title", &at_most(TITLE_MAX))),
        ),
        (
            "an update far past the maximum",
            format!("/knowledgeBases/{knowledge_base}/contents/{content}"),
            far_over.as_str(),
            None,
        ),
        (
            "an update below the minimum",
            format!("/knowledgeBases/{knowledge_base}/contents/{content}"),
            under.as_str(),
            Some(one_violation(&under, "title", &at_least(TITLE_MIN))),
        ),
    ];

    for (case, uri, title, expected) in rows {
        let upload_id = emulator.written_upload(&knowledge_base, b"a passage").await;
        let reply = emulator
            .send(
                "POST",
                &uri,
                Some(json!({
                    "name": format!("name-{case}"),
                    "uploadId": upload_id,
                    "title": title,
                })),
            )
            .await;
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {}",
            reply.status, reply.body
        );
        assert_eq!(
            reply.code(),
            VALIDATION,
            "case {case:?}: expected the modelled {VALIDATION}, got {:?} with {}",
            reply.code(),
            reply.body
        );
        match &expected {
            Some(expected) => assert_eq!(
                reply.message(),
                *expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                reply.message()
            ),
            None => {
                let message = reply.message();
                assert!(
                    message.starts_with("1 validation error detected: Value '")
                        && message.ends_with(&format!(
                            "' at 'title' failed to satisfy constraint: {}",
                            at_most(TITLE_MAX)
                        )),
                    "case {case:?}: expected one clause naming 'title' and the modelled \
                     maximum, got {message:?}"
                );
            }
        }
    }

    // The title AT the maximum is accepted and read back.
    let at_bound = "R".repeat(TITLE_MAX);
    let updated = emulator
        .send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base}/contents/{content}"),
            Some(json!({ "title": at_bound })),
        )
        .await;
    assert_eq!(
        updated.status, 200,
        "case \"an update with a title at the maximum\": expected HTTP 200, got {} with {}",
        updated.status, updated.body
    );
    assert_eq!(
        updated.string("/content/title"),
        at_bound,
        "case \"an update with a title at the maximum\": expected the stored title back, got {}",
        updated.body
    );
}

/// A refused update writes NOTHING: the content keeps the title, the metadata and the
/// revision id it had, whichever member of the request broke its bound.
#[tokio::test]
async fn a_refused_content_update_leaves_the_record_exactly_as_it_was() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("kb-unchanged", "CUSTOM").await;
    let content = emulator
        .content(&knowledge_base, "content-unchanged", b"a passage")
        .await;
    let settled = emulator
        .send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base}/contents/{content}"),
            Some(json!({ "title": "the title it keeps", "metadata": metadata("held", 3) })),
        )
        .await;
    assert_eq!(
        settled.status, 200,
        "case setup: expected HTTP 200, got {} with {}",
        settled.status, settled.body
    );
    let before = settled.body.pointer("/content").cloned().unwrap_or_default();

    for (case, body) in [
        (
            "a title past its maximum",
            json!({ "title": "R".repeat(TITLE_MAX + 1) }),
        ),
        (
            "a metadata map past its maximum",
            json!({ "metadata": metadata("new", METADATA_MAX + 1) }),
        ),
        (
            "both past their maximum",
            json!({
                "title": "R".repeat(TITLE_MAX + 1),
                "metadata": metadata("new", METADATA_MAX + 1),
            }),
        ),
    ] {
        let refused = emulator
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base}/contents/{content}"),
                Some(body),
            )
            .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {}",
            refused.status, refused.body
        );
        let read = emulator
            .send(
                "GET",
                &format!("/knowledgeBases/{knowledge_base}/contents/{content}"),
                None,
            )
            .await;
        for member in ["/content/title", "/content/metadata", "/content/revisionId"] {
            assert_eq!(
                read.body.pointer(member),
                before.pointer(&member["/content".len()..]),
                "case {case:?}: expected {member} unchanged by the refusal, got {}",
                read.body
            );
        }
    }
}

/// What an upload may be started for follows from what the knowledge base HOLDS: a `CUSTOM`
/// knowledge base takes the DOCUMENT media types the published pattern admits, a
/// `QUICK_RESPONSES` one takes the import file's `text/csv` and nothing else, and the other
/// modelled types take none — refused with the sentence this endpoint words that class with.
#[tokio::test]
async fn which_media_types_a_knowledge_base_takes_an_upload_of_follows_from_its_type() {
    let emulator = Emulator::new();

    for kind in KNOWLEDGE_BASE_TYPES {
        // An EXTERNAL or MANAGED knowledge base is its own source, so a create of one
        // carries a source configuration; the other types carry none.
        let body = match kind {
            "EXTERNAL" | "MANAGED" => json!({
                "name": format!("kb-upload-{kind}"),
                "knowledgeBaseType": kind,
                "sourceConfiguration": {
                    "appIntegrations": {
                        "appIntegrationArn": format!(
                            "arn:aws:app-integrations:{REGION}:111122223333:event-integration/x"
                        ),
                    },
                },
            }),
            _ => json!({ "name": format!("kb-upload-{kind}"), "knowledgeBaseType": kind }),
        };
        let created = emulator.send("POST", "/knowledgeBases", Some(body)).await;
        assert_eq!(
            created.status, 200,
            "case \"a {kind} knowledge base\": expected HTTP 200, got {} with {}",
            created.status, created.body
        );
        let knowledge_base = created.string("/knowledgeBase/knowledgeBaseId");

        for content_type in UPLOAD_CONTENT_TYPES {
            let takes = match kind {
                "CUSTOM" => DOCUMENT_CONTENT_TYPES.contains(&content_type),
                "QUICK_RESPONSES" => content_type == CONTENT_TYPE_CSV,
                _ => false,
            };
            let case = format!("a {kind} knowledge base and {content_type}");
            let reply = emulator
                .send(
                    "POST",
                    &format!("/knowledgeBases/{knowledge_base}/upload"),
                    Some(json!({ "contentType": content_type })),
                )
                .await;
            if takes {
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: expected HTTP 200, got {} with {}",
                    reply.status, reply.body
                );
                assert!(
                    !reply.string("/uploadId").is_empty() && !reply.string("/url").is_empty(),
                    "case {case:?}: expected an uploadId and a url, got {}",
                    reply.body
                );
                assert_eq!(
                    reply
                        .body
                        .pointer("/headersToInclude/content-type")
                        .and_then(Value::as_str),
                    Some(content_type),
                    "case {case:?}: expected the media type among the published headers, got {}",
                    reply.body
                );
                continue;
            }
            assert_eq!(
                reply.status, 400,
                "case {case:?}: expected HTTP 400, got {} with {}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.code(),
                VALIDATION,
                "case {case:?}: expected the modelled {VALIDATION}, got {:?} with {}",
                reply.code(),
                reply.body
            );
            assert!(
                reply
                    .message()
                    .starts_with("Unsupported ContentType for KnowledgeBaseType: "),
                "case {case:?}: expected the unsupported-content-type sentence, got {:?}",
                reply.message()
            );
        }
    }
}

/// A CSV staged against a `QUICK_RESPONSES` knowledge base is FOLLOWABLE: the URL the start
/// call hands out takes the import file's bytes, which is the first step of the
/// quick-response import flow.
#[tokio::test]
async fn a_quick_response_import_file_is_staged_through_the_url_the_start_hands_out() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base("kb-import", "QUICK_RESPONSES").await;
    let started = emulator
        .send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base}/upload"),
            Some(json!({ "contentType": CONTENT_TYPE_CSV })),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "case \"staging a CSV\": expected HTTP 200, got {} with {}",
        started.status, started.body
    );
    let url = started.string("/url");
    assert!(
        started
            .body
            .pointer("/urlExpiry")
            .is_some_and(|expiry| expiry.is_number()),
        "case \"staging a CSV\": expected a urlExpiry, got {}",
        started.body
    );
    // The write carries exactly the headers the start call published, which is what the
    // upload plane holds it to.
    let published: Vec<(String, String)> = started
        .body
        .pointer("/headersToInclude")
        .and_then(Value::as_object)
        .map(|headers| {
            headers
                .iter()
                .map(|(name, value)| {
                    (
                        name.clone(),
                        value.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    assert!(
        published
            .iter()
            .any(|(name, value)| name == "content-type" && value == CONTENT_TYPE_CSV),
        "case \"staging a CSV\": expected the CSV media type among the published headers, got {}",
        started.body
    );
    let headers: Vec<(&str, &str)> = published
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let put = emulator
        .follow(
            "PUT",
            &url,
            &headers,
            b"Name,Content,Description\nhello,Hello there,a greeting\n",
        )
        .await;
    assert_eq!(
        put.status, 200,
        "case \"writing the CSV\": expected HTTP 200, got {} with {}",
        put.status, put.body
    );
}
