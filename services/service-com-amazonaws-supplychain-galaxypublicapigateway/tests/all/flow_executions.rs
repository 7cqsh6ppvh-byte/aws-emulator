// SPDX-License-Identifier: CC0-1.0

//! End-to-end behaviour of `GetDataIntegrationFlowExecution` and of
//! `ListDataIntegrationFlowExecutions`, driven over the real wire path (a restJson1 request
//! through the multi-service router into the mounted service), so every assertion is about
//! what a client observes.
//!
//! RULES under test:
//!
//! * the read reports exactly the flow-execution record the store holds for the addressed
//!   triple — every member of it, and nothing invented for the members a run left absent;
//! * the listing reports exactly the stored runs of the addressed flow, in `executionId`
//!   order, projected the way the single-run read projects them, and pages them with
//!   `maxResults` and an opaque `nextToken`;
//! * the gateway authorizes an instance-scoped call against the INSTANCE before it judges
//!   the request's remaining resource labels, so an `instanceId` naming no instance of this
//!   account is `AccessDeniedException` (HTTP 403) carrying the gateway's authorization
//!   sentence and NOT a not-found and NOT a refusal about a flow name — whatever flow,
//!   execution id or flow-name spelling the request named;
//! * within a live instance, a flow the instance does not hold and an `executionId` that
//!   flow does not hold are each `ResourceNotFoundException` (HTTP 404), with the
//!   sentence of the resource that is missing, and a `flowName` outside its modelled
//!   constraint is `ValidationException` (HTTP 400) naming that member;
//! * the read changes nothing a later caller sees;
//! * a flow WRITE begins the runs the flow's new definition owes — one over each distinct
//!   data-lake dataset the flow comes to read, in progress from that write and settling to
//!   SUCCEEDED when the clock owes it — and a source this service holds no data at begins
//!   none;
//! * a dataset an end names by identifier is resolved against the data lake of the INSTANCE
//!   the call addresses, so an identifier naming a dataset of another instance's lake
//!   resolves to nothing — no `datasetId` on that end and no run over it — exactly as an
//!   identifier the addressed lake holds no dataset under does.
//!
//! The executions the cases read are seeded into the shared store through the same
//! `state::service_state` accessor the handler reads it through: a flow execution is
//! created by the flow RUNNING — the model binds no operation that starts one — so the
//! store is the only producer available to a test of the READ. The read therefore answers
//! from persisted records, which is what every assertion below pins.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_supplychain_galaxypublicapigateway::ops::types::{
    DataIntegrationFlowDatasetSource, DataIntegrationFlowExecutionOutputMetadata,
    DataIntegrationFlowExecutionSourceInfo, DataIntegrationFlowS3Source,
};
use service_com_amazonaws_supplychain_galaxypublicapigateway::state::{
    flow_execution_key, is_modelled_uuid, service_state, DataIntegrationFlowExecutionRecord,
    MAX_FLOW_EXECUTIONS_PER_INSTANCE,
};
use service_com_amazonaws_supplychain_galaxypublicapigateway::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region these cases sign for.
const REGION: &str = "us-east-1";

/// The canonical account id this emulator serves (`engine::emulator_account_id`).
const ACCOUNT: &str = "000000000000";

/// The sentences this service answers these refusals with, written out HERE rather than
/// read from the crate: the wording is the requirement, so a drift in what the handler
/// answers fails this suite instead of travelling with it. The flow's own not-found names
/// the flow and its instance, the two `@httpLabel` members of the flow URI; the
/// execution's names the flow and the run id, the two resource labels of the execution URI.
fn expected_flow_not_found_sentence(flow_name: &str, instance_id: &str) -> String {
    format!("Flow {flow_name} does not exist in instance {instance_id}")
}
fn expected_flow_execution_not_found_sentence(flow_name: &str, execution_id: &str) -> String {
    format!("FlowExecution not found for given flowName: {flow_name} and flowExecutionId: {execution_id}")
}

/// The emulator under test: one engine, one service, driven through the router.
struct Emulator {
    router: MultiServiceRouter,
    /// The SAME engine the service was built from, so a case can seed the execution store
    /// and read it back the way the handler does.
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// Send one request and return its HTTP status and JSON body.
    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let body_bytes = match &body {
            Some(value) => Bytes::from(serde_json::to_vec(value).expect("serialize request body")),
            None => Bytes::new(),
        };
        let credential = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/scn/aws4_request, \
             SignedHeaders=host, Signature=00"
        );
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://scn.{REGION}.amazonaws.com{path}"))
            .header("host", format!("scn.{REGION}.amazonaws.com"))
            .header("authorization", credential)
            .header("content-type", "application/json")
            .body(body_bytes)
            .expect("build the request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let parsed = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                panic!(
                    "{method} {path}: body is not JSON ({error}): {}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        (status, parsed)
    }

    /// A live instance of this account, returning its `instanceId`.
    async fn given_instance(&self) -> String {
        let (status, body) = self.send("POST", "/api/instance", Some(json!({}))).await;
        assert_eq!(
            status, 200,
            "CreateInstance expected 200, got {status} with {body}"
        );
        body["instance"]["instanceId"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateInstance carried no instanceId: {body}"))
            .to_string()
    }

    /// A flow of `instance_id`, created through `CreateDataIntegrationFlow`.
    async fn given_flow(&self, instance_id: &str, name: &str) {
        let (status, body) = self
            .send(
                "PUT",
                &format!(
                    "/api/data-integration/instance/{instance_id}/data-integration-flows/{name}"
                ),
                Some(json!({
                    "sources": [{
                        "sourceType": "S3",
                        "sourceName": "orders",
                        "s3Source": { "bucketName": "supply-landing", "prefix": "orders/" },
                    }],
                    "transformation": { "transformationType": "NONE" },
                    "target": {
                        "targetType": "S3",
                        "s3Target": { "bucketName": "supply-exports", "prefix": "orders/" },
                    },
                })),
            )
            .await;
        assert_eq!(
            status, 200,
            "CreateDataIntegrationFlow expected 200, got {status} with {body}"
        );
    }

    /// Record one run of a flow in the shared store, as the flow running records one.
    fn given_execution(&self, record: DataIntegrationFlowExecutionRecord) {
        let state = service_state(&*self.engine).expect("the supplychain store");
        state.lock().flow_executions.insert(
            flow_execution_key(&record.instance_id, &record.flow_name, &record.execution_id),
            record,
        );
    }

    /// `GetDataIntegrationFlowExecution` for one triple.
    async fn get_execution(
        &self,
        instance_id: &str,
        flow_name: &str,
        execution_id: &str,
    ) -> (u16, Value) {
        self.send(
            "GET",
            &format!(
                "/api-data/data-integration/instance/{instance_id}/data-integration-flows/\
                 {flow_name}/executions/{execution_id}"
            ),
            None,
        )
        .await
    }

    /// `ListDataIntegrationFlowExecutions` for one (instance, flow) pair, with `query` (a
    /// leading `?` included, or `""` for none) appended as the caller sent it.
    async fn list_executions(
        &self,
        instance_id: &str,
        flow_name: &str,
        query: &str,
    ) -> (u16, Value) {
        self.send(
            "GET",
            &format!(
                "/api-data/data-integration/instance/{instance_id}/data-integration-flows/\
                 {flow_name}/executions{query}"
            ),
            None,
        )
        .await
    }

    /// The `executionId`s one page of the listing reported, in the order it reported them.
    async fn listed_ids(&self, instance_id: &str, flow_name: &str, query: &str) -> Vec<String> {
        let (status, body) = self.list_executions(instance_id, flow_name, query).await;
        assert_eq!(
            status, 200,
            "ListDataIntegrationFlowExecutions{query}: expected 200, got {status} with {body}"
        );
        body["flowExecutions"]
            .as_array()
            .unwrap_or_else(|| panic!("the listing carried no flowExecutions array: {body}"))
            .iter()
            .map(|entry| {
                entry["executionId"]
                    .as_str()
                    .unwrap_or_else(|| panic!("a listed run carried no executionId: {entry}"))
                    .to_string()
            })
            .collect()
    }

    /// `DeleteDataIntegrationFlow` for one (instance, flow) pair.
    async fn delete_flow(&self, instance_id: &str, name: &str) -> (u16, Value) {
        self.send(
            "DELETE",
            &format!(
                "/api/data-integration/instance/{instance_id}/data-integration-flows/{name}"
            ),
            None,
        )
        .await
    }

    /// `GetDataIntegrationFlow` for one (instance, flow) pair — the read that reports each
    /// dataset end's identity.
    async fn get_flow(&self, instance_id: &str, name: &str) -> (u16, Value) {
        self.send(
            "GET",
            &format!(
                "/api/data-integration/instance/{instance_id}/data-integration-flows/{name}"
            ),
            None,
        )
        .await
    }

    /// `CreateDataIntegrationFlow` for one (instance, name) pair, with `request` as body.
    async fn create_flow(&self, instance_id: &str, name: &str, request: Value) -> (u16, Value) {
        self.send(
            "PUT",
            &format!(
                "/api/data-integration/instance/{instance_id}/data-integration-flows/{name}"
            ),
            Some(request),
        )
        .await
    }

    /// `UpdateDataIntegrationFlow` for one (instance, name) pair — a PATCH, as the model's
    /// `http` trait binds this operation.
    async fn update_flow(&self, instance_id: &str, name: &str, request: Value) -> (u16, Value) {
        self.send(
            "PATCH",
            &format!(
                "/api/data-integration/instance/{instance_id}/data-integration-flows/{name}"
            ),
            Some(request),
        )
        .await
    }

    /// `CreateDataLakeNamespace` for `name`, asserted to succeed.
    async fn given_namespace(&self, instance_id: &str, name: &str) {
        let (status, body) = self
            .send(
                "PUT",
                &format!("/api/datalake/instance/{instance_id}/namespaces/{name}"),
                Some(json!({})),
            )
            .await;
        assert_eq!(
            status, 200,
            "CreateDataLakeNamespace expected 200, got {status} with {body}"
        );
    }

    /// `CreateDataLakeDataset` for one triple, returning the ARN the create reported — the
    /// identifier a flow source names that dataset by, and the one a run over it reports.
    async fn given_dataset(&self, instance_id: &str, namespace: &str, name: &str) -> String {
        let (status, body) = self
            .send(
                "PUT",
                &format!(
                    "/api/datalake/instance/{instance_id}/namespaces/{namespace}/datasets/{name}"
                ),
                Some(json!({
                    "schema": {
                        "name": "SimSchema",
                        "fields": [{ "name": "id", "type": "STRING", "isRequired": true }],
                    }
                })),
            )
            .await;
        assert_eq!(
            status, 200,
            "CreateDataLakeDataset expected 200, got {status} with {body}"
        );
        body["dataset"]["arn"]
            .as_str()
            .unwrap_or_else(|| panic!("the dataset create carried no arn: {body}"))
            .to_string()
    }

    /// Every run flow `flow_name` of `instance_id` holds IN THE STORE, in `executionId`
    /// order — read through the same accessor the handlers answer from.
    ///
    /// Used where a case is about what a WRITE produced: the store is read without asking
    /// the service for anything, so no clock-owed settlement is materialised by the look and
    /// the case does not depend on how fast the host got there.
    fn stored_runs(
        &self,
        instance_id: &str,
        flow_name: &str,
    ) -> Vec<DataIntegrationFlowExecutionRecord> {
        let state = service_state(&*self.engine).expect("the supplychain store");
        let store = state.lock();
        store
            .flow_executions_from(instance_id, flow_name, "")
            .cloned()
            .collect()
    }

    /// How many runs `instance_id` holds in the store, across all of its flows — the
    /// population [`MAX_FLOW_EXECUTIONS_PER_INSTANCE`] caps.
    fn stored_instance_run_count(&self, instance_id: &str) -> usize {
        let state = service_state(&*self.engine).expect("the supplychain store");
        let store = state.lock();
        store.instance_flow_execution_count(instance_id)
    }
}

