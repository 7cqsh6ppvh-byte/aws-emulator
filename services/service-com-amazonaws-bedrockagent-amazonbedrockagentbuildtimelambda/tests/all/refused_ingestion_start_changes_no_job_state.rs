// SPDX-License-Identifier: CC0-1.0

//! What a start the service REFUSED on the data source's own status leaves
//! behind, end to end over HTTP.
//!
//! THE RULE UNDER TEST: ingestion is served only by a data source in the one
//! modelled `DataSourceStatus` documented as ready for it, and a start refused
//! because the data source is in any other status changes NOTHING about the
//! service's ingestion-job state — no job record and no `clientToken` remembered
//! — so the refusal is the same answer however often, and with whatever token, a
//! caller retries it, and `ListIngestionJobs` keeps enumerating exactly the
//! starts the service accepted. A start the service DID accept is remembered
//! under its `@idempotencyToken` and replayed by a repeat of the same request,
//! whatever status the data source has reached since, so the token bookkeeping
//! belongs to the acceptance alone.
//!
//! The rows span what the rule generalises over: which `clientToken` the start
//! carries (none, one of exactly the modelled minimum length, a hyphenated
//! longer one), how often it is retried, and the status the data source is in
//! when it is issued (the terminal failure a connection that never came up
//! settles at, the transient status a create and an update leave behind, and the
//! one status that serves ingestion).
//!
//! Every assertion goes through the router, so it exercises the real wire path
//! (route matching, model constraint validation, serialization) rather than
//! calling a handler directly, and every wait is a poll for the CONDITION the
//! clock owes rather than a sleep.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_bedrockagent_amazonbedrockagentbuildtimelambda::EmulatedService;
use service_com_amazonaws_s3_amazons3::state::service_state as s3_state;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to the `bedrock` signing name: the
/// routing key this service claims on.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/bedrock/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// The region the source container is held in.
const REGION: &str = "eu-west-1";

/// A role ARN matching the modelled `KnowledgeBaseRoleArn` pattern.
const KB_ROLE: &str =
    "arn:aws:iam::000000000000:role/service-role/AmazonBedrockExecutionRoleForKnowledgeBase";

/// The container this emulator HOLDS, which a connector naming it reaches, so
/// that connection comes up and the data source settles ready for ingestion.
const HELD_BUCKET: &str = "refused-start-state-docs";

/// A container no object store of this emulator holds, so the connection a
/// connector naming it opens never comes up.
const ABSENT_BUCKET: &str = "refused-start-state-absent";

/// The one `DataSourceStatus` the model documents as ready for ingestion.
///
/// Source: this service's Smithy model
/// (`smithy_query(query="shape",shape="DataSourceStatus")`).
const READY: &str = "AVAILABLE";

/// The modelled `DataSourceStatus` of a data source whose creation did not
/// complete.
const FAILED: &str = "FAILED";

/// A `clientToken` of exactly the modelled minimum length (`ClientToken`,
/// len 33..256, pattern `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,256}$`).
///
/// Source: `StartIngestionJob`'s `clientToken` member of this service's Smithy
/// model (`smithy_query(query="operation",operation="StartIngestionJob")`).
const TOKEN_SHORTEST: &str = "RefusedStartTokenOfThirtyThreeAbc";

/// A longer `clientToken` carrying the hyphens the same pattern admits between
/// its alphanumeric runs.
const TOKEN_HYPHENATED: &str = "refused-start-token-with-hyphens-in-it";

/// The fixed text of the `ConflictException` sentence a start refused on a data
/// source whose status does not serve ingestion words; the data source's own
/// current `DataSourceStatus` and a period close it.
const BLOCKED_PREFIX: &str = "You cannot start an ingestion job on a data source with status ";

