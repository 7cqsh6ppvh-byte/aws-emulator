// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the upload-pointer refusal the content plane answers
//! `CreateContent` and `UpdateContent` with, driven over HTTP through the same router the
//! production emulator mounts.
//!
//! The rule under test: an `uploadId` the endpoint holds NO live upload for — one no
//! `StartContentUpload` ever issued, whatever its spelling, and one whose URL has expired
//! or whose knowledge base is gone — is refused `ValidationException` (HTTP 400) with the
//! endpoint's fixed sentence for that class, which names the member the way the model
//! spells it; an `uploadId` that IS a live upload of this endpoint, but of ANOTHER
//! knowledge base than the route addresses, is refused with that condition's own fixed
//! sentence; and a live upload of the addressed knowledge base is accepted. Every refusal
//! leaves the addressed content exactly as it was — same revision, same served asset.
//!
//! Each assertion is made over a TABLE whose rows differ in HOW the pointer misses and in
//! the FORM of the id, and over both operations that read a pointer, rather than over one
//! recorded request.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_wisdom_wisdomservice::{state, EmulatedService};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for.
const REGION: &str = "us-west-2";

/// The endpoint host those requests address.
const ENDPOINT_HOST: &str = "wisdom.us-west-2.amazonaws.com";

/// The routing key this service answers under (`src/service.rs`'s
/// `OWN_REGISTRATION_KEY`).
const ROUTE_KEY: &str = "com-amazonaws-wisdom-wisdomservice";

/// A UUID no mint of this service ever hands out, used as an `uploadId` in the form the
/// endpoint's own receipts take.
const ABSENT_UUID: &str = "00000000-0000-0000-0000-000000000000";

/// The only `KnowledgeBaseType` a content may be uploaded into, which `CreateContent`'s own
/// documentation states ("You can only upload content to a knowledge base of type CUSTOM").
const TYPE_CUSTOM: &str = "CUSTOM";

/// A media type this endpoint takes an upload of.
const TYPE_TEXT: &str = "text/plain";

/// The longest `uploadId` the model admits as input
/// (`smithy_query(query="operation",operation="CreateContent")`: `uploadId` -> `UploadId`,
/// `@length{min:1,max:1200}`), so the table reaches the published bound of the member as
/// well as the short spellings.
const UPLOAD_ID_MAX_LENGTH: usize = 1200;

/// The two fixed sentences this endpoint words the upload-pointer refusal with, written out
/// here rather than imported from the implementation so the assertions pin the wire text.
const MESSAGE_INVALID_UPLOAD_ID: &str = "Invalid uploadId";
const MESSAGE_UPLOAD_ID_OF_ANOTHER_KNOWLEDGE_BASE: &str = "Invalid Upload Id";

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

    /// The error code a client branches on: the `x-amzn-errortype` header, falling back to
    /// the body's `__type` for a protocol that carries it only there.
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
}