/// The error code a refusal envelope carries.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The sentence a refusal envelope carries.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// The sentence the gateway refuses an instance-scoped call naming an unknown instance
/// with — fixed except for the `instanceId` the request carried and the account the
/// request was served for.
fn expected_authorization_failure(instance_id: &str) -> String {
    format!(
        "Authorization Failed (Public). The instanceId {instance_id} does not exist, or does not \
         belong to the account {ACCOUNT}"
    )
}

/// An `executionId` of the modelled `UUID` form for `index`.
fn execution_id(index: u64) -> String {
    format!("{index:08x}-0000-4000-8000-{index:012x}")
}

/// RULE: the read reports exactly the stored run — every member it holds, and nothing for
/// the members a run left absent — and it changes nothing a later caller sees.
#[tokio::test]
async fn a_stored_flow_execution_is_reported_exactly_as_it_was_persisted() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    emulator.given_flow(&instance_id, "orders-flow").await;
    let started = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let ended = started + Duration::from_secs(90);

    // Rows span the shapes a run takes: one still in progress with an S3 source and no end
    // or output, one that succeeded from a dataset source with its output metadata, and one
    // that failed and carries the failure message.
    let rows = vec![
        (
            "a run still in progress",
            DataIntegrationFlowExecutionRecord {
                instance_id: instance_id.clone(),
                flow_name: "orders-flow".to_string(),
                execution_id: execution_id(1),
                status: Some("IN_PROGRESS".to_string()),
                source_info: Some(DataIntegrationFlowExecutionSourceInfo {
                    source_type: "S3".to_string(),
                    s3_source: Some(DataIntegrationFlowS3Source {
                        bucket_name: "supply-landing".to_string(),
                        key: "orders/2026-01-01.csv".to_string(),
                    }),
                    dataset_source: None,
                }),
                message: None,
                start_time: Some(started),
                end_time: None,
                output_metadata: None,
                // Seeded runs are owed no clock transition: these cases are about what the
                // read reports for a run the store already holds, so nothing about them
                // settles while they are being read.
                settle_due: None,
            },
            json!({
                "instanceId": instance_id,
                "flowName": "orders-flow",
                "executionId": execution_id(1),
                "status": "IN_PROGRESS",
                "sourceInfo": {
                    "sourceType": "S3",
                    "s3Source": {
                        "bucketName": "supply-landing",
                        "key": "orders/2026-01-01.csv",
                    },
                },
                "startTime": 1_700_000_000,
                // The S3 object the run read, as the reported `arguments` names it: the
                // member is RECORDED, not modelled (`types/flow_execution_wire.rs`).
                "arguments": {
                    "s3SourceLocations": ["s3://supply-landing/orders/2026-01-01.csv"],
                },
            }),
        ),
        (
            "a run that succeeded from a dataset source",
            DataIntegrationFlowExecutionRecord {
                instance_id: instance_id.clone(),
                flow_name: "orders-flow".to_string(),
                execution_id: execution_id(2),
                status: Some("SUCCEEDED".to_string()),
                source_info: Some(DataIntegrationFlowExecutionSourceInfo {
                    source_type: "DATASET".to_string(),
                    s3_source: None,
                    dataset_source: Some(DataIntegrationFlowDatasetSource {
                        dataset_identifier: format!(
                            "arn:aws:scn:{REGION}:{ACCOUNT}:instance/{instance_id}/namespaces/\
                             default/datasets/shipments"
                        ),
                    }),
                }),
                message: None,
                start_time: Some(started),
                end_time: Some(ended),
                output_metadata: Some(DataIntegrationFlowExecutionOutputMetadata {
                    diagnostic_reports_root_s3_uri: Some(
                        "s3://supply-exports/diagnostics/".to_string(),
                    ),
                }),
                settle_due: None,
            },
            json!({
                "instanceId": instance_id,
                "flowName": "orders-flow",
                "executionId": execution_id(2),
                "status": "SUCCEEDED",
                "sourceInfo": {
                    "sourceType": "DATASET",
                    "datasetSource": {
                        "datasetIdentifier": format!(
                            "arn:aws:scn:{REGION}:{ACCOUNT}:instance/{instance_id}/namespaces/\
                             default/datasets/shipments"
                        ),
                    },
                },
                "startTime": 1_700_000_000,
                "endTime": 1_700_000_090,
                "outputMetadata": {
                    "diagnosticReportsRootS3URI": "s3://supply-exports/diagnostics/",
                },
                // A run whose source is a dataset read no S3 object.
                "arguments": { "s3SourceLocations": [] },
            }),
        ),
        (
            "a run that failed, with its message",
            DataIntegrationFlowExecutionRecord {
                instance_id: instance_id.clone(),
                flow_name: "orders-flow".to_string(),
                execution_id: execution_id(3),
                status: Some("FAILED".to_string()),
                source_info: None,
                message: Some("the source object could not be read".to_string()),
                start_time: Some(started),
                end_time: Some(ended),
                output_metadata: None,
                settle_due: None,
            },
            json!({
                "instanceId": instance_id,
                "flowName": "orders-flow",
                "executionId": execution_id(3),
                "status": "FAILED",
                "message": "the source object could not be read",
                "startTime": 1_700_000_000,
                "endTime": 1_700_000_090,
                "arguments": { "s3SourceLocations": [] },
            }),
        ),
    ];

    for (case, record, expected) in rows {
        let id = record.execution_id.clone();
        emulator.given_execution(record);
        let (status, body) = emulator.get_execution(&instance_id, "orders-flow", &id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} with {body}"
        );
        assert_eq!(
            body.get("flowExecution"),
            Some(&expected),
            "case {case:?}: the read must report exactly the stored run, got {body}"
        );

        // A read is a report: looking again answers identically.
        let (again_status, again_body) = emulator
            .get_execution(&instance_id, "orders-flow", &id)
            .await;
        assert_eq!(
            (again_status, &again_body),
            (status, &body),
            "case {case:?}: a repeated read must answer identically, got {again_body}"
        );
    }
}

