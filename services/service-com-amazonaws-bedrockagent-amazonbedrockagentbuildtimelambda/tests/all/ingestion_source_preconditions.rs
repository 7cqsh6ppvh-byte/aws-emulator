// SPDX-License-Identifier: CC0-1.0

//! Where a document's content and its metadata have to come from, and which
//! data sources an ingestion job can be begun for — end to end over HTTP.
//!
//! Two rules are pinned here, each over a table of inputs:
//!
//! * `IngestKnowledgeBaseDocuments` takes a document whose content is defined
//!   INLINE only when its metadata is defined inline too. A document whose
//!   content travels in the request while its metadata names a source outside it
//!   is refused with the modelled `ValidationException`, and nothing is written
//!   for any document the request carried — so the identifier a refused request
//!   named is still one the data source holds no document for, which a later read
//!   reports as `NOT_FOUND` with no `updatedAt`.
//! * `StartIngestionJob` begins a job only for a data source the service has a
//!   source to read documents FROM. A data source whose documents are pushed in
//!   through the document API instead is refused with the modelled
//!   `ValidationException` naming the kind those documents come from, and no job
//!   is persisted — so `ListIngestionJobs` for it stays present and empty.
//!
//! Every assertion here goes through the router, so it exercises the real wire
//! path (route matching, model constraint validation, serialization) rather than
//! calling a handler directly.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to the `bedrock` signing name: the
/// routing key this service claims on.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/bedrock/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// A role ARN matching the modelled `KnowledgeBaseRoleArn` pattern.
const KB_ROLE: &str =
    "arn:aws:iam::000000000000:role/service-role/AmazonBedrockExecutionRoleForKnowledgeBase";

/// An embedding model ARN matching the modelled `BedrockEmbeddingModelArn`.
const EMBEDDING_MODEL: &str =
    "arn:aws:bedrock:eu-west-1::foundation-model/amazon.titan-embed-text-v2:0";

/// The vector store the self-managed knowledge base here binds to.
const VECTOR_BUCKET: &str = "arn:aws:s3vectors:::bucket/source-preconditions-vectors";

/// The index in [`VECTOR_BUCKET`] that store holds.
const VECTOR_INDEX: &str = "source-preconditions-index";

/// The whole sentence a document whose content is defined inline while its
/// metadata names a source outside the request is refused with: fixed text for
/// this error class, interpolating nothing of the request.
const INLINE_METADATA_SENTENCE: &str =
    "Because your document's content was defined inline, you must also define its metadata \
     inline. Retry your request with the metadata defined inline.";

/// The status the modelled `KnowledgeBaseDocumentDetail$status` documents for a
/// document that "wasn't found"
/// (`smithy_query(query="doc",shape="KnowledgeBaseDocumentDetail",member="status")`).
const NOT_FOUND: &str = "NOT_FOUND";

/// Every status a document pushed into a data source passes through, from the
/// same modelled member: the statuses an ACCEPTED ingestion's document can be
/// reported in.
const INGESTION_STATUSES: [&str; 3] = ["STARTING", "IN_PROGRESS", "INDEXED"];

/// One row of the inline-metadata table: the case name, the data source's type,
/// the document's content, the metadata to attach to it, the identifier the
/// document is stored under, and whether the service takes the document.
type InlineMetadataCase = (
    &'static str,
    &'static str,
    Value,
    Option<Value>,
    Value,
    bool,
);

/// One HTTP answer from the emulator, parsed.
#[derive(Debug)]
struct Answer {
    status: u16,
    /// The restJson1 error shape name, from `x-amzn-errortype` or the body's
    /// `__type`; `None` on a success.
    error_type: Option<String>,
    body: Value,
}

