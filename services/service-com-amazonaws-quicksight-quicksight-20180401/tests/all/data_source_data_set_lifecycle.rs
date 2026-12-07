// SPDX-License-Identifier: CC0-1.0

//! The data source -> data set lifecycle, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a signed
//! restJson1 request — so what is asserted is what a QuickSight SDK client would see:
//! the route, the status, and a body the handler computed from the shared store.
//!
//! The rule under test is one rule, applied per operation: a QuickSight resource is
//! identified by `(AwsAccountId, <resource>Id)`, a create persists it, and every later
//! read, list and delete answers from that stored record — so each case varies the
//! inputs the rule generalises over (the source kind, the import mode, the physical
//! table kind, the page size, the account) rather than re-running one recorded call.
//!
//! The last suite reads the import-mode half of that rule off the MODEL rather than off a
//! list written here: the modes a data set may be held in are the members of the model's
//! `DataSetImportMode` enum, so it drives the generated catalog and states that the value
//! set a refusal lists is that enum too.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_quicksight_quicksight_20180401::state as qs_state;
use service_com_amazonaws_quicksight_quicksight_20180401::EmulatedService;

/// The account every case uses unless it is about account keying. This is the
/// canonical account id the emulator presents (`engine::emulator_account_id`).
const ACCOUNT: &str = "000000000000";
/// A second, unrelated 12-digit account id.
const OTHER_ACCOUNT: &str = "210987654321";
/// The region the test client signs for; it is the region in every ARN below.
const REGION: &str = "us-west-2";
/// A password submitted in `Credentials`, asserted never to come back out.
const SECRET_PASSWORD: &str = "pw-never-echoed-42";

/// One emulator: the router a request is dispatched to, plus the shared engine, so a
/// case can also read the store the handlers wrote to.
///
/// `pub(crate)` because every suite in this test target drives the emulator the same
/// way; a sibling suite reuses this one rather than standing up a second harness.
pub(crate) struct Harness {
    router: MultiServiceRouter,
    pub(crate) engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    pub(crate) fn new() -> Self {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These cases are about the handlers, not about signature verification.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        // Athena is mounted on the SAME engine because a data source's connection test
        // resolves the Athena workgroup its parameters name against Athena's own store:
        // a suite registers a workgroup by calling Athena, as a client would.
        router.register_service(service_com_amazonaws_athena_amazonathena::EmulatedService::new(
            Arc::clone(&engine),
        ));
        Self { router, engine }
    }

    /// Invoke one Athena operation on the same emulator, and return `(status, body)`.
    ///
    /// Athena speaks `restJson1`, so an operation is named by the method and URI its model
    /// binds it to rather than by an `x-amz-target` header — `CreateWorkGroup` is
    /// `POST /workgroups`, with every input member in the body
    /// (`services/service-com-amazonaws-athena-amazonathena/OPERATIONS.md`). The router picks
    /// the service from the SigV4 credential scope, so this is the wire path an Athena SDK
    /// client would take.
    pub(crate) async fn athena_call(
        &self,
        method: &str,
        path: &str,
        body: Value,
    ) -> (u16, Value) {
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://athena.{REGION}.amazonaws.com{path}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{REGION}/athena/aws4_request, \
                     SignedHeaders=host, Signature=abc"
                ),
            )
            .header("content-type", "application/json")
            .body(Bytes::from(
                serde_json::to_vec(&body).expect("a JSON request body"),
            ))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Register the Athena workgroup `name` through Athena's own `CreateWorkGroup`, so
    /// a QuickSight data source may connect through it.
    pub(crate) async fn create_athena_work_group(&self, name: &str) {
        let (status, body) = self
            .athena_call("POST", "/workgroups", json!({ "Name": name }))
            .await;
        assert_eq!(
            status, 200,
            "fixture {name:?}: Athena CreateWorkGroup returned {status}: {body}"
        );
    }

    /// Dispatch one request, signed for [`REGION`], and return its status and parsed
    /// JSON body.
    pub(crate) async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        self.call_in_region(REGION, method, path, body).await
    }

    /// [`Self::call`], signed for `region`: the handlers take the request's region from
    /// its SigV4 credential scope, so this is how a case drives one emulator from two
    /// regions.
    pub(crate) async fn call_in_region(
        &self,
        region: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let (status, parsed, _headers) = self
            .call_reporting_headers(region, method, path, body)
            .await;
        (status, parsed)
    }

    /// [`Self::call_in_region`], reporting the response HEADERS beside its status and
    /// body.
    ///
    /// Part of what an answer states travels in a header rather than in the document —
    /// the error shape in `x-amzn-errortype`, the request id of a failed call in
    /// `x-amzn-RequestId` — so a case about one of those reads it here rather than from
    /// the body.
    pub(crate) async fn call_reporting_headers(
        &self,
        region: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value, http::HeaderMap) {
        let payload = match &body {
            Some(value) => Bytes::from(serde_json::to_vec(value).expect("a JSON request body")),
            None => Bytes::new(),
        };
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://quicksight.{region}.amazonaws.com{path}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{region}/quicksight/aws4_request, \
                     SignedHeaders=host, Signature=abc"
                ),
            )
            .header("content-type", "application/json")
            .body(payload)
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let bytes = response.body();
        let parsed = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(bytes).unwrap_or(Value::Null)
        };
        (status, parsed, headers)
    }

    async fn create_data_source(
        &self,
        account: &str,
        id: &str,
        name: &str,
        kind: &str,
    ) -> (u16, Value) {
        self.create_data_source_in(REGION, account, id, name, kind).await
    }

    /// [`Harness::create_data_source`], signed for `region`: the one copy of the create's
    /// request body, so a case that drives two regions sends the same document to both.
    async fn create_data_source_in(
        &self,
        region: &str,
        account: &str,
        id: &str,
        name: &str,
        kind: &str,
    ) -> (u16, Value) {
        self.call_in_region(
            region,
            "POST",
            &format!("/accounts/{account}/data-sources"),
            Some(json!({
                "DataSourceId": id,
                "Name": name,
                "Type": kind,
                "SslProperties": { "DisableSsl": true },
                "Credentials": {
                    "CredentialPair": { "Username": "analyst", "Password": SECRET_PASSWORD }
                },
            })),
        )
        .await
    }

    async fn describe_data_source(&self, account: &str, id: &str) -> (u16, Value) {
        self.call("GET", &format!("/accounts/{account}/data-sources/{id}"), None)
            .await
    }

    async fn delete_data_source(&self, account: &str, id: &str) -> (u16, Value) {
        self.call(
            "DELETE",
            &format!("/accounts/{account}/data-sources/{id}"),
            None,
        )
        .await
    }

    async fn create_data_set(
        &self,
        account: &str,
        id: &str,
        name: &str,
        import_mode: &str,
        physical_table_map: Value,
    ) -> (u16, Value) {
        self.create_data_set_in(REGION, account, id, name, import_mode, physical_table_map)
            .await
    }

    /// [`Harness::create_data_set`], signed for `region`: the one copy of the create's
    /// request body, so a case that drives two regions sends the same document to both.
    async fn create_data_set_in(
        &self,
        region: &str,
        account: &str,
        id: &str,
        name: &str,
        import_mode: &str,
        physical_table_map: Value,
    ) -> (u16, Value) {
        self.call_in_region(
            region,
            "POST",
            &format!("/accounts/{account}/data-sets"),
            Some(json!({
                "DataSetId": id,
                "Name": name,
                "ImportMode": import_mode,
                "PhysicalTableMap": physical_table_map,
            })),
        )
        .await
    }

    async fn describe_data_set(&self, account: &str, id: &str) -> (u16, Value) {
        self.call("GET", &format!("/accounts/{account}/data-sets/{id}"), None)
            .await
    }

    async fn delete_data_set(&self, account: &str, id: &str) -> (u16, Value) {
        self.call("DELETE", &format!("/accounts/{account}/data-sets/{id}"), None)
            .await
    }

    async fn list_data_sets(&self, account: &str, query: &str) -> (u16, Value) {
        self.call("GET", &format!("/accounts/{account}/data-sets{query}"), None)
            .await
    }

    async fn list_data_sources(&self, account: &str, query: &str) -> (u16, Value) {
        self.call(
            "GET",
            &format!("/accounts/{account}/data-sources{query}"),
            None,
        )
        .await
    }

    /// The data source ARN a created source has, as the create response reported it.
    async fn data_source_fixture(&self, account: &str, id: &str, kind: &str) -> String {
        self.data_source_fixture_in(REGION, account, id, kind).await
    }

    /// [`Harness::data_source_fixture`], created by a call signed for `region`.
    async fn data_source_fixture_in(
        &self,
        region: &str,
        account: &str,
        id: &str,
        kind: &str,
    ) -> String {
        let (status, body) = self
            .create_data_source_in(region, account, id, "fixture source", kind)
            .await;
        assert_eq!(status, 202, "fixture {id}: create returned {status}: {body}");
        body["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("fixture {id}: create returned no Arn: {body}"))
            .to_string()
    }

    /// Bring the lifecycle transition the clock owes the data source `(account, id)`
    /// forward, so a case can observe the terminal status without sleeping for the
    /// span.
    ///
    /// `pub(crate)` because every suite that creates a data source needs it: the
    /// create and the update both leave the resource in a non-terminal status.
    pub(crate) fn settle_data_source(&self, account: &str, id: &str) {
        let state = service_com_amazonaws_quicksight_quicksight_20180401::state::service_state(
            &*self.engine,
        )
        .expect("the QuickSight store");
        let mut store = state.lock();
        let record = store
            .data_sources
            .get_mut(&(account.to_string(), id.to_string()))
            .unwrap_or_else(|| panic!("case {id:?}: the created data source is not stored"));
        record.status_settles_at = SystemTime::now() - Duration::from_millis(1);
    }
}

fn data_source_arn(account: &str, id: &str) -> String {
    format!("arn:aws:quicksight:{REGION}:{account}:datasource/{id}")
}

/// A one-entry `PhysicalTableMap` holding a relational table on `data_source_arn`.
fn relational_table_map(data_source_arn: &str) -> Value {
    json!({
        "orders-table": {
            "RelationalTable": {
                "DataSourceArn": data_source_arn,
                "Schema": "public",
                "Name": "orders",
                "InputColumns": [
                    { "Name": "order_id", "Type": "INTEGER" },
                    { "Name": "customer", "Type": "STRING" },
                ],
            }
        }
    })
}

/// A timestamp member is present and is a plausible epoch instant.
fn assert_epoch_timestamp(case: &str, member: &str, value: &Value) {
    let seconds = value.as_f64();
    assert!(
        seconds.is_some_and(|seconds| seconds > 1_600_000_000.0),
        "case {case}: {member} expected an epoch timestamp, got {value}"
    );
}

/// Rows differ along `Type`: the kind the issue cites plus four it does not,
/// including the first and last members of the model's enum. Catalog source:
/// `smithy_query(query="shape", shape="DataSourceType")`.
const DATA_SOURCE_CASES: &[(&str, &str, &str)] = &[
    ("ds-adobe", "Marketing", "ADOBE_ANALYTICS"),
    ("ds-athena", "My Athena", "ATHENA"),
    ("ds-redshift", "Warehouse", "REDSHIFT"),
    ("ds-snowflake", "Snowy", "SNOWFLAKE"),
    ("ds-qbusiness", "Q", "QBUSINESS"),
];