/// RULE: an `instanceId` naming no instance of this account is refused by the
/// authorization step — before the flow or the execution is looked up at all — so the
/// answer is 403 `AccessDeniedException` with the gateway's sentence, whatever the rest of
/// the request names.
#[tokio::test]
async fn an_instance_this_account_does_not_hold_is_an_authorization_failure() {
    let emulator = Emulator::new();
    let live = emulator.given_instance().await;
    emulator.given_flow(&live, "orders-flow").await;
    emulator.given_execution(DataIntegrationFlowExecutionRecord {
        instance_id: live.clone(),
        flow_name: "orders-flow".to_string(),
        execution_id: execution_id(1),
        status: Some("SUCCEEDED".to_string()),
        source_info: None,
        message: None,
        start_time: None,
        end_time: None,
        output_metadata: None,
        settle_due: None,
    });

    // Rows differ along WHY the instance is not this account's, and along what the rest of
    // the request names: a flow and execution that exist under the LIVE instance, and ones
    // that exist nowhere.
    let deleted = emulator.given_instance().await;
    let (status, body) = emulator
        .send("DELETE", &format!("/api/instance/{deleted}"), None)
        .await;
    assert_eq!(
        status, 200,
        "DeleteInstance expected 200, got {status} with {body}"
    );
    // An instance is this account's until its accepted deletion settles, so the row about a
    // deleted instance waits for the removal the clock owes.
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let (status, _) = emulator
            .send("GET", &format!("/api/instance/{deleted}"), None)
            .await;
        if status == 404 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the deletion of {deleted} never settled"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let unknown = "00000000-0000-4000-8000-000000000000".to_string();
    for (case, instance_id) in [
        ("an instance nothing created", unknown),
        ("an instance this account deleted", deleted),
    ] {
        for (what, flow_name, id) in [
            ("a flow and execution that exist elsewhere", "orders-flow", execution_id(1)),
            ("a flow and execution that exist nowhere", "sim2real-nonexistent-flow", execution_id(9)),
        ] {
            let (status, body) = emulator.get_execution(&instance_id, flow_name, &id).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (403, "AccessDeniedException"),
                "case {case:?} with {what}: expected 403 AccessDeniedException, got {status} \
                 with {body}"
            );
            assert_eq!(
                error_message(&body),
                expected_authorization_failure(&instance_id),
                "case {case:?} with {what}: the refusal must carry the gateway's authorization \
                 sentence, got {body}"
            );
        }
    }
}

/// RULE: within a live instance, the missing resource is what the refusal names: a flow the
/// instance does not hold is the flow's not-found, naming the flow and its instance, and an
/// `executionId` the flow does not hold is the execution's — each a 404.
#[tokio::test]
async fn a_missing_flow_or_execution_is_the_not_found_of_what_is_missing() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    emulator.given_flow(&instance_id, "orders-flow").await;
    emulator.given_execution(DataIntegrationFlowExecutionRecord {
        instance_id: instance_id.clone(),
        flow_name: "orders-flow".to_string(),
        execution_id: execution_id(1),
        status: Some("SUCCEEDED".to_string()),
        source_info: None,
        message: None,
        start_time: None,
        end_time: None,
        output_metadata: None,
        settle_due: None,
    });

    // Rows: (case, the flow the request names, the execution it names, the sentence).
    let rows = [
        (
            "a flow that was never created",
            "never-created",
            execution_id(1),
            expected_flow_not_found_sentence("never-created", &instance_id),
        ),
        (
            "a flow name one character off a live one",
            "orders-flo",
            execution_id(1),
            expected_flow_not_found_sentence("orders-flo", &instance_id),
        ),
        (
            "a live flow and an execution it does not hold",
            "orders-flow",
            execution_id(2),
            expected_flow_execution_not_found_sentence("orders-flow", &execution_id(2)),
        ),
        (
            "a live flow and the lowest execution id the shape admits",
            "orders-flow",
            "00000000-0000-0000-0000-000000000000".to_string(),
            expected_flow_execution_not_found_sentence(
                "orders-flow",
                "00000000-0000-0000-0000-000000000000",
            ),
        ),
    ];

    for (case, flow_name, id, sentence) in rows {
        let (status, body) = emulator.get_execution(&instance_id, flow_name, &id).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected 404 ResourceNotFoundException, got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            sentence,
            "case {case:?}: the refusal must carry the not-found sentence of the resource \
             that is missing, got {body}"
        );
        assert!(
            error_message(&body).contains(flow_name),
            "case {case:?}: every sentence of this family names the flow the request \
             addressed, got {body}"
        );
    }

    // The run that IS stored is still readable: none of the refusals touched the store.
    let (status, body) = emulator
        .get_execution(&instance_id, "orders-flow", &execution_id(1))
        .await;
    assert_eq!(
        status, 200,
        "case \"the stored run survives\": expected 200, got {status} with {body}"
    );
}

/// RULE: the execution's not-found sentence is a TEMPLATE whose two variable parts are the
/// request's own `flowName` and `executionId` labels, so whatever pair a caller addresses
/// comes back in the sentence verbatim and nothing else of the request or of the store does.
///
/// Rows span the forms those two labels take within their modelled constraints
/// (`smithy_query(query="operation", operation="GetDataIntegrationFlowExecution")`:
/// `flowName` len 1..256 pattern `^[A-Za-z0-9-]+$`, `executionId` the 36-character `UUID`
/// pattern) — both published `flowName` length bounds, mixed case and digits, and execution
/// ids at either end of the hex range as well as an ordinary one.
#[tokio::test]
async fn the_execution_not_found_sentence_echoes_the_flow_name_and_the_execution_id() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;

    // Rows: (case, flowName, executionId). Every flow below is created, so the refusal is
    // the EXECUTION's and not the flow's.
    let rows = [
        ("the shortest flow name the shape admits", "a".to_string(), execution_id(7)),
        (
            "the longest flow name the shape admits",
            "f".repeat(256),
            execution_id(8),
        ),
        (
            "a mixed-case, digit-bearing, hyphenated name",
            "Orders-Flow-2026".to_string(),
            execution_id(9),
        ),
        (
            "the lowest execution id of the hex range",
            "returns-flow".to_string(),
            "00000000-0000-0000-0000-000000000000".to_string(),
        ),
        (
            "the highest execution id of the hex range",
            "returns-flow-2".to_string(),
            "ffffffff-ffff-ffff-ffff-ffffffffffff".to_string(),
        ),
        (
            "an ordinary version-4 execution id",
            "returns-flow-3".to_string(),
            "6f3a1c58-9d2b-4c7e-8a41-2b5d7e9f0c13".to_string(),
        ),
    ];

    for (case, flow_name, id) in rows {
        emulator.given_flow(&instance_id, &flow_name).await;
        let (status, body) = emulator.get_execution(&instance_id, &flow_name, &id).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected 404 ResourceNotFoundException, got {status} with {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            expected_flow_execution_not_found_sentence(&flow_name, &id),
            "case {case:?}: the refusal must render the flowName-and-flowExecutionId \
             template, got {message:?}"
        );
        assert!(
            message.contains(&flow_name) && message.contains(&id),
            "case {case:?}: the sentence must echo both addressed labels, got {message:?}"
        );
        assert!(
            !message.contains(&instance_id),
            "case {case:?}: the sentence names the flow and the run only, got {message:?}"
        );
    }
}

/// RULE: a run is addressed THROUGH its flow, so it does not outlive the flow whose delete
/// removed it: after `DeleteDataIntegrationFlow` every read of one of that flow's runs is
/// the flow's own not-found, and re-creating the name gives a flow holding none of the
/// runs the removed one held.
#[tokio::test]
async fn a_run_does_not_outlive_the_flow_whose_delete_removed_it() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;

    // Two flows of one instance, each holding runs, so the delete has a flow to leave
    // alone as well as one to remove.
    for flow_name in ["orders-flow", "returns-flow"] {
        emulator.given_flow(&instance_id, flow_name).await;
        for index in [1, 2] {
            emulator.given_execution(DataIntegrationFlowExecutionRecord {
                instance_id: instance_id.clone(),
                flow_name: flow_name.to_string(),
                execution_id: execution_id(index),
                status: Some("SUCCEEDED".to_string()),
                source_info: None,
                message: None,
                start_time: None,
                end_time: None,
                output_metadata: None,
                settle_due: None,
            });
        }
    }

    let (status, body) = emulator.delete_flow(&instance_id, "orders-flow").await;
    assert_eq!(
        status, 200,
        "case \"the delete\": expected 200, got {status} with {body}"
    );

    // Rows: each (flow, run) pair that existed before the delete, and what the read
    // answers for it now.
    for (case, flow_name, index, expected) in [
        ("a run of the deleted flow", "orders-flow", 1, 404),
        ("its second run", "orders-flow", 2, 404),
        ("a run of the flow left alone", "returns-flow", 1, 200),
        ("its second run", "returns-flow", 2, 200),
    ] {
        let (status, body) = emulator
            .get_execution(&instance_id, flow_name, &execution_id(index))
            .await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected {expected}, got {status} with {body}"
        );
        if expected == 404 {
            assert_eq!(
                error_message(&body),
                expected_flow_not_found_sentence(flow_name, &instance_id),
                "case {case:?}: the refusal must name the flow that is missing, got {body}"
            );
        }
    }

    // The name is free again, and the flow created under it holds none of the removed
    // flow's runs: the read is the EXECUTION's not-found, not the flow's.
    emulator.given_flow(&instance_id, "orders-flow").await;
    for index in [1, 2] {
        let (status, body) = emulator
            .get_execution(&instance_id, "orders-flow", &execution_id(index))
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case \"re-created flow, run {index}\": expected 404 ResourceNotFoundException, \
             got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            expected_flow_execution_not_found_sentence("orders-flow", &execution_id(index)),
            "case \"re-created flow, run {index}\": a run of the removed flow must not come \
             back, got {body}"
        );
    }
}