/// The emulator under test: one router over one shared engine, exactly as the
/// production router mounts this service.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        // The self-managed knowledge base here binds to an S3 Vectors index,
        // which `CreateKnowledgeBase` resolves in the service that owns it — so
        // the index is created first, as a caller creates it first against AWS.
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

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> Answer {
        let bytes = body
            .map(|value| Bytes::from(serde_json::to_vec(&value).expect("serialize request body")))
            .unwrap_or_default();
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
        let header_error = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string);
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
        let error_type = header_error.or_else(|| {
            body.get("__type")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        });
        Answer {
            status,
            error_type,
            body,
        }
    }

    /// Create a knowledge base and answer its minted `knowledgeBaseId`.
    async fn knowledge_base(&self, case: &str, request: Value) -> String {
        let created = self.call("PUT", "/knowledgebases/", Some(request)).await;
        assert_eq!(
            created.status, 202,
            "case {case}: expected CreateKnowledgeBase -> 202, got {created:?}"
        );
        created.body["knowledgeBase"]["knowledgeBaseId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: no minted knowledgeBaseId in {created:?}"))
            .to_string()
    }

    /// Attach a data source to `knowledge_base_id` and answer its minted
    /// `dataSourceId`.
    async fn data_source(&self, case: &str, knowledge_base_id: &str, request: Value) -> String {
        let created = self
            .call(
                "PUT",
                &format!("/knowledgebases/{knowledge_base_id}/datasources/"),
                Some(request),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {case}: expected CreateDataSource -> 200, got {created:?}"
        );
        created.body["dataSource"]["dataSourceId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: no minted dataSourceId in {created:?}"))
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
            Some(json!({ "documents": documents })),
        )
        .await
    }

    async fn get_documents(
        &self,
        knowledge_base_id: &str,
        data_source_id: &str,
        identifiers: Vec<Value>,
    ) -> Answer {
        self.call(
            "POST",
            &format!(
                "/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}\
                 /documents/getDocuments"
            ),
            Some(json!({ "documentIdentifiers": identifiers })),
        )
        .await
    }

    async fn start_ingestion_job(&self, knowledge_base_id: &str, data_source_id: &str) -> Answer {
        self.call(
            "PUT",
            &format!(
                "/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}\
                 /ingestionjobs/"
            ),
            Some(json!({ "description": "sync whatever this source offers" })),
        )
        .await
    }

    /// The ingestion jobs `ListIngestionJobs` reports for this pair, asserted to
    /// be the modelled success whose @required list member is PRESENT — an
    /// omitted member fails here, where counting its entries would not.
    async fn listed_jobs(
        &self,
        case: &str,
        knowledge_base_id: &str,
        data_source_id: &str,
    ) -> Vec<Value> {
        let listed = self
            .call(
                "POST",
                &format!(
                    "/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}\
                     /ingestionjobs/"
                ),
                Some(json!({})),
            )
            .await;
        assert_eq!(
            listed.status, 200,
            "case {case}: expected ListIngestionJobs -> 200, got {listed:?}"
        );
        listed.body["ingestionJobSummaries"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {case}: expected the required ingestionJobSummaries present as a \
                     list, got {listed:?}"
                )
            })
            .clone()
    }
}

/// A SELF-MANAGED vector knowledge base: the kind that holds every data source
/// type but the managed connector.
///
/// Source: the `KnowledgeBaseType` enum and the `DataSourceConfiguration`
/// structure of this service's Smithy model
/// (`smithy_query(query="shape",shape="KnowledgeBaseType,DataSourceConfiguration")`).
fn self_managed_knowledge_base(name: &str) -> Value {
    json!({
        "name": name,
        "roleArn": KB_ROLE,
        "knowledgeBaseConfiguration": {
            "type": "VECTOR",
            "vectorKnowledgeBaseConfiguration": { "embeddingModelArn": EMBEDDING_MODEL },
        },
        "storageConfiguration": {
            "type": "S3_VECTORS",
            "s3VectorsConfiguration": {
                "vectorBucketArn": VECTOR_BUCKET,
                "indexName": VECTOR_INDEX,
            },
        },
    })
}

/// A SERVICE-MANAGED knowledge base: the kind that holds managed-connector data
/// sources and no other.
fn managed_knowledge_base(name: &str) -> Value {
    json!({
        "name": name,
        "roleArn": KB_ROLE,
        "knowledgeBaseConfiguration": {
            "type": "MANAGED",
            "managedKnowledgeBaseConfiguration": { "embeddingModelType": "MANAGED" },
        },
    })
}