/// An emulator with just this service mounted on a fresh engine, driven in-process through
/// the production router.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signatures are not what these tests are about; the router still routes by the
        // SigV4 credential scope below, which is also where an ARN's region comes from.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// One signed call of this endpoint, built the way an SDK builds it.
    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{ROUTE_KEY}/aws4_request, \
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
    async fn follow(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Reply {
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
            serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                // A non-JSON body is an asset the plane served: keep the bytes so an
                // assertion can compare what a client reads.
                json!({ "assetBody": String::from_utf8_lossy(&bytes) })
            })
        };
        Reply {
            status,
            error_type,
            body,
        }
    }

    /// A `CUSTOM` knowledge base, as its create persisted it.
    async fn knowledge_base(&self, name: &str) -> String {
        let reply = self
            .send(
                "POST",
                "/knowledgeBases",
                Some(json!({ "name": name, "knowledgeBaseType": TYPE_CUSTOM })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"knowledge base {name}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        reply.string("/knowledgeBase/knowledgeBaseId")
    }

    async fn delete_knowledge_base(&self, knowledge_base_id: &str) {
        let reply = self
            .send("DELETE", &format!("/knowledgeBases/{knowledge_base_id}"), None)
            .await;
        assert_eq!(
            reply.status, 204,
            "case \"delete knowledge base {knowledge_base_id}\": expected HTTP 204, got {} with {}",
            reply.status, reply.body
        );
    }

    /// Start an upload under `knowledge_base_id` and write `asset` through the URL it hands
    /// out, so the `uploadId` names bytes this store holds.
    async fn written_upload(&self, knowledge_base_id: &str, asset: &[u8]) -> String {
        let reply = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/upload"),
                Some(json!({ "contentType": TYPE_TEXT })),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case \"upload under {knowledge_base_id}\": expected HTTP 200, got {} with {}",
            reply.status, reply.body
        );
        let upload_id = reply.string("/uploadId");
        let put = self
            .follow("PUT", &reply.string("/url"), &[("content-type", TYPE_TEXT)], asset)
            .await;
        assert_eq!(
            put.status, 200,
            "case \"PUT the asset of {upload_id}\": expected HTTP 200, got {} with {}",
            put.status, put.body
        );
        upload_id
    }

    async fn create_content(&self, knowledge_base_id: &str, name: &str, upload_id: &str) -> Reply {
        self.send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base_id}/contents"),
            Some(json!({ "name": name, "uploadId": upload_id })),
        )
        .await
    }

    async fn update_content(&self, knowledge_base_id: &str, content_id: &str, body: Value) -> Reply {
        self.send(
            "POST",
            &format!("/knowledgeBases/{knowledge_base_id}/contents/{content_id}"),
            Some(body),
        )
        .await
    }

    async fn get_content(&self, knowledge_base_id: &str, content_id: &str) -> Reply {
        self.send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base_id}/contents/{content_id}"),
            None,
        )
        .await
    }

    /// The revision one content carries and the bytes its published URL serves, which is
    /// what a refusal must leave untouched.
    async fn revision_and_asset(&self, knowledge_base_id: &str, content_id: &str) -> (String, String) {
        let read = self.get_content(knowledge_base_id, content_id).await;
        assert_eq!(
            read.status, 200,
            "case \"read {content_id}\": expected HTTP 200, got {} with {}",
            read.status, read.body
        );
        let served = self
            .follow("GET", &read.string("/content/url"), &[], b"")
            .await;
        assert_eq!(
            served.status, 200,
            "case \"read the asset of {content_id}\": expected HTTP 200, got {} with {}",
            served.status, served.body
        );
        (
            read.string("/content/revisionId"),
            served.string("/assetBody"),
        )
    }

    /// Backdate one upload's expiry through the state seam, so the "the URL is no longer
    /// usable" condition is reachable without waiting out the published window.
    fn expire_upload(&self, upload_id: &str) {
        let store = state::service_state(&*self.engine).expect("the service state");
        let mut store = store.lock();
        let upload = store
            .content_upload_mut(upload_id)
            .expect("the upload just started");
        upload.url_expiry = SystemTime::now() - Duration::from_secs(1);
    }
}

/// One row of the refusal table: how the pointer misses, the `uploadId` the request names,
/// and the fixed sentence the endpoint words that condition with.
struct Row {
    case: &'static str,
    upload_id: String,
    message: &'static str,
}

