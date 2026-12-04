// SPDX-License-Identifier: CC0-1.0

//! What a manual query serves out of a knowledge base holding ONE document.
//!
//! RULE: a query reports every ACTIVE content of a knowledge base one of the named
//! assistant's `KNOWLEDGE_BASE` associations names that carries a term of the query,
//! whichever of that content's searched texts carries it — its uploaded asset, its title or
//! its name — and however many documents the knowledge base holds. A knowledge base holding
//! a single document whose uploaded text carries the term is answered with exactly that
//! content's `contentId`, not with an empty page.
//!
//! The rows differ along what the rule generalises over: WHERE the term sits (the asset
//! alone, the title alone, the name alone, and more than one of them at once) and how many
//! documents the knowledge base holds beside the matching one. The ingestion a create starts
//! is a transition the clock owes, so each case polls for the condition it waits on rather
//! than sleeping for a span — and one case asserts what the two searching surfaces answer
//! BEFORE that transition falls due, which is what the stored record already admits.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_qconnect_wisdomservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite is signed for, and the host they address.
const REGION: &str = "us-west-2";
const ENDPOINT_HOST: &str = "wisdom.us-west-2.amazonaws.com";

/// The media type the documents below are uploaded as.
const UPLOAD_CONTENT_TYPE: &str = "text/plain";

/// The terminal `ContentStatus` of an ingested content and the transient one a create answers
/// (`smithy_query(query="shape",shape="ContentStatus")`).
const CONTENT_STATUS_ACTIVE: &str = "ACTIVE";
const CONTENT_STATUS_CREATE_IN_PROGRESS: &str = "CREATE_IN_PROGRESS";

/// How long a poll waits for an ingestion to finish, and how often it looks again. Generous:
/// the span this endpoint owes the transition is its own, and the poll only has to outlast it
/// on any host.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One wire answer, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: String,
    body: Value,
    text: String,
}

impl Reply {
    fn string(&self, pointer: &str) -> String {
        self.body
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// This service alone, on a fresh engine, driven in-process through the production router.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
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

    /// Follow a URL this service handed out, as a client does.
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
        let raw = response.into_body();
        let text = String::from_utf8_lossy(&raw).to_string();
        let body = serde_json::from_slice(&raw).unwrap_or(Value::Null);
        Reply {
            status,
            error_type,
            body,
            text,
        }
    }