/// A data source of `data_source_type`, carrying the connection member the model
/// pairs with that kind where it pairs one with it.
///
/// Source: the `DataSourceType` enum and the `DataSourceConfiguration` structure
/// of this service's Smithy model
/// (`smithy_query(query="shape",shape="DataSourceType,DataSourceConfiguration")`),
/// which gives `CUSTOM` and `REDSHIFT_METADATA` no member of their own.
fn data_source_of_type(name: &str, data_source_type: &str) -> Value {
    let configuration = match data_source_type {
        "S3" => json!({
            "type": "S3",
            "s3Configuration": { "bucketArn": "arn:aws:s3:::source-preconditions-docs" },
        }),
        "WEB" => json!({
            "type": "WEB",
            "webConfiguration": {
                "sourceConfiguration": {
                    "urlConfiguration": { "seedUrls": [{ "url": "https://example.com/docs" }] },
                },
            },
        }),
        other => json!({ "type": other }),
    };
    json!({ "name": name, "dataSourceConfiguration": configuration })
}

/// A `MANAGED_KNOWLEDGE_BASE_CONNECTOR` data source running the connector
/// `connector` names, with no coordinates of a source outside the service.
fn managed_connector_data_source(name: &str, connector: &str) -> Value {
    json!({
        "name": name,
        "dataSourceConfiguration": {
            "type": "MANAGED_KNOWLEDGE_BASE_CONNECTOR",
            "managedKnowledgeBaseConnectorConfiguration": {
                "connectorParameters": { "type": connector, "version": "1" },
            },
        },
    })
}

/// A document of a custom data source whose content is defined INLINE as text.
fn inline_text_content(id: &str) -> Value {
    json!({
        "dataSourceType": "CUSTOM",
        "custom": {
            "customDocumentIdentifier": { "id": id },
            "sourceType": "IN_LINE",
            "inlineContent": {
                "type": "TEXT",
                "textContent": { "data": "the handbook, in the request itself" },
            },
        },
    })
}

/// A document of a custom data source whose content is defined INLINE in bytes.
fn inline_byte_content(id: &str) -> Value {
    json!({
        "dataSourceType": "CUSTOM",
        "custom": {
            "customDocumentIdentifier": { "id": id },
            "sourceType": "IN_LINE",
            "inlineContent": {
                "type": "BYTE",
                "byteContent": { "mimeType": "text/plain", "data": "aGVsbG8sIGRvY3VtZW50" },
            },
        },
    })
}

/// A document of a custom data source whose content is read from an S3 object,
/// so it is not defined inline.
fn custom_s3_content(id: &str) -> Value {
    json!({
        "dataSourceType": "CUSTOM",
        "custom": {
            "customDocumentIdentifier": { "id": id },
            "sourceType": "S3_LOCATION",
            "s3Location": { "uri": format!("s3://source-preconditions-docs/{id}.txt") },
        },
    })
}

/// A document of an S3 data source, whose content is the object it names.
fn s3_content(key: &str) -> Value {
    json!({
        "dataSourceType": "S3",
        "s3": { "s3Location": { "uri": format!("s3://source-preconditions-docs/{key}") } },
    })
}

/// Metadata defined INLINE: the attributes travel in the request.
fn inline_metadata() -> Value {
    json!({
        "type": "IN_LINE_ATTRIBUTE",
        "inlineAttributes": [
            { "key": "team", "value": { "type": "STRING", "stringValue": "research" } },
        ],
    })
}

/// Metadata read from a file OUTSIDE the request.
fn s3_metadata() -> Value {
    json!({
        "type": "S3_LOCATION",
        "s3Location": { "uri": "s3://source-preconditions-docs/handbook.metadata.json" },
    })
}

/// One document of a request: its content, and the metadata to attach to it
/// where the row attaches any.
fn document(content: Value, metadata: Option<Value>) -> Value {
    match metadata {
        Some(metadata) => json!({ "content": content, "metadata": metadata }),
        None => json!({ "content": content }),
    }
}

/// The identifier of a custom document.
fn custom_identifier(id: &str) -> Value {
    json!({ "dataSourceType": "CUSTOM", "custom": { "id": id } })
}