/// Seed `count` runs of `flow_name`, ids `execution_id(1)`..=`execution_id(count)`, and
/// report those ids in the order the store holds them.
fn seed_runs(emulator: &Emulator, instance_id: &str, flow_name: &str, count: u64) -> Vec<String> {
    (1..=count)
        .map(|index| {
            let id = execution_id(index);
            emulator.given_execution(DataIntegrationFlowExecutionRecord {
                instance_id: instance_id.to_string(),
                flow_name: flow_name.to_string(),
                execution_id: id.clone(),
                status: Some("SUCCEEDED".to_string()),
                source_info: None,
                message: None,
                start_time: None,
                end_time: None,
                output_metadata: None,
                settle_due: None,
            });
            id
        })
        .collect()
}

/// RULE: the listing reports exactly the stored runs of the ADDRESSED flow — none of another
/// flow's — in `executionId` order, and each entry is the projection the single-run read
/// reports for the same run. A flow that has never run lists nothing; neither call changes
/// what a later caller sees.
#[tokio::test]
async fn the_listing_reports_the_addressed_flows_runs_as_the_single_run_read_projects_them() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    for flow_name in ["orders-flow", "returns-flow", "quiet-flow"] {
        emulator.given_flow(&instance_id, flow_name).await;
    }
    // Rows differ along how many runs the addressed flow holds: several, one, and none.
    let orders = seed_runs(&emulator, &instance_id, "orders-flow", 3);
    let returns = seed_runs(&emulator, &instance_id, "returns-flow", 1);

    for (case, flow_name, expected) in [
        ("a flow holding several runs", "orders-flow", orders),
        ("a flow holding one run", "returns-flow", returns),
        ("a flow that has never run", "quiet-flow", Vec::new()),
    ] {
        let (status, body) = emulator.list_executions(&instance_id, flow_name, "").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status} with {body}"
        );
        let listed = emulator.listed_ids(&instance_id, flow_name, "").await;
        assert_eq!(
            listed, expected,
            "case {case:?}: expected the flow's own runs in executionId order {expected:?}, \
             got {listed:?}"
        );
        assert!(
            body.get("nextToken").is_none(),
            "case {case:?}: a page that holds every remaining run carries no token, got {body}"
        );

        // Every entry is the single-run read's projection of the same stored record.
        for id in &expected_ids(&body) {
            let (read_status, read_body) = emulator.get_execution(&instance_id, flow_name, id).await;
            assert_eq!(
                read_status, 200,
                "case {case:?}, run {id}: expected 200 from the read, got {read_status} with \
                 {read_body}"
            );
            let listed_entry = body["flowExecutions"]
                .as_array()
                .and_then(|entries| {
                    entries
                        .iter()
                        .find(|entry| entry["executionId"].as_str() == Some(id.as_str()))
                })
                .unwrap_or_else(|| panic!("case {case:?}: the listing dropped run {id}: {body}"));
            assert_eq!(
                Some(listed_entry),
                read_body.get("flowExecution"),
                "case {case:?}, run {id}: a listed entry must be the read's projection, got \
                 {listed_entry}"
            );
        }

        // A listing is a report: looking again answers identically.
        let (again_status, again_body) = emulator.list_executions(&instance_id, flow_name, "").await;
        assert_eq!(
            (again_status, &again_body),
            (status, &body),
            "case {case:?}: a repeated listing must answer identically, got {again_body}"
        );
    }
}

/// The `executionId`s a listing body carries, in the order it carries them.
fn expected_ids(body: &Value) -> Vec<String> {
    body["flowExecutions"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry["executionId"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: `maxResults` bounds ONE page and `nextToken` resumes the next exactly where the
/// previous stopped, so paging a flow's runs at any admitted page size yields every run once,
/// in `executionId` order, and the last page carries no token.
///
/// Rows span the published range of `DataIntegrationFlowExecutionMaxResults`
/// (`smithy_query(query="shape", shape="DataIntegrationFlowExecutionMaxResults")`:
/// `@range(min: 1, max: 20)`, `@default(10)`) — both bounds, sizes that do and do not divide
/// the run count, a size larger than the count, and the default that applies when the member
/// is absent.
#[tokio::test]
async fn the_listing_pages_the_flows_runs_at_every_admitted_page_size() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    emulator.given_flow(&instance_id, "orders-flow").await;
    let all = seed_runs(&emulator, &instance_id, "orders-flow", 7);

    // Rows: (case, the query the caller sends, the page size it asks for).
    let rows = [
        ("the smallest page the shape admits", "?maxResults=1", 1),
        ("a page size that does not divide the run count", "?maxResults=2", 2),
        ("a page size that divides it exactly", "?maxResults=7", 7),
        ("the largest page the shape admits", "?maxResults=20", 20),
        ("no maxResults at all, so the modelled default", "", 10),
    ];

    for (case, query, size) in rows {
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        // At most one page per run, plus one: a loop that cannot terminate is a failure of
        // the rule, not a reason to spin.
        for _ in 0..=all.len() {
            let page_query = match &token {
                Some(value) => format!("{query}{}nextToken={value}", separator(query)),
                None => query.to_string(),
            };
            let (status, body) = emulator
                .list_executions(&instance_id, "orders-flow", &page_query)
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status} with {body}"
            );
            let page = expected_ids(&body);
            assert!(
                !page.is_empty() && page.len() <= size,
                "case {case:?}: a page must hold between one and {size} runs, got {page:?}"
            );
            seen.extend(page);
            token = body
                .get("nextToken")
                .and_then(Value::as_str)
                .map(str::to_string);
            if token.is_none() {
                break;
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: paging must terminate, still holding a token after {} pages",
            all.len() + 1
        );
        assert_eq!(
            seen, all,
            "case {case:?}: paging must yield every run once in executionId order, got {seen:?}"
        );
    }
}

/// `?` or `&`, whichever continues `query`.
fn separator(query: &str) -> &'static str {
    if query.is_empty() {
        "?"
    } else {
        "&"
    }
}

/// RULE: `maxResults` is held to the range its shape declares, and a value outside it is
/// `ValidationException` (HTTP 400) naming that member — the declared constraint of a member
/// the request carries, judged before the store is read.
///
/// Rows are each published bound of `DataIntegrationFlowExecutionMaxResults`
/// (`@range(min: 1, max: 20)`) and one past each.
#[tokio::test]
async fn a_max_results_outside_the_published_range_is_refused_about_that_member() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    emulator.given_flow(&instance_id, "orders-flow").await;
    seed_runs(&emulator, &instance_id, "orders-flow", 2);

    // Rows: (case, the maxResults sent, the expected status).
    for (case, value, expected) in [
        ("the published minimum", "1", 200),
        ("the published maximum", "20", 200),
        ("one below the minimum", "0", 400),
        ("one above the maximum", "21", 400),
    ] {
        let (status, body) = emulator
            .list_executions(&instance_id, "orders-flow", &format!("?maxResults={value}"))
            .await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected {expected}, got {status} with {body}"
        );
        if expected == 400 {
            assert_eq!(
                (error_code(&body).as_str(), error_message(&body).as_str()),
                (
                    "ValidationException",
                    format!(
                        "1 validation error detected: Value at 'maxResults' failed to satisfy \
                         constraint: Member must have value {} than or equal to {}",
                        if value == "0" { "greater" } else { "less" },
                        if value == "0" { 1 } else { 20 }
                    )
                    .as_str()
                ),
                "case {case:?}: the refusal must name maxResults and its bound, got {body}"
            );
        }
    }
}