/// How long a poll waits for an outcome the CLOCK owes: many times the span the
/// service takes to settle a data source, so a loaded host converges too, and
/// bounded so a hung poll fails the test rather than hanging the suite.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long one poll attempt waits before reading again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One HTTP answer from the emulator, parsed.
#[derive(Debug)]
struct Answer {
    status: u16,
    /// The `x-amzn-errortype` header, which a restJson1 client reads before the
    /// body; `None` on a success.
    error_type_header: Option<String>,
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

/// The emulator under test: one router over one shared engine carrying this
/// service and the object store a connector's source lives in, as the production
/// router mounts them.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        {
            // The container a reachable connector reads, created through Amazon
            // S3's own store — the state a caller's `CreateBucket` leaves behind.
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
        let error_type_header = response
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
        Answer {
            status,
            error_type_header,
            body,
        }
    }

    /// Create the service-managed knowledge base a managed connector belongs to
    /// and answer its minted id.
    async fn knowledge_base(&self, case: &str, name: &str) -> String {
        let created = self
            .call(
                "PUT",
                "/knowledgebases/",
                Some(json!({
                    "name": name,
                    "roleArn": KB_ROLE,
                    "knowledgeBaseConfiguration": {
                        "type": "MANAGED",
                        "managedKnowledgeBaseConfiguration": { "embeddingModelType": "MANAGED" },
                    },
                })),
            )
            .await;
        assert_eq!(
            created.status, 202,
            "case {case:?}: expected CreateKnowledgeBase -> 202, got {created:?}"
        );
        created.string(&["knowledgeBase", "knowledgeBaseId"])
    }

    /// Attach one data source to a knowledge base and answer its minted id.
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
            "case {case:?}: expected CreateDataSource -> 200, got {created:?}"
        );
        created.string(&["dataSource", "dataSourceId"])
    }

    /// The whole data source, as the service's own reader reports it.
    async fn get_data_source(&self, knowledge_base_id: &str, data_source_id: &str) -> Answer {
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
        read
    }

    /// The status a read of the data source reports for it.
    async fn data_source_status(&self, knowledge_base_id: &str, data_source_id: &str) -> String {
        self.get_data_source(knowledge_base_id, data_source_id)
            .await
            .string(&["dataSource", "status"])
    }

    /// Read the data source back until it reports `wanted`: the CONDITION the
    /// clock owes is what is waited for, not a span of time.
    async fn settles_at(
        &self,
        case: &str,
        knowledge_base_id: &str,
        data_source_id: &str,
        wanted: &str,
    ) -> Answer {
        let deadline = Instant::now() + POLL_DEADLINE;
        loop {
            let read = self.get_data_source(knowledge_base_id, data_source_id).await;
            let reported = read.string(&["dataSource", "status"]);
            if reported == wanted {
                return read;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the data source to settle at {wanted}, last read \
                 {reported:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// `UpdateDataSource` storing `request` over the data source — the accepted
    /// change the service applies in the transient status it answers with.
    async fn update_data_source(
        &self,
        case: &str,
        knowledge_base_id: &str,
        data_source_id: &str,
        request: Value,
    ) -> String {
        let updated = self
            .call(
                "PUT",
                &format!("/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}"),
                Some(request),
            )
            .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected UpdateDataSource -> 200, got {updated:?}"
        );
        updated.string(&["dataSource", "status"])
    }

    /// `StartIngestionJob` carrying `token` as its `clientToken`, exactly as a
    /// client sends it — whatever the service answers.
    async fn start(
        &self,
        knowledge_base_id: &str,
        data_source_id: &str,
        token: Option<&str>,
    ) -> Answer {
        let request = match token {
            Some(token) => json!({ "clientToken": token }),
            None => json!({}),
        };
        self.call(
            "PUT",
            &format!(
                "/knowledgebases/{knowledge_base_id}/datasources/{data_source_id}\
                 /ingestionjobs/"
            ),
            Some(request),
        )
        .await
    }

    /// The ids `ListIngestionJobs` enumerates for this pair, in the order it
    /// enumerates them: the @required list member is asserted PRESENT — an
    /// omitted member fails here, where counting its entries would not — and the
    /// listing to fit one page.
    async fn listed_job_ids(
        &self,
        case: &str,
        knowledge_base_id: &str,
        data_source_id: &str,
    ) -> Vec<String> {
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
            "case {case:?}: expected ListIngestionJobs -> 200, got {listed:?}"
        );
        let summaries = listed.body["ingestionJobSummaries"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the required ingestionJobSummaries to be present \
                     as a list, got {listed:?}"
                )
            })
            .clone();
        assert!(
            listed.body["nextToken"].is_null(),
            "case {case:?}: expected the whole listing in one page and so no nextToken, got \
             {listed:?}"
        );
        summaries
            .iter()
            .map(|summary| {
                summary["ingestionJobId"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: a summary carries no ingestionJobId: {summary:?}")
                    })
                    .to_string()
            })
            .collect()
    }
}

