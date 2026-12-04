// SPDX-License-Identifier: CC0-1.0

//! What a data source whose connector the SERVICE runs settles at, end to end over HTTP.
//!
//! THE RULE UNDER TEST: such a data source is stored in the modelled transient `CREATING`
//! and the CLOCK carries it to the OUTCOME of bringing the connector's connection up — the
//! one status the modelled `DataSource$status` documents as ready for ingestion where the
//! service really reached the source its parameters name, and the modelled `FAILED`, saying
//! why, where it did not. The only source this emulator reaches is a container of the object
//! store it holds, so a connector naming a container nothing holds, or a source of a kind
//! nothing here serves, settles failed; and what the status decides follows from it —
//! `StartIngestionJob` over a data source that does not serve ingestion is the modelled
//! `ConflictException` (409) naming that status, so no job is recorded and
//! `ListIngestionJobs` enumerates none.
//!
//! The rows span what the rule generalises over: which connector the service runs (an object
//! store one, two that read a source of their own), whether the container it names is one
//! this emulator holds, and whether the service runs the connector at all (a self-managed
//! configuration is read by an ingestion job rather than connected to at create time, so it
//! settles ready whatever its bucket).
//!
//! Every assertion goes through the router, so it exercises the real wire path, and every
//! wait is a poll for the CONDITION the clock owes rather than a sleep.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService;
use service_com_amazonaws_s3_amazons3::state::service_state as s3_state;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to the `bedrock` signing name: the routing key this
/// service claims on.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/bedrock/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// The region the source container is held in.
const REGION: &str = "eu-west-1";

/// A role ARN matching the modelled `KnowledgeBaseRoleArn` pattern.
const KB_ROLE: &str =
    "arn:aws:iam::000000000000:role/service-role/AmazonBedrockExecutionRoleForKnowledgeBase";

/// An embedding model ARN matching the modelled `BedrockEmbeddingModelArn`.
const EMBEDDING_MODEL: &str =
    "arn:aws:bedrock:eu-west-1::foundation-model/amazon.titan-embed-text-v2:0";

/// The S3 Vectors store the self-managed knowledge base of this suite binds to.
const VECTOR_BUCKET: &str = "arn:aws:s3vectors:::bucket/connection-outcome-vectors";
const VECTOR_INDEX: &str = "connection-outcome-index";

/// The container this emulator HOLDS, which a connector naming it reaches.
const HELD_BUCKET: &str = "connection-outcome-docs";

/// A container no object store of this emulator holds.
const ABSENT_BUCKET: &str = "connection-outcome-absent";

/// The one `DataSourceStatus` the model documents as ready for ingestion.
const READY: &str = "AVAILABLE";

/// The modelled `DataSourceStatus` of a data source whose creation did not complete.
const FAILED: &str = "FAILED";

/// The modelled transient `DataSourceStatus` a create leaves a connector in while the
/// service brings its connection up.
const CREATING: &str = "CREATING";

/// How long a poll waits for the outcome the CLOCK owes: many times the span the service
/// takes to bring a connection up, so a loaded host converges too, and bounded so a hung
/// poll fails the test rather than hanging the suite.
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
}