/// The identifier of a document of an S3 data source.
fn s3_identifier(key: &str) -> Value {
    json!({
        "dataSourceType": "S3",
        "s3": { "uri": format!("s3://source-preconditions-docs/{key}") },
    })
}

/// Assert `answer` is the modelled `ValidationException` whose message is
/// `sentence`, as a restJson1 client reads a refusal: the status, the error-type
/// header and the sentence together.
fn assert_validation_refusal(case: &str, sentence: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 400,
        "case {case}: expected HTTP 400, got {answer:?}"
    );
    assert_eq!(
        answer.error_type.as_deref(),
        Some("ValidationException"),
        "case {case}: expected the ValidationException error type, got {answer:?}"
    );
    assert_eq!(
        answer.body["message"].as_str(),
        Some(sentence),
        "case {case}: expected the message {sentence:?}, got {answer:?}"
    );
}

/// Assert the data source holds no document under `identifier`: the read reports
/// the identity it was asked about with the status the model gives an identifier
/// nothing is stored for, and with NO `updatedAt` — there is no document to have
/// been updated.
async fn assert_holds_no_document(
    emulator: &Emulator,
    case: &str,
    knowledge_base_id: &str,
    data_source_id: &str,
    identifier: &Value,
) {
    let read = emulator
        .get_documents(knowledge_base_id, data_source_id, vec![identifier.clone()])
        .await;
    assert_eq!(
        read.status, 200,
        "case {case}: expected GetKnowledgeBaseDocuments -> 200, got {read:?}"
    );
    let detail = &read.body["documentDetails"][0];
    assert_eq!(
        detail["status"].as_str(),
        Some(NOT_FOUND),
        "case {case}: expected the status of an identifier nothing is stored for, got {read:?}"
    );
    assert_eq!(
        detail["identifier"], *identifier,
        "case {case}: expected the identity the read asked about, got {read:?}"
    );
    assert!(
        detail["updatedAt"].is_null(),
        "case {case}: a document the data source does not hold has no instant it last \
         changed, got {read:?}"
    );
}

/// Assert the data source holds the document `identifier` names, reported in one
/// of the statuses an accepted ingestion passes through and carrying the instant
/// it last changed.
async fn assert_holds_document(
    emulator: &Emulator,
    case: &str,
    knowledge_base_id: &str,
    data_source_id: &str,
    identifier: &Value,
) {
    let read = emulator
        .get_documents(knowledge_base_id, data_source_id, vec![identifier.clone()])
        .await;
    assert_eq!(
        read.status, 200,
        "case {case}: expected GetKnowledgeBaseDocuments -> 200, got {read:?}"
    );
    let detail = &read.body["documentDetails"][0];
    let status = detail["status"].as_str().unwrap_or_default();
    assert!(
        INGESTION_STATUSES.contains(&status),
        "case {case}: expected a status from {INGESTION_STATUSES:?}, got {read:?}"
    );
    assert!(
        detail["updatedAt"].is_string() || detail["updatedAt"].is_number(),
        "case {case}: an ingested document carries the instant it last changed, got {read:?}"
    );
}