/// RULE: an `uploadId` that is not a live upload of the knowledge base the route addresses
/// is refused with the modelled `ValidationException` (HTTP 400) and the endpoint's fixed
/// sentence for the condition that held — one it holds no live upload for at all is worded
/// as the model spells the member, and one it holds under ANOTHER knowledge base has its
/// own sentence — while the addressed content keeps its revision and its served asset.
#[tokio::test]
async fn an_upload_pointer_that_is_not_live_for_this_knowledge_base_is_refused_with_aws_text() {
    let emulator = Emulator::new();
    let knowledge_base_id = emulator.knowledge_base("pointer-kb").await;
    let other_kb_id = emulator.knowledge_base("pointer-other-kb").await;
    let doomed_kb_id = emulator.knowledge_base("pointer-doomed-kb").await;

    // The content every refusal below is aimed at, created from a live pointer of its own
    // knowledge base: the accepted path, which is what makes the refusals meaningful.
    let live_upload = emulator
        .written_upload(&knowledge_base_id, b"the first asset")
        .await;
    let created = emulator
        .create_content(&knowledge_base_id, "guarded", &live_upload)
        .await;
    assert_eq!(
        created.status, 200,
        "case \"a live pointer of this knowledge base\": expected HTTP 200, got {} with {}",
        created.status, created.body
    );
    let content_id = created.string("/content/contentId");
    let before = emulator
        .revision_and_asset(&knowledge_base_id, &content_id)
        .await;

    // A live pointer of another knowledge base, one of this knowledge base whose URL has
    // expired, and one whose knowledge base went away with it.
    let foreign_upload = emulator
        .written_upload(&other_kb_id, b"another base's asset")
        .await;
    let expired_upload = emulator
        .written_upload(&knowledge_base_id, b"an asset nobody finalized in time")
        .await;
    emulator.expire_upload(&expired_upload);
    let orphaned_upload = emulator
        .written_upload(&doomed_kb_id, b"an asset of a knowledge base that is gone")
        .await;
    emulator.delete_knowledge_base(&doomed_kb_id).await;

    let rows = vec![
        Row {
            case: "a pointer no start ever issued, spelled freely",
            upload_id: format!("bogus-upload-{ABSENT_UUID}"),
            message: MESSAGE_INVALID_UPLOAD_ID,
        },
        Row {
            case: "a pointer no start ever issued, in the form this endpoint mints",
            upload_id: ABSENT_UUID.to_string(),
            message: MESSAGE_INVALID_UPLOAD_ID,
        },
        Row {
            case: "a pointer no start ever issued, at the member's maximum length",
            upload_id: "u".repeat(UPLOAD_ID_MAX_LENGTH),
            message: MESSAGE_INVALID_UPLOAD_ID,
        },
        Row {
            case: "a pointer of this knowledge base whose URL has expired",
            upload_id: expired_upload,
            message: MESSAGE_INVALID_UPLOAD_ID,
        },
        Row {
            case: "a pointer whose knowledge base has been deleted",
            upload_id: orphaned_upload,
            message: MESSAGE_INVALID_UPLOAD_ID,
        },
        Row {
            case: "a live pointer of another knowledge base",
            upload_id: foreign_upload,
            message: MESSAGE_UPLOAD_ID_OF_ANOTHER_KNOWLEDGE_BASE,
        },
    ];

    for row in &rows {
        for operation in ["CreateContent", "UpdateContent"] {
            let case = format!("{} ({operation})", row.case);
            let refused = match operation {
                "CreateContent" => {
                    emulator
                        .create_content(
                            &knowledge_base_id,
                            &format!("content-for-{}", row.case),
                            &row.upload_id,
                        )
                        .await
                }
                _ => {
                    emulator
                        .update_content(
                            &knowledge_base_id,
                            &content_id,
                            json!({ "uploadId": row.upload_id }),
                        )
                        .await
                }
            };
            assert_eq!(
                refused.status, 400,
                "case {case:?}: expected HTTP 400, got {} with {}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.code(),
                "ValidationException",
                "case {case:?}: expected ValidationException, got {:?} with {}",
                refused.code(),
                refused.body
            );
            assert_eq!(
                refused.message(),
                row.message,
                "case {case:?}: expected {:?}, got {:?}",
                row.message,
                refused.message()
            );
            let after = emulator
                .revision_and_asset(&knowledge_base_id, &content_id)
                .await;
            assert_eq!(
                after, before,
                "case {case:?}: the refusal changed the content, expected {before:?}, got \
                 {after:?}"
            );
        }
    }

    // The same two operations still take the live pointer of this knowledge base: the
    // refusals above are about the pointer, not about the plane being closed.
    let accepted = emulator
        .create_content(&knowledge_base_id, "accepted-from-a-live-pointer", &live_upload)
        .await;
    assert_eq!(
        accepted.status, 200,
        "case \"CreateContent from a live pointer after the refusals\": expected HTTP 200, got \
         {} with {}",
        accepted.status, accepted.body
    );
    let replaced = emulator
        .update_content(
            &knowledge_base_id,
            &content_id,
            json!({ "uploadId": live_upload }),
        )
        .await;
    assert_eq!(
        replaced.status, 200,
        "case \"UpdateContent from a live pointer after the refusals\": expected HTTP 200, got \
         {} with {}",
        replaced.status, replaced.body
    );
    let after = emulator
        .revision_and_asset(&knowledge_base_id, &content_id)
        .await;
    assert_ne!(
        after.0, before.0,
        "case \"UpdateContent from a live pointer after the refusals\": expected a new \
         revision, got {:?} twice",
        after.0
    );
}