/// The emulator under test: one router over one shared engine carrying this service and the
/// object store a connector's source lives in, as the production router mounts them.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        crate::vector_store_fixture::seed_index(
            &engine,
            VECTOR_BUCKET,
            VECTOR_INDEX,
            crate::vector_store_fixture::EMBEDDING_DIMENSION,
        );
        {
            // The container a reachable connector reads, created through Amazon S3's own
            // store — the state a caller's `CreateBucket` leaves behind.
            let state = s3_state(&*engine).expect("the object store on this engine");
            state.lock().create_bucket(HELD_BUCKET, REGION);
        }
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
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

    /// Create the knowledge base `request` describes and answer its minted id.
    async fn knowledge_base(&self, request: Value) -> String {
        let created = self.call("PUT", "/knowledgebases/", Some(request)).await;
        assert_eq!(
            created.status, 202,
            "setup: expected CreateKnowledgeBase -> 202, got {created:?}"
        );
        created.string(&["knowledgeBase", "knowledgeBaseId"])
    }

    async fn create_data_source(&self, knowledge_base_id: &str, request: Value) -> Answer {
        self.call(
            "PUT",
            &format!("/knowledgebases/{knowledge_base_id}/datasources/"),
            Some(request),
        )
        .await
    }

    async fn get_data_source(&self, knowledge_base_id: &str, data_source_id: &str) -> Answer {
        self.call(
            "GET",
            &format!("/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}"),
            None,
        )
        .await
    }

    /// Read the data source back until it reports `wanted`, answering that read. The
    /// CONDITION is what is waited for, not a span of time.
    async fn settles_at(
        &self,
        case: &str,
        knowledge_base_id: &str,
        data_source_id: &str,
        wanted: &str,
    ) -> Answer {
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let fetched = self.get_data_source(knowledge_base_id, data_source_id).await;
            assert_eq!(
                fetched.status, 200,
                "case {case:?}: expected GetDataSource -> 200, got {fetched:?}"
            );
            let reported = fetched.string(&["dataSource", "status"]);
            if reported == wanted {
                return fetched;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the data source to settle at {wanted}, last read \
                 {reported:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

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

    /// How many ingestion jobs the data source holds, read back through `ListIngestionJobs`.
    async fn ingestion_job_count(&self, knowledge_base_id: &str, data_source_id: &str) -> usize {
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
            "expected ListIngestionJobs -> 200, got {listed:?}"
        );
        listed.body["ingestionJobSummaries"]
            .as_array()
            .map(Vec::len)
            .unwrap_or_else(|| panic!("ingestionJobSummaries is a list in {:?}", listed.body))
    }
}

/// A service-managed knowledge base: the kind that runs a managed connector.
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

/// A self-managed vector knowledge base, bound to this suite's own index.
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
            "s3VectorsConfiguration": { "vectorBucketArn": VECTOR_BUCKET, "indexName": VECTOR_INDEX },
        },
    })
}

/// A managed knowledge base connector data source running `connector`, naming `container` as
/// the container its connection reads when the row names one.
fn managed_connector(name: &str, connector: &str, container: Option<&str>) -> Value {
    let mut parameters = json!({ "type": connector, "version": "1" });
    if let Some(container) = container {
        parameters["connectionConfiguration"] = json!({ "bucketName": container });
    }
    json!({
        "name": name,
        "dataSourceConfiguration": {
            "type": "MANAGED_KNOWLEDGE_BASE_CONNECTOR",
            "managedKnowledgeBaseConnectorConfiguration": { "connectorParameters": parameters },
        },
    })
}

/// A self-managed S3 data source over `bucket`: the service connects to nothing for one, so
/// it is ready as soon as it is stored.
fn self_managed_s3(name: &str, bucket: &str) -> Value {
    json!({
        "name": name,
        "dataSourceConfiguration": {
            "type": "S3",
            "s3Configuration": { "bucketArn": format!("arn:aws:s3:::{bucket}") },
        },
    })
}

/// The sentence a start over a data source whose status does not serve ingestion is refused
/// with: the status read from the data source fills the one variable part.
fn blocked_by_status(status: &str) -> String {
    format!("You cannot start an ingestion job on a data source with status {status}.")
}