/// RULE (the one this suite's listing cases exist for): the gateway authorizes an
/// instance-scoped call against the INSTANCE before it judges the request's remaining
/// resource labels, so an `instanceId` naming no instance of this account is 403
/// `AccessDeniedException` carrying the gateway's authorization sentence — never a refusal
/// about the flow NAME, whatever that name is spelled like.
///
/// Rows cross WHY the instance is not this account's with the form of the `flowName` label:
/// a name the modelled expression admits (`smithy_query(query="shape",
/// shape="DataIntegrationFlowName")`: `@length(min: 1, max: 256)`, `@pattern
/// ^[A-Za-z0-9-]+$`), names outside that expression, and one past the published maximum
/// length.
#[tokio::test]
async fn an_unknown_instance_is_an_authorization_failure_whatever_flow_name_the_listing_names() {
    let emulator = Emulator::new();
    let live = emulator.given_instance().await;
    emulator.given_flow(&live, "orders-flow").await;
    seed_runs(&emulator, &live, "orders-flow", 1);

    // The second row's instance was this account's until its accepted deletion settled.
    let deleted = emulator.given_instance().await;
    let (status, body) = emulator
        .send("DELETE", &format!("/api/instance/{deleted}"), None)
        .await;
    assert_eq!(
        status, 200,
        "DeleteInstance expected 200, got {status} with {body}"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let (status, _) = emulator
            .send("GET", &format!("/api/instance/{deleted}"), None)
            .await;
        if status == 404 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the deletion of {deleted} never settled"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let too_long = "f".repeat(257);
    for (case, instance_id) in [
        (
            "an instance nothing created",
            "00000000-0000-4000-8000-000000000000".to_string(),
        ),
        ("an instance this account deleted", deleted),
    ] {
        for (what, flow_name) in [
            ("a flow that exists under the live instance", "orders-flow"),
            ("a name the expression admits but nothing created", "never-created"),
            ("a name carrying an underscore", "orders_flow"),
            ("a name carrying a dot", "orders.flow"),
            ("a name carrying a plus", "orders+flow"),
            ("a name past the published maximum length", too_long.as_str()),
        ] {
            for query in ["", "?maxResults=1", "?nextToken=zz"] {
                let (status, body) = emulator
                    .list_executions(&instance_id, flow_name, query)
                    .await;
                assert_eq!(
                    (status, error_code(&body).as_str()),
                    (403, "AccessDeniedException"),
                    "case {case:?} with {what} and query {query:?}: expected 403 \
                     AccessDeniedException, got {status} with {body}"
                );
                let message = error_message(&body);
                assert_eq!(
                    message,
                    expected_authorization_failure(&instance_id),
                    "case {case:?} with {what} and query {query:?}: the refusal must carry the \
                     gateway's authorization sentence, got {message:?}"
                );
                assert!(
                    !message.contains("flowName") && !message.contains("nextToken"),
                    "case {case:?} with {what} and query {query:?}: the refusal must not send \
                     the caller to correct another member, got {message:?}"
                );
            }
        }
    }
}

/// RULE: inside an AUTHORIZED instance the `flowName` label is still held to its modelled
/// constraint, so a name outside it is `ValidationException` (HTTP 400) naming that member —
/// authorizing the instance first moves WHEN the name is judged, not whether it is.
///
/// Rows span the forms of `DataIntegrationFlowName` (`@length(min: 1, max: 256)`, `@pattern
/// ^[A-Za-z0-9-]+$`): the published length bounds, one past the maximum, and names outside
/// the expression.
#[tokio::test]
async fn inside_a_live_instance_a_flow_name_outside_the_modelled_constraint_is_refused() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    let longest = "f".repeat(256);
    for flow_name in ["a", longest.as_str(), "Orders-Flow-2026"] {
        emulator.given_flow(&instance_id, flow_name).await;
    }

    let pattern_clause = "1 validation error detected: Value at 'flowName' failed to satisfy \
                          constraint: Member must satisfy regular expression pattern: \
                          [A-Za-z0-9-]+";
    let length_clause = "1 validation error detected: Value at 'flowName' failed to satisfy \
                         constraint: Member must have length less than or equal to 256";
    let too_long = "f".repeat(257);

    // Rows: (case, the flowName sent, the expected status, the expected sentence).
    let rows: Vec<(&str, &str, u16, Option<&str>)> = vec![
        ("the shortest name the shape admits", "a", 200, None),
        ("the longest name the shape admits", longest.as_str(), 200, None),
        (
            "a mixed-case, digit-bearing, hyphenated name",
            "Orders-Flow-2026",
            200,
            None,
        ),
        (
            "one character past the longest name",
            too_long.as_str(),
            400,
            Some(length_clause),
        ),
        (
            "a name carrying an underscore",
            "orders_flow",
            400,
            Some(pattern_clause),
        ),
        ("a name carrying a dot", "orders.flow", 400, Some(pattern_clause)),
        ("a name carrying a plus", "orders+flow", 400, Some(pattern_clause)),
    ];

    for (case, flow_name, expected, sentence) in rows {
        let (status, body) = emulator.list_executions(&instance_id, flow_name, "").await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected {expected}, got {status} with {body}"
        );
        if let Some(sentence) = sentence {
            assert_eq!(
                (error_code(&body).as_str(), error_message(&body).as_str()),
                ("ValidationException", sentence),
                "case {case:?}: the refusal must name flowName and the constraint it broke, \
                 got {body}"
            );
        }
    }

    // The IDENTIFIER label is judged before the instance is authorized, so an `instanceId`
    // outside the modelled `UUID` form is refused about that member and not as an
    // authorization failure.
    let (status, body) = emulator.list_executions("not-a-uuid", "orders_flow", "").await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case \"a malformed instanceId\": expected 400 ValidationException, got {status} with \
         {body}"
    );
    assert!(
        error_message(&body).contains("'instanceId'"),
        "case \"a malformed instanceId\": the refusal must name instanceId, got {body}"
    );
}

/// RULE: a run is addressed THROUGH its flow, so a flow the instance does not hold has no
/// runs to list: the listing reports that flow's own not-found (HTTP 404), the same sentence
/// the single-run read states for the same missing flow, rather than an empty page.
#[tokio::test]
async fn a_flow_the_instance_does_not_hold_has_no_runs_to_list() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    emulator.given_flow(&instance_id, "orders-flow").await;
    seed_runs(&emulator, &instance_id, "orders-flow", 1);

    // Rows differ along how the named flow misses: never created, one character off a live
    // one, and a live one the delete removed.
    emulator.given_flow(&instance_id, "returns-flow").await;
    let (status, body) = emulator.delete_flow(&instance_id, "returns-flow").await;
    assert_eq!(
        status, 200,
        "DeleteDataIntegrationFlow expected 200, got {status} with {body}"
    );

    for (case, flow_name) in [
        ("a flow that was never created", "never-created"),
        ("a flow name one character off a live one", "orders-flo"),
        ("a flow the delete removed", "returns-flow"),
    ] {
        let (status, body) = emulator.list_executions(&instance_id, flow_name, "").await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected 404 ResourceNotFoundException, got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            expected_flow_not_found_sentence(flow_name, &instance_id),
            "case {case:?}: the refusal must carry the flow's own not-found sentence, got {body}"
        );
    }

    // The flow that IS there still lists its run: none of the refusals touched the store.
    let listed = emulator.listed_ids(&instance_id, "orders-flow", "").await;
    assert_eq!(
        listed,
        vec![execution_id(1)],
        "case \"the live flow survives\": expected its one run, got {listed:?}"
    );
}

/// RULE: a `nextToken` is a boundary for the QUERY it was cut from, so a value this listing
/// did not issue for this instance and flow is `ValidationException` (HTTP 400) rather than a
/// silently truncated or restarted page.
#[tokio::test]
async fn a_next_token_this_query_did_not_issue_is_refused() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    let other_instance = emulator.given_instance().await;
    for flow_name in ["orders-flow", "returns-flow"] {
        emulator.given_flow(&instance_id, flow_name).await;
        seed_runs(&emulator, &instance_id, flow_name, 2);
    }
    emulator.given_flow(&other_instance, "orders-flow").await;
    seed_runs(&emulator, &other_instance, "orders-flow", 2);

    let (status, body) = emulator
        .list_executions(&instance_id, "orders-flow", "?maxResults=1")
        .await;
    assert_eq!(
        status, 200,
        "the first page expected 200, got {status} with {body}"
    );
    let token = body["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("the truncated page carried no nextToken: {body}"))
        .to_string();

    // Rows differ along WHOSE boundary the token is: this query's, another flow's of the
    // same instance, another instance's same-named flow, and values no listing ever issued.
    let rows: Vec<(&str, String, &str, u16)> = vec![
        ("the token this query issued", instance_id.clone(), "orders-flow", 200),
        (
            "the same token handed to another flow of the instance",
            instance_id.clone(),
            "returns-flow",
            400,
        ),
        (
            "the same token handed to another instance's same-named flow",
            other_instance.clone(),
            "orders-flow",
            400,
        ),
    ];
    for (case, instance, flow_name, expected) in rows {
        let (status, body) = emulator
            .list_executions(&instance, flow_name, &format!("?nextToken={token}"))
            .await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected {expected}, got {status} with {body}"
        );
        if expected == 400 {
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?}: expected ValidationException, got {body}"
            );
        }
    }

    // Values no listing ever issued, differing along the form they take.
    for (case, value) in [
        ("a value that is not hex at all", "not-a-token"),
        ("hex that decodes to another service's stamp", "73636e3a313a78"),
        (
            "this listing's stamp with a resume key outside the UUID form",
            &::hex::encode(format!(
                "scn:1:data-integration-flow-execution:{instance_id}:orders-flow:nope"
            )),
        ),
    ] {
        let (status, body) = emulator
            .list_executions(&instance_id, "orders-flow", &format!("?nextToken={value}"))
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {body}"
        );
    }
}

/// One `DATASET` source named `source_name` reading the dataset `identifier` names.
fn dataset_source(source_name: &str, identifier: &str) -> Value {
    json!({
        "sourceType": "DATASET",
        "sourceName": source_name,
        "datasetSource": { "datasetIdentifier": identifier },
    })
}

/// One `S3` source named `source_name`: a bucket and a PREFIX, which is all a flow's own
/// configuration carries about an S3 end — never an object key.
fn s3_flow_source(source_name: &str) -> Value {
    json!({
        "sourceType": "S3",
        "sourceName": source_name,
        "s3Source": { "bucketName": "supply-landing", "prefix": "orders/" },
    })
}