    /// An `AGENT` assistant, as its create persisted it.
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
            "case \"assistant {name}\": expected HTTP 200, got {reply:?}"
        );
        reply.string("/assistant/assistantId")
    }

    /// A `CUSTOM` knowledge base, as its create persisted it. `ingested` asks for the
    /// ingestion of its documents a retrieval reads its excerpts out of
    /// (`vectorIngestionConfiguration`).
    async fn knowledge_base(&self, name: &str, ingested: bool) -> String {
        let mut body = json!({ "name": name, "knowledgeBaseType": "CUSTOM" });
        if ingested {
            body["vectorIngestionConfiguration"] = json!({
                "chunkingConfiguration": {
                    "chunkingStrategy": "FIXED_SIZE",
                    "fixedSizeChunkingConfiguration": {
                        "maxTokens": 300,
                        "overlapPercentage": 20,
                    },
                }
            });
        }
        let reply = self.send("POST", "/knowledgeBases", Some(body)).await;
        assert_eq!(
            reply.status, 200,
            "case \"knowledge base {name}\": expected HTTP 200, got {reply:?}"
        );
        reply.string("/knowledgeBase/knowledgeBaseId")
    }

    /// A `KNOWLEDGE_BASE` association between one assistant and one knowledge base, as its
    /// create persisted it.
    async fn associate(&self, assistant_id: &str, knowledge_base_id: &str) -> String {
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
            "case \"associate {knowledge_base_id}\": expected HTTP 200, got {reply:?}"
        );
        reply.string("/assistantAssociation/assistantAssociationId")
    }

    /// Upload `asset` as `content_type` and finalize it into a content named `name` with
    /// `title`. Answers the `contentId`; nothing is waited for.
    async fn created_document(
        &self,
        knowledge_base_id: &str,
        name: &str,
        title: &str,
        asset: &str,
        content_type: &str,
    ) -> String {
        let started = self
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base_id}/upload"),
                Some(json!({ "contentType": content_type })),
            )
            .await;
        assert_eq!(
            started.status, 200,
            "case \"upload for {name}\": expected HTTP 200, got {started:?}"
        );
        let written = self
            .follow(
                "PUT",
                &started.string("/url"),
                &[("content-type", content_type)],
                asset.as_bytes(),
            )
            .await;
        assert_eq!(
            written.status, 200,
            "case \"write the asset of {name}\": expected HTTP 200, got {written:?}"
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
            "case \"create {name}\": expected HTTP 200, got {created:?}"
        );
        created.string("/content/contentId")
    }

    /// [`Self::created_document`], then wait for the ingestion the create started to finish.
    async fn document(
        &self,
        knowledge_base_id: &str,
        name: &str,
        title: &str,
        asset: &str,
        content_type: &str,
    ) -> String {
        let content_id = self
            .created_document(knowledge_base_id, name, title, asset, content_type)
            .await;

        // The move to ACTIVE is a transition the clock owes, so the condition is polled for.
        let deadline = Instant::now() + ACTIVATION_TIMEOUT;
        loop {
            let read = self
                .send(
                    "GET",
                    &format!("/knowledgeBases/{knowledge_base_id}/contents/{content_id}"),
                    None,
                )
                .await;
            if read.string("/content/status") == CONTENT_STATUS_ACTIVE {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case \"ingest {name}\": expected {CONTENT_STATUS_ACTIVE}, last read {read:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        content_id
    }

    /// One query of `assistant_id` for `query_text`.
    async fn query(&self, assistant_id: &str, query_text: &str) -> Reply {
        self.send(
            "POST",
            &format!("/assistants/{assistant_id}/query"),
            Some(json!({ "queryText": query_text, "maxResults": 10 })),
        )
        .await
    }
}

/// The `contentId`s a query answer reports.
fn reported_ids(reply: &Reply) -> Vec<String> {
    reply
        .body
        .pointer("/results")
        .and_then(Value::as_array)
        .map(|results| {
            results
                .iter()
                .map(|result| {
                    result
                        .pointer("/document/contentReference/contentId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One row: the case, the document's name, its title, its uploaded asset, the media type that
/// asset is uploaded as, the term queried for, and how many documents carrying NONE of that
/// term sit beside it.
struct Row {
    case: &'static str,
    name: &'static str,
    title: &'static str,
    asset: &'static str,
    content_type: &'static str,
    term: &'static str,
    siblings: usize,
}

#[tokio::test]
async fn a_query_serves_the_single_document_whose_text_carries_its_term() {
    let rows: Vec<Row> = vec![
        Row {
            case: "one document, the term in its uploaded asset alone",
            name: "pruning-guide",
            title: "Pruning guide",
            asset: "The orchard is pruned in late winter before the buds open.",
            content_type: UPLOAD_CONTENT_TYPE,
            term: "orchard",
            siblings: 0,
        },
        Row {
            case: "one document, the term in its title alone",
            name: "pruning-guide",
            title: "Orchard pruning",
            asset: "Prune in late winter before the buds open.",
            content_type: UPLOAD_CONTENT_TYPE,
            term: "orchard",
            siblings: 0,
        },
        Row {
            case: "one document, the term in its name alone",
            name: "orchard-notes",
            title: "Pruning",
            asset: "Prune in late winter before the buds open.",
            content_type: UPLOAD_CONTENT_TYPE,
            term: "orchard",
            siblings: 0,
        },
        Row {
            case: "one document, the term in every searched text",
            name: "orchard-notes",
            title: "Orchard pruning",
            asset: "The orchard is pruned in late winter.",
            content_type: UPLOAD_CONTENT_TYPE,
            term: "orchard",
            siblings: 0,
        },
        Row {
            case: "the matching document beside two that carry nothing of the query",
            name: "pruning-guide",
            title: "Pruning guide",
            asset: "The orchard is pruned in late winter before the buds open.",
            content_type: UPLOAD_CONTENT_TYPE,
            term: "orchard",
            siblings: 2,
        },
    ];

    for row in rows {
        let case = row.case;
        let emulator = Emulator::new();
        let assistant_id = emulator.assistant("single-document-assistant").await;
        let knowledge_base_id = emulator
            .knowledge_base("kb-single-document", false)
            .await;
        emulator.associate(&assistant_id, &knowledge_base_id).await;
        for sibling in 0..row.siblings {
            emulator
                .document(
                    &knowledge_base_id,
                    &format!("unrelated-{sibling}"),
                    "Unrelated",
                    "Nothing in this document is about fruit trees.",
                    UPLOAD_CONTENT_TYPE,
                )
                .await;
        }
        let content_id = emulator
            .document(
                &knowledge_base_id,
                row.name,
                row.title,
                row.asset,
                row.content_type,
            )
            .await;

        let answered = emulator.query(&assistant_id, row.term).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected HTTP 200, got {answered:?}"
        );
        assert_eq!(
            answered.error_type, "",
            "case {case:?}: a query over a knowledge base this account holds is not a \
             refusal, got {}",
            answered.text
        );
        assert_eq!(
            reported_ids(&answered),
            vec![content_id],
            "case {case:?}: expected exactly the document the query was written for, got {}",
            answered.text
        );
        assert_eq!(
            answered.body.pointer("/nextToken"),
            None,
            "case {case:?}: a query issues no continuation token, got {}",
            answered.text
        );
    }
}

/// RULE, before the clock settles it: what a search over a knowledge base's content considers
/// is what that knowledge base HOLDS, so a document a create has just persisted is served by
/// BOTH searching surfaces of this endpoint — the manual query and the retrieval — while the
/// `ContentStatus` transition that create started is still owed.
#[tokio::test]
async fn both_searching_surfaces_serve_a_document_whose_ingestion_is_still_owed() {
    let emulator = Emulator::new();
    let assistant_id = emulator.assistant("just-created-assistant").await;
    // The retrieval reads its excerpts out of the ingestion of the knowledge base's
    // documents, so this knowledge base is created with one.
    let knowledge_base_id = emulator.knowledge_base("kb-just-created", true).await;
    let association_id = emulator.associate(&assistant_id, &knowledge_base_id).await;

    // Nothing is waited for: the content is read, queried and retrieved as it is.
    let content_id = emulator
        .created_document(
            &knowledge_base_id,
            "pruning-guide",
            "Pruning guide",
            "The orchard is pruned in late winter before the buds open.",
            UPLOAD_CONTENT_TYPE,
        )
        .await;
    let read = emulator
        .send(
            "GET",
            &format!("/knowledgeBases/{knowledge_base_id}/contents/{content_id}"),
            None,
        )
        .await;
    let status = read.string("/content/status");
    assert!(
        status == CONTENT_STATUS_CREATE_IN_PROGRESS || status == CONTENT_STATUS_ACTIVE,
        "case \"a just-created content\": expected one of the two ingestion statuses, got \
         {status:?}"
    );

    let answered = emulator.query(&assistant_id, "orchard").await;
    assert_eq!(
        reported_ids(&answered),
        vec![content_id.clone()],
        "case \"QueryAssistant while it reads {status}\": expected the stored document, got {}",
        answered.text
    );

    let retrieved = emulator
        .send(
            "POST",
            &format!("/assistants/{assistant_id}/retrieve"),
            Some(json!({
                "retrievalQuery": "orchard",
                "retrievalConfiguration": {
                    "knowledgeSource": { "assistantAssociationIds": [association_id] },
                },
            })),
        )
        .await;
    assert_eq!(
        retrieved.status, 200,
        "case \"Retrieve while it reads {status}\": expected HTTP 200, got {retrieved:?}"
    );
    let retrieved_ids: Vec<String> = retrieved
        .body
        .pointer("/results")
        .and_then(Value::as_array)
        .map(|results| {
            results
                .iter()
                .map(|result| {
                    result
                        .pointer("/sourceId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        retrieved_ids,
        vec![content_id],
        "case \"Retrieve while it reads {status}\": expected the stored document, got {}",
        retrieved.text
    );
}