#[tokio::test]
async fn a_created_data_source_reads_back_for_every_kind_of_source() {
    let harness = Harness::new();

    let mut request_ids: Vec<String> = Vec::new();
    for (id, name, kind) in DATA_SOURCE_CASES {
        let (status, body) = harness.create_data_source(ACCOUNT, id, name, kind).await;
        assert_eq!(
            status, 202,
            "case {id}: create expected 202, got {status} with body {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(data_source_arn(ACCOUNT, id)),
            "case {id}: create expected the account+id derived ARN, got {body}"
        );
        assert_eq!(
            body["DataSourceId"],
            json!(id),
            "case {id}: create echoed the wrong id: {body}"
        );
        assert_eq!(
            body["CreationStatus"],
            json!("CREATION_IN_PROGRESS"),
            "case {id}: the create accepts the work, so it expected CreationStatus \
             CREATION_IN_PROGRESS, got {body}"
        );
        // `Status` is `@httpResponseCode`-bound, so it IS the HTTP status asserted
        // above rather than a body member.
        assert_eq!(
            body["Status"],
            Value::Null,
            "case {id}: Status is bound to the HTTP status, so it is not a body member: {body}"
        );
        let request_id = body["RequestId"].as_str().unwrap_or_default().to_string();
        assert!(
            !request_id.is_empty(),
            "case {id}: create expected a RequestId, got {body}"
        );
        request_ids.push(request_id);
    }

    // A caller reading the data source straight after the create still sees the
    // non-terminal status the create reported: the transition is owed, not immediate.
    for (id, _, _) in DATA_SOURCE_CASES {
        let (status, body) = harness.describe_data_source(ACCOUNT, id).await;
        assert_eq!(
            status, 200,
            "case {id}: describe expected 200, got {status} with body {body}"
        );
        assert_eq!(
            body["DataSource"]["Status"],
            json!("CREATION_IN_PROGRESS"),
            "case {id}: before the span is over the data source is still being \
             created: {body}"
        );
    }

    for (id, name, kind) in DATA_SOURCE_CASES {
        // The terminal status is reached by the clock, materialised on read; bringing
        // the due instant forward is how a case observes it without waiting.
        harness.settle_data_source(ACCOUNT, id);
        let (status, body) = harness.describe_data_source(ACCOUNT, id).await;
        assert_eq!(
            status, 200,
            "case {id}: describe expected 200, got {status} with body {body}"
        );
        let source = &body["DataSource"];
        assert_eq!(
            source["DataSourceId"],
            json!(id),
            "case {id}: describe returned the wrong id: {body}"
        );
        assert_eq!(
            source["Name"],
            json!(name),
            "case {id}: describe returned the wrong Name: {body}"
        );
        assert_eq!(
            source["Type"],
            json!(kind),
            "case {id}: describe returned the wrong Type: {body}"
        );
        assert_eq!(
            source["Arn"],
            json!(data_source_arn(ACCOUNT, id)),
            "case {id}: describe returned the wrong Arn: {body}"
        );
        assert_eq!(
            source["Status"],
            json!("CREATION_SUCCESSFUL"),
            "case {id}: describe returned the wrong Status: {body}"
        );
        assert_eq!(
            source["SslProperties"]["DisableSsl"],
            json!(true),
            "case {id}: describe lost the submitted SslProperties: {body}"
        );
        assert_epoch_timestamp(id, "CreatedTime", &source["CreatedTime"]);
        assert_epoch_timestamp(id, "LastUpdatedTime", &source["LastUpdatedTime"]);
        let rendered = body.to_string();
        assert!(
            !rendered.contains(SECRET_PASSWORD),
            "case {id}: describe echoed the submitted credentials: {rendered}"
        );
        request_ids.push(body["RequestId"].as_str().unwrap_or_default().to_string());
    }

    // Every response carries its own request id.
    let unique: std::collections::HashSet<&String> = request_ids.iter().collect();
    assert_eq!(
        unique.len(),
        request_ids.len(),
        "a RequestId repeated across responses: {request_ids:?}"
    );
}

#[tokio::test]
async fn a_type_outside_the_models_enum_is_refused() {
    let harness = Harness::new();
    // Rows: a value of the right shape that is not a member, a lowercased member, and
    // the empty string. None of them names a data source kind.
    for kind in ["NOT_A_SOURCE", "athena", ""] {
        let (status, body) = harness
            .create_data_source(ACCOUNT, "ds-bad-type", "src", kind)
            .await;
        assert_eq!(
            status, 400,
            "case {kind:?}: expected 400 for a Type outside DataSourceType, got {status} with {body}"
        );
        let (describe_status, describe_body) =
            harness.describe_data_source(ACCOUNT, "ds-bad-type").await;
        assert_eq!(
            describe_status, 404,
            "case {kind:?}: a refused create must store nothing, got {describe_status} with {describe_body}"
        );
    }
}

#[tokio::test]
async fn recreating_an_id_that_already_exists_conflicts() {
    let harness = Harness::new();
    let arn = harness
        .data_source_fixture(ACCOUNT, "ds-1", "ATHENA")
        .await;
    let (status, body) = harness
        .create_data_set(
            ACCOUNT,
            "dset-1",
            "Sales",
            "SPICE",
            relational_table_map(&arn),
        )
        .await;
    assert_eq!(status, 200, "fixture data set: got {status} with {body}");

    // Rows: both resource kinds the slice creates. Re-creating either id conflicts.
    let cases: [(&str, String, Value); 2] = [
        (
            "data source",
            format!("/accounts/{ACCOUNT}/data-sources"),
            json!({ "DataSourceId": "ds-1", "Name": "again", "Type": "ATHENA" }),
        ),
        (
            "data set",
            format!("/accounts/{ACCOUNT}/data-sets"),
            json!({
                "DataSetId": "dset-1",
                "Name": "again",
                "ImportMode": "DIRECT_QUERY",
                "PhysicalTableMap": relational_table_map(&arn),
            }),
        ),
    ];
    for (case, path, body) in cases {
        let (status, response) = harness.call("POST", &path, Some(body)).await;
        assert_eq!(
            status, 409,
            "case {case}: expected 409 on a duplicate id, got {status} with {response}"
        );
        assert_eq!(
            response["__type"],
            json!("ResourceExistsException"),
            "case {case}: expected ResourceExistsException, got {response}"
        );
    }

    // The conflict changed nothing: the original records are still the stored ones.
    let (_, source) = harness.describe_data_source(ACCOUNT, "ds-1").await;
    assert_eq!(
        source["DataSource"]["Name"],
        json!("fixture source"),
        "the refused create overwrote the stored data source: {source}"
    );
    let (_, data_set) = harness.describe_data_set(ACCOUNT, "dset-1").await;
    assert_eq!(
        data_set["DataSet"]["ImportMode"],
        json!("SPICE"),
        "the refused create overwrote the stored data set: {data_set}"
    );
}

#[tokio::test]
async fn an_id_the_store_does_not_hold_is_not_found() {
    let harness = Harness::new();
    // Rows: every reader and deleter in the slice, against an id nothing created.
    let cases: [(&str, &str, String); 4] = [
        (
            "DescribeDataSource",
            "GET",
            format!("/accounts/{ACCOUNT}/data-sources/absent"),
        ),
        (
            "DescribeDataSet",
            "GET",
            format!("/accounts/{ACCOUNT}/data-sets/absent"),
        ),
        (
            "DeleteDataSource",
            "DELETE",
            format!("/accounts/{ACCOUNT}/data-sources/absent"),
        ),
        (
            "DeleteDataSet",
            "DELETE",
            format!("/accounts/{ACCOUNT}/data-sets/absent"),
        ),
    ];
    for (case, method, path) in cases {
        let (status, body) = harness.call(method, &path, None).await;
        assert_eq!(
            status, 404,
            "case {case}: expected 404 for an unknown id, got {status} with {body}"
        );
        assert_eq!(
            body["__type"],
            json!("ResourceNotFoundException"),
            "case {case}: expected ResourceNotFoundException, got {body}"
        );
    }
}

#[tokio::test]
async fn resources_are_invisible_under_another_account_id() {
    let harness = Harness::new();
    let arn = harness
        .data_source_fixture(ACCOUNT, "ds-shared-id", "ATHENA")
        .await;
    let (status, body) = harness
        .create_data_set(
            ACCOUNT,
            "dset-shared-id",
            "Sales",
            "SPICE",
            relational_table_map(&arn),
        )
        .await;
    assert_eq!(status, 200, "fixture data set: got {status} with {body}");

    // Rows: the same ids under a different account id, through each reader.
    let cases: [(&str, String); 2] = [
        (
            "data source",
            format!("/accounts/{OTHER_ACCOUNT}/data-sources/ds-shared-id"),
        ),
        (
            "data set",
            format!("/accounts/{OTHER_ACCOUNT}/data-sets/dset-shared-id"),
        ),
    ];
    for (case, path) in cases {
        let (status, body) = harness.call("GET", &path, None).await;
        assert_eq!(
            status, 404,
            "case {case}: another account must not see it, got {status} with {body}"
        );
    }

    for (case, query) in [("data sets", "data-sets"), ("data sources", "data-sources")] {
        let (status, body) = harness
            .call("GET", &format!("/accounts/{OTHER_ACCOUNT}/{query}"), None)
            .await;
        assert_eq!(status, 200, "case {case}: list expected 200, got {body}");
        let items = if query == "data-sets" {
            &body["DataSetSummaries"]
        } else {
            &body["DataSources"]
        };
        assert_eq!(
            items.as_array().map(Vec::len),
            Some(0),
            "case {case}: another account's list must be empty, got {body}"
        );
    }

    // And the same id CAN be created again under the other account, as its own resource.
    let (status, body) = harness
        .create_data_source(OTHER_ACCOUNT, "ds-shared-id", "Theirs", "S3")
        .await;
    assert_eq!(
        status, 202,
        "the same id under another account is a new resource, got {status} with {body}"
    );
    assert_eq!(
        body["Arn"],
        json!(data_source_arn(OTHER_ACCOUNT, "ds-shared-id")),
        "the ARN must carry the owning account id: {body}"
    );
}

#[tokio::test]
async fn a_created_data_set_reads_back_for_both_import_modes() {
    let harness = Harness::new();
    let arn = harness.data_source_fixture(ACCOUNT, "ds-1", "ATHENA").await;

    // Rows: both members of the model's DataSetImportMode enum. Source:
    // smithy_query(query="shape", shape="DataSetImportMode").
    for (id, import_mode, expects_ingestion) in [
        ("dset-spice", "SPICE", true),
        ("dset-direct", "DIRECT_QUERY", false),
    ] {
        let (status, body) = harness
            .create_data_set(ACCOUNT, id, "Sales", import_mode, relational_table_map(&arn))
            .await;
        assert_eq!(
            status, 200,
            "case {import_mode}: create expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(format!("arn:aws:quicksight:{REGION}:{ACCOUNT}:dataset/{id}")),
            "case {import_mode}: create returned the wrong Arn: {body}"
        );
        assert_eq!(
            body["DataSetId"],
            json!(id),
            "case {import_mode}: create echoed the wrong id: {body}"
        );

        let ingestion_id = body["IngestionId"].as_str();
        assert_eq!(
            ingestion_id.is_some(),
            expects_ingestion,
            "case {import_mode}: IngestionId presence expected {expects_ingestion}, got {body}"
        );
        if let Some(ingestion_id) = ingestion_id {
            assert!(
                !ingestion_id.is_empty(),
                "case {import_mode}: expected a non-empty IngestionId, got {body}"
            );
            assert_eq!(
                body["IngestionArn"],
                json!(format!(
                    "arn:aws:quicksight:{REGION}:{ACCOUNT}:dataset/{id}/ingestion/{ingestion_id}"
                )),
                "case {import_mode}: IngestionArn must name the ingestion: {body}"
            );
            // The id names a stored ingestion, not just a value in one response.
            let state = service_com_amazonaws_quicksight_quicksight_20180401::state::service_state(
                &*harness.engine,
            )
            .expect("the QuickSight store");
            let store = state.lock();
            let stored = store
                .ingestions
                .get(&(
                    ACCOUNT.to_string(),
                    id.to_string(),
                    ingestion_id.to_string(),
                ))
                .unwrap_or_else(|| {
                    panic!("case {import_mode}: the returned IngestionId is not stored")
                });
            assert_eq!(
                stored.ingestion_status, "INITIALIZED",
                "case {import_mode}: a new ingestion starts in INITIALIZED, got {:?}",
                stored.ingestion_status
            );
            // The completion the clock owes is materialised by time, not by a sleep,
            // and a caller acting straight away still sees the non-terminal status.
            let started = stored.completes_at
                - service_com_amazonaws_quicksight_quicksight_20180401::state::INGESTION_DURATION;
            assert_eq!(
                stored.status_at(started),
                "INITIALIZED",
                "case {import_mode}: at the start instant the ingestion is not yet complete"
            );
            assert_eq!(
                stored.status_at(stored.completes_at + Duration::from_millis(1)),
                "COMPLETED",
                "case {import_mode}: once due, the ingestion reports COMPLETED"
            );
            assert!(
                stored.completes_at > started,
                "case {import_mode}: the transition span must not be zero"
            );
        }

        let (status, body) = harness.describe_data_set(ACCOUNT, id).await;
        assert_eq!(
            status, 200,
            "case {import_mode}: describe expected 200, got {status} with {body}"
        );
        let data_set = &body["DataSet"];
        assert_eq!(
            data_set["Name"],
            json!("Sales"),
            "case {import_mode}: describe returned the wrong Name: {body}"
        );
        assert_eq!(
            data_set["ImportMode"],
            json!(import_mode),
            "case {import_mode}: describe returned the wrong ImportMode: {body}"
        );
        assert_eq!(
            data_set["PhysicalTableMap"]["orders-table"]["RelationalTable"]["Name"],
            json!("orders"),
            "case {import_mode}: describe lost the submitted PhysicalTableMap: {body}"
        );
        // The output columns are derived from the tables the data set is built on.
        assert_eq!(
            data_set["OutputColumns"],
            json!([
                { "Name": "order_id", "Type": "INTEGER" },
                { "Name": "customer", "Type": "STRING" },
            ]),
            "case {import_mode}: OutputColumns must come from the physical table's columns: {body}"
        );
        assert_eq!(
            data_set["ConsumedSpiceCapacityInBytes"],
            json!(0),
            "case {import_mode}: nothing is ingested yet, so no SPICE capacity is used: {body}"
        );
        assert_epoch_timestamp(import_mode, "CreatedTime", &data_set["CreatedTime"]);
    }
}