/// RULE: a document whose content is defined INLINE is taken only when its
/// metadata is defined inline too; a document whose content comes from outside
/// the request takes metadata from either place.
///
/// The rows differ along what the rule generalises over: where the content comes
/// from (inline text, inline bytes, an S3 object of a custom data source, the
/// object of an S3 data source) and where the metadata comes from (inline, an S3
/// file, nowhere at all).
#[tokio::test]
async fn inline_content_is_taken_only_with_inline_metadata() {
    let emulator = Emulator::new();
    let knowledge_base_id = emulator
        .knowledge_base("setup", self_managed_knowledge_base("inline-metadata-kb"))
        .await;

    // (case, the data source's type, the document's content, its metadata, the
    // identifier the document is stored under, whether it is taken)
    let cases: Vec<InlineMetadataCase> = vec![
        (
            "inline text content with inline metadata",
            "CUSTOM",
            inline_text_content("inline-with-inline"),
            Some(inline_metadata()),
            custom_identifier("inline-with-inline"),
            true,
        ),
        (
            "inline text content with no metadata at all",
            "CUSTOM",
            inline_text_content("inline-with-none"),
            None,
            custom_identifier("inline-with-none"),
            true,
        ),
        (
            "inline text content with metadata read from a file",
            "CUSTOM",
            inline_text_content("inline-with-s3"),
            Some(s3_metadata()),
            custom_identifier("inline-with-s3"),
            false,
        ),
        (
            "inline byte content with metadata read from a file",
            "CUSTOM",
            inline_byte_content("bytes-with-s3"),
            Some(s3_metadata()),
            custom_identifier("bytes-with-s3"),
            false,
        ),
        (
            "inline byte content with inline metadata",
            "CUSTOM",
            inline_byte_content("bytes-with-inline"),
            Some(inline_metadata()),
            custom_identifier("bytes-with-inline"),
            true,
        ),
        (
            "custom content read from an object, with metadata read from a file",
            "CUSTOM",
            custom_s3_content("object-with-s3"),
            Some(s3_metadata()),
            custom_identifier("object-with-s3"),
            true,
        ),
        (
            "custom content read from an object, with inline metadata",
            "CUSTOM",
            custom_s3_content("object-with-inline"),
            Some(inline_metadata()),
            custom_identifier("object-with-inline"),
            true,
        ),
        (
            "a document of an S3 data source, with metadata read from a file",
            "S3",
            s3_content("s3-with-s3.txt"),
            Some(s3_metadata()),
            s3_identifier("s3-with-s3.txt"),
            true,
        ),
        (
            "a document of an S3 data source, with inline metadata",
            "S3",
            s3_content("s3-with-inline.txt"),
            Some(inline_metadata()),
            s3_identifier("s3-with-inline.txt"),
            true,
        ),
    ];

    for (index, (case, data_source_type, content, metadata, identifier, taken)) in
        cases.into_iter().enumerate()
    {
        let data_source_id = emulator
            .data_source(
                case,
                &knowledge_base_id,
                data_source_of_type(&format!("inline-metadata-ds-{index}"), data_source_type),
            )
            .await;

        let answered = emulator
            .ingest(
                &knowledge_base_id,
                &data_source_id,
                vec![document(content, metadata)],
            )
            .await;

        if taken {
            assert_eq!(
                answered.status, 202,
                "case {case}: expected IngestKnowledgeBaseDocuments -> 202, got {answered:?}"
            );
            assert_holds_document(
                &emulator,
                case,
                &knowledge_base_id,
                &data_source_id,
                &identifier,
            )
            .await;
        } else {
            assert_validation_refusal(case, INLINE_METADATA_SENTENCE, &answered);
            assert_holds_no_document(
                &emulator,
                case,
                &knowledge_base_id,
                &data_source_id,
                &identifier,
            )
            .await;
        }
    }
}

/// RULE: a request carrying one document the service refuses writes NOTHING —
/// the whole batch is refused, whatever position the refused document is in, and
/// the data source holds no document of that request afterwards.
///
/// The rows differ along the position of the refused document in the batch and
/// along how many documents the batch carries.
#[tokio::test]
async fn a_refused_document_leaves_its_whole_batch_unwritten() {
    let emulator = Emulator::new();
    let knowledge_base_id = emulator
        .knowledge_base("setup", self_managed_knowledge_base("inline-batch-kb"))
        .await;

    // (case, how many documents the batch carries, which position is refused)
    let cases: [(&str, usize, usize); 4] = [
        ("the only document of the batch", 1, 0),
        ("the first of three documents", 3, 0),
        ("the middle of three documents", 3, 1),
        ("the last of three documents", 3, 2),
    ];

    for (index, (case, carried, refused_at)) in cases.into_iter().enumerate() {
        let data_source_id = emulator
            .data_source(
                case,
                &knowledge_base_id,
                data_source_of_type(&format!("inline-batch-ds-{index}"), "CUSTOM"),
            )
            .await;
        let ids: Vec<String> = (0..carried)
            .map(|position| format!("batch-{index}-document-{position}"))
            .collect();
        let documents: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(position, id)| {
                let metadata = if position == refused_at {
                    s3_metadata()
                } else {
                    inline_metadata()
                };
                document(inline_text_content(id), Some(metadata))
            })
            .collect();

        let answered = emulator
            .ingest(&knowledge_base_id, &data_source_id, documents)
            .await;
        assert_validation_refusal(case, INLINE_METADATA_SENTENCE, &answered);

        for id in &ids {
            assert_holds_no_document(
                &emulator,
                case,
                &knowledge_base_id,
                &data_source_id,
                &custom_identifier(id),
            )
            .await;
        }
    }
}