/// A flow definition over `sources`, with the pipeline's other two ends held constant: the
/// rows of the tables below differ only in what the flow READS.
fn flow_request(sources: Vec<Value>) -> Value {
    json!({
        "sources": sources,
        "transformation": { "transformationType": "NONE" },
        "target": {
            "targetType": "S3",
            "s3Target": { "bucketName": "supply-exports", "prefix": "orders/" },
        },
    })
}

/// The dataset identifier each run of a flow reports, in `datasetIdentifier` order: a run is
/// held under its own `executionId`, which is no order the sources were given in.
fn run_datasets(runs: &[DataIntegrationFlowExecutionRecord]) -> Vec<String> {
    let mut named: Vec<String> = runs
        .iter()
        .filter_map(|record| {
            record
                .source_info
                .as_ref()
                .and_then(|info| info.dataset_source.as_ref())
                .map(|source| source.dataset_identifier.clone())
        })
        .collect();
    named.sort();
    named
}

/// Assert that `record` is a run as a flow write BEGINS one: in progress, started, not
/// ended, not failed, reporting the dataset it reads and an output with no diagnostic
/// location, with its terminal status owed at a later instant.
fn assert_begun_run(case: &str, record: &DataIntegrationFlowExecutionRecord) {
    assert!(
        is_modelled_uuid(&record.execution_id),
        "case {case:?}: executionId must be a lowercase-hex UUID, got {:?}",
        record.execution_id
    );
    assert_eq!(
        record.status.as_deref(),
        Some("IN_PROGRESS"),
        "case {case:?}: a run a write just began is in progress, got {:?}",
        record.status
    );
    let Some(start) = record.start_time else {
        panic!("case {case:?}: a begun run carries a startTime, got {record:?}");
    };
    assert!(
        record.end_time.is_none() && record.message.is_none(),
        "case {case:?}: a run that has neither finished nor failed carries no endTime and no \
         message, got {record:?}"
    );
    assert!(
        record.settle_due.is_some_and(|due| due > start),
        "case {case:?}: the run's terminal status must be owed at an instant after it began, \
         got {record:?}"
    );
    let Some(info) = record.source_info.as_ref() else {
        panic!("case {case:?}: a begun run reports the source it read, got {record:?}");
    };
    assert_eq!(
        (info.source_type.as_str(), info.s3_source.is_none()),
        ("DATASET", true),
        "case {case:?}: a run over a data-lake dataset reports sourceType DATASET and no S3 \
         source, got {info:?}"
    );
    assert!(
        record
            .output_metadata
            .as_ref()
            .is_some_and(|output| output.diagnostic_reports_root_s3_uri.is_none()),
        "case {case:?}: a run reports its output metadata, with no diagnostic-report location \
         while it has written none, got {record:?}"
    );
}

/// Assert that the listed `entry` is a run of `flow_name` whose status and timestamps agree
/// with each other, and report the dataset it names.
///
/// The status is NOT pinned to one value here: the run may have settled between the write
/// and this read, which is the clock's work. What the listing must never report is a run
/// outside the modelled enum, a finished run with no `endTime`, or one still in progress
/// that has already ended or failed.
fn assert_listed_run(case: &str, instance_id: &str, flow_name: &str, entry: &Value) -> String {
    assert_eq!(
        (
            entry["instanceId"].as_str(),
            entry["flowName"].as_str(),
            entry["sourceInfo"]["sourceType"].as_str()
        ),
        (Some(instance_id), Some(flow_name), Some("DATASET")),
        "case {case:?}: a listed run names its instance, its flow and the kind of source it \
         read, got {entry}"
    );
    assert!(
        entry["startTime"].is_number(),
        "case {case:?}: a listed run carries its startTime, got {entry}"
    );
    match entry["status"].as_str() {
        Some("IN_PROGRESS") => assert!(
            entry.get("endTime").is_none() && entry.get("message").is_none(),
            "case {case:?}: a run still in progress has not ended and has not failed, got {entry}"
        ),
        Some("SUCCEEDED") => assert!(
            entry["endTime"].is_number() && entry.get("message").is_none(),
            "case {case:?}: a run that succeeded ended and carries no failure message, got \
             {entry}"
        ),
        other => panic!(
            "case {case:?}: the run of a freshly written flow is in progress or has succeeded, \
             got {other:?} in {entry}"
        ),
    }
    assert!(
        entry["outputMetadata"].is_object(),
        "case {case:?}: a listed run carries its output metadata, got {entry}"
    );
    entry["sourceInfo"]["datasetSource"]["datasetIdentifier"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a listed DATASET run names its dataset: {entry}"))
        .to_string()
}

/// The runs one page of the listing reports, asserted to be a 200.
async fn listed_runs(emulator: &Emulator, case: &str, instance_id: &str, flow: &str) -> Vec<Value> {
    let (status, body) = emulator.list_executions(instance_id, flow, "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListDataIntegrationFlowExecutions expected 200, got {status} with {body}"
    );
    body["flowExecutions"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the listing carried no flowExecutions: {body}"))
        .clone()
}

/// RULE: a flow a caller writes is triggered by a change at its source, and the data a
/// data-lake dataset ALREADY holds is the first such change — so the write begins exactly
/// one run over each distinct dataset of this instance's data lake the flow comes to read,
/// and the listing reports them. A source this service holds no data at — an S3 prefix,
/// whose run would have to report an object key no object has yet produced, or an identifier
/// naming no dataset of the lake — has no run.
#[tokio::test]
async fn a_flow_write_begins_one_run_per_dataset_source_the_service_already_holds() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    emulator.given_namespace(&instance_id, "warehouse").await;
    let orders = emulator
        .given_dataset(&instance_id, "warehouse", "orders")
        .await;
    let returns = emulator
        .given_dataset(&instance_id, "warehouse", "returns")
        .await;
    // The account-less spelling of the same dataset, which the source configuration's own
    // `DatasetIdentifier` pattern (`^[-_/A-Za-z0-9:]+$`) admits beside the full ARN.
    let orders_without_account =
        format!("arn:aws:scn/{instance_id}/namespaces/warehouse/datasets/orders");
    // A well-formed dataset ARN of this instance that the data lake holds no dataset under.
    let never_created = format!(
        "arn:aws:scn:{REGION}:{ACCOUNT}:instance/{instance_id}/namespaces/warehouse/datasets/\
         shipments"
    );

    // Rows differ along the source list the flow is written with: how many dataset sources
    // it has, whether a dataset source sits beside a kind of source the service holds no
    // data at, whether two sources name one dataset, and how the dataset is spelled.
    let rows: Vec<(&str, Vec<Value>, Vec<String>)> = vec![
        (
            "one dataset source",
            vec![dataset_source("orders", &orders)],
            vec![orders.clone()],
        ),
        (
            "two dataset sources",
            vec![
                dataset_source("orders", &orders),
                dataset_source("returns", &returns),
            ],
            vec![orders.clone(), returns.clone()],
        ),
        ("an S3 source alone", vec![s3_flow_source("landing")], vec![]),
        (
            "a dataset source beside an S3 source",
            vec![s3_flow_source("landing"), dataset_source("orders", &orders)],
            vec![orders.clone()],
        ),
        (
            "two sources naming one dataset",
            vec![
                dataset_source("orders", &orders),
                dataset_source("orders_again", &orders),
            ],
            vec![orders.clone()],
        ),
        (
            "a dataset source spelled without the account",
            vec![dataset_source("orders", &orders_without_account)],
            vec![orders.clone()],
        ),
        (
            "a dataset source naming no dataset of this lake",
            vec![dataset_source("shipments", &never_created)],
            vec![],
        ),
    ];

    for (index, (case, sources, expected)) in rows.iter().enumerate() {
        let flow = format!("sourced-flow-{index}");
        let (status, body) = emulator
            .create_flow(&instance_id, &flow, flow_request(sources.clone()))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateDataIntegrationFlow expected 200, got {status} with {body}"
        );

        // What the WRITE began, every member of it: read from the store the handlers answer
        // from, so no clock-owed settlement is materialised by the look.
        let begun = emulator.stored_runs(&instance_id, &flow);
        let mut expected_datasets = expected.clone();
        expected_datasets.sort();
        assert_eq!(
            run_datasets(&begun),
            expected_datasets,
            "case {case:?}: the write must begin one run per distinct dataset the flow reads, \
             got {begun:?}"
        );
        for record in &begun {
            assert_begun_run(case, record);
        }

        // And what a client reads back over the wire for the same flow.
        let listed = listed_runs(&emulator, case, &instance_id, &flow).await;
        let mut named: Vec<String> = Vec::new();
        for entry in &listed {
            named.push(assert_listed_run(case, &instance_id, &flow, entry));
            // The single-run read reaches the same record by its id, so the identity the two
            // report cannot differ. Only the members no clock moves are compared: the run's
            // status and `endTime` are the clock's to change between the two calls.
            let id = entry["executionId"].as_str().unwrap_or_default();
            let (read_status, read_body) = emulator.get_execution(&instance_id, &flow, id).await;
            assert_eq!(
                read_status, 200,
                "case {case:?}: the run {id} the listing reported must be readable, got \
                 {read_status} with {read_body}"
            );
            let run = &read_body["flowExecution"];
            assert_eq!(
                (
                    &run["executionId"],
                    &run["instanceId"],
                    &run["flowName"],
                    &run["sourceInfo"],
                    &run["startTime"]
                ),
                (
                    &entry["executionId"],
                    &entry["instanceId"],
                    &entry["flowName"],
                    &entry["sourceInfo"],
                    &entry["startTime"]
                ),
                "case {case:?}: the single-run read must report the run the listing did, got \
                 {run} for {entry}"
            );
        }
        named.sort();
        let mut expected_sorted = expected.clone();
        expected_sorted.sort();
        assert_eq!(
            named, expected_sorted,
            "case {case:?}: the listing must report exactly the runs the write began, got \
             {listed:?}"
        );
    }
}