/// A `MANAGED_KNOWLEDGE_BASE_CONNECTOR` data source whose object-store connector
/// reads `container`: the SERVICE brings that connection up, so the data source
/// settles at the outcome of reaching the container it names.
///
/// Source: the `DataSourceConfiguration` and
/// `ManagedKnowledgeBaseConnectorConfiguration` structures of this service's
/// Smithy model (`smithy_query(query="shape",shape="DataSourceConfiguration")`).
fn object_store_connector(name: &str, container: &str) -> Value {
    json!({
        "name": name,
        "dataSourceConfiguration": {
            "type": "MANAGED_KNOWLEDGE_BASE_CONNECTOR",
            "managedKnowledgeBaseConnectorConfiguration": {
                "connectorParameters": {
                    "type": "S3",
                    "version": "1",
                    "connectionConfiguration": { "bucketName": container },
                },
            },
        },
    })
}

/// Assert `answer` is the modelled conflict a start on a data source in `status`
/// is refused with: the status the data source itself reports closes the
/// sentence, so no value of this test's own appears in it.
fn assert_blocked_by_status(case: &str, status: &str, answer: &Answer) {
    assert_ne!(
        status, READY,
        "case {case:?}: this assertion needs a data source that does not serve ingestion"
    );
    assert_eq!(
        answer.status, 409,
        "case {case:?}: expected HTTP 409, got {answer:?}"
    );
    assert_eq!(
        answer.error_type_header.as_deref(),
        Some("ConflictException"),
        "case {case:?}: expected x-amzn-errortype: ConflictException, got {answer:?}"
    );
    assert_eq!(
        answer.body["message"].as_str(),
        Some(format!("{BLOCKED_PREFIX}{status}.").as_str()),
        "case {case:?}: expected the sentence {BLOCKED_PREFIX:?} closed by the status the data \
         source reports ({status}) and a period, got {answer:?}"
    );
    assert!(
        answer.body["ingestionJob"].is_null(),
        "case {case:?}: a refusal carries no ingestionJob, got {answer:?}"
    );
}

/// RULE: a start refused because the data source's status does not serve
/// ingestion records nothing — neither a job nor the `clientToken` it carried —
/// so every retry is answered the same refusal and the @required listing stays
/// present and empty.
#[tokio::test]
async fn a_start_refused_on_the_data_sources_status_records_neither_job_nor_token() {
    assert_eq!(
        TOKEN_SHORTEST.len(),
        33,
        "this suite's shortest token is exactly the modelled ClientToken minimum length"
    );
    let emulator = Emulator::new();
    let case = "a connector whose connection never came up";
    let knowledge_base_id = emulator.knowledge_base(case, "refused-start-state-kb").await;
    let data_source_id = emulator
        .data_source(
            case,
            &knowledge_base_id,
            object_store_connector("refused-start-state-absent", ABSENT_BUCKET),
        )
        .await;
    // The terminal failure the clock settles a connection nothing here can bring
    // up at, read back through the service's own reader: it is that status, not a
    // literal of this test, that every refusal below has to name.
    let settled = emulator
        .settles_at(case, &knowledge_base_id, &data_source_id, FAILED)
        .await;
    let status = settled.string(&["dataSource", "status"]);

    // Each row issues the same start twice: a refusal remembers no token, so the
    // retry is answered the refusal again rather than replaying a success, and
    // neither attempt leaves a job in the listing.
    let rows: [(&str, Option<&str>); 3] = [
        ("a start carrying no clientToken", None),
        (
            "a start whose clientToken is the modelled minimum length",
            Some(TOKEN_SHORTEST),
        ),
        (
            "a start whose clientToken carries hyphens",
            Some(TOKEN_HYPHENATED),
        ),
    ];
    for (row, token) in rows {
        for attempt in 1..=2 {
            let case = format!("{row}, attempt {attempt}");
            let answered = emulator
                .start(&knowledge_base_id, &data_source_id, token)
                .await;
            assert_blocked_by_status(&case, &status, &answered);
            assert_eq!(
                emulator
                    .listed_job_ids(&case, &knowledge_base_id, &data_source_id)
                    .await,
                Vec::<String>::new(),
                "case {case:?}: a refused start records no job, so the listing is present and \
                 empty"
            );
            // The refusal is a pre-condition on the resource, so it leaves the
            // data source exactly as the clock settled it.
            let reread = emulator
                .data_source_status(&knowledge_base_id, &data_source_id)
                .await;
            assert_eq!(
                reread, status,
                "case {case:?}: expected the refused start to leave the data source in \
                 {status}, got {reread:?}"
            );
        }
    }
}

