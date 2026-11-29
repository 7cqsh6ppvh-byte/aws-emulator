// SPDX-License-Identifier: CC0-1.0

//! How `ListKnowledgeBaseDocuments` PAGES a data source whose documents include a deletion
//! that has run to its end, end to end over HTTP.
//!
//! One rule is pinned here: a document whose deletion has completed is one of the documents
//! the collection retrieves, reported under the terminal `DocumentStatus` the model gives a
//! document that was not found — so it takes a POSITION in the collection's document order
//! like any other document, counts against the page the request asked for and is resumed
//! after by the `nextToken` that page hands out. A client that walks the pages therefore
//! sees which document a delete removed and that the removal finished, whatever page size
//! it walks with; once that deletion has settled the identity is enumerated no more and the
//! walk converges on the documents the data source still holds.
//!
//! Every assertion goes through the router, so it exercises the real wire path (route
//! matching, model constraint validation, serialization) rather than calling a handler
//! directly, and every document is placed through the public ingestion API.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to the `bedrock` signing name: the routing key
/// this service claims on.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/bedrock/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// A role ARN matching the modelled `KnowledgeBaseRoleArn` pattern.
const KB_ROLE: &str =
    "arn:aws:iam::000000000000:role/service-role/AmazonBedrockExecutionRoleForKnowledgeBase";

/// An embedding model ARN matching the modelled `BedrockEmbeddingModelArn`.
const EMBEDDING_MODEL: &str =
    "arn:aws:bedrock:eu-west-1::foundation-model/amazon.titan-embed-text-v2:0";

/// The vector bucket and index the knowledge bases of this suite bind to.
const VECTOR_BUCKET: &str = "arn:aws:s3vectors:::bucket/deletion-paging-vectors";
const VECTOR_INDEX: &str = "deletion-paging-index";

/// The bucket an S3 data source of this suite reads its source documents from.
const SOURCE_BUCKET: &str = "deletion-paging-docs";

/// How long a poll keeps looking for a transition the CLOCK owes before giving up.
///
/// Deliberately far past every span the store owes a document, because what is asserted is
/// that the collection reports the transition at all, never how fast — so a loaded host
/// converges here instead of failing.
const POLL_CAP: Duration = Duration::from_secs(120);

/// How often a poll looks again while it waits for the condition.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The terminal status of an ingestion and the terminal status of a deletion.
///
/// Source: the `status` member of the `KnowledgeBaseDocumentDetail` shape of this service's
/// Smithy model
/// (`smithy_query(query="doc",shape="KnowledgeBaseDocumentDetail",member="status")`), which
/// documents `INDEXED` as the indexed document and `NOT_FOUND` as "The document wasn't
/// found".
const INDEXED: &str = "INDEXED";
const NOT_FOUND: &str = "NOT_FOUND";

/// One HTTP answer from the emulator, parsed.
#[derive(Debug)]
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The response's `documentDetails`, the @required list every document operation of this
    /// service answers with.
    fn details(&self) -> &Vec<Value> {
        self.body["documentDetails"]
            .as_array()
            .unwrap_or_else(|| panic!("documentDetails is not a list in {:?}", self.body))
    }

    /// The `nextToken` the answer hands out, when more documents remain.
    fn next_token(&self) -> Option<String> {
        self.body["nextToken"].as_str().map(ToString::to_string)
    }
}

/// One document as a page reported it: the identity and the status reported for it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    identifier: Value,
    status: String,
}

/// What walking every page of one listing yielded.
#[derive(Debug)]
struct Walk {
    /// Every document reported, in the order the pages reported them.
    entries: Vec<Entry>,
    /// How many documents each page carried, in page order.
    page_sizes: Vec<usize>,
    /// How many pages the walk had to ask for.
    pages: usize,
}