#[tokio::test]
async fn a_physical_table_naming_an_unstored_data_source_is_not_found() {
    let harness = Harness::new();
    let stored = harness.data_source_fixture(ACCOUNT, "ds-1", "ATHENA").await;
    let absent = data_source_arn(ACCOUNT, "ds-absent");
    // The same data source, but owned by another account — invisible here.
    let other_account = data_source_arn(OTHER_ACCOUNT, "ds-1");

    // Rows: three of the five kinds of PhysicalTable, each naming its data source by
    // ARN, plus a map where only the second entry is unresolvable.
    let cases: [(&str, Value); 6] = [
        (
            "RelationalTable",
            json!({ "t": { "RelationalTable": {
                "DataSourceArn": absent, "Name": "orders",
                "InputColumns": [{ "Name": "a", "Type": "STRING" }] } } }),
        ),
        (
            "CustomSql",
            json!({ "t": { "CustomSql": {
                "DataSourceArn": absent, "Name": "q", "SqlQuery": "select 1",
                "Columns": [{ "Name": "a", "Type": "INTEGER" }] } } }),
        ),
        (
            "S3Source",
            json!({ "t": { "S3Source": {
                "DataSourceArn": absent,
                "InputColumns": [{ "Name": "a", "Type": "STRING" }] } } }),
        ),
        (
            "second entry of two",
            json!({
                "ok": { "RelationalTable": {
                    "DataSourceArn": stored, "Name": "orders",
                    "InputColumns": [{ "Name": "a", "Type": "STRING" }] } },
                "zz-bad": { "RelationalTable": {
                    "DataSourceArn": other_account, "Name": "orders",
                    "InputColumns": [{ "Name": "a", "Type": "STRING" }] } },
            }),
        ),
        (
            "an ARN of another service entirely",
            json!({ "t": { "RelationalTable": {
                "DataSourceArn": "arn:aws:s3:::some-bucket", "Name": "orders",
                "InputColumns": [{ "Name": "a", "Type": "STRING" }] } } }),
        ),
        (
            "the right id in the wrong region",
            json!({ "t": { "RelationalTable": {
                "DataSourceArn": format!("arn:aws:quicksight:eu-west-1:{ACCOUNT}:datasource/ds-1"),
                "Name": "orders",
                "InputColumns": [{ "Name": "a", "Type": "STRING" }] } } }),
        ),
    ];
    for (case, physical_table_map) in cases {
        let (status, body) = harness
            .create_data_set(ACCOUNT, "dset-bad", "Sales", "SPICE", physical_table_map)
            .await;
        assert_eq!(
            status, 404,
            "case {case}: expected 404 for an unresolvable DataSourceArn, got {status} with {body}"
        );
        assert_eq!(
            body["__type"],
            json!("ResourceNotFoundException"),
            "case {case}: expected ResourceNotFoundException, got {body}"
        );
        let (describe_status, describe_body) = harness.describe_data_set(ACCOUNT, "dset-bad").await;
        assert_eq!(
            describe_status, 404,
            "case {case}: a refused create must store nothing, got {describe_status} with {describe_body}"
        );
    }
}

#[tokio::test]
async fn an_import_mode_outside_the_models_enum_is_refused() {
    let harness = Harness::new();
    let arn = harness.data_source_fixture(ACCOUNT, "ds-1", "ATHENA").await;
    for import_mode in ["spice", "SPICE_PLUS", ""] {
        let (status, body) = harness
            .create_data_set(
                ACCOUNT,
                "dset-bad-mode",
                "Sales",
                import_mode,
                relational_table_map(&arn),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {import_mode:?}: expected 400 for an ImportMode outside the enum, got {status} with {body}"
        );
    }
}

#[tokio::test]
async fn listing_pages_through_every_stored_item_exactly_once() {
    let harness = Harness::new();
    let arn = harness.data_source_fixture(ACCOUNT, "ds-page", "ATHENA").await;
    let ids: Vec<String> = (0..7).map(|n| format!("dset-{n:02}")).collect();
    for id in &ids {
        let (status, body) = harness
            .create_data_set(ACCOUNT, id, "Sales", "DIRECT_QUERY", relational_table_map(&arn))
            .await;
        assert_eq!(status, 200, "fixture {id}: got {status} with {body}");
    }

    // Rows: page sizes at both published bounds of MaxResults (1..100) and in between,
    // plus the unpaginated request. Each must walk the 7 data sets exactly once.
    for max_results in [None, Some(1), Some(2), Some(3), Some(7), Some(100)] {
        let case = format!("max-results={max_results:?}");
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let query = match (&token, max_results) {
                (Some(token), Some(max)) => format!("?max-results={max}&next-token={token}"),
                (Some(token), None) => format!("?next-token={token}"),
                (None, Some(max)) => format!("?max-results={max}"),
                (None, None) => String::new(),
            };
            let (status, body) = harness.list_data_sets(ACCOUNT, &query).await;
            assert_eq!(
                status, 200,
                "case {case}: list expected 200, got {status} with {body}"
            );
            let page = body["DataSetSummaries"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case}: no DataSetSummaries in {body}"))
                .clone();
            if let Some(max) = max_results {
                assert!(
                    page.len() <= usize::try_from(max).unwrap_or_default(),
                    "case {case}: a page held {} items, more than MaxResults: {body}",
                    page.len()
                );
            }
            for summary in &page {
                assert_eq!(
                    summary["ImportMode"],
                    json!("DIRECT_QUERY"),
                    "case {case}: a summary came back with the wrong ImportMode: {summary}"
                );
                assert_eq!(
                    summary["Arn"],
                    json!(format!(
                        "arn:aws:quicksight:{REGION}:{ACCOUNT}:dataset/{}",
                        summary["DataSetId"].as_str().unwrap_or_default()
                    )),
                    "case {case}: a summary came back with the wrong Arn: {summary}"
                );
                assert_epoch_timestamp(&case, "CreatedTime", &summary["CreatedTime"]);
                seen.push(summary["DataSetId"].as_str().unwrap_or_default().to_string());
            }
            pages += 1;
            assert!(
                pages <= ids.len() + 1,
                "case {case}: pagination did not terminate after {pages} pages"
            );
            match body["NextToken"].as_str() {
                Some(next) => token = Some(next.to_string()),
                None => break,
            }
        }
        let mut sorted = seen.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(
            sorted, ids,
            "case {case}: paging must yield every id exactly once, saw {seen:?}"
        );
    }
}

#[tokio::test]
async fn a_next_token_this_service_did_not_issue_is_refused() {
    let harness = Harness::new();
    // Rows: an opaque-looking token, a token with this service's prefix but a
    // non-hex body, and an empty one.
    for token in ["not-a-token", "qs1-zzzz", "qs1-abc", ""] {
        for (case, list) in [("data sets", "data-sets"), ("data sources", "data-sources")] {
            let (status, body) = harness
                .call(
                    "GET",
                    &format!("/accounts/{ACCOUNT}/{list}?next-token={token}"),
                    None,
                )
                .await;
            assert_eq!(
                status, 400,
                "case {case} {token:?}: expected 400 for an unparseable NextToken, got {status} with {body}"
            );
            assert_eq!(
                body["__type"],
                json!("InvalidNextTokenException"),
                "case {case} {token:?}: expected InvalidNextTokenException, got {body}"
            );
        }
    }
}

#[tokio::test]
async fn a_max_results_outside_the_modelled_range_is_refused() {
    let harness = Harness::new();
    // The model constrains MaxResults to 1..100: each published bound is accepted and
    // the value just past it is refused.
    for (max_results, expected) in [(1, 200), (100, 200), (0, 400), (101, 400)] {
        let (status, body) = harness
            .list_data_sets(ACCOUNT, &format!("?max-results={max_results}"))
            .await;
        assert_eq!(
            status, expected,
            "case max-results={max_results}: expected {expected}, got {status} with {body}"
        );
    }
}