/// RULE: `StartIngestionJob` begins a job only for a data source the service has
/// a source to read documents from; a data source whose documents are pushed in
/// through the document API is refused with the modelled `ValidationException`
/// naming the kind those documents come from, and no job is persisted for it —
/// so its listing stays present and empty.
///
/// The rows differ along the kind of data source addressed: the kinds whose
/// documents are pushed in (spelled as the data source's own type, and spelled
/// in the connector a service-managed knowledge base runs) and the kinds that
/// name a source of their own.
#[tokio::test]
async fn an_ingestion_job_is_begun_only_for_a_data_source_with_a_source_to_read() {
    let emulator = Emulator::new();
    let self_managed = emulator
        .knowledge_base("setup", self_managed_knowledge_base("job-source-kb"))
        .await;
    let managed = emulator
        .knowledge_base("setup", managed_knowledge_base("job-source-managed-kb"))
        .await;

    // (case, the knowledge base, the data source request, the kind the refusal
    // names — `None` for a data source a job IS begun for)
    let cases: Vec<(&str, &str, Value, Option<&str>)> = vec![
        (
            "a data source whose own type is the pushed kind",
            self_managed.as_str(),
            data_source_of_type("job-source-custom", "CUSTOM"),
            Some("CUSTOM"),
        ),
        (
            "a managed connector that names no source of its own",
            managed.as_str(),
            managed_connector_data_source("job-source-connector", "CUSTOM"),
            Some("CUSTOM"),
        ),
        (
            "a data source crawled from an object store",
            self_managed.as_str(),
            data_source_of_type("job-source-s3", "S3"),
            None,
        ),
        (
            "a data source whose kind carries no connection member of its own",
            self_managed.as_str(),
            data_source_of_type("job-source-redshift", "REDSHIFT_METADATA"),
            None,
        ),
        (
            "a data source crawled from the web",
            self_managed.as_str(),
            data_source_of_type("job-source-web", "WEB"),
            None,
        ),
    ];

    for (case, knowledge_base_id, data_source_request, refused_type) in cases {
        let data_source_id = emulator
            .data_source(case, knowledge_base_id, data_source_request)
            .await;
        let answered = emulator
            .start_ingestion_job(knowledge_base_id, &data_source_id)
            .await;

        match refused_type {
            Some(data_source_type) => {
                assert_validation_refusal(
                    case,
                    &format!(
                        "{data_source_type} data sources don't support the StartIngestionJob \
                         operation."
                    ),
                    &answered,
                );
                assert_eq!(
                    emulator
                        .listed_jobs(case, knowledge_base_id, &data_source_id)
                        .await,
                    Vec::<Value>::new(),
                    "case {case}: a refused start persists no job, so the listing is empty"
                );
            }
            None => {
                assert_eq!(
                    answered.status, 202,
                    "case {case}: expected StartIngestionJob -> 202, got {answered:?}"
                );
                let started = answered.body["ingestionJob"]["ingestionJobId"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case}: no minted ingestionJobId in {answered:?}")
                    })
                    .to_string();
                let listed = emulator
                    .listed_jobs(case, knowledge_base_id, &data_source_id)
                    .await;
                let ids: Vec<&str> = listed
                    .iter()
                    .map(|summary| summary["ingestionJobId"].as_str().unwrap_or_default())
                    .collect();
                assert_eq!(
                    ids,
                    vec![started.as_str()],
                    "case {case}: the accepted start is the one job the listing enumerates, \
                     got {listed:?}"
                );
            }
        }
    }
}