/// RULE: a run is non-terminal when it begins, and the clock owes it its terminal status: it
/// settles to SUCCEEDED, with the `endTime` of the instant it was owed and still no failure
/// message, and nothing about it moves after that — so a client polling the listing for the
/// run to finish converges, and both reads report the same settled run.
#[tokio::test]
async fn a_run_settles_to_succeeded_once_the_clock_owes_it() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    emulator.given_namespace(&instance_id, "warehouse").await;
    let orders = emulator
        .given_dataset(&instance_id, "warehouse", "orders")
        .await;
    let (status, body) = emulator
        .create_flow(
            &instance_id,
            "orders-flow",
            flow_request(vec![dataset_source("orders", &orders)]),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"the flow under test\": CreateDataIntegrationFlow expected 200, got {status} with \
         {body}"
    );

    // Look again until the settlement the clock owes has been materialised, or until the
    // deadline — which is only there to end a case that can never satisfy it.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let settled = loop {
        let listed = listed_runs(&emulator, "settlement poll", &instance_id, "orders-flow").await;
        assert_eq!(
            listed.len(),
            1,
            "case \"settlement poll\": the flow's one run must stay one run, got {listed:?}"
        );
        let run = listed[0].clone();
        if run["status"].as_str() == Some("SUCCEEDED") {
            break run;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case \"settlement poll\": the run never settled, last seen as {run}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };

    let start = settled["startTime"].as_f64().unwrap_or_default();
    assert!(
        settled["endTime"].as_f64().is_some_and(|end| end >= start),
        "case \"a settled run\": the run ended at or after it started, got {settled}"
    );
    assert!(
        settled.get("message").is_none(),
        "case \"a settled run\": a run that succeeded carries no failure message, got {settled}"
    );
    assert_eq!(
        settled["sourceInfo"]["datasetSource"]["datasetIdentifier"].as_str(),
        Some(orders.as_str()),
        "case \"a settled run\": settling must not change the source the run read, got {settled}"
    );

    // A settled run is terminal, so nothing more is owed: the listing and the single-run read
    // report exactly the same record, and a second look reports it unchanged.
    let id = settled["executionId"].as_str().unwrap_or_default();
    let (read_status, read_body) = emulator
        .get_execution(&instance_id, "orders-flow", id)
        .await;
    assert_eq!(
        (read_status, &read_body["flowExecution"]),
        (200, &settled),
        "case \"a settled run\": the single-run read must report the settled run the listing \
         did, got {read_status} with {read_body}"
    );
    let again = listed_runs(&emulator, "a settled run read twice", &instance_id, "orders-flow").await;
    assert_eq!(
        again,
        vec![settled.clone()],
        "case \"a settled run read twice\": a terminal run must not move between reads, got \
         {again:?}"
    );
}

/// RULE: the same rule holds for every write that points a flow at its sources — an update
/// that gives the flow a dataset source it was not reading begins the run that source change
/// owes, while one that re-states a source the flow is already running over begins nothing,
/// so a flow's runs stay one per source it has come to read.
#[tokio::test]
async fn an_update_begins_a_run_only_for_a_source_the_flow_was_not_reading() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    emulator.given_namespace(&instance_id, "warehouse").await;
    let orders = emulator
        .given_dataset(&instance_id, "warehouse", "orders")
        .await;
    let returns = emulator
        .given_dataset(&instance_id, "warehouse", "returns")
        .await;

    // Created over a source the service holds no data at, so the flow starts with no run.
    let (status, body) = emulator
        .create_flow(
            &instance_id,
            "orders-flow",
            flow_request(vec![s3_flow_source("landing")]),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"created over an S3 source\": expected 200, got {status} with {body}"
    );

    // Rows: each is one update's source list and the datasets the flow must then have runs
    // over — the runs accumulate as the flow comes to read new sources, and re-stating a
    // source adds none.
    let rows: Vec<(&str, Vec<Value>, Vec<String>)> = vec![
        (
            "no run until a write points the flow at a dataset",
            vec![s3_flow_source("landing")],
            vec![],
        ),
        (
            "pointed at a dataset it was not reading",
            vec![dataset_source("orders", &orders)],
            vec![orders.clone()],
        ),
        (
            "re-stating the source it is already running over",
            vec![dataset_source("orders", &orders)],
            vec![orders.clone()],
        ),
        (
            "pointed at a second dataset",
            vec![
                dataset_source("orders", &orders),
                dataset_source("returns", &returns),
            ],
            vec![orders.clone(), returns.clone()],
        ),
        (
            "pointed back at an S3 source alone",
            vec![s3_flow_source("landing")],
            vec![orders.clone(), returns.clone()],
        ),
    ];

    for (case, sources, expected) in &rows {
        let (status, body) = emulator
            .update_flow(
                &instance_id,
                "orders-flow",
                json!({ "sources": sources.clone() }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateDataIntegrationFlow expected 200, got {status} with {body}"
        );
        let runs = emulator.stored_runs(&instance_id, "orders-flow");
        let mut expected_sorted = expected.clone();
        expected_sorted.sort();
        assert_eq!(
            run_datasets(&runs),
            expected_sorted,
            "case {case:?}: the flow must hold one run per dataset source it has come to read, \
             got {runs:?}"
        );
        let listed = listed_runs(&emulator, case, &instance_id, "orders-flow").await;
        assert_eq!(
            listed.len(),
            expected.len(),
            "case {case:?}: the listing must report exactly those runs, got {listed:?}"
        );
    }
}

/// RULE: the store keeps a run for the life of its flow, so the population one instance's
/// runs reach is capped ([`MAX_FLOW_EXECUTIONS_PER_INSTANCE`]): a run begun while the
/// instance is at the cap makes room by dropping the instance's OLDEST run, so what a client
/// can read is always the most recent runs and no sequence of writes grows the store without
/// limit.
#[tokio::test]
async fn a_run_begun_at_the_cap_drops_the_instances_oldest_run() {
    let emulator = Emulator::new();
    let instance_id = emulator.given_instance().await;
    emulator.given_namespace(&instance_id, "warehouse").await;
    let orders = emulator
        .given_dataset(&instance_id, "warehouse", "orders")
        .await;
    emulator.given_flow(&instance_id, "history-flow").await;

    // The instance taken to exactly the cap, each run older than the one after it — seeded
    // through the store, as the other cases of this suite seed a run, because no operation
    // of this model starts one.
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for index in 1..=MAX_FLOW_EXECUTIONS_PER_INSTANCE {
        let seq = u64::try_from(index).expect("the cap fits a u64");
        emulator.given_execution(DataIntegrationFlowExecutionRecord {
            instance_id: instance_id.clone(),
            flow_name: "history-flow".to_string(),
            execution_id: execution_id(seq),
            status: Some("SUCCEEDED".to_string()),
            source_info: None,
            message: None,
            start_time: Some(base + Duration::from_secs(seq)),
            end_time: Some(base + Duration::from_secs(seq)),
            output_metadata: None,
            settle_due: None,
        });
    }
    assert_eq!(
        emulator.stored_instance_run_count(&instance_id),
        MAX_FLOW_EXECUTIONS_PER_INSTANCE,
        "case \"the instance at the cap\": the seeded runs must all be held"
    );
    let oldest = execution_id(1);

    // One more run begins: the create of a flow over a dataset of this instance's lake.
    let (status, body) = emulator
        .create_flow(
            &instance_id,
            "orders-flow",
            flow_request(vec![dataset_source("orders", &orders)]),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"a run begun at the cap\": CreateDataIntegrationFlow expected 200, got {status} \
         with {body}"
    );

    assert_eq!(
        emulator.stored_instance_run_count(&instance_id),
        MAX_FLOW_EXECUTIONS_PER_INSTANCE,
        "case \"a run begun at the cap\": the instance's run population must stay at the cap"
    );
    let begun = emulator.stored_runs(&instance_id, "orders-flow");
    assert_eq!(
        run_datasets(&begun),
        vec![orders.clone()],
        "case \"a run begun at the cap\": the new run must be the one the write began, got \
         {begun:?}"
    );
    let (read_status, read_body) = emulator
        .get_execution(&instance_id, "history-flow", &oldest)
        .await;
    assert_eq!(
        (read_status, error_code(&read_body).as_str()),
        (404, "ResourceNotFoundException"),
        "case \"a run begun at the cap\": the instance's oldest run must be the one dropped, \
         got {read_status} with {read_body}"
    );
    // Every younger run is still held: only the oldest made room.
    let kept = emulator.stored_runs(&instance_id, "history-flow");
    assert_eq!(
        kept.len(),
        MAX_FLOW_EXECUTIONS_PER_INSTANCE - 1,
        "case \"a run begun at the cap\": exactly one run must have been dropped"
    );
    assert!(
        kept.iter().all(|record| record.execution_id != oldest),
        "case \"a run begun at the cap\": the dropped run must be gone from the store"
    );
}