#[tokio::test]
async fn a_deleted_resource_is_gone_from_every_read() {
    let harness = Harness::new();
    let arn = harness.data_source_fixture(ACCOUNT, "ds-1", "ATHENA").await;
    for id in ["dset-keep", "dset-drop"] {
        let (status, body) = harness
            .create_data_set(ACCOUNT, id, "Sales", "SPICE", relational_table_map(&arn))
            .await;
        assert_eq!(status, 200, "fixture {id}: got {status} with {body}");
    }

    let (status, body) = harness.delete_data_set(ACCOUNT, "dset-drop").await;
    assert_eq!(status, 200, "delete expected 200, got {status} with {body}");
    assert_eq!(
        body["Arn"],
        json!(format!("arn:aws:quicksight:{REGION}:{ACCOUNT}:dataset/dset-drop")),
        "delete must echo the deleted resource's ARN: {body}"
    );
    assert_eq!(
        body["DataSetId"],
        json!("dset-drop"),
        "delete must echo the deleted id: {body}"
    );

    let (status, body) = harness.describe_data_set(ACCOUNT, "dset-drop").await;
    assert_eq!(
        status, 404,
        "a deleted data set must not describe, got {status} with {body}"
    );
    let (_, body) = harness.list_data_sets(ACCOUNT, "").await;
    let listed: Vec<&str> = body["DataSetSummaries"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["DataSetId"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        listed,
        vec!["dset-keep"],
        "the deleted data set must be gone from the list: {body}"
    );
    // Its ingestions went with it.
    let state =
        service_com_amazonaws_quicksight_quicksight_20180401::state::service_state(&*harness.engine)
            .expect("the QuickSight store");
    let remaining: Vec<String> = state
        .lock()
        .ingestions
        .keys()
        .map(|(_, data_set_id, _)| data_set_id.clone())
        .collect();
    assert!(
        !remaining.iter().any(|id| id == "dset-drop"),
        "a deleted data set's ingestions must be gone too, left: {remaining:?}"
    );

    let (status, body) = harness.delete_data_source(ACCOUNT, "ds-1").await;
    assert_eq!(
        status, 200,
        "deleting the data source expected 200, got {status} with {body}"
    );
    let (status, body) = harness.describe_data_source(ACCOUNT, "ds-1").await;
    assert_eq!(
        status, 404,
        "a deleted data source must not describe, got {status} with {body}"
    );
    let (_, body) = harness.list_data_sources(ACCOUNT, "").await;
    assert_eq!(
        body["DataSources"].as_array().map(Vec::len),
        Some(0),
        "the deleted data source must be gone from the list: {body}"
    );
}

#[tokio::test]
async fn a_read_does_not_change_what_the_next_caller_sees() {
    let harness = Harness::new();
    let arn = harness.data_source_fixture(ACCOUNT, "ds-1", "ATHENA").await;
    let (status, body) = harness
        .create_data_set(
            ACCOUNT,
            "dset-1",
            "Sales",
            "SPICE",
            relational_table_map(&arn),
        )
        .await;
    assert_eq!(status, 200, "fixture data set: got {status} with {body}");

    let snapshot = {
        let state = service_com_amazonaws_quicksight_quicksight_20180401::state::service_state(
            &*harness.engine,
        )
        .expect("the QuickSight store");
        let store = state.lock();
        format!("{:?}", (&store.data_sources, &store.data_sets, &store.ingestions))
    };

    // Rows: every reporting operation in the slice, each called twice.
    for _ in 0..2 {
        for (case, path) in [
            ("DescribeDataSource", format!("/accounts/{ACCOUNT}/data-sources/ds-1")),
            ("DescribeDataSet", format!("/accounts/{ACCOUNT}/data-sets/dset-1")),
            ("ListDataSources", format!("/accounts/{ACCOUNT}/data-sources")),
            ("ListDataSets", format!("/accounts/{ACCOUNT}/data-sets")),
        ] {
            let (status, body) = harness.call("GET", &path, None).await;
            assert_eq!(status, 200, "case {case}: expected 200, got {status} with {body}");
        }
    }

    let after = {
        let state = service_com_amazonaws_quicksight_quicksight_20180401::state::service_state(
            &*harness.engine,
        )
        .expect("the QuickSight store");
        let store = state.lock();
        format!("{:?}", (&store.data_sources, &store.data_sets, &store.ingestions))
    };
    assert_eq!(
        after, snapshot,
        "a reporting operation changed the store it reports on"
    );
}

#[tokio::test]
async fn an_unimplemented_operation_still_answers_501() {
    let harness = Harness::new();
    // The rest of QuickSight is untouched by this slice: it must keep saying
    // "not written yet" rather than answering an empty success.
    let (status, body) = harness
        .call(
            "GET",
            &format!("/accounts/{ACCOUNT}/data-sets/dset-1/ingestions"),
            None,
        )
        .await;
    assert_eq!(
        status, 501,
        "ListIngestions is still a stub and must answer 501, got {status} with {body}"
    );
}

#[tokio::test]
async fn a_create_is_refused_once_the_accounts_ceiling_is_reached() {
    use service_com_amazonaws_quicksight_quicksight_20180401::state as qs_state;

    let harness = Harness::new();
    let arn = harness.data_source_fixture(ACCOUNT, "ds-1", "ATHENA").await;
    let (status, body) = harness
        .create_data_set(
            ACCOUNT,
            "dset-1",
            "Sales",
            "DIRECT_QUERY",
            relational_table_map(&arn),
        )
        .await;
    assert_eq!(status, 200, "fixture data set: got {status} with {body}");

    // Fill the account to its ceiling by cloning the two stored records under fresh
    // ids — the ceiling, not the filling, is what is under test here.
    {
        let state = qs_state::service_state(&*harness.engine).expect("the QuickSight store");
        let mut store = state.lock();
        let source = store
            .data_sources
            .get(&(ACCOUNT.to_string(), "ds-1".to_string()))
            .cloned()
            .expect("the fixture data source");
        // The fixture already holds one of each, so fill to exactly the ceiling.
        for n in 0..qs_state::MAX_DATA_SOURCES_PER_ACCOUNT - 1 {
            let id = format!("filler-{n:05}");
            let mut record = source.clone();
            record.arn = format!("arn:aws:quicksight:{REGION}:{ACCOUNT}:datasource/{id}");
            record.data_source_id = id.clone();
            store.data_sources.insert((ACCOUNT.to_string(), id), record);
        }
        let data_set = store
            .data_sets
            .get(&(ACCOUNT.to_string(), "dset-1".to_string()))
            .cloned()
            .expect("the fixture data set");
        for n in 0..qs_state::MAX_DATA_SETS_PER_ACCOUNT - 1 {
            let id = format!("filler-{n:05}");
            let mut record = data_set.clone();
            record.arn = format!("arn:aws:quicksight:{REGION}:{ACCOUNT}:dataset/{id}");
            record.data_set_id = id.clone();
            store.data_sets.insert((ACCOUNT.to_string(), id), record);
        }
    }

    {
        let state = qs_state::service_state(&*harness.engine).expect("the QuickSight store");
        let store = state.lock();
        assert_eq!(
            store.data_source_count(ACCOUNT),
            qs_state::MAX_DATA_SOURCES_PER_ACCOUNT,
            "the account must be filled to exactly the data source ceiling"
        );
        assert_eq!(
            store.data_set_count(ACCOUNT),
            qs_state::MAX_DATA_SETS_PER_ACCOUNT,
            "the account must be filled to exactly the data set ceiling"
        );
    }

    // Rows: both creates, at the ceiling, then the same create for an account that is
    // nowhere near it — the ceiling is per account, not per process.
    let (status, body) = harness
        .create_data_source(ACCOUNT, "ds-over", "Too many", "ATHENA")
        .await;
    assert_eq!(
        status, 409,
        "case data source at the ceiling: expected 409, got {status} with {body}"
    );
    assert_eq!(
        body["__type"],
        json!("LimitExceededException"),
        "case data source at the ceiling: expected LimitExceededException, got {body}"
    );

    let (status, body) = harness
        .create_data_set(
            ACCOUNT,
            "dset-over",
            "Too many",
            "SPICE",
            relational_table_map(&arn),
        )
        .await;
    assert_eq!(
        status, 409,
        "case data set at the ceiling: expected 409, got {status} with {body}"
    );
    assert_eq!(
        body["__type"],
        json!("LimitExceededException"),
        "case data set at the ceiling: expected LimitExceededException, got {body}"
    );

    let (status, body) = harness
        .create_data_source(OTHER_ACCOUNT, "ds-elsewhere", "Fine", "ATHENA")
        .await;
    assert_eq!(
        status, 202,
        "case another account under the ceiling: expected 202, got {status} with {body}"
    );

    // Freeing a slot lets the create through again.
    let (status, body) = harness.delete_data_source(ACCOUNT, "filler-00000").await;
    assert_eq!(status, 200, "freeing a slot: got {status} with {body}");
    let (status, body) = harness
        .create_data_source(ACCOUNT, "ds-over", "Now there is room", "ATHENA")
        .await;
    assert_eq!(
        status, 202,
        "case a freed slot: expected 202, got {status} with {body}"
    );
}

#[tokio::test]
async fn a_create_is_refused_once_the_whole_store_is_full_however_the_account_id_varies() {
    use service_com_amazonaws_quicksight_quicksight_20180401::state as qs_state;

    let harness = Harness::new();
    let arn = harness.data_source_fixture(ACCOUNT, "ds-1", "ATHENA").await;
    let (status, body) = harness
        .create_data_set(
            ACCOUNT,
            "dset-1",
            "Sales",
            "DIRECT_QUERY",
            relational_table_map(&arn),
        )
        .await;
    assert_eq!(status, 200, "fixture data set: got {status} with {body}");

    // Fill both stores to their TOTAL ceilings, spread over many synthetic account ids
    // — the shape a create loop that varies the request's account id produces.
    {
        let state = qs_state::service_state(&*harness.engine).expect("the QuickSight store");
        let mut store = state.lock();
        let source = store
            .data_sources
            .get(&(ACCOUNT.to_string(), "ds-1".to_string()))
            .cloned()
            .expect("the fixture data source");
        for n in 0..qs_state::MAX_DATA_SOURCES - 1 {
            let account = format!("{:012}", 100_000_000 + n / 100);
            let id = format!("filler-{n:06}");
            let mut record = source.clone();
            record.arn = format!("arn:aws:quicksight:{REGION}:{account}:datasource/{id}");
            record.data_source_id = id.clone();
            store.data_sources.insert((account, id), record);
        }
        let data_set = store
            .data_sets
            .get(&(ACCOUNT.to_string(), "dset-1".to_string()))
            .cloned()
            .expect("the fixture data set");
        for n in 0..qs_state::MAX_DATA_SETS - 1 {
            let account = format!("{:012}", 100_000_000 + n / 100);
            let id = format!("filler-{n:06}");
            let mut record = data_set.clone();
            record.arn = format!("arn:aws:quicksight:{REGION}:{account}:dataset/{id}");
            record.data_set_id = id.clone();
            store.data_sets.insert((account, id), record);
        }
        assert_eq!(
            store.data_sources.len(),
            qs_state::MAX_DATA_SOURCES,
            "the store must be filled to exactly the total data source ceiling"
        );
        assert_eq!(
            store.data_sets.len(),
            qs_state::MAX_DATA_SETS,
            "the store must be filled to exactly the total data set ceiling"
        );
    }

    // Rows: a brand-new account id — far below the per-account ceiling — for both
    // creates. The total ceiling holds however the caller varies the account id.
    for account in [OTHER_ACCOUNT, "999999999999"] {
        let (status, body) = harness
            .create_data_source(account, "ds-over", "Too many", "ATHENA")
            .await;
        assert_eq!(
            status, 409,
            "case account {account}: a fresh account must not reset the total ceiling, got {status} with {body}"
        );
        assert_eq!(
            body["__type"],
            json!("LimitExceededException"),
            "case account {account}: expected LimitExceededException, got {body}"
        );

        let (status, body) = harness
            .create_data_set(
                account,
                "dset-over",
                "Too many",
                "SPICE",
                relational_table_map(&arn),
            )
            .await;
        assert_eq!(
            status, 409,
            "case account {account}: a fresh account must not reset the total data set ceiling, got {status} with {body}"
        );
        assert_eq!(
            body["__type"],
            json!("LimitExceededException"),
            "case account {account}: expected LimitExceededException, got {body}"
        );
    }
}

#[tokio::test]
async fn an_account_id_outside_the_modelled_pattern_is_refused() {
    let harness = Harness::new();
    // `AwsAccountId` is `len 12..12, pattern ^[0-9]{12}$`, enforced before the handler
    // runs, so a malformed account id never becomes a store key. Rows: too short, too
    // long, and non-digits.
    for account in ["12345678901", "1234567890123", "abcdefghijkl"] {
        let (status, body) = harness
            .create_data_source(account, "ds-1", "src", "ATHENA")
            .await;
        assert_eq!(
            status, 400,
            "case account {account:?}: expected 400 for an account id outside the pattern, got {status} with {body}"
        );
        let (status, body) = harness.describe_data_source(account, "ds-1").await;
        assert_eq!(
            status, 400,
            "case account {account:?}: describe must refuse it too, got {status} with {body}"
        );
    }
}

/// The clock-owed span of a SPICE ingestion is a real, non-zero duration.
#[test]
fn an_ingestions_completion_is_due_within_the_chosen_span() {
    let span = service_com_amazonaws_quicksight_quicksight_20180401::state::INGESTION_DURATION;
    assert!(
        span >= Duration::from_millis(250) && span <= Duration::from_millis(750),
        "the transition span must be between 250 and 750 ms, got {span:?}"
    );
    assert!(
        SystemTime::now() + span > SystemTime::now(),
        "the span must move the due instant forward"
    );
}

// ---------------------------------------------------------------------------
// Ingestions: the refresh of ONE data set — the call that starts it, the read
// that reports it and the cancel that stops it.
//
// The rule these cases assert: an ingestion is a child of one data set,
// identified by `(AwsAccountId, DataSetId, IngestionId)`; an ingestion loads a
// data set's rows into SPICE, so `CreateIngestion` mints and starts one only for
// a data set held in SPICE and refuses a call naming a data set in any other
// import mode. A started refresh begins in a non-terminal status and the clock
// then carries it to `COMPLETED`, or to `CANCELLED` when a cancel takes it out
// of flight, and every read and cancel answers from that one stored record. So
// each row varies what the rule generalises over — the import mode, the
// ingestion type, the form of the ids, the data set, the account and the
// account's edition — rather than re-running one recorded call.
// ---------------------------------------------------------------------------

/// A data set's ingestion ARN in [`REGION`].
fn ingestion_arn(account: &str, data_set_id: &str, ingestion_id: &str) -> String {
    format!("arn:aws:quicksight:{REGION}:{account}:dataset/{data_set_id}/ingestion/{ingestion_id}")
}

/// A data set's ARN in [`REGION`].
fn data_set_arn(account: &str, data_set_id: &str) -> String {
    format!("arn:aws:quicksight:{REGION}:{account}:dataset/{data_set_id}")
}

/// `PUT /accounts/{account}/data-sets/{data_set_id}/ingestions/{ingestion_id}`, with
/// `IngestionType` left out of the body when the row names none.
async fn create_ingestion(
    harness: &Harness,
    account: &str,
    data_set_id: &str,
    ingestion_id: &str,
    ingestion_type: Option<&str>,
) -> (u16, Value) {
    let mut body = json!({});
    if let Some(ingestion_type) = ingestion_type {
        body["IngestionType"] = json!(ingestion_type);
    }
    harness
        .call(
            "PUT",
            &format!("/accounts/{account}/data-sets/{data_set_id}/ingestions/{ingestion_id}"),
            Some(body),
        )
        .await
}

async fn describe_ingestion(
    harness: &Harness,
    account: &str,
    data_set_id: &str,
    ingestion_id: &str,
) -> (u16, Value) {
    let (status, body, _) =
        ingestion_call_in_region(harness, REGION, "GET", account, data_set_id, ingestion_id).await;
    (status, body)
}

async fn cancel_ingestion(
    harness: &Harness,
    account: &str,
    data_set_id: &str,
    ingestion_id: &str,
) -> (u16, Value) {
    let (status, body, _) =
        ingestion_call_in_region(harness, REGION, "DELETE", account, data_set_id, ingestion_id)
            .await;
    (status, body)
}

/// Create a data source and a data set of `import_mode` under `account`, so a row has a
/// data set to refresh. The source carries no `DataSourceParameters`, so it describes no
/// connection to test.
async fn data_set_to_refresh(
    harness: &Harness,
    account: &str,
    data_set_id: &str,
    import_mode: &str,
) {
    data_set_to_refresh_in(harness, REGION, account, data_set_id, import_mode).await;
}

/// [`data_set_to_refresh`], created by calls signed for `region`, so a row that addresses
/// the data set from another region creates it there first.
async fn data_set_to_refresh_in(
    harness: &Harness,
    region: &str,
    account: &str,
    data_set_id: &str,
    import_mode: &str,
) {
    let source_arn = harness
        .data_source_fixture_in(region, account, &format!("src-{data_set_id}"), "ATHENA")
        .await;
    let (status, body) = harness
        .create_data_set_in(
            region,
            account,
            data_set_id,
            "Sales",
            import_mode,
            relational_table_map(&source_arn),
        )
        .await;
    assert_eq!(
        status, 200,
        "fixture {data_set_id} ({import_mode}) in {region}: create returned {status} with {body}"
    );
}

/// Bring the terminal transition the clock owes one ingestion forward, so a case can
/// observe the status it ends in without waiting out the span.
fn settle_ingestion(harness: &Harness, account: &str, data_set_id: &str, ingestion_id: &str) {
    let state = qs_state::service_state(&*harness.engine).expect("the QuickSight store");
    let mut store = state.lock();
    let record = store
        .ingestion_mut(account, data_set_id, ingestion_id)
        .unwrap_or_else(|| panic!("case {ingestion_id:?}: the created ingestion is not stored"));
    record.completes_at = SystemTime::now() - Duration::from_millis(1);
}

/// The status one stored ingestion reports at the instant it started — the status a
/// caller acting straight after the create sees, read off the stored due instant rather
/// than off the wall clock.
fn ingestion_status_at_start(
    harness: &Harness,
    account: &str,
    data_set_id: &str,
    ingestion_id: &str,
) -> String {
    let state = qs_state::service_state(&*harness.engine).expect("the QuickSight store");
    let store = state.lock();
    let record = store
        .ingestion(account, data_set_id, ingestion_id)
        .unwrap_or_else(|| panic!("case {ingestion_id:?}: the created ingestion is not stored"));
    record
        .status_at(record.completes_at - qs_state::INGESTION_DURATION)
        .to_string()
}

/// One refresh of one data set, and what the ingestion it starts must report.
struct IngestionCase {
    /// The data set the row refreshes, created by the row itself.
    data_set_id: &'static str,
    /// Its `ImportMode`, which decides the status the refresh ends in.
    import_mode: &'static str,
    /// The `IngestionId` the row addresses, varied over the forms the model's pattern
    /// (`^[a-zA-Z0-9-_]+$`, 1..128) allows.
    ingestion_id: String,
    /// The `IngestionType` the request names, or `None` to leave the member out.
    ingestion_type: Option<&'static str>,
    /// The `IngestionRequestType` the ingestion must then report.
    expected_request_type: &'static str,
}

/// Rows spanning both members of `IngestionType` plus a request that names no type at
/// all, over `IngestionId`s of different forms (a dash, an underscore, mixed case, the
/// model's minimum and maximum length). Catalog source:
/// `smithy_query(query="shape", shape="IngestionType")`; the id's form is what
/// `IngestionId`'s own `@pattern` (`^[a-zA-Z0-9-_]+$`, 1..128) allows.
fn ingestion_cases() -> Vec<IngestionCase> {
    vec![
        IngestionCase {
            data_set_id: "dset-spice-default",
            import_mode: "SPICE",
            ingestion_id: "ing-1".to_string(),
            ingestion_type: None,
            expected_request_type: "FULL_REFRESH",
        },
        IngestionCase {
            data_set_id: "dset-spice-full",
            import_mode: "SPICE",
            ingestion_id: "Ingestion_2".to_string(),
            ingestion_type: Some("FULL_REFRESH"),
            expected_request_type: "FULL_REFRESH",
        },
        IngestionCase {
            data_set_id: "dset-spice-incremental",
            import_mode: "SPICE",
            // The model's maximum `IngestionId` length.
            ingestion_id: "i".repeat(128),
            ingestion_type: Some("INCREMENTAL_REFRESH"),
            expected_request_type: "INCREMENTAL_REFRESH",
        },
        IngestionCase {
            data_set_id: "dset-spice-short-id",
            import_mode: "SPICE",
            // The model's minimum `IngestionId` length.
            ingestion_id: "i".to_string(),
            ingestion_type: Some("FULL_REFRESH"),
            expected_request_type: "FULL_REFRESH",
        },
    ]
}

#[tokio::test]
async fn a_started_ingestion_reads_back_and_completes_when_the_clock_owes_it() {
    let harness = Harness::new();

    for case in ingestion_cases() {
        let IngestionCase {
            data_set_id,
            import_mode,
            ingestion_id,
            ingestion_type,
            expected_request_type,
        } = case;
        let name = format!("{data_set_id}/{ingestion_type:?}");
        data_set_to_refresh(&harness, ACCOUNT, data_set_id, import_mode).await;

        let (status, body) =
            create_ingestion(&harness, ACCOUNT, data_set_id, &ingestion_id, ingestion_type).await;
        assert_eq!(
            status, 200,
            "case {name}: create expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(ingestion_arn(ACCOUNT, data_set_id, &ingestion_id)),
            "case {name}: create must report the ARN of the ingestion it started: {body}"
        );
        assert_eq!(
            body["IngestionId"],
            json!(ingestion_id),
            "case {name}: create echoed the wrong IngestionId: {body}"
        );
        assert_eq!(
            body["IngestionStatus"],
            json!("INITIALIZED"),
            "case {name}: a refresh starts in a non-terminal status: {body}"
        );

        // A caller acting at the instant the refresh started still sees that
        // non-terminal status: the span the clock owes it is not zero.
        assert_eq!(
            ingestion_status_at_start(&harness, ACCOUNT, data_set_id, &ingestion_id),
            "INITIALIZED",
            "case {name}: at the start instant the ingestion is already over"
        );

        // Read back before the transition falls due: the record is there, reporting the
        // status it was started in.
        let (status, body) = describe_ingestion(&harness, ACCOUNT, data_set_id, &ingestion_id).await;
        assert_eq!(
            status, 200,
            "case {name}: describe expected 200, got {status} with {body}"
        );
        let ingestion = &body["Ingestion"];
        assert_eq!(
            ingestion["Arn"],
            json!(ingestion_arn(ACCOUNT, data_set_id, &ingestion_id)),
            "case {name}: describe reported the wrong Arn: {body}"
        );
        assert_eq!(
            ingestion["IngestionId"],
            json!(ingestion_id),
            "case {name}: describe reported the wrong IngestionId: {body}"
        );
        assert_eq!(
            ingestion["RequestSource"],
            json!("MANUAL"),
            "case {name}: a refresh the caller asked for has a MANUAL request source: {body}"
        );
        assert_eq!(
            ingestion["RequestType"],
            json!(expected_request_type),
            "case {name}: describe reported the wrong RequestType: {body}"
        );
        assert_epoch_timestamp(&name, "Ingestion.CreatedTime", &ingestion["CreatedTime"]);
        assert_eq!(
            ingestion["ErrorInfo"],
            Value::Null,
            "case {name}: a refresh that is running reports no ErrorInfo: {body}"
        );

        // Once the clock owes the transition, the read reports the status the refresh
        // ends in.
        settle_ingestion(&harness, ACCOUNT, data_set_id, &ingestion_id);
        let (status, body) = describe_ingestion(&harness, ACCOUNT, data_set_id, &ingestion_id).await;
        assert_eq!(
            status, 200,
            "case {name}: describe after the span expected 200, got {status} with {body}"
        );
        let ingestion = &body["Ingestion"];
        assert_eq!(
            ingestion["IngestionStatus"],
            json!("COMPLETED"),
            "case {name}: expected the refresh to end COMPLETED: {body}"
        );
        assert_eq!(
            ingestion["ErrorInfo"],
            Value::Null,
            "case {name}: a refresh that loaded its rows reports no ErrorInfo: {body}"
        );
    }
}

/// The `DataSetImportMode` members a data set can be in, and whether a refresh of one
/// has rows to load. Catalog source:
/// `smithy_query(query="shape", shape="DataSetImportMode")`.
const IMPORT_MODES: &[(&str, bool)] = &[("SPICE", true), ("DIRECT_QUERY", false)];

#[tokio::test]
async fn a_refresh_of_a_data_set_that_is_not_held_in_spice_is_refused() {
    let harness = Harness::new();

    for (import_mode, refreshable) in IMPORT_MODES {
        let data_set_id = &format!("dset-{}", import_mode.to_lowercase());
        data_set_to_refresh(&harness, ACCOUNT, data_set_id, import_mode).await;

        // Rows: with and without an `IngestionType`, so what decides the answer is the
        // import mode the data set is in and nothing the request names.
        for ingestion_type in [None, Some("FULL_REFRESH"), Some("INCREMENTAL_REFRESH")] {
            let case = format!("{import_mode}/{ingestion_type:?}");
            let ingestion_id = format!("ing-{}", ingestion_type.unwrap_or("none"));
            let (status, body) =
                create_ingestion(&harness, ACCOUNT, data_set_id, &ingestion_id, ingestion_type)
                    .await;
            if *refreshable {
                assert_eq!(
                    status, 200,
                    "case {case}: a data set held in SPICE can be refreshed, got {status} with {body}"
                );
                continue;
            }
            assert_eq!(
                status, 400,
                "case {case}: refreshing a data set not held in SPICE expected 400, got {status} with {body}"
            );
            assert_eq!(
                body["Message"],
                json!(not_accelerated_message(&data_set_arn(ACCOUNT, data_set_id))),
                "case {case}: the refusal must say the data set is not accelerated and \
                 label the data set it declined to refresh: {body}"
            );

            // The refused call started nothing: the data set holds no record under that
            // id, which is a different refusal from the data set itself being absent.
            let (status, read) =
                describe_ingestion(&harness, ACCOUNT, data_set_id, &ingestion_id).await;
            assert_eq!(
                status, 400,
                "case {case}: a refused refresh must start no ingestion, got {status} with {read}"
            );
            assert_eq!(
                read["Message"],
                json!(format!(
                    "No record with datasetId {data_set_id} and ingestionId {ingestion_id}"
                )),
                "case {case}: the read must report no record for that id: {read}"
            );
        }
    }
}

/// A second region, so a row shows the data set the refusal labels is addressed in the
/// region the request was signed for rather than in a fixed one.
const OTHER_REGION: &str = "eu-central-1";

/// The sentence a refresh of a data set that is not held in SPICE is refused with: the
/// data set is not accelerated, so the refresh does not happen, and the `datasetId: `
/// label carries the data set's own ARN as its only variable part.
fn not_accelerated_message(data_set_arn: &str) -> String {
    format!("DataSet is not accelerated. Will not refresh. datasetId: {data_set_arn}")
}

/// A data set's ARN in `region`, as the service builds it from the request's own path
/// labels.
fn data_set_arn_in(region: &str, account: &str, data_set_id: &str) -> String {
    format!("arn:aws:quicksight:{region}:{account}:dataset/{data_set_id}")
}

/// [`create_ingestion`], signed for `region` and reporting the response headers, so a
/// row can read the error class off `x-amzn-errortype` and see the region the ARN in the
/// message is scoped to.
async fn create_ingestion_in_region(
    harness: &Harness,
    region: &str,
    account: &str,
    data_set_id: &str,
    ingestion_id: &str,
    ingestion_type: Option<&str>,
) -> (u16, Value, http::HeaderMap) {
    let mut body = json!({});
    if let Some(ingestion_type) = ingestion_type {
        body["IngestionType"] = json!(ingestion_type);
    }
    harness
        .call_reporting_headers(
            region,
            "PUT",
            &format!("/accounts/{account}/data-sets/{data_set_id}/ingestions/{ingestion_id}"),
            Some(body),
        )
        .await
}

/// One refused refresh: where the data set lives, how the request addresses it, and
/// which import mode it is held in.
struct NotAcceleratedCase {
    /// The region the request is signed for, which is the region of the ARN the refusal
    /// labels.
    region: &'static str,
    /// The account holding the data set.
    account: &'static str,
    /// The data set, varied over the forms a `DataSetId` takes.
    data_set_id: String,
    /// The `IngestionId` the request addresses, varied over the forms the model's
    /// pattern (`^[a-zA-Z0-9-_]+$`, 1..128) allows.
    ingestion_id: String,
    /// The `IngestionType` the request names, or `None` to leave the member out.
    ingestion_type: Option<&'static str>,
    /// The non-SPICE `DataSetImportMode` the data set is held in.
    import_mode: &'static str,
}

/// Rows spanning what the rule generalises over: the region the call is signed for, the
/// account, the form and length of the `DataSetId` and of the `IngestionId`, the
/// `IngestionType` the request names, and the non-SPICE import mode the data set is held
/// in. The modes a data set can be held in are the members of the model's
/// `DataSetImportMode` enum (`smithy_query(query="shape", shape="DataSetImportMode")`);
/// `SPICE` is the one a refresh has rows to load, so every other member belongs here.
fn not_accelerated_cases() -> Vec<NotAcceleratedCase> {
    vec![
        NotAcceleratedCase {
            region: REGION,
            account: ACCOUNT,
            data_set_id: "dset-direct-plain".to_string(),
            ingestion_id: "ing-1".to_string(),
            ingestion_type: None,
            import_mode: "DIRECT_QUERY",
        },
        NotAcceleratedCase {
            region: OTHER_REGION,
            account: ACCOUNT,
            data_set_id: "dset_direct_underscored".to_string(),
            ingestion_id: "Ingestion_2".to_string(),
            ingestion_type: Some("FULL_REFRESH"),
            import_mode: "DIRECT_QUERY",
        },
        NotAcceleratedCase {
            region: REGION,
            account: OTHER_ACCOUNT,
            // A one-character id, and the model's maximum `IngestionId` length.
            data_set_id: "d".to_string(),
            ingestion_id: "i".repeat(128),
            ingestion_type: Some("INCREMENTAL_REFRESH"),
            import_mode: "DIRECT_QUERY",
        },
        NotAcceleratedCase {
            region: OTHER_REGION,
            account: OTHER_ACCOUNT,
            data_set_id: format!("dset-{}", "x".repeat(60)),
            // The model's minimum `IngestionId` length.
            ingestion_id: "i".to_string(),
            ingestion_type: Some("FULL_REFRESH"),
            import_mode: "DIRECT_QUERY",
        },
    ]
}

#[tokio::test]
async fn the_refusal_of_a_refresh_of_a_data_set_not_held_in_spice_labels_that_data_set() {
    let harness = Harness::new();

    for case in not_accelerated_cases() {
        let NotAcceleratedCase {
            region,
            account,
            data_set_id,
            ingestion_id,
            ingestion_type,
            import_mode,
        } = case;
        let name = format!("{region}/{account}/{data_set_id}/{ingestion_type:?}");
        data_set_to_refresh(&harness, account, &data_set_id, import_mode).await;

        let (status, body, headers) = create_ingestion_in_region(
            &harness,
            region,
            account,
            &data_set_id,
            &ingestion_id,
            ingestion_type,
        )
        .await;
        assert_eq!(
            status, 400,
            "case {name}: refreshing a data set not held in SPICE expected 400, got \
             {status} with {body}"
        );
        assert_eq!(
            headers.get("x-amzn-errortype").and_then(|v| v.to_str().ok()),
            Some("InvalidParameterValueException"),
            "case {name}: the refused class travels in x-amzn-errortype, got {headers:?}"
        );
        let expected = not_accelerated_message(&data_set_arn_in(region, account, &data_set_id));
        assert_eq!(
            body["Message"],
            json!(expected),
            "case {name}: expected {expected:?}, got {body}"
        );
        // The data set's ARN is the only variable part: the mode it is held in is an
        // internal token the refusal does not surface.
        let message = body["Message"].as_str().unwrap_or_default();
        assert!(
            !message.contains(import_mode),
            "case {name}: the refusal must not name the import mode, got {message:?}"
        );

        // The refused call started nothing: the data set holds no record under that id.
        let (status, read) = describe_ingestion(&harness, account, &data_set_id, &ingestion_id).await;
        assert_eq!(
            status, 400,
            "case {name}: a refused refresh must start no ingestion, got {status} with {read}"
        );
        assert_eq!(
            read["Message"],
            json!(format!(
                "No record with datasetId {data_set_id} and ingestionId {ingestion_id}"
            )),
            "case {name}: the read of a run that was never started must report no record: {read}"
        );
    }
}

#[tokio::test]
async fn an_ingestion_id_the_data_set_already_holds_is_refused_and_changes_nothing() {
    let harness = Harness::new();
    data_set_to_refresh(&harness, ACCOUNT, "dset-1", "SPICE").await;
    data_set_to_refresh(&harness, ACCOUNT, "dset-2", "SPICE").await;
    data_set_to_refresh(&harness, OTHER_ACCOUNT, "dset-1", "SPICE").await;

    let (status, body) =
        create_ingestion(&harness, ACCOUNT, "dset-1", "ing-1", Some("FULL_REFRESH")).await;
    assert_eq!(status, 200, "the first create: got {status} with {body}");

    // Rows: the same id again, with and without a different IngestionType — neither may
    // replace the ingestion already running under that id.
    for ingestion_type in [None, Some("INCREMENTAL_REFRESH")] {
        let (status, body) =
            create_ingestion(&harness, ACCOUNT, "dset-1", "ing-1", ingestion_type).await;
        assert_eq!(
            status, 409,
            "case {ingestion_type:?}: an id the data set holds expected 409, got {status} with {body}"
        );
        assert_eq!(
            body["Message"],
            json!(format!(
                "Ingestion {} already exists",
                ingestion_arn(ACCOUNT, "dset-1", "ing-1")
            )),
            "case {ingestion_type:?}: the conflict must name the ingestion by its ARN: {body}"
        );
        assert_eq!(
            body["ResourceType"],
            json!("INGESTION"),
            "case {ingestion_type:?}: the conflict is about an ingestion: {body}"
        );

        let (_, read) = describe_ingestion(&harness, ACCOUNT, "dset-1", "ing-1").await;
        assert_eq!(
            read["Ingestion"]["RequestType"],
            json!("FULL_REFRESH"),
            "case {ingestion_type:?}: the refused create must not have changed the record: {read}"
        );
    }

    // The identity is the triple, so the same id is free under another data set and
    // under another account.
    for (account, data_set_id) in [(ACCOUNT, "dset-2"), (OTHER_ACCOUNT, "dset-1")] {
        let (status, body) = create_ingestion(&harness, account, data_set_id, "ing-1", None).await;
        assert_eq!(
            status, 200,
            "case {account}/{data_set_id}: the same id elsewhere expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["Arn"],
            json!(ingestion_arn(account, data_set_id, "ing-1")),
            "case {account}/{data_set_id}: the ARN must name the data set it refreshes: {body}"
        );
    }
}

/// One operation addressed at an ingestion through the data set it refreshes: its name,
/// its HTTP method, and the request body it needs — the refresh takes one, the read and
/// the cancel take none.
/// Source: smithy_query(query="operation",
/// operation="CreateIngestion,DescribeIngestion,CancelIngestion").
struct IngestionRoute {
    operation: &'static str,
    method: &'static str,
    body: Option<Value>,
}

/// Every operation this crate serves at
/// `/accounts/{AwsAccountId}/data-sets/{DataSetId}/ingestions/{IngestionId}`: the refresh
/// that starts an ingestion, the read, and the cancel. (`ListIngestions`, the fourth
/// operation addressed through a data set's ingestions, is still a stub and answers 501.)
fn ingestion_routes() -> Vec<IngestionRoute> {
    vec![
        IngestionRoute {
            operation: "CreateIngestion",
            method: "PUT",
            body: Some(json!({})),
        },
        IngestionRoute {
            operation: "DescribeIngestion",
            method: "GET",
            body: None,
        },
        IngestionRoute {
            operation: "CancelIngestion",
            method: "DELETE",
            body: None,
        },
    ]
}

/// Require every ingestion route addressed at `(region, account, data_set_id)` to refuse
/// with 404, `ResourceNotFoundException`, and QuickSight's refresh-path wording for a data
/// set it holds none of: the PREPARED DATA SOURCE named by the id the request's own path
/// label carried, ending in a period, with no `ResourceType` — the member
/// `ResourceNotFoundException` leaves optional and this miss is not classified by.
async fn assert_prepared_data_source_not_found(
    harness: &Harness,
    case: &str,
    region: &str,
    account: &str,
    data_set_id: &str,
) {
    let expected = format!("PreparedDataSource {data_set_id} is not found.");
    for route in ingestion_routes() {
        let operation = route.operation;
        let (status, body) = harness
            .call_in_region(
                region,
                route.method,
                &format!("/accounts/{account}/data-sets/{data_set_id}/ingestions/ing-1"),
                route.body.clone(),
            )
            .await;
        assert_eq!(
            status, 404,
            "case {case:?}/{operation}: a data set the account holds none of expected \
             404, got {status} with {body}"
        );
        assert_eq!(
            body["__type"],
            json!("ResourceNotFoundException"),
            "case {case:?}/{operation}: expected ResourceNotFoundException, got {body}"
        );
        assert_eq!(
            body["Message"],
            json!(expected),
            "case {case:?}/{operation}: expected the message {expected:?}, got {:?}",
            body["Message"]
        );
        assert!(
            body.get("ResourceType").is_none(),
            "case {case:?}/{operation}: this miss carries no ResourceType, got {:?}",
            body.get("ResourceType")
        );
        // Nothing of the emulator's own rendering of the address reaches the caller: the
        // id travels as the request sent it, with no ARN built around it.
        let message = body["Message"].as_str().unwrap_or_default();
        assert!(
            !message.contains("arn:") && !message.contains(region) && !message.contains(account),
            "case {case:?}/{operation}: the message must carry the id alone, got {message:?}"
        );
    }
}

/// One address an ingestion call is refused at: the case name, the region the call is
/// signed for, the account it names, and the `DataSetId` label it carries.
struct AbsentDataSet {
    case: &'static str,
    region: &'static str,
    account: &'static str,
    data_set_id: String,
}

#[tokio::test]
async fn every_ingestion_call_on_a_data_set_the_account_does_not_hold_is_refused() {
    let harness = Harness::new();
    data_set_to_refresh(&harness, OTHER_ACCOUNT, "dset-elsewhere", "SPICE").await;
    data_set_to_refresh(&harness, ACCOUNT, "dset-deleted", "SPICE").await;
    let (status, body) = harness
        .call(
            "DELETE",
            &format!("/accounts/{ACCOUNT}/data-sets/dset-deleted"),
            None,
        )
        .await;
    assert_eq!(
        status, 200,
        "fixture dset-deleted: the delete expected 200, got {status} with {body}"
    );

    // Rows: a data set this account never created, one another account holds, and one
    // this account held and deleted — over `DataSetId`s of different length and
    // composition, different accounts and different signed regions, because the id the
    // message names is the request's own and nothing else about the address enters it.
    // `DataSetId` targets `ResourceId`, which carries no pattern and no length bound, so
    // any id the URI can hold is admissible.
    // Source: smithy_query(query="shape", shape="ResourceId,AwsAccountId").
    let rows = vec![
        AbsentDataSet {
            case: "an id nothing created",
            region: REGION,
            account: ACCOUNT,
            data_set_id: "dset-missing".to_string(),
        },
        AbsentDataSet {
            case: "an id another account holds",
            region: REGION,
            account: ACCOUNT,
            data_set_id: "dset-elsewhere".to_string(),
        },
        AbsentDataSet {
            case: "a data set this account deleted",
            region: REGION,
            account: ACCOUNT,
            data_set_id: "dset-deleted".to_string(),
        },
        AbsentDataSet {
            case: "an id of one character, signed for another region",
            region: "eu-central-1",
            account: ACCOUNT,
            data_set_id: "d".to_string(),
        },
        AbsentDataSet {
            case: "dashes, underscores and mixed case, under another account",
            region: "us-east-1",
            account: OTHER_ACCOUNT,
            data_set_id: "Sales_Orders-2024".to_string(),
        },
        AbsentDataSet {
            case: "a long id",
            region: "ap-southeast-2",
            account: "999999999999",
            data_set_id: "d".repeat(96),
        },
        AbsentDataSet {
            case: "an id that reads like the tail of an ARN",
            region: REGION,
            account: ACCOUNT,
            data_set_id: "dataset-arn-lookalike".to_string(),
        },
    ];
    for row in &rows {
        assert_prepared_data_source_not_found(
            &harness,
            row.case,
            row.region,
            row.account,
            &row.data_set_id,
        )
        .await;
    }

    // Nothing was stored for any of those calls.
    let state = qs_state::service_state(&*harness.engine).expect("the QuickSight store");
    let held: Vec<String> = state
        .lock()
        .ingestions
        .keys()
        .filter(|(account, _, _)| account == ACCOUNT)
        .map(|(_, data_set, ingestion)| format!("{data_set}/{ingestion}"))
        .collect();
    assert!(
        held.is_empty(),
        "a refused create must store nothing, left: {held:?}"
    );

    // And the data set another account does hold still serves its refresh, so those
    // refusals came from the address the call named rather than from a broken path. (An
    // ingestion id a data set that IS held has no record of is a different refusal
    // entirely — an unusable parameter value, not an absent resource:
    // `a_read_or_cancel_of_an_ingestion_the_data_set_does_not_hold_is_refused` below.)
    let (status, body) =
        create_ingestion(&harness, OTHER_ACCOUNT, "dset-elsewhere", "ing-1", None).await;
    assert_eq!(
        status, 200,
        "the held data set must still serve a refresh, got {status} with {body}"
    );
    assert_eq!(
        body["IngestionId"],
        json!("ing-1"),
        "the refresh must report the ingestion it started: {body}"
    );
}

#[tokio::test]
async fn a_read_or_cancel_of_an_ingestion_the_data_set_does_not_hold_is_refused() {
    let harness = Harness::new();
    data_set_to_refresh(&harness, ACCOUNT, "dset-spice", "SPICE").await;
    data_set_to_refresh(&harness, ACCOUNT, "dset-direct", "DIRECT_QUERY").await;
    data_set_to_refresh(&harness, ACCOUNT, "dset-sibling", "SPICE").await;
    let (status, body) = create_ingestion(&harness, ACCOUNT, "dset-sibling", "ing-held", None).await;
    assert_eq!(status, 200, "fixture ingestion: got {status} with {body}");

    // Rows: an id no data set holds, on a SPICE data set and on a direct-query one; and
    // an id a SIBLING data set of the same account holds, which this one does not.
    //
    // The data set resolves in every row, so nothing the call addressed is absent: only
    // the refresh RUN the id names has no record, which the refresh path refuses as an
    // unusable parameter value (400 `InvalidParameterValueException`) naming the lookup
    // key by the request's own two path labels.
    for (data_set_id, ingestion_id) in [
        ("dset-spice", "ing-unknown"),
        ("dset-direct", "ing-unknown"),
        ("dset-spice", "ing-held"),
    ] {
        let case = format!("{data_set_id}/{ingestion_id}");
        let expected = json!(format!(
            "No record with datasetId {data_set_id} and ingestionId {ingestion_id}"
        ));
        for (operation, (status, body)) in [
            (
                "DescribeIngestion",
                describe_ingestion(&harness, ACCOUNT, data_set_id, ingestion_id).await,
            ),
            (
                "CancelIngestion",
                cancel_ingestion(&harness, ACCOUNT, data_set_id, ingestion_id).await,
            ),
        ] {
            assert_eq!(
                status, 400,
                "case {case}/{operation} expected 400, got {status} with {body}"
            );
            assert_eq!(
                body["__type"],
                json!("InvalidParameterValueException"),
                "case {case}/{operation}: expected InvalidParameterValueException, got {body}"
            );
            assert_eq!(
                body["Message"], expected,
                "case {case}/{operation}: expected {expected:?}, got {:?}",
                body["Message"]
            );
            assert!(
                body.get("ResourceType").is_none(),
                "case {case}/{operation}: this refusal carries no ResourceType, got {:?}",
                body.get("ResourceType")
            );
        }
    }

    // The ingestion the sibling data set holds is untouched by any of that.
    let (status, body) = describe_ingestion(&harness, ACCOUNT, "dset-sibling", "ing-held").await;
    assert_eq!(
        status, 200,
        "the held ingestion must still read back, got {status} with {body}"
    );
}

/// One address an ingestion lookup misses at: the data set exists, the `IngestionId` the
/// request carries has no record under it.
struct NoIngestionRecord {
    /// The region the call is signed for.
    region: &'static str,
    /// The account holding the data set.
    account: &'static str,
    /// The data set, varied over the forms a `DataSetId` takes — `DataSetId` targets
    /// `String` with no pattern and no length bound.
    /// Source: `smithy_query(query="operation", operation="DescribeIngestion")`.
    data_set_id: String,
    /// The import mode the data set is held in, so the rule is exercised both where an
    /// ingestion COULD have been recorded (`SPICE`) and where one never can
    /// (`DIRECT_QUERY`).
    import_mode: &'static str,
    /// Another `IngestionId` the same data set does hold a record under, or `None`.
    recorded_ingestion_id: Option<&'static str>,
    /// The `IngestionId` the lookup misses on, varied over the forms the model's grammar
    /// admits — `@length` 1..128 over `@pattern` `^[a-zA-Z0-9-_]+$`.
    /// Source: `smithy_query(query="shape", shape="IngestionId")`.
    ingestion_id: String,
}

/// Rows spanning what the rule generalises over: the signed region, the account, the form
/// and length of both identifiers, the import mode the data set is held in, and whether
/// the data set holds other ingestion records at all. The `IngestionId` rows include both
/// published bounds of its length (1 and 128); one past the maximum is a different
/// refusal — the identifier's own grammar, covered by `refusal_messages`.
fn no_ingestion_record_cases() -> Vec<NoIngestionRecord> {
    vec![
        NoIngestionRecord {
            region: REGION,
            account: ACCOUNT,
            data_set_id: "dset-spice-empty".to_string(),
            import_mode: "SPICE",
            recorded_ingestion_id: None,
            ingestion_id: "ing-never-started".to_string(),
        },
        NoIngestionRecord {
            region: REGION,
            account: ACCOUNT,
            data_set_id: "dset-spice-busy".to_string(),
            import_mode: "SPICE",
            // A data set that DOES hold a run: the miss is on the id, not on the path.
            recorded_ingestion_id: Some("ing-held"),
            ingestion_id: "Ingestion_Other-7".to_string(),
        },
        NoIngestionRecord {
            region: OTHER_REGION,
            account: ACCOUNT,
            // A direct-query data set can never hold a run, so every id misses on it.
            data_set_id: "dset_direct_query".to_string(),
            import_mode: "DIRECT_QUERY",
            recorded_ingestion_id: None,
            // The minimum length the model admits.
            ingestion_id: "i".to_string(),
        },
        NoIngestionRecord {
            region: "ap-southeast-2",
            account: OTHER_ACCOUNT,
            data_set_id: "d".to_string(),
            import_mode: "DIRECT_QUERY",
            recorded_ingestion_id: None,
            // The maximum length the model admits.
            ingestion_id: "i".repeat(128),
        },
        NoIngestionRecord {
            region: "us-east-1",
            account: "999999999999",
            data_set_id: format!("Sales_Orders-2024-{}", "x".repeat(80)),
            import_mode: "SPICE",
            recorded_ingestion_id: Some("RUN_1"),
            ingestion_id: "run-0_A9".to_string(),
        },
    ]
}

/// `GET`/`DELETE` on `/accounts/{a}/data-sets/{d}/ingestions/{i}`, signed for `region`
/// and reporting the response headers so a row can read the error class off
/// `x-amzn-errortype`.
async fn ingestion_call_in_region(
    harness: &Harness,
    region: &str,
    method: &str,
    account: &str,
    data_set_id: &str,
    ingestion_id: &str,
) -> (u16, Value, http::HeaderMap) {
    harness
        .call_reporting_headers(
            region,
            method,
            &format!("/accounts/{account}/data-sets/{data_set_id}/ingestions/{ingestion_id}"),
            None,
        )
        .await
}

#[tokio::test]
async fn an_ingestion_id_an_existing_data_set_has_no_record_of_is_refused_as_an_invalid_value() {
    let harness = Harness::new();

    for case in no_ingestion_record_cases() {
        let NoIngestionRecord {
            region,
            account,
            data_set_id,
            import_mode,
            recorded_ingestion_id,
            ingestion_id,
        } = case;
        let name = format!("{region}/{account}/{data_set_id}/{ingestion_id}");
        data_set_to_refresh_in(&harness, region, account, &data_set_id, import_mode).await;
        if let Some(recorded) = recorded_ingestion_id {
            let (status, body, _) =
                create_ingestion_in_region(&harness, region, account, &data_set_id, recorded, None)
                    .await;
            assert_eq!(
                status, 200,
                "case {name}: the fixture run expected 200, got {status} with {body}"
            );
        }

        // Both operations addressed at that URI — the read and the cancel — classify the
        // same lookup the same way.
        let expected = format!(
            "No record with datasetId {data_set_id} and ingestionId {ingestion_id}"
        );
        for method in ["GET", "DELETE"] {
            let (status, body, headers) = ingestion_call_in_region(
                &harness,
                region,
                method,
                account,
                &data_set_id,
                &ingestion_id,
            )
            .await;
            assert_eq!(
                status, 400,
                "case {name} ({method}): an id the data set holds no record under expected \
                 400, got {status} with {body}"
            );
            assert_eq!(
                headers.get("x-amzn-errortype").and_then(|v| v.to_str().ok()),
                Some("InvalidParameterValueException"),
                "case {name} ({method}): the refused class travels in x-amzn-errortype, got \
                 {headers:?}"
            );
            let stated = body["Message"].as_str().unwrap_or_default();
            assert_eq!(
                stated, expected,
                "case {name} ({method}): expected {expected:?}, got {stated:?}"
            );
            // The two identifiers travel exactly as the request's path labels carried
            // them: nothing of the emulator's own ARN, region or account rendering enters
            // the sentence.
            assert!(
                !stated.contains("arn:")
                    && !stated.contains(region)
                    && !stated.contains(account),
                "case {name} ({method}): the message must carry the two bare ids alone, got \
                 {stated:?}"
            );
            assert!(
                body.get("ResourceType").is_none(),
                "case {name} ({method}): this refusal carries no ResourceType, got {:?}",
                body.get("ResourceType")
            );
        }

        // Neither call wrote anything: the run the data set does hold still reads back,
        // and the missed id still has no record.
        if let Some(recorded) = recorded_ingestion_id {
            let (status, body, _) =
                ingestion_call_in_region(&harness, region, "GET", account, &data_set_id, recorded)
                    .await;
            assert_eq!(
                status, 200,
                "case {name}: the run the data set holds must still read back, got {status} \
                 with {body}"
            );
            assert_eq!(
                body["Ingestion"]["IngestionId"],
                json!(recorded),
                "case {name}: the read must report the run it was asked for: {body}"
            );
        }
    }

    // The data-set-absent branch is the OTHER refusal and stays where it is: 404
    // `ResourceNotFoundException`, naming the prepared data source the refresh would have
    // loaded.
    assert_prepared_data_source_not_found(
        &harness,
        "an id no data set is held under",
        REGION,
        ACCOUNT,
        "dset-absent",
    )
    .await;
}

#[tokio::test]
async fn a_cancel_stops_an_ingestion_in_flight_and_is_refused_once_it_is_over() {
    let harness = Harness::new();
    data_set_to_refresh(&harness, ACCOUNT, "dset-spice", "SPICE").await;

    // An ingestion still in flight stops, and stays stopped: the completion the clock
    // owed it is no longer owed.
    let (status, body) = create_ingestion(&harness, ACCOUNT, "dset-spice", "ing-cancel", None).await;
    assert_eq!(status, 200, "the create: got {status} with {body}");
    let (status, body) = cancel_ingestion(&harness, ACCOUNT, "dset-spice", "ing-cancel").await;
    assert_eq!(status, 200, "the cancel expected 200, got {status} with {body}");
    assert_eq!(
        body["Arn"],
        json!(ingestion_arn(ACCOUNT, "dset-spice", "ing-cancel")),
        "the cancel must report the ingestion's own ARN: {body}"
    );
    assert_eq!(
        body["IngestionId"],
        json!("ing-cancel"),
        "the cancel must report the ingestion's own id: {body}"
    );
    let (_, body) = describe_ingestion(&harness, ACCOUNT, "dset-spice", "ing-cancel").await;
    assert_eq!(
        body["Ingestion"]["IngestionStatus"],
        json!("CANCELLED"),
        "a cancelled ingestion reports CANCELLED: {body}"
    );
    settle_ingestion(&harness, ACCOUNT, "dset-spice", "ing-cancel");
    let (_, body) = describe_ingestion(&harness, ACCOUNT, "dset-spice", "ing-cancel").await;
    assert_eq!(
        body["Ingestion"]["IngestionStatus"],
        json!("CANCELLED"),
        "a cancelled ingestion must not later report a completion: {body}"
    );

    // Rows: each terminal status an ingestion can already be in when a cancel arrives —
    // one that ran to completion, and one already cancelled.
    let (status, body) = create_ingestion(&harness, ACCOUNT, "dset-spice", "ing-done", None).await;
    assert_eq!(status, 200, "the completed fixture: got {status} with {body}");
    settle_ingestion(&harness, ACCOUNT, "dset-spice", "ing-done");

    for (data_set_id, ingestion_id, expected_status) in [
        ("dset-spice", "ing-done", "COMPLETED"),
        ("dset-spice", "ing-cancel", "CANCELLED"),
    ] {
        let case = format!("{ingestion_id} ({expected_status})");
        let (status, body) = cancel_ingestion(&harness, ACCOUNT, data_set_id, ingestion_id).await;
        assert_eq!(
            status, 400,
            "case {case}: cancelling an ingestion that is over expected 400, got {status} with {body}"
        );
        assert_eq!(
            body["Message"],
            json!(format!(
                "Ingestion {} is in status {expected_status}",
                ingestion_arn(ACCOUNT, data_set_id, ingestion_id)
            )),
            "case {case}: the refusal must name the ingestion and the status it is in: {body}"
        );
        let (_, read) = describe_ingestion(&harness, ACCOUNT, data_set_id, ingestion_id).await;
        assert_eq!(
            read["Ingestion"]["IngestionStatus"],
            json!(expected_status),
            "case {case}: the refused cancel must not have changed the status: {read}"
        );
    }
}

#[tokio::test]
async fn an_ingestion_type_outside_the_models_enum_is_refused_and_stores_nothing() {
    let harness = Harness::new();
    data_set_to_refresh(&harness, ACCOUNT, "dset-spice", "SPICE").await;

    // Rows: a type that is not a member, one differing only in case, and one that only
    // prefixes a member. The catalog is `IngestionType`'s two members; source:
    // `smithy_query(query="shape", shape="IngestionType")`.
    for ingestion_type in ["PARTIAL_REFRESH", "full_refresh", "FULL"] {
        let (status, body) = create_ingestion(
            &harness,
            ACCOUNT,
            "dset-spice",
            "ing-1",
            Some(ingestion_type),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {ingestion_type}: expected 400 for a type outside the enum, got {status} with {body}"
        );
        let (status, read) = describe_ingestion(&harness, ACCOUNT, "dset-spice", "ing-1").await;
        assert_eq!(
            status, 400,
            "case {ingestion_type}: a refused create must store nothing, got {status} with {read}"
        );
        assert_eq!(
            read["Message"],
            json!("No record with datasetId dset-spice and ingestionId ing-1"),
            "case {ingestion_type}: the read must report no record for that id: {read}"
        );
    }

    // Both members of the enum are accepted, so the refusal above is about the value
    // and not about the member being read at all.
    for (ingestion_type, ingestion_id) in [
        ("FULL_REFRESH", "ing-full"),
        ("INCREMENTAL_REFRESH", "ing-incremental"),
    ] {
        let (status, body) = create_ingestion(
            &harness,
            ACCOUNT,
            "dset-spice",
            ingestion_id,
            Some(ingestion_type),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {ingestion_type}: expected 200 for a member of the enum, got {status} with {body}"
        );
    }
}

/// The account editions and the manual refreshes each allows one data set in a 24-hour
/// period. Source: the `CreateIngestion` documentation — "You can manually refresh
/// datasets in an Enterprise edition account 32 times in a 24-hour period. You can
/// manually refresh datasets in a Standard edition account 8 times in a 24-hour period."
const MANUAL_REFRESH_ALLOWANCES: &[(&str, usize)] = &[("ENTERPRISE", 32), ("STANDARD", 8)];

#[tokio::test]
async fn the_manual_refresh_allowance_bounds_one_data_sets_refreshes_per_24_hours() {
    for (edition, allowance) in MANUAL_REFRESH_ALLOWANCES {
        let harness = Harness::new();
        // The account edition is the account's own, so each row signs one up — except
        // the Enterprise row, which asserts the edition an account that never signed up
        // reports.
        let account = "100000000007";
        if *edition != "ENTERPRISE" {
            let (status, body) = harness
                .call(
                    "POST",
                    &format!("/account/{account}"),
                    Some(json!({
                        "AccountName": "refresh-allowance",
                        "AuthenticationMethod": "IAM_ONLY",
                        "NotificationEmail": "ops@example.com",
                        "Edition": edition,
                    })),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {edition}: the sign-up got {status} with {body}"
            );
        }
        // A data set's own create starts its first load rather than a refresh of it, so
        // the count this allowance bounds starts at zero for a data set nobody has
        // refreshed.
        data_set_to_refresh(&harness, account, "dset-1", "SPICE").await;
        data_set_to_refresh(&harness, account, "dset-2", "SPICE").await;

        for n in 0..*allowance {
            let (status, body) =
                create_ingestion(&harness, account, "dset-1", &format!("ing-{n:03}"), None).await;
            assert_eq!(
                status, 200,
                "case {edition}: refresh {n} of {allowance} expected 200, got {status} with {body}"
            );
        }

        let (status, body) = create_ingestion(&harness, account, "dset-1", "ing-over", None).await;
        assert_eq!(
            status, 409,
            "case {edition}: the refresh past the allowance expected 409, got {status} with {body}"
        );
        assert_eq!(
            body["Message"],
            json!(format!(
                "Reached max limit of {allowance} manual refreshes in a 24-hour period for \
                 {edition} edition dataSet {}",
                data_set_arn(account, "dset-1")
            )),
            "case {edition}: the refusal must name the allowance, the edition and the data set: {body}"
        );

        // The allowance is one data set's, so a sibling data set of the same account is
        // untouched by it.
        let (status, body) = create_ingestion(&harness, account, "dset-2", "ing-000", None).await;
        assert_eq!(
            status, 200,
            "case {edition}: a sibling data set keeps its own allowance, got {status} with {body}"
        );

        // The period is the trailing 24 hours: refreshes older than that no longer count
        // against it.
        {
            let state = qs_state::service_state(&*harness.engine).expect("the QuickSight store");
            let mut store = state.lock();
            let long_ago = qs_state::now_timestamp(
                SystemTime::now() - qs_state::MANUAL_REFRESH_WINDOW - Duration::from_secs(60),
            );
            for ((_, data_set_id, _), record) in store.ingestions.iter_mut() {
                if data_set_id == "dset-1" {
                    record.created_time = long_ago;
                }
            }
        }
        let (status, body) = create_ingestion(&harness, account, "dset-1", "ing-after", None).await;
        assert_eq!(
            status, 200,
            "case {edition}: once the period has passed the refresh is allowed, got {status} with {body}"
        );
    }
}

/// Values no member of the model's `DataSetImportMode` enum names: the wrong case, a
/// spelling without the separator the enum uses, and a mode the enum does not carry.
const NOT_IMPORT_MODES: &[&str] = &["spice", "DIRECTQUERY", "SPICE_CAPACITY"];

/// The member path a validation refusal names, for a request member whose value is no
/// member of the enum the model targets it at.
///
/// `pub(crate)` because every suite that drives a modelled enum over the wire reads the
/// same refusal; the wording is the framework's, rendered from the model.
pub(crate) const ENUM_CONSTRAINT: &str =
    "failed to satisfy constraint: Member must satisfy enum value set:";

/// The enum value set a validation refusal lists, as a sorted set.
///
/// The refusal is rendered from the model's own enum, so this set is what the generated
/// catalog a handler reads must agree with — comparing the two is how a suite states that
/// the values an operation accepts are the model's rather than a list frozen anywhere.
///
/// `pub(crate)` for the same reason as [`ENUM_CONSTRAINT`].
pub(crate) fn refused_enum_value_set(body: &Value) -> Vec<String> {
    let message = body["message"].as_str().unwrap_or_default();
    let listed = message
        .rsplit_once('[')
        .map(|(_, tail)| tail)
        .unwrap_or_default();
    let listed = listed.strip_suffix(']').unwrap_or(listed);
    let mut values: Vec<String> = listed
        .split(", ")
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect();
    values.sort();
    values
}

/// `catalog` as a sorted set, so it can be compared with [`refused_enum_value_set`].
pub(crate) fn sorted_catalog(catalog: &[&str]) -> Vec<String> {
    let mut values: Vec<String> = catalog.iter().map(|value| (*value).to_string()).collect();
    values.sort();
    values
}

/// The import modes a data set may be held in are the members of the model's
/// `DataSetImportMode` enum, so this row set is the GENERATED catalog rather than a copy
/// of it frozen in this file: a revision of the model that adds a member is exercised here
/// without an edit, and one that renames or drops a member fails here instead of silently
/// going untested.
///
/// The rule: `CreateDataSet` accepts exactly the members of that enum — each is stored and
/// reported back by `DescribeDataSet` — and refuses anything else with
/// `InvalidParameterValueException` naming the whole catalog.
#[tokio::test]
async fn every_import_mode_the_model_declares_is_accepted_and_nothing_else_is() {
    use service_com_amazonaws_quicksight_quicksight_20180401::ops::types as qs_types;

    let harness = Harness::new();
    let arn = harness
        .data_source_fixture(ACCOUNT, "ds-import-modes", "ATHENA")
        .await;

    assert!(
        qs_types::DATA_SET_IMPORT_MODE_VALUES.len() > 1,
        "the DataSetImportMode catalog must name more than one mode, got {:?}",
        qs_types::DATA_SET_IMPORT_MODE_VALUES
    );

    for &import_mode in qs_types::DATA_SET_IMPORT_MODE_VALUES {
        let id = format!("dset-{}", import_mode.to_lowercase());
        let (status, body) = harness
            .create_data_set(
                ACCOUNT,
                &id,
                "Sales",
                import_mode,
                relational_table_map(&arn),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {import_mode:?}: create expected 200, got {status} with {body}"
        );

        let (status, body) = harness.describe_data_set(ACCOUNT, &id).await;
        assert_eq!(
            status, 200,
            "case {import_mode:?}: describe expected 200, got {status} with {body}"
        );
        assert_eq!(
            body["DataSet"]["ImportMode"],
            json!(import_mode),
            "case {import_mode:?}: the read must report the mode the create carried: {body}"
        );
    }

    let expected_catalog = sorted_catalog(qs_types::DATA_SET_IMPORT_MODE_VALUES);
    for &import_mode in NOT_IMPORT_MODES {
        let (status, body) = harness
            .create_data_set(
                ACCOUNT,
                "dset-outside-the-catalog",
                "Sales",
                import_mode,
                relational_table_map(&arn),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {import_mode:?}: expected 400, got {status} with {body}"
        );
        assert_eq!(
            body["__type"],
            json!("ValidationException"),
            "case {import_mode:?}: expected ValidationException, got {body}"
        );
        let message = body["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("Value at 'importMode'") && message.contains(ENUM_CONSTRAINT),
            "case {import_mode:?}: the refusal must name the member it is about, got \
             {message:?}"
        );
        assert_eq!(
            refused_enum_value_set(&body),
            expected_catalog,
            "case {import_mode:?}: the refused value set must be the model's own enum, got \
             {message:?}"
        );

        let (status, body) = harness
            .describe_data_set(ACCOUNT, "dset-outside-the-catalog")
            .await;
        assert_eq!(
            status, 404,
            "case {import_mode:?}: a refused create must store nothing, got {status} with {body}"
        );
    }
}
