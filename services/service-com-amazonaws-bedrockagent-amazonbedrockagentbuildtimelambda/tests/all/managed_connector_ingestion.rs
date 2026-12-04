// SPDX-License-Identifier: CC0-1.0

//! What an ingestion job over a data source the SERVICE connects to its source does, end
//! to end over HTTP.
//!
//! THE RULES UNDER TEST:
//!
//! * a data source whose configuration the service STORED settles in the one status the
//!   modelled `DataSource$status` documents as ready for ingestion once the service reached
//!   the source its connector names, and `StartIngestionJob` over it is accepted;
//! * the source documents a job accounts for are the objects of the container the data
//!   source's stored configuration names — the bucket a self-managed S3 configuration names
//!   in its `bucketArn`, and the bucket a managed knowledge base connector names in the
//!   `connectionConfiguration` its connector parameters carry — so one rule answers for
//!   both kinds of configuration, and the documents are the knowledge base's afterwards;
//! * a data source whose connector names no container this emulator holds has no source for
//!   the service to connect to at all, so its creation does not complete: it settles in the
//!   modelled `FAILED`, saying why, and an ingestion job over it is refused with the
//!   modelled conflict naming that status rather than accepted.
//!
//! The rows span what those rules generalise over: which connector the data source runs,
//! whether its parameters name a container at all, whether that container is one this
//! emulator holds, how many objects it holds, and whether the configuration is the
//! service-run one or the self-managed one.
//!
//! Every assertion here goes through the router, so it exercises the real wire path (route
//! matching, model constraint validation, serialization) rather than calling a handler
//! directly, and every wait is a poll for the CONDITION the clock owes rather than an
//! assertion about how long it took.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService;
use service_com_amazonaws_s3_amazons3::state::{service_state as s3_state, Object};
use smithy_server_runtime::MultiServiceRouter;

use crate::vector_store_fixture::{seed_index, EMBEDDING_DIMENSION};

/// A SigV4 `Authorization` header scoped to the `bedrock` signing name: the routing key
/// this service claims on.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/bedrock/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// The region the source bucket is held in.
const REGION: &str = "eu-west-1";

/// A role ARN matching the modelled `KnowledgeBaseRoleArn` pattern.
const KB_ROLE: &str =
    "arn:aws:iam::000000000000:role/service-role/AmazonBedrockExecutionRoleForKnowledgeBase";

/// An embedding model ARN matching the modelled `BedrockEmbeddingModelArn`, for the
/// self-managed row.
const EMBEDDING_MODEL: &str =
    "arn:aws:bedrock:eu-west-1::foundation-model/amazon.titan-embed-text-v2:0";

/// The vector store the self-managed row's knowledge base binds to.
const VECTOR_BUCKET: &str = "arn:aws:s3vectors:::bucket/managed-connector-ingestion-vectors";

/// The index of [`VECTOR_BUCKET`] that row's knowledge base names.
const INDEX: &str = "managed-connector-ingestion-index";

/// The bucket the data sources of this suite read their documents from.
const SOURCE_BUCKET: &str = "managed-connector-ingestion-docs";

/// A bucket no object store of this emulator holds, so a connector naming it names no
/// container here.
const ABSENT_BUCKET: &str = "managed-connector-ingestion-absent";

/// The one `DataSourceStatus` the model documents as ready for ingestion.
const READY_FOR_INGESTION: &str = "AVAILABLE";

/// The modelled `DataSourceStatus` of a data source whose creation did not complete, which
/// is where one settles whose source the service could not reach.
const CONNECTION_FAILED: &str = "FAILED";

/// The terminal `IngestionJobStatus` of a run that finished.
const JOB_COMPLETE: &str = "COMPLETE";

/// How long a poll waits for a condition the CLOCK owes: many times the spans this service
/// owes, so a loaded machine still converges, and bounded so a hung poll fails the test
/// rather than hanging the suite.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long one poll attempt waits before reading again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One HTTP answer from the emulator, parsed.
#[derive(Debug)]
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The value at a path of the body, or `Value::Null` where the body carries none.
    fn member(&self, path: &[&str]) -> &Value {
        let mut at = &self.body;
        for key in path {
            at = &at[*key];
        }
        at
    }

    fn string(&self, path: &[&str]) -> String {
        self.member(path)
            .as_str()
            .unwrap_or_else(|| panic!("{path:?} is not a string in {:?}", self.body))
            .to_string()
    }

    /// One counter of a job's statistics.
    fn counter(&self, member: &str) -> i64 {
        self.member(&["ingestionJob", "statistics", member])
            .as_i64()
            .unwrap_or_else(|| panic!("statistics.{member} is not a number in {:?}", self.body))
    }
}