/// One row: the knowledge base and data source to create, the status the create reports, the
/// status the clock settles the data source at, and whether a start over it is served.
struct Row {
    case: &'static str,
    knowledge_base: Value,
    data_source: Value,
    at_create: &'static str,
    settles_at: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an object-store connector naming a container this emulator holds",
            knowledge_base: managed_knowledge_base("outcome-held-kb"),
            data_source: managed_connector("outcome-held", "S3", Some(HELD_BUCKET)),
            at_create: CREATING,
            settles_at: READY,
        },
        Row {
            case: "an object-store connector naming a container nothing here holds",
            knowledge_base: managed_knowledge_base("outcome-absent-kb"),
            data_source: managed_connector("outcome-absent", "S3", Some(ABSENT_BUCKET)),
            at_create: CREATING,
            settles_at: FAILED,
        },
        Row {
            case: "a SHAREPOINT connector, whose source is no container here",
            knowledge_base: managed_knowledge_base("outcome-sharepoint-kb"),
            data_source: managed_connector("outcome-sharepoint", "SHAREPOINT", None),
            at_create: CREATING,
            settles_at: FAILED,
        },
        Row {
            case: "a CONFLUENCE connector, whose source is no container here either",
            knowledge_base: managed_knowledge_base("outcome-confluence-kb"),
            data_source: managed_connector("outcome-confluence", "CONFLUENCE", None),
            at_create: CREATING,
            settles_at: FAILED,
        },
        Row {
            case: "a self-managed S3 data source over a container nothing here holds",
            knowledge_base: vector_knowledge_base("outcome-self-managed-kb"),
            data_source: self_managed_s3("outcome-self-managed", ABSENT_BUCKET),
            at_create: READY,
            settles_at: READY,
        },
    ]
}

/// RULE: a data source settles at the outcome of bringing its connector's connection up —
/// ready where the service reached the source the connector names, the modelled `FAILED`
/// with its reason where it did not — and an ingestion job over one that does not serve
/// ingestion is refused with the modelled conflict naming that status, leaving no job for
/// `ListIngestionJobs` to enumerate.
#[tokio::test]
async fn a_data_source_settles_at_the_outcome_of_its_connectors_connection() {
    let emulator = Emulator::new();

    for row in rows() {
        let case = row.case;
        let knowledge_base_id = emulator.knowledge_base(row.knowledge_base).await;
        let created = emulator
            .create_data_source(&knowledge_base_id, row.data_source)
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected CreateDataSource -> 200, got {created:?}"
        );
        let data_source_id = created.string(&["dataSource", "dataSourceId"]);
        let reported = created.string(&["dataSource", "status"]);
        assert_eq!(
            reported, row.at_create,
            "case {case:?}: expected the create to report {}, got {reported:?}",
            row.at_create
        );

        // The outcome the CLOCK owes, read back through the service's own reader.
        let settled = emulator
            .settles_at(case, &knowledge_base_id, &data_source_id, row.settles_at)
            .await;
        let reasons = settled.member(&["dataSource", "failureReasons"]);
        if row.settles_at == FAILED {
            assert!(
                reasons
                    .as_array()
                    .is_some_and(|reasons| reasons.iter().any(|reason| reason
                        .as_str()
                        .is_some_and(|reason| !reason.is_empty()))),
                "case {case:?}: a data source whose connection did not come up reports why, \
                 got {reasons:?}"
            );
        } else {
            assert!(
                reasons.is_null(),
                "case {case:?}: nothing failed on this data source, so it reports no reason, \
                 got {reasons:?}"
            );
        }

        // What the settled status decides: whether an ingestion job over the data source is
        // begun at all.
        let answered = emulator
            .start_ingestion_job(&knowledge_base_id, &data_source_id)
            .await;
        let jobs = emulator
            .ingestion_job_count(&knowledge_base_id, &data_source_id)
            .await;
        if row.settles_at == READY {
            assert_eq!(
                answered.status, 202,
                "case {case:?}: a data source ready for ingestion serves the start, got \
                 {answered:?}"
            );
            assert_eq!(
                jobs, 1,
                "case {case:?}: the accepted start leaves exactly one job behind, got {jobs}"
            );
            continue;
        }
        assert_eq!(
            answered.status, 409,
            "case {case:?}: expected the modelled conflict, got {answered:?}"
        );
        assert_eq!(
            answered.body["message"].as_str(),
            Some(blocked_by_status(row.settles_at).as_str()),
            "case {case:?}: expected the sentence naming the data source's own status, got \
             {answered:?}"
        );
        assert_eq!(
            jobs, 0,
            "case {case:?}: a refused start records no job, got {jobs}"
        );
    }
}