/// RULE: the `@idempotencyToken` bookkeeping belongs to the ACCEPTANCE alone — a
/// token a refused start carried is still free for the start that the data source
/// does serve, and once an accepted start has been remembered under it, a repeat
/// of that request replays the job it minted whatever status the data source has
/// reached since.
#[tokio::test]
async fn a_client_token_is_consumed_by_the_accepted_start_alone() {
    let emulator = Emulator::new();
    let case = "a connector whose connection comes up";
    let knowledge_base_id = emulator
        .knowledge_base(case, "refused-start-state-held-kb")
        .await;
    let data_source_id = emulator
        .data_source(
            case,
            &knowledge_base_id,
            object_store_connector("refused-start-state-held", HELD_BUCKET),
        )
        .await;

    // Issued while the service is still bringing the connector's connection up:
    // the status the data source reports is read FIRST, so what is asserted is
    // the one outcome that status implies rather than whichever branch the clock
    // happened to have taken.
    let before = emulator
        .data_source_status(&knowledge_base_id, &data_source_id)
        .await;
    let early = emulator
        .start(&knowledge_base_id, &data_source_id, Some(TOKEN_SHORTEST))
        .await;
    if before == READY {
        assert_eq!(
            early.status, 202,
            "case {case:?}: a data source the clock had settled ready serves the start, got \
             {early:?}"
        );
    } else {
        assert_blocked_by_status(case, &before, &early);
        assert_eq!(
            emulator
                .listed_job_ids(case, &knowledge_base_id, &data_source_id)
                .await,
            Vec::<String>::new(),
            "case {case:?}: the refused start records no job"
        );
    }

    // Once the connection has come up the data source serves ingestion, and the
    // token the refused start carried is still free: the start is accepted and
    // mints a job under it.
    let case = "the same clientToken once the data source serves ingestion";
    emulator
        .settles_at(case, &knowledge_base_id, &data_source_id, READY)
        .await;
    let accepted = emulator
        .start(&knowledge_base_id, &data_source_id, Some(TOKEN_SHORTEST))
        .await;
    assert_eq!(
        accepted.status, 202,
        "case {case:?}: expected StartIngestionJob -> 202, got {accepted:?}"
    );
    let minted = accepted.string(&["ingestionJob", "ingestionJobId"]);
    assert_eq!(
        emulator
            .listed_job_ids(case, &knowledge_base_id, &data_source_id)
            .await,
        vec![minted.clone()],
        "case {case:?}: the accepted start is the one job the listing enumerates"
    );

    // An accepted start IS remembered under its token: the repeat reports the job
    // it already minted rather than starting a second one.
    let case = "a repeat of the accepted start";
    let replayed = emulator
        .start(&knowledge_base_id, &data_source_id, Some(TOKEN_SHORTEST))
        .await;
    assert_eq!(
        replayed.status, 202,
        "case {case:?}: expected the replay to be served, got {replayed:?}"
    );
    assert_eq!(
        replayed.string(&["ingestionJob", "ingestionJobId"]),
        minted,
        "case {case:?}: expected the job the acceptance minted, got {replayed:?}"
    );

    // And the replay is what the token decides, ahead of the status gate: an
    // accepted update leaves the data source in the transient status that serves
    // no new start, and the same request is still answered its own job.
    let case = "a repeat of the accepted start while an update is being applied";
    let updating = emulator
        .update_data_source(
            case,
            &knowledge_base_id,
            &data_source_id,
            object_store_connector("refused-start-state-held", HELD_BUCKET),
        )
        .await;
    assert_ne!(
        updating, READY,
        "case {case:?}: expected the accepted update to report the transient status it is \
         applied in, got {updating:?}"
    );
    let after_update = emulator
        .start(&knowledge_base_id, &data_source_id, Some(TOKEN_SHORTEST))
        .await;
    assert_eq!(
        after_update.status, 202,
        "case {case:?}: expected the replay to be served, got {after_update:?}"
    );
    assert_eq!(
        after_update.string(&["ingestionJob", "ingestionJobId"]),
        minted,
        "case {case:?}: expected the job the acceptance minted, got {after_update:?}"
    );
    assert_eq!(
        emulator
            .listed_job_ids(case, &knowledge_base_id, &data_source_id)
            .await,
        vec![minted],
        "case {case:?}: no replay starts a second job, so the listing still enumerates one"
    );
}