/// The emulator under test: one router over one shared engine carrying this service and the
/// object store its ingestion reads, exactly as the production router mounts them.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        seed_index(&engine, VECTOR_BUCKET, INDEX, EMBEDDING_DIMENSION);
        {
            let state = s3_state(&*engine).expect("the object store on this engine");
            state.lock().create_bucket(SOURCE_BUCKET, REGION);
        }
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        Self { router, engine }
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

    /// Hold `body` at `key` of the source bucket, through Amazon S3's own store — the one
    /// map its `PutObject` writes and its `GetObject` reads.
    fn hold_object(&self, key: &str, body: &str) {
        let state = s3_state(&*self.engine).expect("the object store on this engine");
        let written = state.lock().put_object(
            SOURCE_BUCKET,
            key,
            Object::stored(body.as_bytes().to_vec(), Some("text/plain".to_string())),
        );
        assert!(
            written.is_some(),
            "setup: the source document at {key:?} must be stored"
        );
    }

    /// Create the knowledge base `request` describes and answer its minted id.
    async fn knowledge_base(&self, request: Value) -> String {
        let created = self.call("PUT", "/knowledgebases/", Some(request)).await;
        assert_eq!(
            created.status, 202,
            "setup: expected CreateKnowledgeBase -> 202, got {created:?}"
        );
        created.string(&["knowledgeBase", "knowledgeBaseId"])
    }

    /// Attach the data source `request` describes and answer its minted id.
    async fn data_source(&self, knowledge_base_id: &str, request: Value) -> String {
        let created = self
            .call(
                "PUT",
                &format!("/knowledgebases/{knowledge_base_id}/datasources/"),
                Some(request),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "setup: expected CreateDataSource -> 200, got {created:?}"
        );
        created.string(&["dataSource", "dataSourceId"])
    }

    /// The status `GetDataSource` reports for the data source.
    async fn data_source_status(&self, knowledge_base_id: &str, data_source_id: &str) -> String {
        let read = self
            .call(
                "GET",
                &format!("/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}"),
                None,
            )
            .await;
        assert_eq!(
            read.status, 200,
            "expected GetDataSource -> 200, got {read:?}"
        );
        read.string(&["dataSource", "status"])
    }

    /// Read the data source until the plane reports `wanted`, the status this row's
    /// configuration settles at. The CONDITION is what is waited for, not a span of time.
    async fn wait_for_status(
        &self,
        case: &str,
        knowledge_base_id: &str,
        data_source_id: &str,
        wanted: &str,
    ) {
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let reported = self
                .data_source_status(knowledge_base_id, data_source_id)
                .await;
            if reported == wanted {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the data source to reach {wanted}, last read \
                 {reported:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// One `StartIngestionJob` call, as the caller reads it.
    async fn start_ingestion_job(&self, knowledge_base_id: &str, data_source_id: &str) -> Answer {
        self.call(
            "PUT",
            &format!(
                "/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}\
                 /ingestionjobs/"
            ),
            Some(json!({})),
        )
        .await
    }

    /// Start an ingestion job and read it back until the clock has completed it, answering
    /// the completed job as `GetIngestionJob` reports it.
    async fn run_ingestion_job(
        &self,
        case: &str,
        knowledge_base_id: &str,
        data_source_id: &str,
    ) -> Answer {
        let started = self
            .call(
                "PUT",
                &format!(
                    "/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}\
                     /ingestionjobs/"
                ),
                Some(json!({})),
            )
            .await;
        assert_eq!(
            started.status, 202,
            "case {case:?}: expected StartIngestionJob -> 202, got {started:?}"
        );
        let ingestion_job_id = started.string(&["ingestionJob", "ingestionJobId"]);
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let read = self
                .call(
                    "GET",
                    &format!(
                        "/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}\
                         /ingestionjobs/{ingestion_job_id}"
                    ),
                    None,
                )
                .await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: expected GetIngestionJob -> 200, got {read:?}"
            );
            if read.string(&["ingestionJob", "status"]) == JOB_COMPLETE {
                return read;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the clock to complete the job, last read {read:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// The `s3://` URIs `ListKnowledgeBaseDocuments` reports for the data source, sorted.
    async fn document_uris(&self, knowledge_base_id: &str, data_source_id: &str) -> Vec<String> {
        let listed = self
            .call(
                "POST",
                &format!(
                    "/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}/documents"
                ),
                Some(json!({})),
            )
            .await;
        assert_eq!(
            listed.status, 200,
            "expected ListKnowledgeBaseDocuments -> 200, got {listed:?}"
        );
        let mut uris: Vec<String> = listed
            .member(&["documentDetails"])
            .as_array()
            .unwrap_or_else(|| panic!("documentDetails is a list in {:?}", listed.body))
            .iter()
            .map(|detail| {
                detail["identifier"]["s3"]["uri"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        uris.sort();
        uris
    }
}

/// The `s3://` URI of one object of the source bucket, as a knowledge-base document names
/// it.
fn uri(key: &str) -> String {
    format!("s3://{SOURCE_BUCKET}/{key}")
}

/// A service-managed knowledge base request: the kind whose vector store the service
/// provisions, which therefore carries no `storageConfiguration` of its own.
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

/// A self-managed vector knowledge base request, bound to the suite's own index.
fn vector_knowledge_base(name: &str) -> Value {
    json!({
        "name": name,
        "roleArn": KB_ROLE,
        "knowledgeBaseConfiguration": {
            "type": "VECTOR",
            "vectorKnowledgeBaseConfiguration": { "embeddingModelArn": EMBEDDING_MODEL },
        },
        "storageConfiguration": {
            "type": "S3_VECTORS",
            "s3VectorsConfiguration": { "vectorBucketArn": VECTOR_BUCKET, "indexName": INDEX },
        },
    })
}

/// A managed knowledge base connector data source running the connector `connector`, with
/// the connection `connection` names when the row names one.
fn managed_connector(name: &str, connector: &str, connection: Option<Value>) -> Value {
    let mut parameters = json!({ "type": connector, "version": "1" });
    if let Some(connection) = connection {
        parameters["connectionConfiguration"] = connection;
    }
    json!({
        "name": name,
        "dataSourceConfiguration": {
            "type": "MANAGED_KNOWLEDGE_BASE_CONNECTOR",
            "managedKnowledgeBaseConnectorConfiguration": { "connectorParameters": parameters },
        },
    })
}

/// A self-managed S3 data source over `bucket`.
fn self_managed_s3(name: &str, bucket: &str) -> Value {
    json!({
        "name": name,
        "dataSourceConfiguration": {
            "type": "S3",
            "s3Configuration": { "bucketArn": format!("arn:aws:s3:::{bucket}") },
        },
    })
}

/// One row of the ingestion table.
struct Row {
    case: &'static str,
    /// The knowledge base the data source is attached to.
    knowledge_base: Value,
    /// The data source whose source the job enumerates.
    data_source: Value,
    /// The objects the suite's source bucket holds for the row, as `(key, body)`.
    objects: Vec<(&'static str, &'static str)>,
    /// Whether the service REACHES the source the stored configuration names, which is what
    /// decides whether the data source settles ready for ingestion. A row that does not
    /// reach its source runs no job, so it states no `indexed` keys.
    reached: bool,
    /// The keys of the source bucket the job must take in, in URI order — read only for a
    /// row whose source the service reached, which is the only row a job runs for.
    indexed: Vec<&'static str>,
}

/// RULE: a data source settles ready for ingestion once the service reached the source its
/// stored configuration names, and the job started over it accounts for the objects of the
/// container that configuration names — whichever kind of configuration names it — so the
/// documents the knowledge base holds afterwards are exactly those objects. One whose source
/// the service did not reach settles FAILED instead and serves no ingestion at all.
#[tokio::test]
async fn an_ingestion_job_takes_in_the_objects_its_stored_configuration_names() {
    let rows = vec![
        Row {
            case: "a managed S3 connector over a bucket holding one object",
            knowledge_base: managed_knowledge_base("managed-one"),
            data_source: managed_connector(
                "managed-one-source",
                "S3",
                Some(json!({ "bucketName": SOURCE_BUCKET })),
            ),
            objects: vec![("notes/pier.txt", "Pier nine is dredged every spring.")],
            reached: true,
            indexed: vec!["notes/pier.txt"],
        },
        Row {
            case: "a managed S3 connector over a bucket holding three objects",
            knowledge_base: managed_knowledge_base("managed-three"),
            data_source: managed_connector(
                "managed-three-source",
                "S3",
                Some(json!({ "bucketName": SOURCE_BUCKET })),
            ),
            objects: vec![
                ("notes/pier.txt", "Pier nine is dredged every spring."),
                ("notes/crane.txt", "Crane C-4 is inspected every 60 days."),
                ("menu/galley.txt", "The galley serves barley stew on Monday."),
            ],
            reached: true,
            indexed: vec!["menu/galley.txt", "notes/crane.txt", "notes/pier.txt"],
        },
        Row {
            case: "a managed S3 connector naming a bucket no object store holds",
            knowledge_base: managed_knowledge_base("managed-absent"),
            data_source: managed_connector(
                "managed-absent-source",
                "S3",
                Some(json!({ "bucketName": ABSENT_BUCKET })),
            ),
            objects: vec![("notes/pier.txt", "Pier nine is dredged every spring.")],
            reached: false,
            indexed: Vec::new(),
        },
        Row {
            case: "a managed CONFLUENCE connector, whose source is no container here",
            knowledge_base: managed_knowledge_base("managed-confluence"),
            data_source: managed_connector("managed-confluence-source", "CONFLUENCE", None),
            objects: vec![("notes/pier.txt", "Pier nine is dredged every spring.")],
            reached: false,
            indexed: Vec::new(),
        },
        Row {
            case: "a self-managed S3 data source over the same bucket",
            knowledge_base: vector_knowledge_base("self-managed-one"),
            data_source: self_managed_s3("self-managed-source", SOURCE_BUCKET),
            objects: vec![("notes/pier.txt", "Pier nine is dredged every spring.")],
            reached: true,
            indexed: vec!["notes/pier.txt"],
        },
    ];

    for row in rows {
        let emulator = Emulator::new();
        for (key, body) in &row.objects {
            emulator.hold_object(key, body);
        }
        let knowledge_base_id = emulator.knowledge_base(row.knowledge_base).await;
        let data_source_id = emulator
            .data_source(&knowledge_base_id, row.data_source)
            .await;
        if !row.reached {
            // The connection never came up, so the data source settles in the modelled
            // failure status and the start is the conflict that status earns.
            emulator
                .wait_for_status(row.case, &knowledge_base_id, &data_source_id, CONNECTION_FAILED)
                .await;
            let refused = emulator
                .start_ingestion_job(&knowledge_base_id, &data_source_id)
                .await;
            assert_eq!(
                refused.status, 409,
                "case {:?}: expected StartIngestionJob -> 409, got {refused:?}",
                row.case
            );
            assert_eq!(
                refused.body["message"].as_str(),
                Some("You cannot start an ingestion job on a data source with status FAILED."),
                "case {:?}: expected the conflict naming the data source's status, got \
                 {refused:?}",
                row.case
            );
            let held = emulator
                .document_uris(&knowledge_base_id, &data_source_id)
                .await;
            assert!(
                held.is_empty(),
                "case {:?}: a data source no job ran over holds no document, got {held:?}",
                row.case
            );
            continue;
        }
        emulator
            .wait_for_status(row.case, &knowledge_base_id, &data_source_id, READY_FOR_INGESTION)
            .await;

        let completed = emulator
            .run_ingestion_job(row.case, &knowledge_base_id, &data_source_id)
            .await;
        let expected = i64::try_from(row.indexed.len()).expect("a small count");
        assert_eq!(
            completed.counter("numberOfNewDocumentsIndexed"),
            expected,
            "case {:?}: expected {expected} newly indexed documents, got {:?}",
            row.case,
            completed.member(&["ingestionJob", "statistics"])
        );
        assert_eq!(
            completed.counter("numberOfDocumentsScanned"),
            expected,
            "case {:?}: expected {expected} scanned documents, got {:?}",
            row.case,
            completed.member(&["ingestionJob", "statistics"])
        );
        assert_eq!(
            completed.counter("numberOfDocumentsFailed"),
            0,
            "case {:?}: nothing failed on this run, got {:?}",
            row.case,
            completed.member(&["ingestionJob", "statistics"])
        );

        let held = emulator
            .document_uris(&knowledge_base_id, &data_source_id)
            .await;
        let wanted: Vec<String> = row.indexed.iter().map(|key| uri(key)).collect();
        assert_eq!(
            held, wanted,
            "case {:?}: expected the knowledge base to hold exactly the objects the job took \
             in, got {held:?}",
            row.case
        );
    }
}