impl Walk {
    /// The status this walk reported for `identifier`, or `None` when the walk did not
    /// enumerate it at all.
    fn status_of(&self, identifier: &Value) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| &entry.identifier == identifier)
            .map(|entry| entry.status.as_str())
    }

    /// The identities enumerated, in the order enumerated.
    fn identifiers(&self) -> Vec<Value> {
        self.entries
            .iter()
            .map(|entry| entry.identifier.clone())
            .collect()
    }
}

/// The emulator under test: one router over one shared engine, exactly as the production
/// router mounts this service.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        // A self-managed vector knowledge base binds to an S3 Vectors index, which
        // `CreateKnowledgeBase` resolves in the service that owns it — so the index exists
        // first, as a caller creates it first against AWS.
        crate::vector_store_fixture::seed_index(
            &engine,
            VECTOR_BUCKET,
            VECTOR_INDEX,
            crate::vector_store_fixture::EMBEDDING_DIMENSION,
        );
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, method: &str, uri: &str, body: Value) -> Answer {
        let bytes = Bytes::from(serde_json::to_vec(&body).expect("serialize request body"));
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "bedrock-agent.eu-west-1.amazonaws.com")
            .header("authorization", AUTHORIZATION)
            .header("content-type", "application/json")
            .body(bytes)
            .expect("build the request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let body: Value = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or_else(|error| {
                panic!(
                    "{method} {uri} -> {status} body is not JSON ({error}): {}",
                    String::from_utf8_lossy(&raw)
                )
            })
        };
        Answer { status, body }
    }

    /// Create a knowledge base and answer its minted `knowledgeBaseId`.
    async fn knowledge_base(&self, name: &str) -> String {
        let created = self
            .call(
                "PUT",
                "/knowledgebases/",
                json!({
                    "name": name,
                    "roleArn": KB_ROLE,
                    "knowledgeBaseConfiguration": {
                        "type": "VECTOR",
                        "vectorKnowledgeBaseConfiguration": {
                            "embeddingModelArn": EMBEDDING_MODEL,
                        },
                    },
                    "storageConfiguration": {
                        "type": "S3_VECTORS",
                        "s3VectorsConfiguration": {
                            "vectorBucketArn": VECTOR_BUCKET,
                            "indexName": VECTOR_INDEX,
                        },
                    },
                }),
            )
            .await;
        assert_eq!(
            created.status, 202,
            "case setup: expected CreateKnowledgeBase -> 202, got {created:?}"
        );
        created.body["knowledgeBase"]["knowledgeBaseId"]
            .as_str()
            .expect("a minted knowledgeBaseId")
            .to_string()
    }

    /// Attach a data source holding documents of the kind `content_kind` names and answer
    /// its minted `dataSourceId`.
    async fn data_source(
        &self,
        knowledge_base_id: &str,
        name: &str,
        content_kind: &str,
    ) -> String {
        let mut configuration = json!({ "type": content_kind });
        if content_kind == "S3" {
            configuration["s3Configuration"] =
                json!({ "bucketArn": format!("arn:aws:s3:::{SOURCE_BUCKET}") });
        }
        let created = self
            .call(
                "PUT",
                &format!("/knowledgebases/{knowledge_base_id}/datasources/"),
                json!({ "name": name, "dataSourceConfiguration": configuration }),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case setup: expected CreateDataSource -> 200, got {created:?}"
        );
        created.body["dataSource"]["dataSourceId"]
            .as_str()
            .expect("a minted dataSourceId")
            .to_string()
    }

    async fn ingest(
        &self,
        knowledge_base_id: &str,
        data_source_id: &str,
        documents: Vec<Value>,
    ) -> Answer {
        self.call(
            "PUT",
            &format!("/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}/documents"),
            json!({ "documents": documents }),
        )
        .await
    }

    async fn delete_documents(
        &self,
        knowledge_base_id: &str,
        data_source_id: &str,
        identifiers: Vec<Value>,
    ) -> Answer {
        self.call(
            "POST",
            &format!(
                "/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}\
                 /documents/deleteDocuments"
            ),
            json!({ "documentIdentifiers": identifiers }),
        )
        .await
    }

    /// One `ListKnowledgeBaseDocuments` page: `max_results` and `next_token` are carried
    /// only when the case names them, so a row can also exercise the request that omits
    /// both.
    async fn list_documents(
        &self,
        knowledge_base_id: &str,
        data_source_id: &str,
        max_results: Option<i32>,
        next_token: Option<&str>,
    ) -> Answer {
        let mut body = json!({});
        if let Some(max_results) = max_results {
            body["maxResults"] = json!(max_results);
        }
        if let Some(next_token) = next_token {
            body["nextToken"] = json!(next_token);
        }
        self.call(
            "POST",
            &format!("/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}/documents"),
            body,
        )
        .await
    }

    /// Walk every page of the listing with the page size `max_results` names, following the
    /// `nextToken` each page hands out.
    async fn walk(
        &self,
        knowledge_base_id: &str,
        data_source_id: &str,
        max_results: Option<i32>,
    ) -> Walk {
        let mut entries: Vec<Entry> = Vec::new();
        let mut page_sizes: Vec<usize> = Vec::new();
        let mut pages = 0usize;
        let mut token: Option<String> = None;
        loop {
            let page = self
                .list_documents(
                    knowledge_base_id,
                    data_source_id,
                    max_results,
                    token.as_deref(),
                )
                .await;
            assert_eq!(
                page.status, 200,
                "case paging: expected ListKnowledgeBaseDocuments -> 200, got {page:?}"
            );
            pages += 1;
            page_sizes.push(page.details().len());
            for detail in page.details() {
                entries.push(Entry {
                    identifier: detail["identifier"].clone(),
                    status: detail["status"].as_str().unwrap_or_default().to_string(),
                });
            }
            token = page.next_token();
            if token.is_none() {
                return Walk {
                    entries,
                    page_sizes,
                    pages,
                };
            }
            assert!(
                pages <= 64,
                "case paging: the walk must terminate, got {pages} pages so far \
                 ({entries:?})"
            );
        }
    }

    /// Walk the listing until every one of `identifiers` is enumerated with `status`, or
    /// [`POLL_CAP`] passes: the progression is owed by the CLOCK, so the CONDITION is waited
    /// for rather than a duration — and the whole walk is the condition, so the pages
    /// compared against each other are pages of one converged listing.
    async fn walk_until(
        &self,
        knowledge_base_id: &str,
        data_source_id: &str,
        max_results: Option<i32>,
        identifiers: &[Value],
        status: &str,
    ) -> Walk {
        let deadline = Instant::now() + POLL_CAP;
        loop {
            let walked = self
                .walk(knowledge_base_id, data_source_id, max_results)
                .await;
            let reached = identifiers
                .iter()
                .all(|identifier| walked.status_of(identifier) == Some(status));
            if reached || Instant::now() >= deadline {
                return walked;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Walk the listing until none of `identifiers` is enumerated any more, or [`POLL_CAP`]
    /// passes.
    async fn walk_until_absent(
        &self,
        knowledge_base_id: &str,
        data_source_id: &str,
        max_results: Option<i32>,
        identifiers: &[Value],
    ) -> Walk {
        let deadline = Instant::now() + POLL_CAP;
        loop {
            let walked = self
                .walk(knowledge_base_id, data_source_id, max_results)
                .await;
            let gone = identifiers
                .iter()
                .all(|identifier| walked.status_of(identifier).is_none());
            if gone || Instant::now() >= deadline {
                return walked;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// The id a document of that kind is given: a custom document carries its own id, an S3
/// document is the object at its URI.
fn document_id(content_kind: &str, name: &str) -> String {
    match content_kind {
        "S3" => format!("s3://{SOURCE_BUCKET}/{name}.txt"),
        _ => name.to_string(),
    }
}

/// A document whose content is of the kind `content_kind` names, identified by `id`.
///
/// Source: the `ContentDataSourceType` enum and the `DocumentContent` structure of this
/// service's Smithy model
/// (`smithy_query(query="shape",shape="ContentDataSourceType,DocumentContent")`): the kind
/// names which sibling member carries the document's own content.
fn document_of_kind(content_kind: &str, id: &str) -> Value {
    match content_kind {
        "CUSTOM" => json!({
            "content": {
                "dataSourceType": "CUSTOM",
                "custom": {
                    "customDocumentIdentifier": { "id": id },
                    "sourceType": "IN_LINE",
                    "inlineContent": {
                        "type": "TEXT",
                        "textContent": { "data": "the document's text" },
                    },
                },
            },
        }),
        "S3" => json!({
            "content": {
                "dataSourceType": "S3",
                "s3": { "s3Location": { "uri": id } },
            },
        }),
        other => panic!("no document shape for the content kind {other}"),
    }
}

/// The identifier the store holds a document of that kind under.
///
/// Source: the `DocumentIdentifier` structure of this service's Smithy model
/// (`smithy_query(query="shape",shape="DocumentIdentifier")`).
fn identifier_of_kind(content_kind: &str, id: &str) -> Value {
    match content_kind {
        "CUSTOM" => json!({ "dataSourceType": "CUSTOM", "custom": { "id": id } }),
        "S3" => json!({ "dataSourceType": "S3", "s3": { "uri": id } }),
        other => panic!("no identifier shape for the content kind {other}"),
    }
}

/// How many documents each page of a collection of `total` documents carries at the page
/// size `page_size`, in page order: full pages and then whatever is left over, and one empty
/// page for a collection holding nothing (a listing always answers a page).
fn pages_of(total: usize, page_size: usize) -> Vec<usize> {
    let page_size = page_size.max(1);
    let mut sizes = Vec::new();
    let mut left = total;
    while left > 0 {
        let carried = left.min(page_size);
        sizes.push(carried);
        left -= carried;
    }
    if sizes.is_empty() {
        sizes.push(0);
    }
    sizes
}

/// One row of the table below: a data source holding documents of one kind, a delete over
/// some of them, and the page size the listing is walked with.
#[derive(Debug)]
struct Row {
    /// What this row is, named in every assertion of it.
    case: &'static str,
    /// The kind of content the data source holds, a value of the modelled
    /// `ContentDataSourceType`.
    content_kind: &'static str,
    /// The documents ingested, in the order they are pushed in — deliberately not their
    /// document order.
    ingested: &'static [&'static str],
    /// Which of those documents one delete names.
    deleted: &'static [&'static str],
    /// The `maxResults` the walk asks each page for, or `None` for the request that omits
    /// the member.
    max_results: Option<i32>,
}

/// RULE: a document whose deletion has COMPLETED is one of the documents the collection
/// retrieves, so it holds a position in the collection's document order, counts against the
/// page size the request asked for and is resumed after by the `nextToken` the page hands
/// out — a paged walk reports it under the terminal status of its deletion exactly as it
/// reports a document the data source still holds.
///
/// The rows differ along what the rule generalises over: the kind of content the data source
/// holds (each value of the modelled `ContentDataSourceType`), how many documents it holds,
/// which of them one delete names (the first, one in the middle, several, every one of
/// them), and the page size walked with — the published bounds of the modelled `maxResults`
/// range (1..1000), a size between them, and the member omitted. The ids are ingested out of
/// document order in every row, so what is asserted is the collection's order rather than
/// the order of ingestion.
#[tokio::test]
async fn a_completed_deletion_holds_its_place_in_the_paged_listing() {
    let emulator = Emulator::new();
    let knowledge_base_id = emulator.knowledge_base("deletion-paging-kb").await;

    let rows: Vec<Row> = vec![
        Row {
            case: "one document deleted, one document to a page",
            content_kind: "CUSTOM",
            ingested: &["paged-c", "paged-a", "paged-b"],
            deleted: &["paged-b"],
            max_results: Some(1),
        },
        Row {
            case: "the first document of the order deleted, two to a page",
            content_kind: "CUSTOM",
            ingested: &["paged-d", "paged-a", "paged-c", "paged-b"],
            deleted: &["paged-a"],
            max_results: Some(2),
        },
        Row {
            case: "two of four documents deleted, two to a page",
            content_kind: "CUSTOM",
            ingested: &["paged-b", "paged-d", "paged-a", "paged-c"],
            deleted: &["paged-a", "paged-c"],
            max_results: Some(2),
        },
        Row {
            case: "every document of an S3 data source deleted, one to a page",
            content_kind: "S3",
            ingested: &["paged-b", "paged-a"],
            deleted: &["paged-a", "paged-b"],
            max_results: Some(1),
        },
        Row {
            case: "a page at the range's upper bound",
            content_kind: "CUSTOM",
            ingested: &["paged-c", "paged-a", "paged-b"],
            deleted: &["paged-c"],
            max_results: Some(1000),
        },
        Row {
            case: "maxResults omitted",
            content_kind: "CUSTOM",
            ingested: &["paged-b", "paged-c", "paged-a"],
            deleted: &["paged-b"],
            max_results: None,
        },
    ];

    for (position, row) in rows.into_iter().enumerate() {
        let Row {
            case,
            content_kind,
            ingested: ingested_ids,
            deleted: deleted_ids,
            max_results,
        } = row;
        let data_source_id = emulator
            .data_source(
                &knowledge_base_id,
                &format!("paging-{}-{position}", content_kind.to_lowercase()),
                content_kind,
            )
            .await;
        let ids: Vec<String> = ingested_ids
            .iter()
            .map(|name| document_id(content_kind, name))
            .collect();
        let doomed: Vec<Value> = deleted_ids
            .iter()
            .map(|name| identifier_of_kind(content_kind, &document_id(content_kind, name)))
            .collect();
        // The collection orders one data source's documents by the document's own id, so
        // the expected order is the ingested ids sorted — whatever order they were pushed
        // in.
        let mut ordered_ids = ids.clone();
        ordered_ids.sort();
        let expected_order: Vec<Value> = ordered_ids
            .iter()
            .map(|id| identifier_of_kind(content_kind, id))
            .collect();

        let ingested = emulator
            .ingest(
                &knowledge_base_id,
                &data_source_id,
                ids.iter()
                    .map(|id| document_of_kind(content_kind, id))
                    .collect(),
            )
            .await;
        assert_eq!(
            ingested.status, 202,
            "case {case}: expected IngestKnowledgeBaseDocuments -> 202, got {ingested:?}"
        );
        let indexed = emulator
            .walk_until(
                &knowledge_base_id,
                &data_source_id,
                max_results,
                &expected_order,
                INDEXED,
            )
            .await;
        assert_eq!(
            indexed.entries.len(),
            ids.len(),
            "case {case}: expected the {} ingested document(s) enumerated, got {:?}",
            ids.len(),
            indexed.entries
        );

        let accepted = emulator
            .delete_documents(&knowledge_base_id, &data_source_id, doomed.clone())
            .await;
        assert_eq!(
            accepted.status, 202,
            "case {case}: expected DeleteKnowledgeBaseDocuments -> 202, got {accepted:?}"
        );

        // The clock carries the deletion to its end, and the paged walk is where a client
        // sees that: the deleted document keeps its place in the order, under the terminal
        // status of its deletion.
        let walked = emulator
            .walk_until(
                &knowledge_base_id,
                &data_source_id,
                max_results,
                &doomed,
                NOT_FOUND,
            )
            .await;
        assert_eq!(
            walked.identifiers(),
            expected_order,
            "case {case}: expected the completed deletion(s) in the collection's document \
             order beside the documents still held, got {:?}",
            walked.entries
        );
        for identifier in &doomed {
            assert_eq!(
                walked.status_of(identifier),
                Some(NOT_FOUND),
                "case {case}: expected {NOT_FOUND} for the completed deletion of \
                 {identifier:?}, got {:?}",
                walked.entries
            );
        }
        for identifier in &expected_order {
            if doomed.contains(identifier) {
                continue;
            }
            assert_eq!(
                walked.status_of(identifier),
                Some(INDEXED),
                "case {case}: expected {INDEXED} for the document the delete did not name \
                 ({identifier:?}), got {:?}",
                walked.entries
            );
        }

        // The deletion counts against the page like any other document: the walk takes as
        // many pages as the whole collection needs at this page size, and every page but
        // the last is full.
        let page_size = max_results.map_or(expected_order.len(), |requested| {
            usize::try_from(requested).expect("a positive maxResults")
        });
        assert_eq!(
            walked.page_sizes,
            pages_of(expected_order.len(), page_size),
            "case {case}: expected the completed deletion(s) to count against the page like \
             any other document, so {} document(s) at a page size of {page_size} take those \
             pages; got {} page(s) of {:?}",
            expected_order.len(),
            walked.pages,
            walked.page_sizes
        );
    }
}

/// RULE (the other end of it): once a completed deletion has settled the identity is
/// enumerated no more, so a client walking the pages converges on the documents the data
/// source still holds — in the same order, with the paging bound respected.
#[tokio::test]
async fn a_settled_deletion_leaves_the_paged_listing() {
    let emulator = Emulator::new();
    let knowledge_base_id = emulator.knowledge_base("deletion-settling-paging-kb").await;
    let data_source_id = emulator
        .data_source(&knowledge_base_id, "settling-paging-custom", "CUSTOM")
        .await;

    let ids: Vec<String> = ["settling-c", "settling-a", "settling-b"]
        .iter()
        .map(|name| document_id("CUSTOM", name))
        .collect();
    let ingested = emulator
        .ingest(
            &knowledge_base_id,
            &data_source_id,
            ids.iter()
                .map(|id| document_of_kind("CUSTOM", id))
                .collect(),
        )
        .await;
    assert_eq!(
        ingested.status, 202,
        "case setup: expected IngestKnowledgeBaseDocuments -> 202, got {ingested:?}"
    );

    let doomed = vec![identifier_of_kind("CUSTOM", &ids[1])];
    let survivors: Vec<Value> = vec![
        identifier_of_kind("CUSTOM", &ids[2]),
        identifier_of_kind("CUSTOM", &ids[0]),
    ];
    let all: Vec<Value> = ids
        .iter()
        .map(|id| identifier_of_kind("CUSTOM", id))
        .collect();
    let indexed = emulator
        .walk_until(&knowledge_base_id, &data_source_id, Some(1), &all, INDEXED)
        .await;
    assert_eq!(
        indexed.entries.len(),
        ids.len(),
        "case setup: expected every ingested document enumerated, got {:?}",
        indexed.entries
    );

    let accepted = emulator
        .delete_documents(&knowledge_base_id, &data_source_id, doomed.clone())
        .await;
    assert_eq!(
        accepted.status, 202,
        "case setup: expected DeleteKnowledgeBaseDocuments -> 202, got {accepted:?}"
    );

    let settled = emulator
        .walk_until_absent(&knowledge_base_id, &data_source_id, Some(1), &doomed)
        .await;
    assert_eq!(
        settled.identifiers(),
        survivors,
        "case a settled deletion: expected the walk to converge on the documents the data \
         source still holds, in the collection's document order, got {:?}",
        settled.entries
    );
    assert_eq!(
        settled.page_sizes,
        pages_of(survivors.len(), 1),
        "case a settled deletion: expected one page per remaining document at a page size \
         of 1, got {} page(s) of {:?}",
        settled.pages,
        settled.page_sizes
    );
    for identifier in &survivors {
        assert_eq!(
            settled.status_of(identifier),
            Some(INDEXED),
            "case a settled deletion: expected {INDEXED} for the document the delete did \
             not name ({identifier:?}), got {:?}",
            settled.entries
        );
    }
}