/// A flow definition over `sources` that WRITES into the dataset `target` names, so one
/// request exercises both dataset ends of the pipeline.
fn flow_request_to_dataset(sources: Vec<Value>, target: &str) -> Value {
    json!({
        "sources": sources,
        "transformation": { "transformationType": "NONE" },
        "target": {
            "targetType": "DATASET",
            "datasetTarget": { "datasetIdentifier": target },
        },
    })
}

/// One dataset end of a flow read, by the JSON pointer it sits at.
fn dataset_end(case: &str, body: &Value, pointer: &str) -> Value {
    body.pointer(pointer).cloned().unwrap_or_else(|| {
        panic!("case {case:?}: the flow read carries no end at {pointer}: {body}")
    })
}

/// The `datasetId` one dataset end reports, or `None` when it reports none.
fn end_dataset_id(end: &Value) -> Option<String> {
    end.get("datasetId")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// One row of the instance-boundary table: how a dataset end's identifier is spelled, and
/// whether it names a dataset of the data lake of the instance the call addresses.
struct BoundaryRow {
    case: String,
    identifier: String,
    resolves: bool,
}

/// RULE: a resource an instance-scoped request names by identifier is resolved against the
/// addressed instance alone — a dataset ARN spells the instance that owns the dataset, so an
/// identifier naming a dataset of another instance's data lake names nothing the addressed
/// lake holds and resolves exactly as an identifier that lake holds no dataset under does:
/// the end reports no `datasetId`, and a source end begins no run.
///
/// The rows differ along what the rule generalises over: which instance the identifier's ARN
/// names (the addressed one, another live one, one nobody created), how the ARN is spelled
/// (with the account and without, both forms the identifier admits), and which namespace the
/// named dataset lives in (one a caller created, one every instance comes with) — with a
/// row whose identifier the addressed lake holds nothing under as the baseline the
/// cross-instance rows must be indistinguishable from.
#[tokio::test]
async fn a_dataset_end_resolves_only_within_the_instance_the_call_addresses() {
    let emulator = Emulator::new();
    let addressed = emulator.given_instance().await;
    let other = emulator.given_instance().await;
    emulator.given_namespace(&addressed, "warehouse").await;
    emulator.given_namespace(&other, "warehouse").await;
    // The SAME namespace and dataset name under both instances, so the two identifiers
    // differ in nothing but the instance their ARN names.
    let own = emulator
        .given_dataset(&addressed, "warehouse", "orders")
        .await;
    let foreign = emulator.given_dataset(&other, "warehouse", "orders").await;
    // Another instance's dataset in a namespace every instance comes with.
    let foreign_predefined = emulator.given_dataset(&other, "default", "product").await;
    // A UUID of the modelled shape that no instance of this store was created under.
    let unknown_instance = "00000000-0000-4000-8000-000000000000";

    // The other instance's dataset IS resolvable — through a flow of the instance that owns
    // it. So what the addressed instance reports about it below is about the instance
    // boundary, not about a dataset nothing holds.
    let (status, body) = emulator
        .create_flow(
            &other,
            "owning-flow",
            flow_request_to_dataset(vec![dataset_source("orders", &foreign)], &foreign),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"the owning instance\": CreateDataIntegrationFlow expected 200, got {status} \
         with {body}"
    );
    let (status, body) = emulator.get_flow(&other, "owning-flow").await;
    assert_eq!(
        status, 200,
        "case \"the owning instance\": GetDataIntegrationFlow expected 200, got {status} with \
         {body}"
    );
    let foreign_id = end_dataset_id(&dataset_end(
        "the owning instance",
        &body,
        "/flow/sources/0/datasetSource",
    ));
    assert!(
        foreign_id.as_deref().is_some_and(is_modelled_uuid),
        "case \"the owning instance\": the end must report the id of the dataset its own lake \
         holds, got {foreign_id:?}"
    );
    let owning_runs = emulator.stored_runs(&other, "owning-flow");
    assert_eq!(
        run_datasets(&owning_runs),
        vec![foreign.clone()],
        "case \"the owning instance\": the write must begin the run over its own dataset, got \
         {owning_runs:?}"
    );

    let rows = [
        BoundaryRow {
            case: "this instance's dataset".to_string(),
            identifier: own.clone(),
            resolves: true,
        },
        BoundaryRow {
            case: "this instance's dataset spelled without the account".to_string(),
            identifier: format!("arn:aws:scn/{addressed}/namespaces/warehouse/datasets/orders"),
            resolves: true,
        },
        BoundaryRow {
            case: "another instance's dataset of the same namespace and name".to_string(),
            identifier: foreign.clone(),
            resolves: false,
        },
        BoundaryRow {
            case: "another instance's dataset spelled without the account".to_string(),
            identifier: format!("arn:aws:scn/{other}/namespaces/warehouse/datasets/orders"),
            resolves: false,
        },
        BoundaryRow {
            case: "another instance's dataset of a pre-defined namespace".to_string(),
            identifier: foreign_predefined.clone(),
            resolves: false,
        },
        BoundaryRow {
            case: "a dataset of an instance nobody created".to_string(),
            identifier: format!(
                "arn:aws:scn:{REGION}:{ACCOUNT}:instance/{unknown_instance}/namespaces/\
                 warehouse/datasets/orders"
            ),
            resolves: false,
        },
        BoundaryRow {
            case: "this instance's identifier the lake holds nothing under".to_string(),
            identifier: format!(
                "arn:aws:scn:{REGION}:{ACCOUNT}:instance/{addressed}/namespaces/warehouse/\
                 datasets/shipments"
            ),
            resolves: false,
        },
    ];

    // The id the addressed instance's own dataset is reported by, collected across the rows:
    // one dataset keeps one id, however many ends name it.
    let mut own_id: Option<String> = None;
    let mut expected_runs = 0usize;

    for (index, row) in rows.iter().enumerate() {
        let BoundaryRow {
            case,
            identifier,
            resolves,
        } = row;
        let flow = format!("boundary-flow-{index}");
        let (status, body) = emulator
            .create_flow(
                &addressed,
                &flow,
                flow_request_to_dataset(vec![dataset_source("orders", identifier)], identifier),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateDataIntegrationFlow expected 200, got {status} with {body}"
        );

        // What the WRITE began: a run only over a dataset the addressed lake holds, and that
        // run names the dataset by the ARN the dataset itself carries.
        let begun = emulator.stored_runs(&addressed, &flow);
        let expected_datasets: Vec<String> = if *resolves {
            vec![own.clone()]
        } else {
            Vec::new()
        };
        assert_eq!(
            run_datasets(&begun),
            expected_datasets,
            "case {case:?}: the write must begin a run only over a dataset of the addressed \
             instance's lake, got {begun:?}"
        );
        for record in &begun {
            assert_begun_run(case, record);
        }
        if *resolves {
            expected_runs += 1;
        }

        // And what the flow read reports for each end of the pipeline.
        let (status, body) = emulator.get_flow(&addressed, &flow).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetDataIntegrationFlow expected 200, got {status} with {body}"
        );
        for (end_case, pointer) in [
            ("source", "/flow/sources/0/datasetSource"),
            ("target", "/flow/target/datasetTarget"),
        ] {
            let end = dataset_end(case, &body, pointer);
            assert_eq!(
                end.get("datasetIdentifier").and_then(Value::as_str),
                Some(identifier.as_str()),
                "case {case:?}, {end_case}: the end must echo the identifier it was written \
                 with, got {end}"
            );
            let reported = end_dataset_id(&end);
            if *resolves {
                let dataset_id = reported.clone().unwrap_or_else(|| {
                    panic!(
                        "case {case:?}, {end_case}: an end naming a dataset of this lake must \
                         report that dataset's id, got {end}"
                    )
                });
                assert!(
                    is_modelled_uuid(&dataset_id),
                    "case {case:?}, {end_case}: the dataset's id must be of the modelled UUID \
                     shape, got {dataset_id:?}"
                );
                match &own_id {
                    Some(seen) => assert_eq!(
                        seen, &dataset_id,
                        "case {case:?}, {end_case}: one dataset must keep one id, got \
                         {dataset_id:?}"
                    ),
                    None => own_id = Some(dataset_id),
                }
            } else {
                assert_eq!(
                    reported, None,
                    "case {case:?}, {end_case}: an identifier naming no dataset of the \
                     addressed instance's lake must report no id, got {end}"
                );
            }
        }
    }

    // The addressed instance's dataset and the other's are two datasets, so the ids they are
    // reported by differ — the cross-instance rows above report none, not this one's.
    assert_ne!(
        own_id, foreign_id,
        "the two instances' datasets must be reported by different ids, got {own_id:?}"
    );
    // Nothing the cross-instance rows named got a run, in either instance.
    assert_eq!(
        emulator.stored_instance_run_count(&addressed),
        expected_runs,
        "only a source naming a dataset of the addressed instance's lake may begin a run"
    );
    assert_eq!(
        emulator.stored_instance_run_count(&other),
        1,
        "a flow of another instance must not add runs to the instance that owns the dataset"
    );
}
