// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the Agent Registry discovery read path.
//!
//! Every request goes through the same `MultiServiceRouter::dispatch` the emulator
//! serves on its socket, so routing, restJson1 (de)serialization and the modelled
//! constraints are exercised exactly as a client would exercise them.
//!
//! This model binds no operation that creates a registry or a record: both are the Agent
//! Registry CONTROL plane's resources, held in ITS store in the shared engine, and a
//! discovery read reports that store. So the seeding below writes the OWNER's store
//! through its own state module ([`seed_record`]) — which is also what makes a seeded
//! record readable through `GetRegistryRecord` — and a sibling suite drives the same
//! records in through the control plane's real operations.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use aws_smithy_types::date_time::Format as TimestampFormat;
use aws_smithy_types::{DateTime, Document};
use serde_json::{json, Value};
use service_com_amazonaws_agentregistry_agentregistry::ops::types::{
    Descriptors as DiscoveredDescriptors, SEARCH_TYPE_VALUES, VALIDATION_EXCEPTION_REASON_VALUES,
};
use service_com_amazonaws_agentregistry_agentregistry::state::page_tokens::{self, PageTokenKey};
use service_com_amazonaws_agentregistry_agentregistry::state::search_page::{
    self, Page, SearchFingerprint,
};
use service_com_amazonaws_agentregistry_agentregistry::state::{
    record_page, service_state, RegistryRecord as DiscoveredRecord,
};
use service_com_amazonaws_agentregistry_agentregistry::EmulatedService;
use service_com_amazonaws_agentregistry_agentregistry::ops::types as discovered;
use service_com_amazonaws_agentregistry_agentregistry::state::descriptor_text;
use service_com_amazonaws_agentregistrycontrol_agentregistrycontrol::ops::types::{
    A2aAgentCardDescriptor, AgUiDescriptor, AgentSkillsAdditionalData,
    AgentSkillsDefinitionDescriptor, AgentSkillsMdDescriptor, CustomDescriptor,
    CustomMetadataSchemaConfiguration, DescriptorSource, DescriptorSourceFromUrl, Descriptors,
    HttpDescriptor, McpServerAdditionalData, McpServerDescriptor, McpToolsDescriptor,
    RecordTypeSchemaOverride,
};
use service_com_amazonaws_agentregistrycontrol_agentregistrycontrol::state as owner;
use smithy_server_runtime::MultiServiceRouter;

/// The registry the single-registry cases read.
pub(crate) const REGISTRY: &str = "abc123def456";
/// A second registry, holding more records than a default page, so the documented
/// page defaults are observable.
pub(crate) const BULK_REGISTRY: &str = "bulkreg00001";
/// A registry that exists but holds no *discoverable* record, so a refusal can be
/// shown not to depend on what the store holds.
pub(crate) const EMPTY_REGISTRY: &str = "emptyreg0001";
/// How many records `BULK_REGISTRY` holds.
const BULK_RECORDS: usize = 12;

/// 2026-01-01T00:00:00Z, the instant the seeded records were created.
const CREATED_AT_SECS: i64 = 1_767_225_600;
/// 2026-02-02T00:00:00Z, the instant `rec000000001` was last updated.
const UPDATED_AT_SECS: i64 = 1_769_990_400;

/// The discoverable (`APPROVED`) records of [`REGISTRY`], in the record-id order
/// every read reports them in.
const DISCOVERABLE: [&str; 3] = ["rec000000001", "rec000000002", "rec000000004"];

/// A router serving this service over a freshly seeded store.
pub(crate) fn seeded_router() -> MultiServiceRouter {
    seeded_router_with_engine().0
}

/// A router serving this service over a freshly seeded store, beside the engine that holds
/// it — which is what a test needs to reach the key this store's pagination tokens are
/// authenticated under ([`store_token_key`]).
pub(crate) fn seeded_router_with_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    seed(&engine);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// The key the store in `engine` mints and reads its pagination tokens under: the one a
/// request served by a router over that engine is answered with.
pub(crate) fn store_token_key(engine: &Arc<engine::InMemoryEngine>) -> PageTokenKey {
    service_state(&**engine)
        .expect("the in-memory engine carries this service's state")
        .lock()
        .page_token_key()
}

/// One record as the control plane stores it, with the members a discovery read reports
/// spelled by the case and every other member of the owner's record at its empty value.
///
/// A test states what the rule under test varies over — ids, name, type, version, status,
/// descriptors, custom metadata, timestamps — and nothing else: a record's tags,
/// provenance and compliance status are the control plane's and appear in no discovery
/// response.
pub(crate) struct Seeded(owner::RegistryRecord);

impl Seeded {
    /// A record with the members the model marks `@required`. Both ARNs are derived from
    /// the stored ids when it is inserted ([`seed_record`]), so a case never spells them.
    pub(crate) fn new(
        record_id: impl Into<String>,
        name: impl Into<String>,
        record_type: impl Into<String>,
        record_version: impl Into<String>,
        status: impl Into<String>,
        created_at: DateTime,
    ) -> Self {
        Self(owner::RegistryRecord {
            record_id: record_id.into(),
            record_arn: String::new(),
            registry_arn: String::new(),
            name: name.into(),
            display_name: None,
            description: None,
            record_type: record_type.into(),
            descriptors: None,
            record_version: record_version.into(),
            status: status.into(),
            status_reason: None,
            provenance: Vec::new(),
            custom_metadata: None,
            created_by: None,
            created_by_auto_detection: None,
            created_at,
            updated_at: created_at,
            tags: BTreeMap::new(),
            pending: None,
            // A seeded record of this suite carries no uploaded skill package: a sibling
            // suite varies over one end to end (`tests/all/record_skill_package.rs`), so no
            // row of these tests does.
            artifact_sha256: None,
            // A seeded record publishes no revision of its own: a row states the status it
            // is in, and a discovery read projects the record as it stands.
            approved_revision: None,
            // A seeded record's workload is not quarantined: the discovery surface reports
            // no member of a quarantine, so no row of these tests varies over one.
            quarantine: None,
        })
    }

    #[must_use]
    pub(crate) fn with_display_name(mut self, display_name: impl Into<String>) -> Self {
        self.0.display_name = Some(display_name.into());
        self
    }

    #[must_use]
    pub(crate) fn with_description(mut self, description: impl Into<String>) -> Self {
        self.0.description = Some(description.into());
        self
    }

    #[must_use]
    pub(crate) fn with_descriptors(mut self, descriptors: Descriptors) -> Self {
        self.0.descriptors = Some(descriptors);
        self
    }

    #[must_use]
    pub(crate) fn with_custom_metadata(mut self, custom_metadata: Document) -> Self {
        self.0.custom_metadata = Some(custom_metadata);
        self
    }

    #[must_use]
    pub(crate) fn with_updated_at(mut self, updated_at: DateTime) -> Self {
        self.0.updated_at = updated_at;
        self
    }
}

/// Insert `record` into `registry_id` in the store that OWNS it — the control plane's —
/// creating that registry there if it is absent, and deriving both ARNs from the stored
/// ids exactly as `CreateRegistry` and `CreateRegistryRecord` do, so a discovery read and
/// a control-plane read report the same ARNs for the same resource.
pub(crate) fn seed_record(
    engine: &Arc<engine::InMemoryEngine>,
    registry_id: &str,
    record: Seeded,
) {
    let state = engine.state::<owner::ComAmazonawsAgentregistrycontrolAgentregistrycontrolState>();
    let mut state = state.lock();
    let registry_arn = owner::registry_arn(REGION, registry_id);
    let mut record = record.0;
    record.registry_arn = registry_arn.clone();
    record.record_arn = owner::record_arn(&registry_arn, &record.record_id);
    let created_at = record.created_at;
    state
        .registry_name_index
        .insert(registry_id.to_string(), registry_id.to_string());
    let registry = state
        .registries
        .entry(registry_id.to_string())
        .or_insert_with(|| owner::Registry {
            registry_id: registry_id.to_string(),
            registry_arn,
            // A registry's name is unique within the account; the id serves as one, so
            // every seeded registry carries a name no other does.
            name: registry_id.to_string(),
            description: None,
            encryption_configuration: None,
            discovery_configuration: None,
            approval_configuration: None,
            custom_metadata_schema_configuration: None,
            auto_detection: None,
            // A registry whose creation has finished: what `CreateRegistry` leaves once
            // the clock has moved it past `CREATING`.
            status: owner::REGISTRY_READY.to_string(),
            status_reason: None,
            created_at,
            updated_at: created_at,
            tags: BTreeMap::new(),
            // A seeded registry holds no record visibility configuration: it is the control
            // plane's, and no discovery response carries a member of one.
            record_visibility: owner::RecordVisibility::default(),
            records: BTreeMap::new(),
            pending: None,
        });
    registry
        .records
        .insert(record.record_id.clone(), record);
}

/// Give `registry_id` the `customMetadataSchemaConfiguration` `configuration` in the store
/// that OWNS it, as `CreateRegistry` and `UpdateRegistry` store one.
///
/// A registry's configuration is what decides whether a discovery response carries its
/// records' `customMetadata` at all — the member "is only present if the registry has a
/// custom metadata schema configured" — so a registry whose records' metadata a case reads
/// back declares one, and a registry no case configures declares none, which is what a
/// create that omits the member leaves.
pub(crate) fn seed_custom_metadata_schema(
    engine: &Arc<engine::InMemoryEngine>,
    registry_id: &str,
    configuration: CustomMetadataSchemaConfiguration,
) {
    let state = engine.state::<owner::ComAmazonawsAgentregistrycontrolAgentregistrycontrolState>();
    let mut state = state.lock();
    let registry = state.registries.get_mut(registry_id).unwrap_or_else(|| {
        panic!("registry {registry_id} must hold a record before its schema is configured")
    });
    registry.custom_metadata_schema_configuration = Some(configuration);
}

/// A configuration whose `defaultSchema` is `schema`, the common attributes every record
/// type of the registry may carry.
pub(crate) fn default_schema(schema: &str) -> CustomMetadataSchemaConfiguration {
    CustomMetadataSchemaConfiguration {
        default_schema: Some(schema.to_string()),
        record_type_schema_overrides: None,
    }
}

/// The Region every seeded ARN is scoped to, and the one every call below signs for.
pub(crate) const REGION: &str = "us-east-1";

/// Seed one registry with a mix of record types, statuses, descriptor sets and
/// custom metadata, plus a second registry large enough to see a page default.
fn seed(engine: &Arc<engine::InMemoryEngine>) {
    let created_at = DateTime::from_secs(CREATED_AT_SECS);

    seed_record(
        engine,
        REGISTRY,
        Seeded::new(
            "rec000000001",
            "payments-mcp",
            "MCP",
            "1.0.0",
            "APPROVED",
            created_at,
        )
        .with_display_name("Payments MCP")
        .with_description("Processes payment intents")
        .with_descriptors(Descriptors {
            mcp_server: Some(McpServerDescriptor {
                data: Some("{\"tools\":[\"charge\"]}".to_string()),
                data_schema_version: Some("2025-06-18".to_string()),
                ..McpServerDescriptor::default()
            }),
            http: Some(HttpDescriptor::default()),
            ..Descriptors::default()
        })
        .with_custom_metadata(document_object(&[
            ("environment", Document::String("production".to_string())),
            ("requiresApproval", Document::Bool(false)),
        ]))
        .with_updated_at(DateTime::from_secs(UPDATED_AT_SECS)),
    );

    seed_record(
        engine,
        REGISTRY,
        Seeded::new(
            "rec000000002",
            "support-agent",
            "AGENT",
            "2.1",
            "APPROVED",
            created_at,
        )
        .with_description("Handles support conversations")
        .with_descriptors(Descriptors {
            a2a_agent_card: Some(A2aAgentCardDescriptor::default()),
            ..Descriptors::default()
        })
        .with_custom_metadata(document_object(&[(
            "environment",
            Document::String("staging".to_string()),
        )])),
    );

    // Not discoverable: the model's `RegistryRecordStatus` doc says a DEPRECATED
    // record is not.
    seed_record(
        engine,
        REGISTRY,
        Seeded::new(
            "rec000000003",
            "old-agent",
            "AGENT",
            "1.0",
            "DEPRECATED",
            created_at,
        ),
    );

    seed_record(
        engine,
        REGISTRY,
        Seeded::new(
            "rec000000004",
            "skills-pack",
            "SKILL",
            "3.0",
            "APPROVED",
            created_at,
        )
        .with_display_name("Payments skills")
        .with_descriptors(Descriptors {
            agent_skills_definition: Some(AgentSkillsDefinitionDescriptor::default()),
            ..Descriptors::default()
        }),
    );

    // Not discoverable either: DRAFT is "before it is submitted".
    seed_record(
        engine,
        REGISTRY,
        Seeded::new(
            "rec000000005",
            "draft-gateway",
            "GATEWAY",
            "0.1",
            "DRAFT",
            created_at,
        ),
    );

    // REJECTED is not discoverable either, so this registry resolves but answers
    // every discovery read with nothing.
    seed_record(
        engine,
        EMPTY_REGISTRY,
        Seeded::new(
            "void00000001",
            "void-record",
            "CUSTOM",
            "1.0",
            "REJECTED",
            created_at,
        ),
    );

    // [`REGISTRY`] declares the custom metadata fields its records carry, which is what
    // makes their `customMetadata` part of the discovery surface at all; the other seeded
    // registries declare no schema, and their records carry no metadata.
    seed_custom_metadata_schema(
        engine,
        REGISTRY,
        default_schema(
            "{\"type\":\"object\",\"properties\":{\
               \"environment\":{\"type\":\"string\"},\
               \"requiresApproval\":{\"type\":\"boolean\"}}}",
        ),
    );

    for index in 1..=BULK_RECORDS {
        seed_record(
            engine,
            BULK_REGISTRY,
            Seeded::new(
                format!("bulk{index:08}"),
                format!("bulk-service-{index:02}"),
                "CUSTOM",
                "1.0",
                "APPROVED",
                created_at,
            ),
        );
    }
}

fn document_object(entries: &[(&str, Document)]) -> Document {
    let mut map = HashMap::new();
    for (key, value) in entries {
        map.insert((*key).to_string(), value.clone());
    }
    Document::Object(map)
}

/// POST `path` with `body` through the router, returning the HTTP status and the
/// parsed response body.
pub(crate) async fn post(router: &MultiServiceRouter, path: &str, body: &Value) -> (u16, Value) {
    let response = post_response(router, path, body).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or_else(|error| {
            panic!(
                "response body is not JSON ({error}): {}",
                String::from_utf8_lossy(response.body())
            )
        })
    };
    (status, parsed)
}

/// POST `path` with `body` through the router, returning the WHOLE response — so a
/// test can read the headers a refusal carries as well as its body.
pub(crate) async fn post_response(
    router: &MultiServiceRouter,
    path: &str,
    body: &Value,
) -> http::Response<bytes::Bytes> {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://agent-registry.us-east-1.amazonaws.com{path}"))
        .header("host", "agent-registry.us-east-1.amazonaws.com")
        .header("content-type", "application/json")
        // The SigV4 credential scope is what the router reads to pick the service.
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 \
             Credential=testkeyid/20260101/us-east-1/agent-registry/aws4_request, \
             SignedHeaders=host, Signature=0",
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("the request builds");
    router.dispatch(request).await
}

pub(crate) fn list_path(registry: &str) -> String {
    format!(
        "/registries/{}/discoverable-records-list",
        encode_label(registry)
    )
}

/// The `@httpLabel` form of an identifier: every byte outside the unreserved set is
/// percent-encoded, so the `:` and `/` of a registry ARN arrive escaped and so does
/// the space or punctuation a malformed identifier carries.
pub(crate) fn encode_label(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// The `recordId`s of a response's `registryRecords`, in response order.
pub(crate) fn record_ids(case: &str, body: &Value) -> Vec<String> {
    body["registryRecords"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: registryRecords must be a list, got {body}"))
        .iter()
        .map(|record| {
            record["recordId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: recordId must be a string: {record}"))
                .to_string()
        })
        .collect()
}

/// Walk every page of List, returning the record ids in page order and asserting
/// the last page carries no `nextToken`.
async fn list_every_page(
    router: &MultiServiceRouter,
    case: &str,
    registry: &str,
    max_results: Option<i64>,
    filters: Option<Value>,
) -> Vec<String> {
    let mut collected = Vec::new();
    let mut next_token: Option<String> = None;
    for page in 0..64 {
        let mut body = json!({});
        if let Some(max) = max_results {
            body["maxResults"] = json!(max);
        }
        if let Some(filters) = filters.clone() {
            body["filters"] = filters;
        }
        if let Some(token) = &next_token {
            body["nextToken"] = json!(token);
        }
        let (status, response) = post(router, &list_path(registry), &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: page {page} must be 200, got {status}: {response}"
        );
        collected.extend(record_ids(case, &response));
        next_token = response["nextToken"].as_str().map(str::to_string);
        if next_token.is_none() {
            return collected;
        }
    }
    panic!("case {case:?}: List never reached a final page: {collected:?}");
}

#[tokio::test]
async fn list_pages_through_exactly_the_discoverable_records_at_every_page_size() {
    let router = seeded_router();
    // The rule generalises over page size, so the table spans it: one record per
    // page, a page that divides the result set, a page that does not, a page larger
    // than the result set, and no `maxResults` at all.
    let cases: [(&str, Option<i64>); 6] = [
        ("maxResults=1", Some(1)),
        ("maxResults=2", Some(2)),
        ("maxResults=3", Some(3)),
        ("maxResults=4", Some(4)),
        ("maxResults=100", Some(100)),
        ("maxResults absent", None),
    ];
    for (case, max_results) in cases {
        let collected = list_every_page(&router, case, REGISTRY, max_results, None).await;
        assert_eq!(
            collected, DISCOVERABLE,
            "case {case:?}: paging must yield every discoverable record exactly once, got {collected:?}"
        );
    }

    // The same rule over a result set bigger than one page, in a registry whose
    // records are seeded in bulk.
    let bulk: Vec<String> = (1..=BULK_RECORDS).map(|n| format!("bulk{n:08}")).collect();
    for max_results in [1_i64, 5, 7, 100] {
        let case = format!("bulk maxResults={max_results}");
        let collected =
            list_every_page(&router, &case, BULK_REGISTRY, Some(max_results), None).await;
        assert_eq!(
            collected, bulk,
            "case {case:?}: paging must yield every discoverable record exactly once, got {collected:?}"
        );
    }
}

/// The list read, as a page-size case addresses it.
const LIST_READ: &str = "list";
/// The search read, as a page-size case addresses it.
const SEARCH_READ: &str = "search";

/// Ask one of the two paginated reads for a page of [`BULK_REGISTRY`], with
/// `maxResults` spelled only when the case names one — so an absent member really is
/// absent on the wire.
async fn page_of(
    router: &MultiServiceRouter,
    read: &str,
    max_results: Option<i64>,
) -> (u16, Value) {
    let (path, mut body) = if read == LIST_READ {
        (list_path(BULK_REGISTRY), json!({}))
    } else {
        (
            "/discoverable-records-search".to_string(),
            // A query with no term matches every discoverable record, so what bounds
            // the answer is the page size alone.
            json!({ "searchQuery": "", "registryIds": [BULK_REGISTRY] }),
        )
    };
    if let Some(max) = max_results {
        body["maxResults"] = json!(max);
    }
    post(router, &path, &body).await
}

/// Resolving a paginated read's page size is ONE rule, so both reads that have one
/// answer by it: an absent `maxResults` is served at that read's documented default,
/// a value the documented range admits bounds the answer at exactly that many
/// records, and a value outside that range is refused 400 `ValidationException`
/// naming `maxResults`.
///
/// Each read keeps its own documented numbers: `maxResults` is `@range{min:1,max:100}`
/// with no default on the list and `@range{min:1,max:50}` with `@default: 10` on the
/// search (`smithy_query(query="operation",
/// operation="ListDiscoverableRegistryRecords,SearchDiscoverableRegistryRecords")`), whose
/// own doc narrows that range to 1 through 20 for the `HYBRID` and `SEMANTIC` ranking
/// methods — and `HYBRID` is what a request naming no `searchType` is ranked by.
/// [`BULK_REGISTRY`] holds fewer discoverable records than either maximum, so a page
/// bounded above that count carries every one of them.
#[tokio::test]
async fn both_paginated_reads_resolve_their_page_size_by_the_same_rule() {
    let router = seeded_router();
    // (read, maxResults in the request, records in the answer): each read's published
    // minimum, a value strictly between its bounds, its published maximum, and the
    // absent member — the four points the rule distinguishes.
    let served: [(&str, Option<i64>, usize); 8] = [
        (LIST_READ, Some(1), 1),
        (LIST_READ, Some(7), 7),
        (LIST_READ, Some(100), BULK_RECORDS),
        (LIST_READ, None, BULK_RECORDS),
        (SEARCH_READ, Some(1), 1),
        (SEARCH_READ, Some(7), 7),
        (SEARCH_READ, Some(20), BULK_RECORDS),
        (SEARCH_READ, None, 10),
    ];
    for (read, max_results, expected) in served {
        let case = format!("{read} maxResults={max_results:?}");
        let (status, body) = page_of(&router, read, max_results).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {body}"
        );
        let found = record_ids(&case, &body);
        assert_eq!(
            found.len(),
            expected,
            "case {case:?}: expected {expected} records, got {found:?}"
        );
    }

    // (read, maxResults): one past the maximum each read serves — the modelled bound on
    // the list, the bound the default ranking method documents on the search — its
    // published minimum less one, and a value that is no count at all.
    let refused: [(&str, i64); 7] = [
        (LIST_READ, 101),
        (LIST_READ, 0),
        (LIST_READ, -1),
        (SEARCH_READ, 21),
        (SEARCH_READ, 51),
        (SEARCH_READ, 0),
        (SEARCH_READ, -1),
    ];
    for (read, max_results) in refused {
        let case = format!("{read} maxResults={max_results}");
        let (status, body) = page_of(&router, read, Some(max_results)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {body}"
        );
        assert!(
            body["__type"]
                .as_str()
                .is_some_and(|code| code.contains("ValidationException")),
            "case {case:?}: expected a ValidationException, got {body}"
        );
        let message = body["message"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: message must be a string: {body}"));
        assert!(
            message.contains("maxResults"),
            "case {case:?}: the refusal must name maxResults, got {message:?}"
        );
    }
}

#[tokio::test]
async fn list_first_page_reports_a_token_only_while_records_remain() {
    let router = seeded_router();
    // (maxResults, records on page 1, whether a token follows)
    let cases: [(i64, usize, bool); 4] = [(1, 1, true), (2, 2, true), (3, 3, false), (4, 3, false)];
    for (max_results, expected_len, expects_token) in cases {
        let case = format!("maxResults={max_results}");
        let (status, body) = post(
            &router,
            &list_path(REGISTRY),
            &json!({ "maxResults": max_results }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status}");
        let ids = record_ids(&case, &body);
        assert_eq!(
            ids.len(),
            expected_len,
            "case {case:?}: expected {expected_len} records, got {ids:?}"
        );
        assert_eq!(
            body["nextToken"].is_string(),
            expects_token,
            "case {case:?}: expected nextToken present={expects_token}, got {}",
            body["nextToken"]
        );
        if expects_token {
            let token = body["nextToken"].as_str().expect("a token");
            assert!(
                !ids.contains(&token.to_string()),
                "case {case:?}: nextToken must be opaque, not a record id: {token}"
            );
        }
    }
}

#[tokio::test]
async fn list_applies_filters_conjunctively() {
    let router = seeded_router();
    // Every case is driven through paging too, so filtering and pagination compose.
    let cases: [(&str, Value, Vec<&str>); 9] = [
        (
            "recordType=MCP",
            json!([{ "name": "recordType", "values": ["MCP"] }]),
            vec!["rec000000001"],
        ),
        (
            "recordType=AGENT",
            json!([{ "name": "recordType", "values": ["AGENT"] }]),
            vec!["rec000000002"],
        ),
        (
            "recordType=SKILL",
            json!([{ "name": "recordType", "values": ["SKILL"] }]),
            vec!["rec000000004"],
        ),
        (
            // The only GATEWAY record is DRAFT, so it is not discoverable.
            "recordType=GATEWAY",
            json!([{ "name": "recordType", "values": ["GATEWAY"] }]),
            vec![],
        ),
        (
            "descriptorType=http",
            json!([{ "name": "descriptorType", "values": ["http"] }]),
            vec!["rec000000001"],
        ),
        (
            "descriptorType=a2aAgentCard",
            json!([{ "name": "descriptorType", "values": ["a2aAgentCard"] }]),
            vec!["rec000000002"],
        ),
        (
            "descriptorType=agentSkillsDefinition",
            json!([{ "name": "descriptorType", "values": ["agentSkillsDefinition"] }]),
            vec!["rec000000004"],
        ),
        (
            "recordType=MCP AND descriptorType=mcpServer",
            json!([
                { "name": "recordType", "values": ["MCP"] },
                { "name": "descriptorType", "values": ["mcpServer"] },
            ]),
            vec!["rec000000001"],
        ),
        (
            "recordType=AGENT AND descriptorType=mcpServer (filters are conjunctive)",
            json!([
                { "name": "recordType", "values": ["AGENT"] },
                { "name": "descriptorType", "values": ["mcpServer"] },
            ]),
            vec![],
        ),
    ];
    for (case, filters, expected) in cases {
        let collected =
            list_every_page(&router, case, REGISTRY, Some(1), Some(filters.clone())).await;
        assert_eq!(
            collected, expected,
            "case {case:?}: expected {expected:?}, got {collected:?}"
        );
    }
}

#[tokio::test]
async fn list_summaries_carry_the_derived_arns_and_descriptor_keys_but_no_descriptors() {
    let router = seeded_router();
    let (status, body) = post(&router, &list_path(REGISTRY), &json!({})).await;
    assert_eq!(status, 200, "expected 200, got {status}: {body}");
    let records = body["registryRecords"]
        .as_array()
        .expect("registryRecords must be a list");

    // (recordId, recordType, recordVersion, descriptorTypes)
    let expected: [(&str, &str, &str, Vec<&str>); 3] = [
        ("rec000000001", "MCP", "1.0.0", vec!["mcpServer", "http"]),
        ("rec000000002", "AGENT", "2.1", vec!["a2aAgentCard"]),
        ("rec000000004", "SKILL", "3.0", vec!["agentSkillsDefinition"]),
    ];
    for (record, (record_id, record_type, record_version, descriptor_types)) in
        records.iter().zip(expected)
    {
        let case = record_id;
        assert_eq!(
            record["recordId"], json!(record_id),
            "case {case:?}: wrong recordId: {record}"
        );
        assert_eq!(
            record["registryArn"],
            json!(format!(
                "arn:aws:agent-registry:us-east-1:000000000000:registry/{REGISTRY}"
            )),
            "case {case:?}: registryArn must be derived from the stored id: {record}"
        );
        assert_eq!(
            record["recordArn"],
            json!(format!(
                "arn:aws:agent-registry:us-east-1:000000000000:registry/{REGISTRY}/record/{record_id}"
            )),
            "case {case:?}: recordArn must be derived from the stored ids: {record}"
        );
        assert_eq!(
            record["recordType"], json!(record_type),
            "case {case:?}: wrong recordType: {record}"
        );
        assert_eq!(
            record["recordVersion"], json!(record_version),
            "case {case:?}: wrong recordVersion: {record}"
        );
        assert_eq!(
            record["status"], json!("APPROVED"),
            "case {case:?}: only APPROVED records are discoverable: {record}"
        );
        let actual_descriptor_types: Vec<&str> = record["descriptorTypes"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: descriptorTypes must be a list: {record}"))
            .iter()
            .map(|value| value.as_str().expect("a descriptor key"))
            .collect();
        assert_eq!(
            actual_descriptor_types, descriptor_types,
            "case {case:?}: expected descriptorTypes {descriptor_types:?}, got {actual_descriptor_types:?}"
        );
        assert!(
            record.get("descriptors").is_none(),
            "case {case:?}: a list summary must not carry descriptors: {record}"
        );
        for (member, expected_secs) in [
            ("createdAt", CREATED_AT_SECS),
            (
                "updatedAt",
                if record_id == "rec000000001" {
                    UPDATED_AT_SECS
                } else {
                    CREATED_AT_SECS
                },
            ),
        ] {
            assert!(
                denotes_instant(&record[member], expected_secs),
                "case {case:?}: {member} must report the stored instant ({expected_secs}), got {}",
                record[member]
            );
        }
    }
}

/// Whether `value` reports the instant `expected_secs` in the wire form this model
/// declares for it: the RFC 3339 `date-time` STRING its target timestamp shape
/// (`DateTimestamp`, `@timestampFormat("date-time")`) asks for — never the
/// epoch-seconds number the `restJson1` protocol defaults to, which no client bound
/// to this model can read for such a member.
fn denotes_instant(value: &Value, expected_secs: i64) -> bool {
    match value {
        Value::String(rendered) => DateTime::from_secs(expected_secs)
            .fmt(TimestampFormat::DateTime)
            .is_ok_and(|expected| *rendered == expected),
        _ => false,
    }
}

#[tokio::test]
async fn a_registry_identifier_may_be_a_bare_id_or_the_registry_arn() {
    let router = seeded_router();
    let arn = format!("arn:aws:agent-registry:us-east-1:000000000000:registry/{REGISTRY}");
    for identifier in [REGISTRY.to_string(), arn] {
        let case = format!("List {identifier}");
        let (status, body) = post(&router, &list_path(&identifier), &json!({})).await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status}: {body}");
        assert_eq!(
            record_ids(&case, &body),
            DISCOVERABLE,
            "case {case:?}: an ARN and a bare id must name the same registry"
        );

        let case = format!("Search {identifier}");
        let (status, body) = post(
            &router,
            "/discoverable-records-search",
            &json!({ "searchQuery": "", "registryIds": [identifier], "maxResults": 20 }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status}: {body}");
        assert_eq!(
            record_ids(&case, &body),
            DISCOVERABLE,
            "case {case:?}: an ARN and a bare id must name the same registry"
        );

        let case = format!("BatchGet {identifier}");
        let (status, body) = post(
            &router,
            "/discoverable-records-batch",
            &json!({ "entries": [{ "registryId": identifier, "recordIds": ["rec000000001"] }] }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status}: {body}");
        assert_eq!(
            record_ids(&case, &body),
            vec!["rec000000001"],
            "case {case:?}: an ARN and a bare id must name the same registry"
        );
    }
}

#[tokio::test]
async fn an_unknown_registry_is_reported_as_resource_not_found() {
    let router = seeded_router();
    let unknown = "000000000000";
    let (status, body) = post(&router, &list_path(unknown), &json!({})).await;
    assert_eq!(status, 404, "List: expected 404, got {status}: {body}");
    assert!(
        body["__type"]
            .as_str()
            .is_some_and(|code| code.contains("ResourceNotFoundException")),
        "List: expected ResourceNotFoundException, got {body}"
    );

    let (status, body) = post(
        &router,
        "/discoverable-records-search",
        &json!({ "searchQuery": "payments", "registryIds": [unknown], "maxResults": 10 }),
    )
    .await;
    assert_eq!(status, 404, "Search: expected 404, got {status}: {body}");
    assert!(
        body["__type"]
            .as_str()
            .is_some_and(|code| code.contains("ResourceNotFoundException")),
        "Search: expected ResourceNotFoundException, got {body}"
    );
}

#[tokio::test]
async fn batch_get_reports_each_unresolvable_record_without_failing_the_call() {
    let router = seeded_router();
    let record_arn =
        format!("arn:aws:agent-registry:us-east-1:000000000000:registry/{REGISTRY}/record/rec000000002");
    let missing_arn =
        format!("arn:aws:agent-registry:us-east-1:000000000000:registry/{REGISTRY}/record/zzz999999999");
    // An existing record id, but under a registry the entry does not name.
    let foreign_arn =
        format!("arn:aws:agent-registry:us-east-1:000000000000:registry/{BULK_REGISTRY}/record/rec000000001");
    // (requested identifier, resolves?) — the class spans the two identifier forms
    // the model accepts, an unknown id, and a record whose status keeps it off the
    // discovery surface.
    let cases: [(&str, bool); 6] = [
        ("rec000000001", true),
        (record_arn.as_str(), true),
        ("zzz999999999", false),
        (missing_arn.as_str(), false),
        // A record ARN scoped to a different registry than the entry names.
        (foreign_arn.as_str(), false),
        // rec000000003 is DEPRECATED: stored, but not discoverable.
        ("rec000000003", false),
    ];
    let requested: Vec<&str> = cases.iter().map(|(identifier, _)| *identifier).collect();
    let (status, body) = post(
        &router,
        "/discoverable-records-batch",
        &json!({ "entries": [{ "registryId": REGISTRY, "recordIds": requested }] }),
    )
    .await;
    assert_eq!(status, 200, "expected a partial success 200, got {status}: {body}");

    let returned = record_ids("batch", &body);
    assert_eq!(
        returned,
        vec!["rec000000001", "rec000000002"],
        "expected only the resolvable records, got {returned:?}"
    );
    let errors = body["errors"].as_array().expect("errors must be a list");
    let reported: Vec<(&str, &str, &str)> = errors
        .iter()
        .map(|error| {
            (
                error["registryId"].as_str().unwrap_or_default(),
                error["recordId"].as_str().unwrap_or_default(),
                error["errorCode"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    let expected: Vec<(&str, &str, &str)> = cases
        .iter()
        .filter(|(_, resolves)| !resolves)
        .map(|(identifier, _)| (REGISTRY, *identifier, "RESOURCE_NOT_FOUND"))
        .collect();
    assert_eq!(
        reported, expected,
        "each unresolvable record must be reported once, with the identifier echoed in the form supplied: expected {expected:?}, got {reported:?}"
    );
}

#[tokio::test]
async fn batch_get_error_entries_carry_only_the_members_the_service_populates() {
    let router = seeded_router();
    let unknown_arn =
        format!("arn:aws:agent-registry:us-east-1:000000000000:registry/{REGISTRY}/record/zzz999999999");
    // An existing record id, but under a registry the entry does not name.
    let foreign_arn =
        format!("arn:aws:agent-registry:us-east-1:000000000000:registry/{BULK_REGISTRY}/record/rec000000001");
    // (case, the registry the entry names, the record ids it asks for, the ids
    // reported in `errors`) — the class spans why a record does not resolve (unknown
    // id, unknown ARN, an ARN scoped to another registry, a status that keeps the
    // record off the discovery surface, a registry exposing no record at all), the two
    // identifier forms `RecordIdentifier` admits, and how many entries one call
    // reports.
    let cases: [(&str, &str, Vec<&str>, Vec<&str>); 6] = [
        (
            "one unknown id",
            REGISTRY,
            vec!["zzz999999999"],
            vec!["zzz999999999"],
        ),
        (
            "an unknown id in ARN form",
            REGISTRY,
            vec![unknown_arn.as_str()],
            vec![unknown_arn.as_str()],
        ),
        (
            "an existing record scoped to another registry",
            REGISTRY,
            vec![foreign_arn.as_str()],
            vec![foreign_arn.as_str()],
        ),
        (
            // rec000000003 is DEPRECATED: stored, but not discoverable.
            "a stored record that is not discoverable",
            REGISTRY,
            vec!["rec000000003"],
            vec!["rec000000003"],
        ),
        (
            "several unresolvable ids beside a resolvable one",
            REGISTRY,
            vec!["rec000000001", "zzz999999999", "rec000000003", "yyy888888888"],
            vec!["zzz999999999", "rec000000003", "yyy888888888"],
        ),
        (
            "a registry exposing no discoverable record",
            EMPTY_REGISTRY,
            vec!["rec000000001"],
            vec!["rec000000001"],
        ),
    ];
    for (case, registry_id, requested, unresolvable) in cases {
        let (status, body) = post(
            &router,
            "/discoverable-records-batch",
            &json!({ "entries": [{ "registryId": registry_id, "recordIds": requested }] }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status}: {body}");
        let errors = body["errors"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: errors must be a list, got {body}"));
        // A per-record error reports the echoed registryId, the echoed recordId and
        // the machine-readable errorCode, and NOTHING else: the optional
        // human-readable `message` is a detail this service does not add, so the
        // serialized entry's member set is these three for every such record.
        let expected: Vec<Value> = unresolvable
            .iter()
            .map(|record_id| {
                json!({
                    "registryId": registry_id,
                    "recordId": record_id,
                    "errorCode": "RESOURCE_NOT_FOUND",
                })
            })
            .collect();
        assert_eq!(
            errors, &expected,
            "case {case:?}: expected exactly {expected:?}, got {errors:?}"
        );
        for error in errors {
            assert!(
                error.get("message").is_none(),
                "case {case:?}: a per-record error must carry no message member, got {error}"
            );
        }
    }
}

#[tokio::test]
async fn batch_get_serializes_both_required_lists_even_when_one_is_empty() {
    let router = seeded_router();
    // (case, the registry the entry names, the record ids it asks for, records, errors)
    let cases: [(&str, &str, Value, usize, usize); 3] = [
        (
            "all resolve",
            REGISTRY,
            json!(["rec000000001", "rec000000002"]),
            2,
            0,
        ),
        ("none resolve", REGISTRY, json!(["zzz999999999"]), 0, 1),
        (
            // A registry that EXISTS but exposes none of the requested records: the
            // per-record `errors` list is for exactly this, while a registry the
            // store does not hold is refused outright (pinned by
            // `tests/all/registry_read_refusals.rs`).
            "registry with no discoverable record",
            EMPTY_REGISTRY,
            json!(["rec000000001"]),
            0,
            1,
        ),
    ];
    for (case, registry_id, record_ids_requested, records, errors) in cases {
        let (status, body) = post(
            &router,
            "/discoverable-records-batch",
            &json!({ "entries": [{ "registryId": registry_id, "recordIds": record_ids_requested }] }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status}: {body}");
        assert_eq!(
            body["registryRecords"].as_array().map(Vec::len),
            Some(records),
            "case {case:?}: expected {records} records, got {body}"
        );
        assert_eq!(
            body["errors"].as_array().map(Vec::len),
            Some(errors),
            "case {case:?}: expected {errors} errors, got {body}"
        );
    }
}

#[tokio::test]
async fn batch_get_returns_the_full_summary_and_search_returns_the_identical_one() {
    let router = seeded_router();
    let (status, batch) = post(
        &router,
        "/discoverable-records-batch",
        &json!({ "entries": [{ "registryId": REGISTRY, "recordIds": ["rec000000001"] }] }),
    )
    .await;
    assert_eq!(status, 200, "BatchGet: expected 200, got {status}: {batch}");
    let from_batch = &batch["registryRecords"][0];

    assert_eq!(
        from_batch["descriptors"],
        json!({
            "mcpServer": {
                "data": "{\"tools\":[\"charge\"]}",
                "dataSchemaVersion": "2025-06-18",
            },
            "http": {},
        }),
        "BatchGet must return the stored descriptors: {from_batch}"
    );
    assert_eq!(
        from_batch["customMetadata"],
        json!({ "environment": "production", "requiresApproval": false }),
        "BatchGet must return the stored customMetadata: {from_batch}"
    );
    assert_eq!(
        from_batch["displayName"], json!("Payments MCP"),
        "BatchGet must return the stored displayName: {from_batch}"
    );

    let (status, search) = post(
        &router,
        "/discoverable-records-search",
        &json!({ "searchQuery": "payments-mcp", "registryIds": [REGISTRY], "maxResults": 10 }),
    )
    .await;
    assert_eq!(status, 200, "Search: expected 200, got {status}: {search}");
    let from_search = &search["registryRecords"][0];
    assert_eq!(
        from_search, from_batch,
        "a record must render identically in Search and BatchGet: {from_search} vs {from_batch}"
    );
}

#[tokio::test]
async fn search_matches_name_display_name_and_description_case_insensitively() {
    let router = seeded_router();
    // (searchQuery, expected recordIds in relevance order)
    let cases: [(&str, Vec<&str>); 8] = [
        // `payments` is in rec000000001's name and rec000000004's displayName, so
        // the name match ranks first.
        ("payments", vec!["rec000000001", "rec000000004"]),
        ("PAYMENTS", vec!["rec000000001", "rec000000004"]),
        ("Payments", vec!["rec000000001", "rec000000004"]),
        ("support-agent", vec!["rec000000002"]),
        // Only in a description.
        ("conversations", vec!["rec000000002"]),
        // Only in a displayName.
        ("payments skills", vec!["rec000000004"]),
        // An empty query matches every discoverable record.
        ("", DISCOVERABLE.to_vec()),
        ("no-such-substring", vec![]),
    ];
    for (query, expected) in cases {
        let (status, body) = post(
            &router,
            "/discoverable-records-search",
            &json!({ "searchQuery": query, "registryIds": [REGISTRY], "maxResults": 20 }),
        )
        .await;
        assert_eq!(status, 200, "case {query:?}: expected 200, got {status}: {body}");
        let found = record_ids(query, &body);
        assert_eq!(
            found, expected,
            "case {query:?}: expected {expected:?}, got {found:?}"
        );
    }
}

#[tokio::test]
async fn search_truncates_to_max_results_defaulting_to_ten() {
    let router = seeded_router();
    // (maxResults in the request, expected result count) over a registry holding
    // more records than the documented default page.
    let cases: [(Option<i64>, usize); 5] = [
        (Some(1), 1),
        (Some(10), 10),
        (Some(20), BULK_RECORDS),
        (Some(12), 12),
        // Absent: the model declares `@default: 10`.
        (None, 10),
    ];
    for (max_results, expected) in cases {
        let case = format!("maxResults={max_results:?}");
        let mut body = json!({ "searchQuery": "bulk", "registryIds": [BULK_REGISTRY] });
        if let Some(max) = max_results {
            body["maxResults"] = json!(max);
        }
        let (status, response) = post(&router, "/discoverable-records-search", &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {response}"
        );
        let found = record_ids(&case, &response);
        assert_eq!(
            found.len(),
            expected,
            "case {case:?}: expected {expected} records, got {found:?}"
        );
    }
}

#[tokio::test]
async fn search_applies_the_documented_metadata_filter_operators() {
    let router = seeded_router();
    // The operators the `filters` member documents: $eq, $ne, $in, $and, $or, over
    // a record field and over a `customMetadata.{key}` field, with a string and a
    // native JSON boolean operand.
    let cases: [(&str, Value, Vec<&str>); 9] = [
        (
            "customMetadata.environment $eq production",
            json!({ "customMetadata.environment": { "$eq": "production" } }),
            vec!["rec000000001"],
        ),
        (
            "customMetadata.environment $ne production",
            json!({ "customMetadata.environment": { "$ne": "production" } }),
            vec!["rec000000002", "rec000000004"],
        ),
        (
            "customMetadata.environment $in {production,staging}",
            json!({ "customMetadata.environment": { "$in": ["production", "staging"] } }),
            vec!["rec000000001", "rec000000002"],
        ),
        (
            "customMetadata.requiresApproval $eq false (native boolean)",
            json!({ "customMetadata.requiresApproval": { "$eq": false } }),
            vec!["rec000000001"],
        ),
        (
            "recordType $eq AGENT",
            json!({ "recordType": { "$eq": "AGENT" } }),
            vec!["rec000000002"],
        ),
        (
            "status $in {APPROVED}",
            json!({ "status": { "$in": ["APPROVED"] } }),
            DISCOVERABLE.to_vec(),
        ),
        (
            "$or over recordType",
            json!({ "$or": [
                { "recordType": { "$eq": "MCP" } },
                { "recordType": { "$eq": "SKILL" } },
            ] }),
            vec!["rec000000001", "rec000000004"],
        ),
        (
            "$and over recordType and customMetadata",
            json!({ "$and": [
                { "recordType": { "$eq": "MCP" } },
                { "customMetadata.environment": { "$eq": "production" } },
            ] }),
            vec!["rec000000001"],
        ),
        (
            "$and that nothing satisfies",
            json!({ "$and": [
                { "recordType": { "$eq": "MCP" } },
                { "customMetadata.environment": { "$eq": "staging" } },
            ] }),
            vec![],
        ),
    ];
    for (case, filters, expected) in cases {
        let (status, body) = post(
            &router,
            "/discoverable-records-search",
            &json!({
                "searchQuery": "",
                "registryIds": [REGISTRY],
                "maxResults": 20,
                "filters": filters,
            }),
        )
        .await;
        assert_eq!(status, 200, "case {case:?}: expected 200, got {status}: {body}");
        let mut found = record_ids(case, &body);
        found.sort();
        let mut expected: Vec<String> = expected.iter().map(|id| (*id).to_string()).collect();
        expected.sort();
        assert_eq!(
            found, expected,
            "case {case:?}: expected {expected:?}, got {found:?}"
        );
    }
}

#[tokio::test]
async fn input_outside_a_constraint_or_the_documented_grammar_is_refused_with_400() {
    let router = seeded_router();
    // (case, path, body) — each one violates a modelled constraint or the filter
    // grammar the `filters` member documents.
    let long_query = "q".repeat(300);
    let many_record_ids: Vec<String> = (1..=101).map(|n| format!("rec{n:09}")).collect();
    let cases: [(&str, &str, Value); 18] = [
        (
            "searchQuery longer than 256",
            "/discoverable-records-search",
            json!({ "searchQuery": long_query, "registryIds": [REGISTRY], "maxResults": 10 }),
        ),
        (
            "maxResults above the maximum the default search type documents",
            "/discoverable-records-search",
            json!({ "searchQuery": "", "registryIds": [REGISTRY], "maxResults": 21 }),
        ),
        (
            "maxResults above the modelled search maximum",
            "/discoverable-records-search",
            json!({ "searchQuery": "", "registryIds": [REGISTRY], "maxResults": 51 }),
        ),
        (
            "maxResults explicitly zero (search)",
            "/discoverable-records-search",
            json!({ "searchQuery": "", "registryIds": [REGISTRY], "maxResults": 0 }),
        ),
        (
            "maxResults below the documented search minimum",
            "/discoverable-records-search",
            json!({ "searchQuery": "", "registryIds": [REGISTRY], "maxResults": -1 }),
        ),
        (
            "registryIds empty",
            "/discoverable-records-search",
            json!({ "searchQuery": "", "registryIds": [], "maxResults": 10 }),
        ),
        (
            // `registryIds` is modelled @length{min:1,max:1}.
            "registryIds names two registries",
            "/discoverable-records-search",
            json!({ "searchQuery": "", "registryIds": [REGISTRY, BULK_REGISTRY], "maxResults": 10 }),
        ),
        (
            "filters names a field that is not filterable",
            "/discoverable-records-search",
            json!({ "searchQuery": "", "registryIds": [REGISTRY], "maxResults": 10,
                    "filters": { "nope": { "$eq": "x" } } }),
        ),
        (
            "filters names an operator the service does not support",
            "/discoverable-records-search",
            json!({ "searchQuery": "", "registryIds": [REGISTRY], "maxResults": 10,
                    "filters": { "name": { "$gt": "a" } } }),
        ),
        (
            "filters is not an object",
            "/discoverable-records-search",
            json!({ "searchQuery": "", "registryIds": [REGISTRY], "maxResults": 10,
                    "filters": ["name"] }),
        ),
        (
            "filters carries an empty $in",
            "/discoverable-records-search",
            json!({ "searchQuery": "", "registryIds": [REGISTRY], "maxResults": 10,
                    "filters": { "recordType": { "$in": [] } } }),
        ),
        (
            "filters hides a bad operator behind a term that does not hold",
            "/discoverable-records-search",
            json!({ "searchQuery": "", "registryIds": [REGISTRY], "maxResults": 10,
                    "filters": { "$and": [
                        { "recordType": { "$eq": "NOTHING_MATCHES" } },
                        { "name": { "$gt": "a" } },
                    ] } }),
        ),
        (
            "recordIds empty",
            "/discoverable-records-batch",
            json!({ "entries": [{ "registryId": REGISTRY, "recordIds": [] }] }),
        ),
        (
            // `recordIds` is modelled @length{min:1,max:100}.
            "recordIds beyond the documented maximum of 100",
            "/discoverable-records-batch",
            json!({ "entries": [{ "registryId": REGISTRY, "recordIds": many_record_ids }] }),
        ),
        (
            // `entries` is modelled @length{min:1,max:1}.
            "entries names two registries",
            "/discoverable-records-batch",
            json!({ "entries": [
                { "registryId": REGISTRY, "recordIds": ["rec000000001"] },
                { "registryId": BULK_REGISTRY, "recordIds": ["bulk00000001"] },
            ] }),
        ),
        (
            "entries absent",
            "/discoverable-records-batch",
            json!({}),
        ),
        (
            "maxResults above the documented list maximum",
            "/registries/abc123def456/discoverable-records-list",
            json!({ "maxResults": 101 }),
        ),
        (
            "maxResults explicitly zero (list)",
            "/registries/abc123def456/discoverable-records-list",
            json!({ "maxResults": 0 }),
        ),
    ];
    for (case, path, body) in cases {
        let (status, response) = post(&router, path, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 ValidationException, got {status}: {response}"
        );
        assert!(
            response["__type"]
                .as_str()
                .is_some_and(|code| code.contains("ValidationException")),
            "case {case:?}: expected a ValidationException, got {response}"
        );
    }

    // More than the modelled maximum of 10 filters.
    let filters: Vec<Value> = (0..11)
        .map(|_| json!({ "name": "recordType", "values": ["MCP"] }))
        .collect();
    let (status, response) = post(
        &router,
        &list_path(REGISTRY),
        &json!({ "filters": filters }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"11 filters\": expected 400, got {status}: {response}"
    );
}

#[tokio::test]
async fn a_malformed_filter_is_refused_whatever_the_store_holds() {
    let router = seeded_router();
    // The filter grammar is a property of the request, so the same bad filter must
    // be refused against a registry holding discoverable records and against one
    // holding none — refusal cannot depend on what the store happens to contain.
    for (case, registry) in [
        ("registry with discoverable records", REGISTRY),
        ("registry with no discoverable record", EMPTY_REGISTRY),
    ] {
        let (status, body) = post(
            &router,
            "/discoverable-records-search",
            &json!({
                "searchQuery": "",
                "registryIds": [registry],
                "maxResults": 10,
                "filters": { "nope": { "$eq": "x" } },
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a filter naming an unfilterable field must be refused, got {status}: {body}"
        );
    }

    // A well-formed filter against the same empty registry is a plain empty page.
    let (status, body) = post(
        &router,
        "/discoverable-records-search",
        &json!({
            "searchQuery": "",
            "registryIds": [EMPTY_REGISTRY],
            "maxResults": 10,
            "filters": { "recordType": { "$eq": "CUSTOM" } },
        }),
    )
    .await;
    assert_eq!(status, 200, "expected 200, got {status}: {body}");
    assert!(
        record_ids("empty registry", &body).is_empty(),
        "a registry with no discoverable record must answer with none, got {body}"
    );
}

/// A malformed filter expression is refused by the first of its terms in KEY ORDER: the
/// object holding them is an unordered map, so one expression draws one refusal naming one
/// of its terms however many of them are malformed, and a repeated request is answered the
/// same.
///
/// The rows span where in an expression the walk stops — a logical operator, a field name,
/// an operator inside a field's object — and in each the OTHER malformed term sorts after
/// the one the refusal must name.
#[tokio::test]
async fn a_malformed_filter_expression_is_refused_by_its_first_term_in_key_order() {
    let router = seeded_router();
    // (case, filters, the term the refusal must name, the term it must not)
    let cases: [(&str, Value, &str, &str); 4] = [
        (
            "a logical operator sorting before a malformed field term",
            json!({ "$and": 1, "customMetadata.env": 2 }),
            "$and",
            "customMetadata.env",
        ),
        (
            "a field name sorting before a malformed logical operator",
            json!({ "!bad": { "$eq": "x" }, "$or": 1 }),
            "!bad",
            "$or",
        ),
        (
            "two unfilterable field names",
            json!({ "aaa": 1, "zzz": 2 }),
            "aaa",
            "zzz",
        ),
        (
            "two unsupported operators inside one field's object",
            json!({ "name": { "$gt": "a", "$nope": "b" } }),
            "$gt",
            "$nope",
        ),
    ];
    for (case, filters, named, not_named) in cases {
        // Repeated, because the container behind each request's own expression is a fresh
        // one: a refusal decided by its iteration order would differ between these.
        for attempt in 0..4 {
            let case = format!("{case}, attempt {attempt}");
            let (status, response) = post(
                &router,
                SEARCH_PATH,
                &json!({
                    "searchQuery": "",
                    "registryIds": [REGISTRY],
                    "maxResults": 10,
                    "filters": filters,
                }),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400 ValidationException, got {status}: {response}"
            );
            let message = response["message"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a message, got {response}"));
            assert!(
                message.contains(named) && !message.contains(not_named),
                "case {case:?}: expected the refusal to name {named:?} and not {not_named:?}, \
                 got {message:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_next_token_this_service_did_not_issue_is_refused() {
    let router = seeded_router();
    for token in ["not-a-token", "rec000000001", "ffff"] {
        let (status, body) = post(
            &router,
            &list_path(REGISTRY),
            &json!({ "nextToken": token }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {token:?}: expected 400, got {status}: {body}"
        );
        let reason = body["reason"]
            .as_str()
            .unwrap_or_else(|| panic!("case {token:?}: reason must be a string: {body}"));
        assert!(
            VALIDATION_EXCEPTION_REASON_VALUES.contains(&reason),
            "case {token:?}: reason must be one of the model's ValidationExceptionReason values {VALIDATION_EXCEPTION_REASON_VALUES:?}, got {reason:?}"
        );
    }

    // A token this service DID issue, but for another registry, is refused too: it
    // names a position in the registry it was minted for.
    let (status, body) = post(
        &router,
        &list_path(BULK_REGISTRY),
        &json!({ "maxResults": 1 }),
    )
    .await;
    assert_eq!(status, 200, "expected 200, got {status}: {body}");
    let foreign_token = body["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("the first bulk page must carry a token: {body}"))
        .to_string();
    let (status, body) = post(
        &router,
        &list_path(REGISTRY),
        &json!({ "nextToken": foreign_token }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a token minted for another registry must be refused, got {status}: {body}"
    );
}

/// The width of the authenticator every pagination token of this service carries ahead of
/// the position it names, named from the shared module that computes it
/// (`service_common::page_tokens::AUTHENTICATOR_BYTES`) rather than restated, so a row below
/// can build a value with the exact SHAPE of a minted token.
const AUTHENTICATOR_BYTES: usize = service_common::page_tokens::AUTHENTICATOR_BYTES;

/// How many hexadecimal characters one byte of a token is spelled in, this service's
/// rendering of an opaque token being hexadecimal.
const HEX_CHARS_PER_BYTE: usize = 2;

/// The version tag at the head of the position both reads write into a token. It is a
/// constant of the crate, so it is public knowledge: the rows below assemble a position
/// exactly as a caller that had read this service's token shape would.
const TOKEN_PREFIX: &str = "v1:";

/// The whole sentence the list read answers a `nextToken` it did not issue with.
const LIST_TOKEN_NOT_ISSUED: &str =
    "nextToken is not a pagination token this service issued for this registry.";

/// `position`, rendered every way a caller can render it: the hexadecimal position alone,
/// the position behind an authenticator the caller made up, and the position authenticated
/// under a key of the caller's own (another store's key — another emulator process, or a
/// restarted one).
fn caller_assembled(position: &str) -> Vec<(String, String)> {
    let mut assembled = vec![(
        format!("the position {position:?} with no authenticator"),
        hex::encode(position),
    )];
    for (filler_case, filler) in [("all-zero", 0x00_u8), ("all-ones", 0xff_u8)] {
        assembled.push((
            format!("the position {position:?} behind an {filler_case} authenticator"),
            hex::encode(
                [
                    vec![filler; AUTHENTICATOR_BYTES].as_slice(),
                    position.as_bytes(),
                ]
                .concat(),
            ),
        ));
    }
    assembled.push((
        format!("the position {position:?} authenticated under another store's key"),
        page_tokens::mint(&PageTokenKey::new(), position),
    ));
    assembled
}

/// A token the service issued, changed by whoever holds it: one byte different in the
/// authenticator, one byte different in the position, one byte dropped and one appended.
fn tampered(token: &str) -> Vec<(String, String)> {
    let bytes = hex::decode(token).expect("a token this service issued is hexadecimal");
    let mut rows = Vec::new();
    for (case, index) in [
        ("its first authenticator byte", 0),
        ("its last authenticator byte", AUTHENTICATOR_BYTES - 1),
        ("its last position byte", bytes.len() - 1),
    ] {
        let mut changed = bytes.clone();
        changed[index] ^= 0x01;
        rows.push((
            format!("an issued token with {case} changed"),
            hex::encode(changed),
        ));
    }
    rows.push((
        "an issued token with its last byte dropped".to_string(),
        hex::encode(&bytes[..bytes.len() - 1]),
    ));
    rows.push((
        "an issued token with a byte appended".to_string(),
        hex::encode([bytes.as_slice(), b"x"].concat()),
    ));
    rows
}

/// The `nextToken` the list read of `registry` hands back for a page of one record: a token
/// this service itself issued.
async fn list_token(router: &MultiServiceRouter, registry: &str) -> String {
    let (status, body) = post(router, &list_path(registry), &json!({ "maxResults": 1 })).await;
    assert_eq!(
        status, 200,
        "case {registry:?}: expected 200, got {status}: {body}"
    );
    body["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {registry:?}: a truncated page must carry a token: {body}"))
        .to_string()
}

/// A `nextToken` names a position this read ISSUED, or it names none at all: the position
/// travels inside the token, so what the read recognises it by is the authenticator it
/// carries under a secret only this store holds. A value the caller ASSEMBLED — in the exact
/// shape a minted token has, naming a position of its choosing — is refused 400 rather than
/// served as a resume position the service never offered.
///
/// The rows span what the rule generalises over: the position named (after each discoverable
/// record, after a record id the registry does not hold, and the empty position), how the
/// caller rendered it (the position alone, behind an authenticator it made up, and
/// authenticated under a key of its own), and a token the service DID issue, changed in its
/// authenticator and in its position. The contrast is the token the read handed back, which
/// still resumes exactly where it stopped.
#[tokio::test]
async fn a_list_pagination_token_the_caller_assembled_names_no_page() {
    let (router, engine) = seeded_router_with_engine();

    let mut cases: Vec<(String, String)> = Vec::new();
    for record_id in DISCOVERABLE.iter().copied().chain(["rec999999999", ""]) {
        cases.extend(caller_assembled(&format!(
            "{TOKEN_PREFIX}{REGISTRY}:{record_id}"
        )));
    }
    let issued = list_token(&router, REGISTRY).await;
    cases.extend(tampered(&issued));
    // A position this store's own key DOES authenticate, naming another registry: the
    // registry a token was issued for is part of the position, so it is refused too.
    cases.push((
        "a position in another registry, authenticated under this store's key".to_string(),
        page_tokens::mint(
            &store_token_key(&engine),
            &format!("{TOKEN_PREFIX}{BULK_REGISTRY}:{}", DISCOVERABLE[0]),
        ),
    ));

    for (case, token) in &cases {
        let (status, body) = post(
            &router,
            &list_path(REGISTRY),
            &json!({ "nextToken": token }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {body}"
        );
        assert_eq!(
            body["reason"].as_str(),
            Some("CannotParse"),
            "case {case:?}: a token this service did not issue cannot be parsed, got {body}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(LIST_TOKEN_NOT_ISSUED),
            "case {case:?}: expected the token refusal's own sentence, got {body}"
        );
    }

    // The contrast: the token the read itself handed back resumes the walk after the record
    // that page stopped on.
    let (status, body) = post(
        &router,
        &list_path(REGISTRY),
        &json!({ "maxResults": 1, "nextToken": issued }),
    )
    .await;
    assert_eq!(status, 200, "expected 200, got {status}: {body}");
    assert_eq!(
        record_ids("the token this read issued", &body),
        vec![DISCOVERABLE[1].to_string()],
        "the issued token must resume after the record its page stopped on, got {body}"
    );

    // And the token it issued is the position behind an authenticator, not the position
    // rendered on its own: the position is readable under the store's key and under no
    // other, and the token is exactly one authenticator longer than it.
    let key = store_token_key(&engine);
    let position = page_tokens::payload(&key, &issued).unwrap_or_else(|| {
        panic!("an issued token's position must read back under the store's key: {issued}")
    });
    assert_eq!(
        issued.len(),
        (position.len() + AUTHENTICATOR_BYTES) * HEX_CHARS_PER_BYTE,
        "an issued token must carry an authenticator over its position {position:?}, got {issued}"
    );
    assert_eq!(
        page_tokens::payload(&PageTokenKey::new(), &issued),
        None,
        "an issued token must name no position under another store's key, got {issued}"
    );
}

#[tokio::test]
async fn reading_does_not_change_what_a_later_caller_sees() {
    let router = seeded_router();
    let mut seen = Vec::new();
    for round in 0..3 {
        let (status, body) = post(&router, &list_path(REGISTRY), &json!({})).await;
        assert_eq!(status, 200, "round {round}: expected 200, got {status}: {body}");
        seen.push(record_ids("repeat", &body));

        let (status, body) = post(
            &router,
            "/discoverable-records-batch",
            &json!({ "entries": [{ "registryId": REGISTRY, "recordIds": ["rec000000001"] }] }),
        )
        .await;
        assert_eq!(status, 200, "round {round}: expected 200, got {status}: {body}");

        let (status, body) = post(
            &router,
            "/discoverable-records-search",
            &json!({ "searchQuery": "", "registryIds": [REGISTRY], "maxResults": 20 }),
        )
        .await;
        assert_eq!(status, 200, "round {round}: expected 200, got {status}: {body}");
    }
    assert!(
        seen.windows(2).all(|pair| pair[0] == pair[1]),
        "a read must not change what a later caller sees, got {seen:?}"
    );
}

/// One row of the custom-metadata presence table: what the owning registry declares about
/// custom metadata, what the record stores, and the member a discovery response then carries.
struct MetadataRow {
    case: &'static str,
    /// The registry this row's record lives in, satisfying `RegistryIdentifier`.
    registry_id: &'static str,
    /// The record's `recordType` — what a per-record-type schema override applies to.
    record_type: &'static str,
    /// The registry's `customMetadataSchemaConfiguration`, or `None` for a registry that
    /// declares no custom metadata schema at all.
    configuration: Option<CustomMetadataSchemaConfiguration>,
    /// The metadata the record itself stores.
    stored: Option<Document>,
    /// The `customMetadata` a discovery response carries for it, or `None` for a response
    /// that carries no such member.
    published: Option<Value>,
    /// A `customMetadata.{key}` filter field and the value the record stores under it, for a
    /// row whose record carries metadata a filter can name.
    filter: Option<(&'static str, Value)>,
}

/// The record id every row seeds, one per registry.
const METADATA_RECORD: &str = "metadatarec1";

/// The rows the two metadata-presence suites share: a registry declaring the common
/// attributes, one declaring a single record type's fields and no common ones, two declaring
/// nothing, and a declaring registry whose record attaches no metadata or an empty document.
fn metadata_rows() -> Vec<MetadataRow> {
    // The schemas are `CustomMetadataSchemaDefinition`s — "A JSON Schema" — naming the
    // fields the records below carry.
    let common = default_schema(
        "{\"type\":\"object\",\"properties\":{\
           \"environment\":{\"type\":\"string\"},\
           \"requiresApproval\":{\"type\":\"boolean\"}}}",
    );
    vec![
        MetadataRow {
            case: "a registry declaring the common attributes, metadata of both value types",
            registry_id: "schemadefault1",
            record_type: "MCP",
            configuration: Some(common.clone()),
            stored: Some(document_object(&[
                ("environment", Document::String("production".to_string())),
                ("requiresApproval", Document::Bool(false)),
            ])),
            published: Some(json!({ "environment": "production", "requiresApproval": false })),
            filter: Some(("customMetadata.environment", json!("production"))),
        },
        MetadataRow {
            case: "a registry declaring one record type's fields and no common ones",
            registry_id: "schemaoverride",
            record_type: "AGENT",
            configuration: Some(CustomMetadataSchemaConfiguration {
                default_schema: None,
                record_type_schema_overrides: Some(vec![RecordTypeSchemaOverride {
                    record_type: "AGENT".to_string(),
                    schema: "{\"type\":\"object\",\"properties\":{\"tier\":{\"type\":\"string\"}}}"
                        .to_string(),
                }]),
            }),
            stored: Some(document_object(&[(
                "tier",
                Document::String("gold".to_string()),
            )])),
            published: Some(json!({ "tier": "gold" })),
            filter: Some(("customMetadata.tier", json!("gold"))),
        },
        MetadataRow {
            case: "a registry declaring no schema, over a record that stores metadata",
            registry_id: "schemalessmeta",
            record_type: "MCP",
            configuration: None,
            stored: Some(document_object(&[
                ("environment", Document::String("production".to_string())),
                ("requiresApproval", Document::Bool(true)),
            ])),
            published: None,
            filter: Some(("customMetadata.environment", json!("production"))),
        },
        MetadataRow {
            case: "a registry declaring no schema, over a record that stores none",
            registry_id: "schemalessbare",
            record_type: "CUSTOM",
            configuration: None,
            stored: None,
            published: None,
            filter: None,
        },
        MetadataRow {
            case: "a declaring registry whose record attaches no metadata",
            registry_id: "schemanometa01",
            record_type: "MCP",
            configuration: Some(common.clone()),
            stored: None,
            published: None,
            filter: None,
        },
        MetadataRow {
            case: "a declaring registry whose record attaches an empty document",
            registry_id: "schemaemptymet",
            record_type: "MCP",
            configuration: Some(common),
            stored: Some(document_object(&[])),
            published: Some(json!({})),
            filter: None,
        },
    ]
}

/// A router over a store holding one record per row of [`metadata_rows`], each in its own
/// registry so a row's registry declares what that row states and nothing else.
fn metadata_router(rows: &[MetadataRow]) -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    for row in rows {
        let mut record = Seeded::new(
            METADATA_RECORD,
            "metadata-record",
            row.record_type,
            "1.0.0",
            "APPROVED",
            DateTime::from_secs(CREATED_AT_SECS),
        );
        if let Some(stored) = row.stored.clone() {
            record = record.with_custom_metadata(stored);
        }
        seed_record(&engine, row.registry_id, record);
        if let Some(configuration) = row.configuration.clone() {
            seed_custom_metadata_schema(&engine, row.registry_id, configuration);
        }
    }
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router
}

/// The single `registryRecords` entry of a response, which every row's read answers with.
fn only_summary(case: &str, body: &Value) -> Value {
    let records = body["registryRecords"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: registryRecords must be a list, got {body}"));
    assert_eq!(
        records.len(),
        1,
        "case {case:?}: expected exactly one record, got {body}"
    );
    records[0].clone()
}

/// Assert `summary` carries the `customMetadata` the row expects: the stated document, or no
/// such member at all.
fn assert_published_metadata(case: &str, summary: &Value, published: Option<&Value>) {
    match published {
        Some(expected) => assert_eq!(
            summary.get("customMetadata"),
            Some(expected),
            "case {case:?}: expected customMetadata {expected}, got {summary}"
        ),
        None => assert_eq!(
            summary.get("customMetadata"),
            None,
            "case {case:?}: expected no customMetadata member, got {summary}"
        ),
    }
}

/// `RegistryRecordSummary$customMetadata` "is only present if the registry has a custom
/// metadata schema configured", so a record's metadata reaches the discovery surface only
/// through a registry that declares a custom metadata schema — whatever metadata the record
/// itself stores — and both reads that serve the summary answer the same way.
#[tokio::test]
async fn custom_metadata_is_published_only_where_the_owning_registry_declares_a_schema() {
    let rows = metadata_rows();
    let router = metadata_router(&rows);
    for row in &rows {
        let case = row.case;
        let (status, batch) = post(
            &router,
            "/discoverable-records-batch",
            &json!({ "entries": [{
                "registryId": row.registry_id,
                "recordIds": [METADATA_RECORD],
            }] }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: BatchGet expected 200, got {status}: {batch}"
        );
        let from_batch = only_summary(case, &batch);
        assert_published_metadata(case, &from_batch, row.published.as_ref());

        let (status, search) = post(
            &router,
            "/discoverable-records-search",
            &json!({
                "searchQuery": "",
                "registryIds": [row.registry_id],
                "maxResults": 10,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: Search expected 200, got {status}: {search}"
        );
        let from_search = only_summary(case, &search);
        assert_eq!(
            from_search, from_batch,
            "case {case:?}: a record renders identically in Search and BatchGet, \
             got {from_search} vs {from_batch}"
        );
    }
}

/// The `filters` member names `customMetadata.{key}` fields of the record, so a filter is
/// evaluated against the metadata the record STORES; what the registry's schema
/// configuration decides is whether the answer carries that metadata back.
#[tokio::test]
async fn a_metadata_filter_selects_on_the_stored_metadata_whatever_the_registry_declares() {
    let rows = metadata_rows();
    let router = metadata_router(&rows);
    for row in &rows {
        let Some((field, value)) = row.filter.clone() else {
            continue;
        };
        let case = row.case;
        let (status, body) = post(
            &router,
            "/discoverable-records-search",
            &json!({
                "searchQuery": "",
                "registryIds": [row.registry_id],
                "maxResults": 10,
                "filters": { field: { "$eq": value } },
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {body}"
        );
        let found = record_ids(case, &body);
        assert_eq!(
            found,
            vec![METADATA_RECORD.to_string()],
            "case {case:?}: {field} $eq {value} must select the record storing it, got {found:?}"
        );
        assert_published_metadata(case, &only_summary(case, &body), row.published.as_ref());
    }
}

/// A `searchQuery` is a natural-language phrase, so a record matches when every term
/// of the query occurs in its searchable text — in any order, across fields, and not
/// necessarily adjacently — and a term no record carries narrows the answer to none.
#[tokio::test]
async fn search_matches_every_term_of_a_phrase_in_any_order() {
    let router = seeded_router();
    // (searchQuery, expected recordIds in relevance order). The seeded text is
    // rec000000001 "payments-mcp" / "Payments MCP" / "Processes payment intents",
    // rec000000002 "support-agent" / "Handles support conversations" and
    // rec000000004 "skills-pack" / "Payments skills".
    let cases: [(&str, Vec<&str>); 10] = [
        // Every term of the phrase is in one description, in another order than the
        // description words them.
        ("intents processes payment", vec!["rec000000001"]),
        ("payment intents", vec!["rec000000001"]),
        // Both terms in the record's name.
        ("mcp payments", vec!["rec000000001"]),
        // One term in the name, the other only in the description.
        ("support conversations", vec!["rec000000002"]),
        // Casing is not part of the match.
        ("HANDLES Support", vec!["rec000000002"]),
        // One term in the name, the other only in the displayName, and the query is
        // written with the whitespace a person types.
        ("  skills   payments  ", vec!["rec000000004"]),
        // Terms are conjunctive: no record carries both of these.
        ("payments conversations", vec![]),
        ("payments mcp skills", vec![]),
        // A phrase nothing in the registry is described by.
        ("tide forecast harbor", vec![]),
        // A single term in two records ranks the one matching the more specific field
        // first: a name match before a displayName match.
        ("payments", vec!["rec000000001", "rec000000004"]),
    ];
    for (query, expected) in cases {
        let (status, body) = post(
            &router,
            "/discoverable-records-search",
            &json!({ "searchQuery": query, "registryIds": [REGISTRY], "maxResults": 20 }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {query:?}: expected 200, got {status}: {body}"
        );
        let found = record_ids(query, &body);
        assert_eq!(
            found, expected,
            "case {query:?}: expected {expected:?}, got {found:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The ranking method a search is answered by (`searchType`), and the search read's own
// `@paginated` pair.
//
// RULE: a search ranks a registry's discoverable records by the method the request names,
// reports that method back, and serves one page of that ranking — the page size the
// method's own documented range admits, resumed only by a request that repeats the search
// the token was issued for and only while that token's documented lifetime lasts.
//
// The value set is the model's own, through this crate's generated catalogue of it
// (`ops::types::SEARCH_TYPE_VALUES` for `com.amazonaws.agentregistry#SearchType`,
// `smithy_query(query="shape", shape="SearchType")`); nothing below spells one by hand.
// ---------------------------------------------------------------------------

/// The search read's route.
const SEARCH_PATH: &str = "/discoverable-records-search";

/// The method a request naming no `searchType` is ranked by, and the one its answer
/// reports: `searchType`'s own doc — "the service uses `HYBRID` in Amazon Web Services
/// Regions that support semantic search" — and the response member's — "this is the default
/// for the Amazon Web Services Region: `HYBRID` where semantic search is supported".
const DEFAULT_SEARCH_TYPE: &str = "HYBRID";

/// The members `SearchType` declares, which a case names one of.
const KEYWORD: &str = "KEYWORD";
const SEMANTIC: &str = "SEMANTIC";
const HYBRID: &str = "HYBRID";

/// A search request over `registry` for `query`, carrying `searchType` only when the case
/// names one — so an absent member really is absent on the wire.
fn search_body(registry: &str, query: &str, search_type: Option<&str>) -> Value {
    let mut body = json!({ "searchQuery": query, "registryIds": [registry] });
    if let Some(search_type) = search_type {
        body["searchType"] = json!(search_type);
    }
    body
}

/// Walk every page of one search, returning the record ids in page order and asserting
/// each page is served and the last one carries no token.
async fn search_every_page(router: &MultiServiceRouter, case: &str, body: &Value) -> Vec<String> {
    let mut collected = Vec::new();
    let mut next_token: Option<String> = None;
    for page in 0..64 {
        let mut body = body.clone();
        if let Some(token) = &next_token {
            body["nextToken"] = json!(token);
        }
        let (status, response) = post(router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: page {page} must be 200, got {status}: {response}"
        );
        collected.extend(record_ids(case, &response));
        next_token = response["nextToken"].as_str().map(str::to_string);
        if next_token.is_none() {
            return collected;
        }
    }
    panic!("case {case:?}: the search never reached a final page: {collected:?}");
}

/// Every successful search reports the method it ranked by: the one the request named, or
/// the Region's default when it named none. The rows span every member the model declares
/// and the absent member, each over a query that matches two records, every record and no
/// record — so what is reported is the method and not what the query happened to match.
#[tokio::test]
async fn every_search_answer_reports_the_search_type_it_ranked_with() {
    let router = seeded_router();
    let mut requested: Vec<Option<&str>> = SEARCH_TYPE_VALUES.iter().copied().map(Some).collect();
    requested.push(None);
    for search_type in requested {
        for query in ["payments", "", "no-such-substring"] {
            let case = format!("searchType={search_type:?} over {query:?}");
            let mut body = search_body(REGISTRY, query, search_type);
            body["maxResults"] = json!(20);
            let (status, response) = post(&router, SEARCH_PATH, &body).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status}: {response}"
            );
            let expected = search_type.unwrap_or(DEFAULT_SEARCH_TYPE);
            assert_eq!(
                response["searchType"].as_str(),
                Some(expected),
                "case {case:?}: expected searchType {expected:?}, got {response}"
            );
        }
    }

    // A value outside the enumerated type names no method the model declares, in any form:
    // the empty string, a declared value in another casing, and a ranking method of some
    // other search engine.
    for refused in ["", "keyword", "VECTOR"] {
        let case = format!("searchType={refused:?}");
        let (status, response) = post(
            &router,
            SEARCH_PATH,
            &search_body(REGISTRY, "", Some(refused)),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert!(
            response["__type"]
                .as_str()
                .is_some_and(|code| code.contains("ValidationException")),
            "case {case:?}: expected a ValidationException, got {response}"
        );
    }
}

/// `maxResults` is bounded by the range the search type documents — "Valid values are 1
/// through 50 when `searchType` is `KEYWORD`, and 1 through 20 when it is `HYBRID` or
/// `SEMANTIC`. The default value is 10." — so the same page size is served for one method
/// and refused for another. The rows walk each method's own bounds, the value one past
/// each, the modelled maximum and one past it, and the values that are no count at all.
#[tokio::test]
async fn each_search_type_bounds_its_page_by_the_range_its_own_doc_states() {
    let router = seeded_router();
    // (searchType, maxResults, records the page carries) — [`BULK_REGISTRY`] holds
    // `BULK_RECORDS` discoverable records, so a page bounded above that count carries
    // every one of them.
    let served: [(Option<&str>, i64, usize); 9] = [
        (Some(KEYWORD), 1, 1),
        (Some(KEYWORD), 20, BULK_RECORDS),
        (Some(KEYWORD), 50, BULK_RECORDS),
        (Some(SEMANTIC), 1, 1),
        (Some(SEMANTIC), 20, BULK_RECORDS),
        (Some(HYBRID), 1, 1),
        (Some(HYBRID), 20, BULK_RECORDS),
        (None, 20, BULK_RECORDS),
        (None, 7, 7),
    ];
    for (search_type, max_results, expected) in served {
        let case = format!("searchType={search_type:?} maxResults={max_results}");
        let mut body = search_body(BULK_REGISTRY, "bulk", search_type);
        body["maxResults"] = json!(max_results);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {response}"
        );
        let found = record_ids(&case, &response);
        assert_eq!(
            found.len(),
            expected,
            "case {case:?}: expected {expected} records, got {found:?}"
        );
    }

    // (searchType, maxResults): one past the maximum the method documents, the modelled
    // maximum of 50 for the two methods documented below it, one past the modelled
    // maximum for every method, and the two values that are no page size at all.
    let refused: [(Option<&str>, i64); 11] = [
        (Some(SEMANTIC), 21),
        (Some(SEMANTIC), 50),
        (Some(HYBRID), 21),
        (Some(HYBRID), 50),
        (None, 21),
        (Some(KEYWORD), 51),
        (Some(SEMANTIC), 51),
        (Some(HYBRID), 51),
        (None, 51),
        (Some(KEYWORD), 0),
        (Some(KEYWORD), -1),
    ];
    for (search_type, max_results) in refused {
        let case = format!("searchType={search_type:?} maxResults={max_results}");
        let mut body = search_body(BULK_REGISTRY, "bulk", search_type);
        body["maxResults"] = json!(max_results);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        let message = response["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("maxResults"),
            "case {case:?}: the refusal must name maxResults, got {message:?}"
        );
    }
}

/// A keyword-matched result set is enumerable, so every record the query matches is
/// reachable a page at a time and no record is repeated or skipped — whatever page size
/// the walk uses. The rows span the page sizes the rule generalises over: one record per
/// page, a size that divides the result set, one that does not, one at the result set's
/// own size and one above it; and both methods whose result set the query's terms decide.
#[tokio::test]
async fn a_keyword_ranked_search_pages_through_every_matching_record_exactly_once() {
    let router = seeded_router();
    let mut every: Vec<String> = (1..=BULK_RECORDS).map(|n| format!("bulk{n:08}")).collect();
    every.sort();
    for search_type in [Some(KEYWORD), Some(HYBRID), None] {
        for max_results in [1_i64, 5, 7, 12, 20] {
            let case = format!("searchType={search_type:?} walked at maxResults={max_results}");
            let mut body = search_body(BULK_REGISTRY, "bulk", search_type);
            body["maxResults"] = json!(max_results);
            let mut collected = search_every_page(&router, &case, &body).await;
            collected.sort();
            assert_eq!(
                collected, every,
                "case {case:?}: paging must yield every matching record exactly once, got {collected:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The TOTAL one search answers with, across every page of it.
//
// The numbers below are the operation's own
// (`smithy_query(query="doc", shape="SearchDiscoverableRegistryRecords")`): "Returns at
// most 1000 results across all pages when `searchType` is `KEYWORD`, and at most 20 results
// when it is `HYBRID` or `SEMANTIC`. To retrieve more records, refine the query or filters,
// or use `ListDiscoverableRegistryRecords` to list every record."
// ---------------------------------------------------------------------------

/// The total a `KEYWORD`-ranked search answers with across all its pages.
const TOTAL_RESULTS_KEYWORD: usize = 1000;
/// The total a `HYBRID`- or `SEMANTIC`-ranked search answers with across all its pages.
const TOTAL_RESULTS_RANKED: usize = 20;

/// The term every record the total-bound cases seed carries in its name, so what a search
/// of one of their registries matches is the whole registry.
const TOTAL_QUERY: &str = "total";

/// How many pages one search of these cases may be walked over before the walk is read as
/// never ending: one page per result the widest total admits, and room to spare — a search
/// that honours its total reaches its last page well inside this, whatever page size a case
/// walks it at.
const MAX_PAGES_WALKED: usize = TOTAL_RESULTS_KEYWORD + 2;

/// The registry a case over `records` discoverable records reads, as `RegistryIdentifier`
/// admits one (`^…[a-zA-Z0-9]{12,16}$`).
fn total_registry(records: usize) -> String {
    format!("totalreg{records:04}")
}

/// Seed [`total_registry`] with `records` `APPROVED` records whose names all carry
/// [`TOTAL_QUERY`], so every one of them is a result of a search for that term.
fn seed_total_registry(engine: &Arc<engine::InMemoryEngine>, records: usize) {
    let created_at = DateTime::from_secs(CREATED_AT_SECS);
    let registry_id = total_registry(records);
    for index in 1..=records {
        seed_record(
            engine,
            &registry_id,
            Seeded::new(
                format!("tot{index:09}"),
                format!("total-service-{index}"),
                "CUSTOM",
                "1.0",
                "APPROVED",
                created_at,
            ),
        );
    }
}

/// Walk every page of one search, asserting each page is served and the walk ends, and
/// returning the record ids PAGE BY PAGE — so a case reads both the total the pages served
/// between them and the size of the page a total cut short.
async fn search_pages(
    router: &MultiServiceRouter,
    case: &str,
    body: &Value,
) -> Vec<Vec<String>> {
    let mut pages: Vec<Vec<String>> = Vec::new();
    let mut next_token: Option<String> = None;
    for page in 0..MAX_PAGES_WALKED {
        let mut body = body.clone();
        if let Some(token) = &next_token {
            body["nextToken"] = json!(token);
        }
        let (status, response) = post(router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: page {page} must be 200, got {status}: {response}"
        );
        pages.push(record_ids(case, &response));
        next_token = response["nextToken"].as_str().map(str::to_string);
        if next_token.is_none() {
            return pages;
        }
    }
    panic!(
        "case {case:?}: the search never reached a final page, it served {} pages",
        pages.len()
    );
}

/// Assert that walking `body` serves `expected` results between its pages — each page
/// carrying what is left of that total up to the page size, none of them repeating a
/// record, and the last of them carrying no `nextToken` ([`search_pages`]) — and return the
/// results in page order.
async fn served_within_the_total(
    router: &MultiServiceRouter,
    case: &str,
    body: &Value,
    page_size: usize,
    expected: usize,
) -> Vec<String> {
    let pages = search_pages(router, case, body).await;
    let served: Vec<String> = pages.iter().flatten().cloned().collect();
    assert_eq!(
        served.len(),
        expected,
        "case {case:?}: the pages of one search must serve {expected} results between them, \
         got {} over {} pages",
        served.len(),
        pages.len()
    );
    let mut remaining = expected;
    for (index, page) in pages.iter().enumerate() {
        let wanted = remaining.min(page_size);
        assert_eq!(
            page.len(),
            wanted,
            "case {case:?}: page {index} must carry {wanted} results, got {}",
            page.len()
        );
        remaining -= page.len();
    }
    let mut distinct = served.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        served.len(),
        "case {case:?}: no record may be served twice across the pages of one search, got \
         {} distinct of {} served",
        distinct.len(),
        served.len()
    );
    served
}

/// A `HYBRID`-ranked search — the method a request naming no `searchType` is ranked by —
/// answers with "at most 20 results" between all of its pages, so a registry holding more
/// matching records than that is served that many and no token follows them, while a result
/// set inside the total is walked to its end. The rows span the sizes the rule generalises
/// over: a result set below the documented total, one exactly at it, one past it and one
/// well past it; each walked at a page that divides the total, one that does not and one at
/// the method's own documented maximum.
#[tokio::test]
async fn a_hybrid_ranked_search_answers_with_no_more_than_the_total_results_it_documents() {
    let (router, engine) = seeded_router_with_engine();
    let rows: [usize; 4] = [
        TOTAL_RESULTS_RANKED - 1,
        TOTAL_RESULTS_RANKED,
        TOTAL_RESULTS_RANKED + 1,
        TOTAL_RESULTS_RANKED + 5,
    ];
    for records in rows {
        seed_total_registry(&engine, records);
    }
    for records in rows {
        let registry = total_registry(records);
        let expected = records.min(TOTAL_RESULTS_RANKED);
        for search_type in [Some(HYBRID), None] {
            // The same total is the same ranking, however many pages it took: the records
            // one page size served are the records every other page size served.
            let mut served_before: Option<Vec<String>> = None;
            for page_size in [1_usize, 7, 20] {
                let case = format!(
                    "searchType={search_type:?} over {records} matching records, walked at \
                     maxResults={page_size}"
                );
                let mut body = search_body(&registry, TOTAL_QUERY, search_type);
                body["maxResults"] = json!(page_size);
                let mut served =
                    served_within_the_total(&router, &case, &body, page_size, expected).await;
                served.sort();
                if let Some(before) = &served_before {
                    assert_eq!(
                        &served, before,
                        "case {case:?}: the total must carry the same results whatever the \
                         page size, got {served:?} against {before:?}"
                    );
                }
                served_before = Some(served);
            }
        }
    }
}

/// A `KEYWORD`-ranked search answers with "at most 1000 results across all pages", so a
/// result set past that total is walked to the total and no further — the one rule the
/// similarity-ranked methods apply at their own, smaller total. The rows span a result set
/// below the documented total, one exactly at it and one past it, each walked at the
/// method's own documented maximum page and at a page size that divides neither.
#[tokio::test]
async fn a_keyword_ranked_search_answers_with_no_more_than_the_total_results_it_documents() {
    let (router, engine) = seeded_router_with_engine();
    let rows: [usize; 3] = [
        TOTAL_RESULTS_KEYWORD - 1,
        TOTAL_RESULTS_KEYWORD,
        TOTAL_RESULTS_KEYWORD + 5,
    ];
    for records in rows {
        seed_total_registry(&engine, records);
    }
    for records in rows {
        let registry = total_registry(records);
        let expected = records.min(TOTAL_RESULTS_KEYWORD);
        for page_size in [50_usize, 37] {
            let case = format!(
                "searchType=KEYWORD over {records} matching records, walked at \
                 maxResults={page_size}"
            );
            let mut body = search_body(&registry, TOTAL_QUERY, Some(KEYWORD));
            body["maxResults"] = json!(page_size);
            served_within_the_total(&router, &case, &body, page_size, expected).await;
        }
    }
}

/// A `SEMANTIC` search "[r]anks records by semantic similarity to the query and returns the
/// most similar records, up to `maxResults`, even when none of them closely matches the
/// query", so a query whose terms no record carries still answers with a ranking — while
/// the two methods whose result set the terms decide answer with nothing. That one page
/// already carries "the maximum number of results for its search type", so no token
/// follows it.
#[tokio::test]
async fn a_semantic_search_ranks_records_whose_text_no_term_of_the_query_matches() {
    let router = seeded_router();
    // A phrase nothing in either registry is described by, so nothing matches it term by
    // term. (case, the registry, maxResults, records the answer carries) — the registry
    // holding three discoverable records, and the bulk registry holding more than a page.
    let rows: [(&str, &str, i64, usize); 4] = [
        (
            "fewer discoverable records than the page",
            REGISTRY,
            20,
            DISCOVERABLE.len(),
        ),
        ("as many records as the page", BULK_REGISTRY, 12, BULK_RECORDS),
        ("more records than the page", BULK_REGISTRY, 5, 5),
        ("one record per page", BULK_REGISTRY, 1, 1),
    ];
    for (row, registry, max_results, expected) in rows {
        let case = format!("SEMANTIC over a registry with {row}");
        let mut body = search_body(registry, "tide forecast harbor", Some(SEMANTIC));
        body["maxResults"] = json!(max_results);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {response}"
        );
        let found = record_ids(&case, &response);
        assert_eq!(
            found.len(),
            expected,
            "case {case:?}: expected {expected} ranked records, got {found:?}"
        );
        assert!(
            response["nextToken"].is_null(),
            "case {case:?}: a similarity ranking is served in one page, got {response}"
        );
    }

    // The contrast: the same query under the two methods whose result set the query's
    // terms decide carries no record at all.
    for search_type in [Some(KEYWORD), Some(HYBRID), None] {
        let case = format!("searchType={search_type:?} over a query no term of which matches");
        let mut body = search_body(REGISTRY, "tide forecast harbor", search_type);
        body["maxResults"] = json!(20);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {response}"
        );
        assert!(
            record_ids(&case, &response).is_empty() && response["nextToken"].is_null(),
            "case {case:?}: a keyword-matched result set carries only what the terms match, \
             got {response}"
        );
    }
}

/// The token the first page of `body` carries.
async fn first_page_token(router: &MultiServiceRouter, case: &str, body: &Value) -> String {
    let (status, response) = post(router, SEARCH_PATH, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200, got {status}: {response}"
    );
    response["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the first page must carry a token: {response}"))
        .to_string()
}

/// A token resumes ONE search: "send the same `searchQuery`, `registryIds`, `filters`, and
/// `searchType` that you used for the first page. If any of them differ, the request fails
/// with a `ValidationException`." The rows change one of those four at a time — and, as the
/// contrast, the page size, which is no part of the search a token names.
#[tokio::test]
async fn a_search_token_resumes_only_the_search_it_was_issued_for() {
    let router = seeded_router();
    let mut first = search_body(BULK_REGISTRY, "bulk", Some(KEYWORD));
    first["maxResults"] = json!(5);
    let token = first_page_token(&router, "the first page of a keyword search", &first).await;

    let with = |member: &str, value: Value| {
        let mut body = first.clone();
        body[member] = value;
        body
    };
    // (case, the body the token is replayed with, whether the search is resumed)
    let replays: [(&str, Value, bool); 6] = [
        ("the same search", first.clone(), true),
        (
            "the same search at another page size, which the token does not name",
            with("maxResults", json!(3)),
            true,
        ),
        (
            "another searchQuery",
            with("searchQuery", json!("bulk-service-01")),
            false,
        ),
        (
            "another registry",
            with("registryIds", json!([REGISTRY])),
            false,
        ),
        ("another searchType", with("searchType", json!(HYBRID)), false),
        (
            "a metadata filter the first page did not carry",
            with("filters", json!({ "recordType": { "$eq": "CUSTOM" } })),
            false,
        ),
    ];
    for (case, mut body, is_resumed) in replays {
        body["nextToken"] = json!(token);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        if is_resumed {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the search to resume, got {status}: {response}"
            );
            assert!(
                !record_ids(case, &response).is_empty(),
                "case {case:?}: a resumed page carries the records after the first, got {response}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        let message = response["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("nextToken"),
            "case {case:?}: the refusal must name nextToken, got {message:?}"
        );
    }

    // A string this service never issued names no position at all, which is the modelled
    // `CannotParse` reading every opaque token of this service gets.
    for refused in ["not-a-token", "bulk00000001", "ffff"] {
        let case = format!("nextToken={refused:?}");
        let mut body = first.clone();
        body["nextToken"] = json!(refused);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            response["reason"].as_str(),
            Some("CannotParse"),
            "case {case:?}: a token this service did not issue cannot be parsed, got {response}"
        );
    }
}

/// The query the bulk registry's records are walked by below, and how many of them one
/// page of that walk carries — small enough that the walk spans several pages, so a token
/// is issued and replayed at all.
const BULK_QUERY: &str = "bulk";
const BULK_PAGE: usize = 5;

/// Walk every page of the bulk keyword search, naming the registry on each page by
/// `forms[page % forms.len()]` — so a walk can name it one way on the page a token is
/// issued for and another way on the page that replays it — and return the record ids in
/// page order.
async fn search_every_page_naming(
    router: &MultiServiceRouter,
    case: &str,
    forms: &[&str],
) -> Vec<String> {
    let mut collected = Vec::new();
    let mut next_token: Option<String> = None;
    for page in 0..64 {
        let mut body = search_body(forms[page % forms.len()], BULK_QUERY, Some(KEYWORD));
        body["maxResults"] = json!(BULK_PAGE);
        if let Some(token) = &next_token {
            body["nextToken"] = json!(token);
        }
        let (status, response) = post(router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: page {page} must be 200, got {status}: {response}"
        );
        collected.extend(record_ids(case, &response));
        next_token = response["nextToken"].as_str().map(str::to_string);
        if next_token.is_none() {
            return collected;
        }
    }
    panic!("case {case:?}: the search never reached a final page: {collected:?}");
}

/// A `RegistryIdentifier` names one registry in either of the two forms the model admits —
/// "You can provide either the full Amazon Web Services Resource Name (ARN) or the registry
/// ID" — so two requests naming one registry, one by each form, describe ONE search: a
/// token issued for a page that spelled the registry one way resumes for a request that
/// spells it the other, and the walk serves the same records in the same order and each
/// exactly once whichever form each page named.
///
/// The contrast is what the token does name: the registry it was issued for and not
/// whichever one the replay spells — a replay naming ANOTHER registry describes another
/// search and is refused, in either form.
#[tokio::test]
async fn a_search_token_resumes_the_registry_its_pages_name_in_either_admitted_form() {
    let router = seeded_router();
    let arn = owner::registry_arn(REGION, BULK_REGISTRY);
    let id = BULK_REGISTRY;
    // (case, the form each page of the walk names the registry in, cycled): every page one
    // form, and alternating from either form — so a token issued under one form is replayed
    // under the other and back.
    let walks: [(&str, Vec<&str>); 4] = [
        ("every page names the registry id", vec![id]),
        ("every page names the registry ARN", vec![arn.as_str()]),
        (
            "page 1 names the registry id and the next its ARN",
            vec![id, arn.as_str()],
        ),
        (
            "page 1 names the registry ARN and the next its id",
            vec![arn.as_str(), id],
        ),
    ];
    let mut by_one_form: Option<Vec<String>> = None;
    for (case, forms) in &walks {
        let served = search_every_page_naming(&router, case, forms).await;
        assert!(
            served.len() > BULK_PAGE,
            "case {case:?}: the walk must span more than one page for a token to be \
             replayed at all, got {served:?}"
        );
        let mut once = served.clone();
        once.sort();
        once.dedup();
        assert_eq!(
            once.len(),
            served.len(),
            "case {case:?}: expected each record served exactly once, got {served:?}"
        );
        match &by_one_form {
            None => by_one_form = Some(served),
            Some(expected) => assert_eq!(
                &served, expected,
                "case {case:?}: expected the records a walk naming one form serves, \
                 {expected:?}, got {served:?}"
            ),
        }
    }

    // A token still names ONE registry: replayed for a search over another registry — named
    // by its id or by its ARN, the same two forms — it names no page.
    let other_arn = owner::registry_arn(REGION, REGISTRY);
    let mut first = search_body(id, BULK_QUERY, Some(KEYWORD));
    first["maxResults"] = json!(BULK_PAGE);
    let token = first_page_token(&router, "the first page of the bulk search", &first).await;
    for (case, other) in [
        ("another registry by id", REGISTRY),
        ("another registry by ARN", other_arn.as_str()),
    ] {
        let mut body = search_body(other, BULK_QUERY, Some(KEYWORD));
        body["maxResults"] = json!(BULK_PAGE);
        body["nextToken"] = json!(token);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            response["reason"].as_str(),
            Some("FieldValidationFailed"),
            "case {case:?}: a token issued for another search is a field-validation \
             failure, got {response}"
        );
        let message = response["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("nextToken") && message.contains("registryIds"),
            "case {case:?}: the refusal must name nextToken and the members a resuming \
             request repeats, got {message:?}"
        );
    }
}

/// "A pagination token expires 15 minutes after the service returns the first page": a
/// token names a page of its search until that instant and none after it, whatever else
/// about the request is unchanged.
///
/// The lifetime is read against a token minted at a chosen instant rather than by waiting
/// for one to pass, so the rule is pinned at both sides of its edge — through the same
/// codec the handler mints with ([`search_page`]) and over the same HTTP path.
#[tokio::test]
async fn a_search_token_past_its_documented_lifetime_names_no_page() {
    assert_eq!(
        search_page::TOKEN_LIFETIME,
        Duration::from_secs(15 * 60),
        "a pagination token expires 15 minutes after the first page is returned"
    );

    let (router, engine) = seeded_router_with_engine();
    let key = store_token_key(&engine);
    let fingerprint = SearchFingerprint::of("bulk", &[BULK_REGISTRY.to_string()], None, KEYWORD);
    let issued = search_page::now_secs();
    let page = search_page::first_page_at(issued);
    let token = search_page::token(&key, &page, 5, &fingerprint);

    // The rule itself, at both sides of its edge: (case, the instant the token is read at,
    // whether it still names a page).
    let lifetime = search_page::TOKEN_LIFETIME.as_secs();
    let instants: [(&str, u64, bool); 5] = [
        ("the instant it was issued", issued, true),
        ("a minute into its lifetime", issued + 60, true),
        ("a second before it expires", issued + lifetime - 1, true),
        ("the instant it expires", issued + lifetime, false),
        ("a minute after it expired", issued + lifetime + 60, false),
    ];
    for (case, now, names_a_page) in instants {
        let resumed = search_page::resume_at(&key, &token, &fingerprint, now);
        assert_eq!(
            resumed.is_ok(),
            names_a_page,
            "case {case:?}: expected the token to name a page: {names_a_page}, got {resumed:?}"
        );
    }

    // The lifetime bounds the token from both sides: an expiry further out than one whole
    // lifetime is one no first page of this search can have issued, so it names no page
    // either — the rule cannot be stretched by a token carrying a later instant.
    for (case, beyond) in [
        ("a second past one whole lifetime", lifetime + 1),
        ("a day past one whole lifetime", lifetime + 86_400),
    ] {
        let stretched = search_page::token(
            &key,
            &Page {
                served: 5,
                expires_at: issued + beyond,
            },
            5,
            &fingerprint,
        );
        let resumed = search_page::resume_at(&key, &stretched, &fingerprint, issued);
        assert!(
            resumed.is_err(),
            "case {case:?}: an expiry past the documented lifetime names no page, got {resumed:?}"
        );
    }

    // And over the wire: a token whose lifetime has passed is refused, while one minted
    // the same way with its lifetime ahead of it resumes the search.
    let expired = search_page::token(
        &key,
        &Page {
            served: 5,
            expires_at: issued,
        },
        5,
        &fingerprint,
    );
    let mut request = search_body(BULK_REGISTRY, "bulk", Some(KEYWORD));
    request["maxResults"] = json!(5);
    for (case, token, expected) in [
        ("a token within its lifetime", token, 200),
        ("a token past its lifetime", expired, 400),
    ] {
        let mut body = request.clone();
        body["nextToken"] = json!(token);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected {expected}, got {status}: {response}"
        );
    }
}

/// The search read resumes only a page it ISSUED. Its token carries an expiry, the count of
/// records its earlier pages served and the digest of the search — all values a caller can
/// compute for itself — so what tells a token this read handed back from one a caller
/// assembled is the authenticator over them, under a secret only this store holds.
///
/// The rows span the same ground as the list read's: the position named (the first page
/// again, the page after the first, a page past the whole ranking), the rendering the caller
/// produced it in, and a token this read DID issue, changed in its authenticator and in its
/// position.
#[tokio::test]
async fn a_search_pagination_token_the_caller_assembled_names_no_page() {
    let (router, engine) = seeded_router_with_engine();
    let mut request = search_body(BULK_REGISTRY, "bulk", Some(KEYWORD));
    request["maxResults"] = json!(5);
    let fingerprint = SearchFingerprint::of("bulk", &[BULK_REGISTRY.to_string()], None, KEYWORD);
    // Inside the documented lifetime, so what refuses each row is the authenticator and not
    // the expiry the row carries.
    let expires_at = search_page::now_secs() + search_page::TOKEN_LIFETIME.as_secs() / 2;

    let mut cases: Vec<(String, String)> = Vec::new();
    for served in [0_usize, 5, 11] {
        cases.extend(caller_assembled(&format!(
            "{TOKEN_PREFIX}{expires_at}:{served}:{}",
            fingerprint.as_str()
        )));
    }
    let issued = first_page_token(&router, "the first page of a keyword search", &request).await;
    cases.extend(tampered(&issued));

    for (case, token) in &cases {
        let mut body = request.clone();
        body["nextToken"] = json!(token);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        assert_eq!(
            response["reason"].as_str(),
            Some("CannotParse"),
            "case {case:?}: a token this service did not issue cannot be parsed, got {response}"
        );
    }

    // The contrast: the token this read handed back resumes the search it was issued for,
    // and its position reads back under the store's key and under no other.
    let mut body = request.clone();
    body["nextToken"] = json!(issued);
    let (status, response) = post(&router, SEARCH_PATH, &body).await;
    assert_eq!(status, 200, "expected 200, got {status}: {response}");
    assert!(
        !record_ids("the token this read issued", &response).is_empty(),
        "the issued token must resume the search, got {response}"
    );
    let key = store_token_key(&engine);
    let position = page_tokens::payload(&key, &issued).unwrap_or_else(|| {
        panic!("an issued token's position must read back under the store's key: {issued}")
    });
    assert_eq!(
        issued.len(),
        (position.len() + AUTHENTICATOR_BYTES) * HEX_CHARS_PER_BYTE,
        "an issued token must carry an authenticator over its position {position:?}, got {issued}"
    );
    assert_eq!(
        page_tokens::payload(&PageTokenKey::new(), &issued),
        None,
        "an issued token must name no position under another store's key, got {issued}"
    );
}

/// How deeply a metadata filter may nest before this service refuses to evaluate it, and
/// the deepest nesting it does evaluate: the bound the search handler states
/// (`MAX_FILTER_DEPTH`), which is what keeps a filter expression's nesting — the one part of
/// a request whose depth the caller chooses — from being walked at all past it.
const DEEPEST_FILTER: usize = 10;

/// A filter expression nesting `levels` of `$and`, with a term the registry's records
/// satisfy at the bottom.
fn nested_filter(levels: usize) -> Value {
    let mut filters = json!({ "status": { "$in": ["APPROVED"] } });
    for _ in 0..levels {
        filters = json!({ "$and": [filters] });
    }
    filters
}

/// A filter expression's nesting is bounded, so a request cannot choose how deep this
/// service walks: nesting up to the documented depth is evaluated, and past it the request
/// is refused 400 naming `filters` — rather than walked, which is also why the walk that
/// takes a resumption token's fingerprint over the same expression keeps its work on the
/// heap rather than on the serving thread's stack. Every row stays well inside the nesting
/// the protocol itself reads, so what each one exercises is this service's own bound.
#[tokio::test]
async fn a_metadata_filter_is_evaluated_only_as_deep_as_the_service_states() {
    let router = seeded_router();
    // (case, levels of nesting, whether the search is served) — the shallowest expression,
    // one below the bound, the bound itself, one past it, and far past it.
    let cases: [(&str, usize, bool); 5] = [
        ("no nesting at all", 0, true),
        ("one level below the bound", DEEPEST_FILTER - 1, true),
        ("at the bound", DEEPEST_FILTER, true),
        ("one level past the bound", DEEPEST_FILTER + 1, false),
        ("far past the bound", DEEPEST_FILTER * 2, false),
    ];
    for (case, levels, is_served) in cases {
        let mut body = search_body(REGISTRY, "", Some(KEYWORD));
        body["maxResults"] = json!(20);
        body["filters"] = nested_filter(levels);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        if is_served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status}: {response}"
            );
            assert_eq!(
                record_ids(case, &response).len(),
                DISCOVERABLE.len(),
                "case {case:?}: the filter admits every discoverable record, got {response}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status}: {response}"
        );
        let message = response["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("filters"),
            "case {case:?}: the refusal must name filters, got {message:?}"
        );
    }
}

/// The fewest and the most operands one container of a metadata filter carries: the breadth
/// bounds the search handler states (`MIN_FILTER_TERMS` / `MAX_FILTER_TERMS`), which hold for
/// every container the documented grammar has — an expression's terms, a `$and`/`$or` branch
/// array, a field's operator object and `$in`'s candidate array.
const NARROWEST_FILTER: usize = 1;
const WIDEST_FILTER: usize = 100;

/// `count` filter branches no seeded record satisfies, so what a `$or` over them answers is
/// decided by the one branch beside them and its breadth is the case's.
fn filler_branches(count: usize) -> Vec<Value> {
    (0..count)
        .map(|index| json!({ "name": { "$eq": format!("no-such-record-{index}") } }))
        .collect()
}

/// A `$or` whose branch array carries `count` branches, the last of which every `MCP`
/// record satisfies.
fn or_over_branches(count: usize) -> Value {
    let mut branches = filler_branches(count - 1);
    branches.push(json!({ "recordType": { "$eq": "MCP" } }));
    json!({ "$or": branches })
}

/// A `$in` whose candidate array carries `count` values, the last of which every
/// discoverable record carries.
fn in_over_values(count: usize) -> Value {
    let mut values: Vec<Value> = (0..count - 1)
        .map(|index| json!(format!("no-such-status-{index}")))
        .collect();
    values.push(json!("APPROVED"));
    json!({ "status": { "$in": values } })
}

/// An expression carrying `count` terms, each naming a `customMetadata.{key}` field no
/// seeded record carries and so satisfied by every one of them.
fn expression_of_terms(count: usize) -> Value {
    let terms: serde_json::Map<String, Value> = (0..count)
        .map(|index| (format!("customMetadata.absent-{index}"), json!({ "$ne": "x" })))
        .collect();
    Value::Object(terms)
}

/// Every operand container of a metadata filter carries between one operand and the breadth
/// this service states, whichever container of the grammar it is: one carrying nothing names
/// nothing to evaluate, so the request is refused 400 naming `filters` rather than answered
/// by whatever the empty container's arm happens to seed — an empty `$or` is not "no record
/// matched" and an empty `$and` is not "the filter narrowed nothing". The rows span the
/// container kinds (expression, `$and`/`$or` branch array, operator object, `$in` candidate
/// array), each at its empty breadth, at one operand, at the stated breadth and one past it,
/// and an empty container both at the top of an expression and nested inside one.
#[tokio::test]
async fn a_metadata_filter_container_carries_between_one_operand_and_the_stated_breadth() {
    let router = seeded_router();
    let mcp = vec!["rec000000001"];
    // (case, filters, the record ids the search answers, or None when it is refused 400)
    let cases: [(&str, Value, Option<Vec<&str>>); 18] = [
        ("$or over no branch", json!({ "$or": [] }), None),
        ("$and over no branch", json!({ "$and": [] }), None),
        (
            "$and over no branch beside a term every record satisfies",
            json!({ "status": { "$in": ["APPROVED"] }, "$and": [] }),
            None,
        ),
        (
            "$or over no branch nested inside a $and",
            json!({ "$and": [{ "$or": [] }] }),
            None,
        ),
        (
            "an expression carrying no term as a $or branch",
            json!({ "$or": [{}] }),
            None,
        ),
        (
            "an expression carrying no term",
            expression_of_terms(0),
            None,
        ),
        (
            "a field naming no operator",
            json!({ "name": {} }),
            None,
        ),
        ("$in over no value", json!({ "recordType": { "$in": [] } }), None),
        (
            "$or at the narrowest breadth",
            or_over_branches(NARROWEST_FILTER),
            Some(mcp.clone()),
        ),
        (
            "$or at the widest breadth",
            or_over_branches(WIDEST_FILTER),
            Some(mcp.clone()),
        ),
        (
            "$or one branch past the widest breadth",
            or_over_branches(WIDEST_FILTER + 1),
            None,
        ),
        (
            "$and at the narrowest breadth",
            json!({ "$and": [{ "recordType": { "$eq": "MCP" } }] }),
            Some(mcp.clone()),
        ),
        (
            "a field naming one operator",
            json!({ "recordType": { "$eq": "SKILL" } }),
            Some(vec!["rec000000004"]),
        ),
        (
            "$in at the narrowest breadth",
            in_over_values(NARROWEST_FILTER),
            Some(DISCOVERABLE.to_vec()),
        ),
        (
            "$in at the widest breadth",
            in_over_values(WIDEST_FILTER),
            Some(DISCOVERABLE.to_vec()),
        ),
        (
            "$in one value past the widest breadth",
            in_over_values(WIDEST_FILTER + 1),
            None,
        ),
        (
            "an expression at the widest breadth",
            expression_of_terms(WIDEST_FILTER),
            Some(DISCOVERABLE.to_vec()),
        ),
        (
            "an expression one term past the widest breadth",
            expression_of_terms(WIDEST_FILTER + 1),
            None,
        ),
    ];
    for (case, filters, expected) in cases {
        let mut body = search_body(REGISTRY, "", Some(KEYWORD));
        body["maxResults"] = json!(20);
        body["filters"] = filters;
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        let Some(expected) = expected else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400, got {status}: {response}"
            );
            assert!(
                response["__type"]
                    .as_str()
                    .is_some_and(|code| code.contains("ValidationException")),
                "case {case:?}: expected a ValidationException, got {response}"
            );
            assert!(
                response["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("filters")),
                "case {case:?}: the refusal must name the member it refused, got {response}"
            );
            continue;
        };
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {response}"
        );
        let mut found = record_ids(case, &response);
        found.sort();
        let mut expected: Vec<String> = expected.iter().map(|id| (*id).to_string()).collect();
        expected.sort();
        assert_eq!(
            found, expected,
            "case {case:?}: expected {expected:?}, got {found:?}"
        );
    }
}

/// A member the discovery surface publishes for content no store holds is ABSENT, not
/// empty: a record seeded with no skill package reports no `artifact` (the member only a
/// batch-get carries at all), and one seeded with no signature agent card — the seventh
/// descriptor entry key — reports no `descriptors.signatureAgentCard` either, under any
/// search type. What a record of the owning store DOES carry under that key is projected
/// like its six siblings, which the suite driving both planes end to end pins
/// (`tests/all/owner_store_is_the_discovery_surface.rs`).
#[tokio::test]
async fn no_discovery_answer_carries_a_package_or_a_signature_card_no_store_holds() {
    let router = seeded_router();
    let (status, batch) = post(
        &router,
        "/discoverable-records-batch",
        &json!({ "entries": [{ "registryId": REGISTRY, "recordIds": DISCOVERABLE }] }),
    )
    .await;
    assert_eq!(status, 200, "BatchGet: expected 200, got {status}: {batch}");
    let mut answers = vec![("batch-get".to_string(), batch)];
    for search_type in [Some(KEYWORD), Some(SEMANTIC), Some(HYBRID), None] {
        let mut body = search_body(REGISTRY, "", search_type);
        body["maxResults"] = json!(20);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 200,
            "case searchType={search_type:?}: expected 200, got {status}: {response}"
        );
        answers.push((format!("search searchType={search_type:?}"), response));
    }
    for (case, answer) in answers {
        let records = answer["registryRecords"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: registryRecords must be a list: {answer}"))
            .clone();
        assert!(
            !records.is_empty(),
            "case {case:?}: the answer must carry records to assert about: {answer}"
        );
        for record in &records {
            assert!(
                record.get("artifact").is_none(),
                "case {case:?}: no record has a skill package, so none may report one: {record}"
            );
            assert!(
                record["descriptors"].get("signatureAgentCard").is_none(),
                "case {case:?}: no record carries a signature agent card: {record}"
            );
        }
    }
}

/// One record as a paginated read sees it: the record id the case spells, and every other
/// member at the value a record carries when nothing else is under test. Built directly
/// rather than seeded through a registry, because what the cases below vary is the ORDER
/// the records reach the paging rule in, and no store lets a caller choose that.
fn discovered_record(record_id: &str) -> DiscoveredRecord {
    let registry_arn = owner::registry_arn(REGION, REGISTRY);
    DiscoveredRecord {
        record_arn: owner::record_arn(&registry_arn, record_id),
        record_id: record_id.to_string(),
        registry_arn,
        name: format!("record-{record_id}"),
        display_name: None,
        description: None,
        record_type: "CUSTOM".to_string(),
        record_version: "1.0".to_string(),
        status: "APPROVED".to_string(),
        descriptors: DiscoveredDescriptors::default(),
        custom_metadata: None,
        custom_metadata_schema_configured: false,
        // No package: what the pagination rule orders records by is their ids, and a
        // record's skill package is no part of that.
        artifact_sha256: None,
        created_at: DateTime::from_secs(CREATED_AT_SECS),
        updated_at: DateTime::from_secs(CREATED_AT_SECS),
    }
}

/// The orders a case hands `sorted`'s records to the paging rule in, each named for the
/// assertion that reports it.
///
/// The rule generalises over the order the records arrive in, so the rows span it: the
/// ascending order a map keyed by record id happens to yield, its reverse, a rotation of
/// it (which puts the greatest id in the middle of the feed), the odd records before the
/// even ones, and the ids ordered by their last characters — the feeds an unordered
/// container, a list in insertion order or a ranked result set could hand over.
fn source_orderings(sorted: &[String]) -> Vec<(&'static str, Vec<String>)> {
    let mut reversed = sorted.to_vec();
    reversed.reverse();
    let mut rotated = sorted.to_vec();
    rotated.rotate_right(sorted.len() / 2);
    let mut alternating: Vec<String> = sorted.iter().step_by(2).cloned().collect();
    alternating.extend(sorted.iter().skip(1).step_by(2).cloned());
    let mut backwards = sorted.to_vec();
    backwards.sort_by_key(|record_id| record_id.chars().rev().collect::<String>());
    vec![
        ("ascending record id", sorted.to_vec()),
        ("descending record id", reversed),
        ("rotated", rotated),
        ("every other record first", alternating),
        ("by the record id read backwards", backwards),
    ]
}

/// Walk every page of `source` at `page_size` through the shared paging rule, asserting
/// what each page promises on its own — no page longer than the size asked for, every page
/// that carries a resumption position full, and that position the last record ON the page —
/// and answer the record ids in page order.
fn walk_pages(case: &str, source: &[DiscoveredRecord], page_size: usize) -> Vec<String> {
    let mut collected: Vec<String> = Vec::new();
    let mut resume_after: Option<String> = None;
    for page_number in 0..=source.len() {
        let page = record_page::page_after(source.iter(), resume_after.as_deref(), page_size);
        let served: Vec<String> = page
            .records
            .iter()
            .map(|record| record.record_id.clone())
            .collect();
        assert!(
            served.len() <= page_size,
            "case {case:?}: page {page_number} may carry at most {page_size} records, got {served:?}"
        );
        let next = page.resume_after.map(str::to_string);
        if let Some(next) = &next {
            assert_eq!(
                served.len(),
                page_size,
                "case {case:?}: page {page_number} resumes at {next:?}, so it must be full, got {served:?}"
            );
            assert_eq!(
                Some(next.as_str()),
                served.last().map(String::as_str),
                "case {case:?}: page {page_number} must resume after the record it stopped on, got {served:?}"
            );
        }
        collected.extend(served);
        if next.is_none() {
            return collected;
        }
        resume_after = next;
    }
    panic!("case {case:?}: the walk never reached a final page: {collected:?}");
}

/// A page of a paginated discovery read is cut from ONE total order over the records — the
/// ascending record-id order the read establishes itself — and a resumption keeps exactly
/// the records that order puts after the position the previous page stopped on. So a walk
/// serves every record exactly once, in that order, WHATEVER order the records reach the
/// rule in: a page cut from any other order would skip the records sorting below the
/// resumption position and repeat the ones sorting above it.
///
/// The rows span what the rule generalises over: the number of records (none, one, fewer
/// than a page, several pages' worth), the order they arrive in ([`source_orderings`]) and
/// the page size (one record per page, sizes that divide the set and sizes that do not, the
/// set's own size, one above it and the operation's documented maximum).
#[test]
fn a_page_is_cut_from_record_id_order_whatever_order_the_records_arrive_in() {
    let mut unordered_feeds = 0_usize;
    for count in [0_usize, 1, 2, 5, 12] {
        let sorted: Vec<String> = (1..=count).map(|index| format!("rec{index:09}")).collect();
        for (ordering, order) in source_orderings(&sorted) {
            if order != sorted {
                unordered_feeds += 1;
            }
            let source: Vec<DiscoveredRecord> = order
                .iter()
                .map(|record_id| discovered_record(record_id))
                .collect();
            for page_size in [1_usize, 2, 3, 5, 12, 13, 100] {
                let case =
                    format!("{count} records fed in {ordering} order, {page_size} per page");
                let collected = walk_pages(&case, &source, page_size);
                assert_eq!(
                    collected, sorted,
                    "case {case:?}: the walk must serve every record exactly once in ascending \
                     record-id order, got {collected:?}"
                );
            }
        }
    }
    assert!(
        unordered_feeds > 0,
        "the table must feed records in orders other than ascending record id, got \
         {unordered_feeds} such feeds"
    );
}

/// Both paginated reads of this service serve a registry's records in that one order and
/// resume exactly where the previous page stopped, so a walk over a registry holding more
/// records than a page yields every discoverable record once, in record-id order, at every
/// page size: the sizes below span one record per page, sizes that divide the result set
/// and sizes that do not, the set's own size and one above it.
#[tokio::test]
async fn both_paginated_reads_walk_a_registry_in_record_id_order_exactly_once() {
    let router = seeded_router();
    let every: Vec<String> = (1..=BULK_RECORDS)
        .map(|index| format!("bulk{index:08}"))
        .collect();

    for max_results in [1_i64, 2, 5, 7, 11, 12, 13] {
        let case = format!("List over {BULK_RECORDS} records at maxResults={max_results}");
        let collected =
            list_every_page(&router, &case, BULK_REGISTRY, Some(max_results), None).await;
        assert_eq!(
            collected, every,
            "case {case:?}: List must page through every discoverable record exactly once in \
             record-id order, got {collected:?}"
        );
    }

    // A `KEYWORD` ranking consults no similarity, and every record of this registry carries
    // the query's term in its name, so the whole result set is ranked equally and what
    // orders the answer is the order the records were ranked in.
    for max_results in [1_i64, 5, 12, 50] {
        let case = format!("KEYWORD search over {BULK_RECORDS} records at maxResults={max_results}");
        let mut body = search_body(BULK_REGISTRY, "bulk", Some(KEYWORD));
        body["maxResults"] = json!(max_results);
        let collected = search_every_page(&router, &case, &body).await;
        assert_eq!(
            collected, every,
            "case {case:?}: a search must page through every matching record exactly once in \
             record-id order, got {collected:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The record text a search reads.
//
// RULE: a search ranks a query against every text source the model names — `SearchType`'s
// own doc, "the record name, description, descriptors, and custom metadata text values",
// `smithy_query(query="doc", shape="SearchType", member="KEYWORD")` — so a record whose
// only match is a term inside a descriptor (a tool name, a payload, the URL it was taken
// from) or inside a custom-metadata text value IS a result, ranked after the records that
// match a more specific field; a metadata value that is no text and a metadata key are no
// record text and match nothing.
// ---------------------------------------------------------------------------

/// A registry whose records' name, displayName and description share no word with the terms
/// below, so a row's term occurs in exactly the source the row names. It declares a custom
/// metadata schema, so its records' metadata is published as well as stored.
const TEXT_REGISTRY: &str = "textsearch001";

/// A registry declaring NO custom metadata schema, so its record's metadata reaches no
/// response at all — a search still reads the metadata the record STORES, as a
/// `customMetadata.{key}` filter does.
const SCHEMALESS_TEXT_REGISTRY: &str = "textsearch002";

/// The record carrying the term in no field but its stored custom metadata, in the registry
/// that publishes none of it.
const SCHEMALESS_TEXT_RECORD: &str = "txt000000010";

/// A registry whose records carry a descriptor payload far longer than the text one ranking
/// reads of one record.
const BOUNDED_TEXT_REGISTRY: &str = "textsearch003";

/// A descriptor source naming `path` on a host no request ever leaves this process for.
fn descriptor_source(path: &str) -> DescriptorSource {
    DescriptorSource {
        from_url: Some(DescriptorSourceFromUrl {
            url: format!("https://example.invalid/{path}"),
            ..DescriptorSourceFromUrl::default()
        }),
    }
}

/// A router over a store holding one record per text source a search reads, each with a
/// distinctive term in exactly one of them, plus the four records whose term sits in the
/// name, the displayName, the description, a descriptor and the custom metadata, so a
/// single query ranks all five against each other.
fn text_sources_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let created_at = DateTime::from_secs(CREATED_AT_SECS);

    seed_record(
        &engine,
        TEXT_REGISTRY,
        Seeded::new(
            "txt000000001",
            "alpha-one",
            "MCP",
            "1.0.0",
            "APPROVED",
            created_at,
        )
        .with_description("First of the seeded records")
        .with_descriptors(Descriptors {
            mcp_server: Some(McpServerDescriptor {
                data: Some("{\"tools\":[{\"name\":\"refundOrder\"}]}".to_string()),
                data_schema_version: Some("2026-04-09".to_string()),
                additional_data: Some(McpServerAdditionalData {
                    tools: Some(McpToolsDescriptor {
                        data: Some("{\"tools\":[\"listInvoices\"]}".to_string()),
                        data_schema_version: None,
                    }),
                }),
                source: Some(descriptor_source("mcp/zebrafish.json")),
            }),
            ..Descriptors::default()
        }),
    );

    seed_record(
        &engine,
        TEXT_REGISTRY,
        Seeded::new(
            "txt000000002",
            "beta-two",
            "AGENT",
            "2.0.0",
            "APPROVED",
            created_at,
        )
        .with_descriptors(Descriptors {
            a2a_agent_card: Some(A2aAgentCardDescriptor {
                data: Some("{\"skills\":[\"itineraryPlanner\"]}".to_string()),
                ..A2aAgentCardDescriptor::default()
            }),
            ..Descriptors::default()
        })
        .with_custom_metadata(document_object(&[
            ("ownerteam", Document::String("bluejay".to_string())),
            ("retired", Document::Bool(true)),
        ])),
    );

    seed_record(
        &engine,
        TEXT_REGISTRY,
        Seeded::new(
            "txt000000003",
            "gamma-three",
            "SKILL",
            "3.0.0",
            "APPROVED",
            created_at,
        )
        .with_descriptors(Descriptors {
            agent_skills_definition: Some(AgentSkillsDefinitionDescriptor {
                data: Some("{\"skills\":[\"tideCharts\"]}".to_string()),
                additional_data: Some(AgentSkillsAdditionalData {
                    skill_md: Some(AgentSkillsMdDescriptor {
                        data: Some("# harborGuide".to_string()),
                        data_schema_version: None,
                        source: Some(descriptor_source("skills/manifest-krill.md")),
                    }),
                    ..AgentSkillsAdditionalData::default()
                }),
                ..AgentSkillsDefinitionDescriptor::default()
            }),
            ..Descriptors::default()
        }),
    );

    seed_record(
        &engine,
        TEXT_REGISTRY,
        Seeded::new(
            "txt000000004",
            "delta-four",
            "CUSTOM",
            "4.0.0",
            "APPROVED",
            created_at,
        )
        .with_descriptors(Descriptors {
            custom: Some(CustomDescriptor {
                data: Some("{\"operation\":\"mintCoupon\"}".to_string()),
            }),
            http: Some(HttpDescriptor {
                source: Some(descriptor_source("http/pelican")),
            }),
            ..Descriptors::default()
        }),
    );

    seed_record(
        &engine,
        TEXT_REGISTRY,
        Seeded::new(
            "txt000000005",
            "epsilon-five",
            "CUSTOM",
            "5.0.0",
            "APPROVED",
            created_at,
        )
        .with_descriptors(Descriptors {
            agui: Some(AgUiDescriptor {
                source: Some(descriptor_source("agui/narwhal")),
            }),
            ..Descriptors::default()
        }),
    );

    // The five records one query ranks against each other, each carrying the same term in
    // exactly one source: the name, the displayName, the description, a descriptor payload
    // and a custom-metadata text value.
    seed_record(
        &engine,
        TEXT_REGISTRY,
        Seeded::new(
            "txt000000006",
            "refundorder-gateway",
            "CUSTOM",
            "6.0.0",
            "APPROVED",
            created_at,
        ),
    );
    seed_record(
        &engine,
        TEXT_REGISTRY,
        Seeded::new(
            "txt000000007",
            "eta-seven",
            "CUSTOM",
            "7.0.0",
            "APPROVED",
            created_at,
        )
        .with_custom_metadata(document_object(&[(
            "handoffnote",
            Document::String("refundorder helper".to_string()),
        )])),
    );
    seed_record(
        &engine,
        TEXT_REGISTRY,
        Seeded::new(
            "txt000000008",
            "theta-eight",
            "CUSTOM",
            "8.0.0",
            "APPROVED",
            created_at,
        )
        .with_description("Handles refundorder retries"),
    );
    seed_record(
        &engine,
        TEXT_REGISTRY,
        Seeded::new(
            "txt000000009",
            "iota-nine",
            "CUSTOM",
            "9.0.0",
            "APPROVED",
            created_at,
        )
        .with_display_name("Refundorder console"),
    );

    seed_custom_metadata_schema(
        &engine,
        TEXT_REGISTRY,
        default_schema(
            "{\"type\":\"object\",\"properties\":{\
               \"ownerteam\":{\"type\":\"string\"},\
               \"retired\":{\"type\":\"boolean\"},\
               \"handoffnote\":{\"type\":\"string\"}}}",
        ),
    );

    seed_record(
        &engine,
        SCHEMALESS_TEXT_REGISTRY,
        Seeded::new(
            SCHEMALESS_TEXT_RECORD,
            "kappa-ten",
            "CUSTOM",
            "1.0.0",
            "APPROVED",
            created_at,
        )
        .with_custom_metadata(document_object(&[(
            "ownerteam",
            Document::String("bluejay".to_string()),
        )])),
    );

    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router
}

/// The methods whose result set the query's terms decide: the two the model declares and
/// the absent member the Region defaults to `HYBRID` for.
const TERM_RANKED_SEARCH_TYPES: [Option<&str>; 3] = [Some(KEYWORD), Some(HYBRID), None];

/// A term carried by a descriptor or by a custom-metadata text value matches the record
/// carrying it: the model ranks a query against "the record name, description, descriptors,
/// and custom metadata text values", so a record is no longer excluded for carrying the
/// query's terms in a source outside its name, displayName and description.
///
/// The rows span the sources the rule generalises over — every descriptor entry a record
/// can carry, each of its text members (a payload, a schema version, the URL it was taken
/// from) including the ones nested in `additionalData`, and a custom-metadata text value —
/// plus the values that are no record text: a metadata boolean and a metadata key.
#[tokio::test]
async fn a_search_matches_the_descriptor_and_custom_metadata_text_the_model_names() {
    let router = text_sources_router();
    // (the source the term occurs in, searchQuery, the records it matches)
    let rows: [(&str, &str, Vec<&str>); 19] = [
        ("an mcpServer data payload (a tool name)", "refundorder", vec![
            "txt000000006",
            "txt000000009",
            "txt000000008",
            "txt000000001",
            "txt000000007",
        ]),
        (
            "an mcpServer additionalData tools payload",
            "listinvoices",
            vec!["txt000000001"],
        ),
        (
            "an mcpServer dataSchemaVersion",
            "2026-04-09",
            vec!["txt000000001"],
        ),
        (
            "an mcpServer source URL",
            "zebrafish",
            vec!["txt000000001"],
        ),
        (
            "an a2aAgentCard data payload",
            "itineraryplanner",
            vec!["txt000000002"],
        ),
        (
            "an a2aAgentCard data payload, the query in another casing",
            "ITINERARYPLANNER",
            vec!["txt000000002"],
        ),
        (
            "an agentSkillsDefinition data payload",
            "tidecharts",
            vec!["txt000000003"],
        ),
        (
            "an agentSkillsDefinition additionalData skillMd payload",
            "harborGuide",
            vec!["txt000000003"],
        ),
        (
            "an agentSkillsDefinition additionalData skillMd source URL",
            "krill",
            vec!["txt000000003"],
        ),
        (
            "a custom descriptor data payload",
            "mintcoupon",
            vec!["txt000000004"],
        ),
        ("an http descriptor source URL", "pelican", vec!["txt000000004"]),
        ("an agui descriptor source URL", "narwhal", vec!["txt000000005"]),
        (
            "a custom-metadata text value",
            "bluejay",
            vec!["txt000000002"],
        ),
        (
            "one term in the record's name and one only in its descriptor",
            "beta itineraryplanner",
            vec!["txt000000002"],
        ),
        (
            "terms carried by two different records, so no record carries both",
            "alpha bluejay",
            vec![],
        ),
        (
            "a custom-metadata KEY, which is no text value of the record",
            "ownerteam",
            vec![],
        ),
        (
            "the key of a custom-metadata text value",
            "handoffnote",
            vec![],
        ),
        (
            "a custom-metadata BOOLEAN value, which is no text value",
            "true",
            vec![],
        ),
        (
            "a term no source of any record's text carries",
            "flamingo",
            vec![],
        ),
    ];
    for (source, query, expected) in rows {
        for search_type in TERM_RANKED_SEARCH_TYPES {
            let case = format!("{source}, searchType={search_type:?}, query {query:?}");
            let mut body = search_body(TEXT_REGISTRY, query, search_type);
            body["maxResults"] = json!(20);
            let (status, response) = post(&router, SEARCH_PATH, &body).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status}: {response}"
            );
            let found = record_ids(&case, &response);
            assert_eq!(
                found, expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }
    }
}

/// The rank is the most specific field the query's terms occur in, and the two sources the
/// model names beyond the summary's own text members are the least specific of them: a
/// descriptor match ranks after a name, displayName or description match, and a
/// custom-metadata match after the descriptor.
#[tokio::test]
async fn a_search_ranks_a_descriptor_match_after_the_more_specific_fields() {
    let router = text_sources_router();
    // Each of these records carries the term in exactly one source, most specific first.
    let expected = vec![
        "txt000000006".to_string(),
        "txt000000009".to_string(),
        "txt000000008".to_string(),
        "txt000000001".to_string(),
        "txt000000007".to_string(),
    ];
    for search_type in TERM_RANKED_SEARCH_TYPES {
        let case = format!("searchType={search_type:?} ranking name, displayName, description, descriptor, metadata");
        let mut body = search_body(TEXT_REGISTRY, "refundorder", search_type);
        body["maxResults"] = json!(20);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {response}"
        );
        let found = record_ids(&case, &response);
        assert_eq!(
            found, expected,
            "case {case:?}: expected {expected:?}, got {found:?}"
        );
    }
}

/// `SEMANTIC` "[r]anks records by semantic similarity to the query", over the same text a
/// keyword ranking matches, so a query reading like a record's descriptor payload or its
/// custom-metadata text ranks that record first.
#[tokio::test]
async fn a_semantic_search_scores_descriptor_and_custom_metadata_text() {
    let router = text_sources_router();
    // (the source the query reads like, searchQuery, the record it must rank first)
    let rows: [(&str, &str, &str); 5] = [
        (
            "an mcpServer additionalData tools payload",
            "{\"tools\":[\"listInvoices\"]}",
            "txt000000001",
        ),
        (
            "an a2aAgentCard data payload",
            "{\"skills\":[\"itineraryPlanner\"]}",
            "txt000000002",
        ),
        (
            "an agentSkillsDefinition additionalData skillMd payload",
            "# harborGuide",
            "txt000000003",
        ),
        (
            "a custom descriptor data payload",
            "{\"operation\":\"mintCoupon\"}",
            "txt000000004",
        ),
        ("a custom-metadata text value", "bluejay", "txt000000002"),
    ];
    for (source, query, first) in rows {
        let case = format!("SEMANTIC over a query reading like {source}");
        let mut body = search_body(TEXT_REGISTRY, query, Some(SEMANTIC));
        body["maxResults"] = json!(20);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {response}"
        );
        let found = record_ids(&case, &response);
        assert_eq!(
            found.first().map(String::as_str),
            Some(first),
            "case {case:?}: expected {first} ranked first, got {found:?}"
        );
    }
}

/// A search reads the custom metadata the record STORES, the same document a
/// `customMetadata.{key}` filter is evaluated against: what the owning registry's schema
/// configuration decides is only whether the answer carries that metadata back.
#[tokio::test]
async fn a_search_matches_stored_metadata_text_whatever_the_registry_declares() {
    let router = text_sources_router();
    for search_type in TERM_RANKED_SEARCH_TYPES {
        let case = format!("searchType={search_type:?} over a registry declaring no schema");
        let mut body = search_body(SCHEMALESS_TEXT_REGISTRY, "bluejay", search_type);
        body["maxResults"] = json!(20);
        let (status, response) = post(&router, SEARCH_PATH, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200, got {status}: {response}"
        );
        let found = record_ids(&case, &response);
        assert_eq!(
            found,
            vec![SCHEMALESS_TEXT_RECORD.to_string()],
            "case {case:?}: a stored metadata text value must match, got {found:?}"
        );
        // And the record it matched publishes none of that metadata, so what was matched is
        // what the record stores.
        assert_published_metadata(&case, &only_summary(&case, &response), None);
    }
}

/// A search reads a BOUNDED amount of one record's text: a search ranks every discoverable
/// record of the registry it was given, so what one request can ask the emulator to scan is
/// capped per record rather than growing with the size of the payloads a record carries.
/// The rows place the same distinctive term at the start of a long payload and far beyond
/// any such cap, so the first is read and the second is not.
#[tokio::test]
async fn a_search_reads_a_bounded_prefix_of_one_record_s_text() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let created_at = DateTime::from_secs(CREATED_AT_SECS);
    // Far longer than any per-record text budget the service reads, so the rows do not
    // depend on the exact number it chooses.
    let filler = "x".repeat(64 * 1024);
    for (record_id, data) in [
        ("txt000000011", format!("withinbudget {filler}")),
        ("txt000000012", format!("{filler} beyondbudget")),
    ] {
        seed_record(
            &engine,
            BOUNDED_TEXT_REGISTRY,
            Seeded::new(record_id, record_id, "CUSTOM", "1.0.0", "APPROVED", created_at)
                .with_descriptors(Descriptors {
                    custom: Some(CustomDescriptor { data: Some(data) }),
                    ..Descriptors::default()
                }),
        );
    }
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));

    // (where the term sits in the payload, searchQuery, the records it matches)
    let rows: [(&str, &str, Vec<&str>); 2] = [
        (
            "at the start of a long descriptor payload",
            "withinbudget",
            vec!["txt000000011"],
        ),
        (
            "past any bounded prefix of a descriptor payload",
            "beyondbudget",
            vec![],
        ),
    ];
    for (position, query, expected) in rows {
        for search_type in TERM_RANKED_SEARCH_TYPES {
            let case = format!("a term {position}, searchType={search_type:?}");
            let mut body = search_body(BOUNDED_TEXT_REGISTRY, query, search_type);
            body["maxResults"] = json!(20);
            let (status, response) = post(&router, SEARCH_PATH, &body).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status}: {response}"
            );
            let found = record_ids(&case, &response);
            assert_eq!(
                found, expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }
    }
}

/// The registry of the key-order rows that vary only over the order a record's metadata
/// document was WRITTEN in, so every record it holds carries the same metadata entries.
const METADATA_ORDER_REGISTRY: &str = "mdorder00001";

/// The name every key-order record carries: the same one, so the text budget each of them
/// is ranked under is spent identically before its metadata is reached, and nothing but the
/// metadata decides which of them a term matches.
const METADATA_ORDER_NAME: &str = "metadata-order";

/// How many custom-metadata entries a key-order record carries, and how many bytes the value
/// under each of its keys holds.
///
/// Their text together is far longer than any per-record text budget a ranking reads, so the
/// budget always cuts the read part-way through them whatever number the service chooses —
/// which is what makes the order the values are read in observable at all.
const METADATA_ENTRIES: usize = 24;
const METADATA_VALUE_BYTES: usize = 512;

/// The custom metadata of a key-order record, written into its document in `insertion`
/// order: `METADATA_ENTRIES` entries, the key `md{nn}` holding a value that OPENS with the
/// distinctive term `mdterm{nn}` and is padded to `METADATA_VALUE_BYTES`, so one search per
/// term reports whether the value under that key was read.
///
/// The insertion order is what the container behind a `Document` object is free to iterate
/// in, so a row that writes the same entries in another order carries the same metadata and
/// must be searched the same.
fn key_ordered_metadata(insertion: &[usize]) -> Document {
    let entries: Vec<(String, Document)> = insertion
        .iter()
        .map(|index| {
            let term = format!("mdterm{index:02}");
            let padding = "y".repeat(METADATA_VALUE_BYTES - term.len() - 1);
            (
                format!("md{index:02}"),
                Document::String(format!("{term} {padding}")),
            )
        })
        .collect();
    let borrowed: Vec<(&str, Document)> = entries
        .iter()
        .map(|(key, value)| (key.as_str(), value.clone()))
        .collect();
    document_object(&borrowed)
}

/// Seed `registry` with one record per insertion order in `rows`, each carrying the same
/// metadata entries and `descriptor_bytes` of descriptor text read BEFORE them.
fn seed_key_ordered_records(
    engine: &Arc<engine::InMemoryEngine>,
    registry: &str,
    rows: &[(&str, Vec<usize>, &str)],
    descriptor_bytes: usize,
) {
    let created_at = DateTime::from_secs(CREATED_AT_SECS);
    for (_, insertion, record_id) in rows {
        let mut record = Seeded::new(
            *record_id,
            METADATA_ORDER_NAME,
            "CUSTOM",
            "1.0.0",
            "APPROVED",
            created_at,
        )
        .with_custom_metadata(key_ordered_metadata(insertion));
        if descriptor_bytes > 0 {
            record = record.with_descriptors(Descriptors {
                custom: Some(CustomDescriptor {
                    data: Some("z".repeat(descriptor_bytes)),
                }),
                ..Descriptors::default()
            });
        }
        seed_record(engine, registry, record);
    }
}

/// A router over a freshly seeded store holding the key-order records of one row.
fn key_ordered_router(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(engine)));
    router
}

/// Which of a key-order record's metadata values a search READ, one flag per key in key
/// order: the value under `md{nn}` was read when a search for the term it opens with answers
/// with `expected`, and was not read when that search answers with nothing.
///
/// Every record of a row holds the same metadata entries, so a term matches all of them or
/// none — asserted here, before the flag is reported — and every term-ranked search type
/// reads the same text, so all of them answer the same.
async fn metadata_values_read(
    router: &MultiServiceRouter,
    row: &str,
    registry: &str,
    expected: &[String],
) -> Vec<bool> {
    let mut read = Vec::with_capacity(METADATA_ENTRIES);
    for index in 0..METADATA_ENTRIES {
        let term = format!("mdterm{index:02}");
        let mut matched: Option<bool> = None;
        for search_type in TERM_RANKED_SEARCH_TYPES {
            let case =
                format!("{row}, the term under key md{index:02}, searchType={search_type:?}");
            let mut body = search_body(registry, &term, search_type);
            body["maxResults"] = json!(20);
            let (status, response) = post(router, SEARCH_PATH, &body).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status}: {response}"
            );
            let found = record_ids(&case, &response);
            assert!(
                found.is_empty() || found == expected,
                "case {case:?}: records holding the same metadata entries are read the same, so \
                 the term matches all of {expected:?} or none of them, got {found:?}"
            );
            let answered = !found.is_empty();
            if let Some(previously) = matched {
                assert_eq!(
                    answered, previously,
                    "case {case:?}: every term-ranked search type reads the same text, got \
                     {answered} where another answered {previously}"
                );
            }
            matched = Some(answered);
        }
        read.push(matched.expect("a term is searched under at least one search type"));
    }
    read
}

/// How many of a record's metadata values, in key order, the budget reached — asserting
/// first that the values read really are a PREFIX of that order rather than a set picked out
/// of it.
fn values_read_in_key_order(case: &str, read: &[bool]) -> usize {
    let cut = read
        .iter()
        .position(|was_read| !was_read)
        .unwrap_or(read.len());
    assert!(
        read[cut..].iter().all(|was_read| !was_read),
        "case {case:?}: expected the values the budget reached to be a prefix of the key order, \
         got {read:?}"
    );
    cut
}

/// A record's custom-metadata text is read in KEY ORDER under the per-record text budget: the
/// document holding it is an unordered map, so the values a search reads of a record carrying
/// more metadata text than the budget allows are the ones under the keys that sort first, and
/// two records holding the same entries are searched the same however their documents were
/// written.
///
/// The rows differ only in the order the same entries were written into the document — the
/// one thing a reader that walked the container's own order would answer differently for.
#[tokio::test]
async fn a_search_reads_a_record_s_metadata_text_in_key_order() {
    let interleaved: Vec<usize> = (0..METADATA_ENTRIES)
        .filter(|index| index % 2 == 0)
        .chain((0..METADATA_ENTRIES).filter(|index| index % 2 == 1))
        .collect();
    // (the order the record's document was written in, that order, the record id)
    let rows: [(&str, Vec<usize>, &str); 3] = [
        (
            "the keys written in order",
            (0..METADATA_ENTRIES).collect(),
            "txt000000021",
        ),
        (
            "the keys written in reverse",
            (0..METADATA_ENTRIES).rev().collect(),
            "txt000000022",
        ),
        (
            "the even keys written before the odd",
            interleaved,
            "txt000000023",
        ),
    ];
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    seed_key_ordered_records(&engine, METADATA_ORDER_REGISTRY, &rows, 0);
    let router = key_ordered_router(&engine);

    let expected: Vec<String> = rows
        .iter()
        .map(|(_, _, record_id)| (*record_id).to_string())
        .collect();
    let case = "three records holding the same metadata entries in three written orders";
    let read = metadata_values_read(&router, case, METADATA_ORDER_REGISTRY, &expected).await;
    let cut = values_read_in_key_order(case, &read);
    assert!(
        cut > 0,
        "case {case:?}: expected the value under the first key to be read, got {read:?}"
    );
    assert!(
        cut < METADATA_ENTRIES,
        "case {case:?}: expected the budget to stop before the last key, so the order is \
         observable, got {read:?}"
    );
}

/// What the budget spends BEFORE a record's metadata is read only cuts that same key-ordered
/// read shorter: a descriptor's text is read first, so a record carrying more of it is
/// searched over a PREFIX of the metadata values a record carrying less of it is searched
/// over, never over a different selection of them.
///
/// The rows span how much of the budget is left for the metadata — none spent, part of it,
/// most of it — each over two records whose documents were written in opposite orders.
#[tokio::test]
async fn a_descriptor_spending_the_budget_shortens_the_same_key_ordered_metadata_read() {
    // (the row, the bytes of descriptor text read before the metadata, its registry, the two
    // records holding the same metadata entries)
    let rows: [(&str, usize, &str, [&str; 2]); 3] = [
        (
            "no descriptor",
            0,
            "mdorder00002",
            ["txt000000031", "txt000000032"],
        ),
        (
            "a descriptor spending part of the budget",
            1024,
            "mdorder00003",
            ["txt000000033", "txt000000034"],
        ),
        (
            "a descriptor spending most of the budget",
            3072,
            "mdorder00004",
            ["txt000000035", "txt000000036"],
        ),
    ];
    let mut cuts: Vec<(&str, usize)> = Vec::new();
    for (row, descriptor_bytes, registry, record_ids_of_row) in rows {
        let written: [(&str, Vec<usize>, &str); 2] = [
            (
                "the keys written in order",
                (0..METADATA_ENTRIES).collect(),
                record_ids_of_row[0],
            ),
            (
                "the keys written in reverse",
                (0..METADATA_ENTRIES).rev().collect(),
                record_ids_of_row[1],
            ),
        ];
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        seed_key_ordered_records(&engine, registry, &written, descriptor_bytes);
        let router = key_ordered_router(&engine);
        let expected: Vec<String> = record_ids_of_row.iter().map(|id| (*id).to_string()).collect();
        let read = metadata_values_read(&router, row, registry, &expected).await;
        cuts.push((row, values_read_in_key_order(row, &read)));
    }

    for pair in cuts.windows(2) {
        let (wider, wider_cut) = pair[0];
        let (narrower, narrower_cut) = pair[1];
        assert!(
            narrower_cut <= wider_cut,
            "case {narrower:?}: expected no more metadata values to be read than the {wider_cut} \
             of {wider:?}, got {narrower_cut}"
        );
    }
    let (widest, widest_cut) = cuts[0];
    let (narrowest, narrowest_cut) = cuts[cuts.len() - 1];
    assert!(
        narrowest_cut < widest_cut,
        "case {narrowest:?}: expected a descriptor spending most of the budget to leave fewer \
         than the {widest_cut} metadata values {widest:?} reads, got {narrowest_cut}"
    );
}

/// Every descriptor entry the model declares contributes its text, member by member — the
/// entry keys are the model's own set (`state::DESCRIPTOR_TYPE_KEYS`, the member names of
/// `smithy_query(query="shape", shape="Descriptors")`), the seventh,
/// `signatureAgentCard`, among them.
#[test]
fn descriptor_text_reads_every_descriptor_entry_the_model_declares() {
    let source = Some(discovered::DescriptorSource {
        from_url: Some(discovered::DescriptorSourceFromUrl {
            url: "https://example.invalid/taken-from".to_string(),
        }),
    });
    // (the entry key, the descriptors a record carries, the text they contribute)
    let rows: [(&str, discovered::Descriptors, Vec<&str>); 8] = [
        (
            "mcpServer",
            discovered::Descriptors {
                mcp_server: Some(discovered::McpServerDescriptor {
                    data: Some("mcp-payload".to_string()),
                    data_schema_version: Some("mcp-version".to_string()),
                    additional_data: Some(discovered::McpServerAdditionalData {
                        tools: Some(discovered::McpToolsDescriptor {
                            data: Some("tools-payload".to_string()),
                            data_schema_version: Some("tools-version".to_string()),
                        }),
                    }),
                    source: source.clone(),
                }),
                ..discovered::Descriptors::default()
            },
            vec![
                "mcp-payload",
                "mcp-version",
                "tools-payload",
                "tools-version",
                "https://example.invalid/taken-from",
            ],
        ),
        (
            "a2aAgentCard",
            discovered::Descriptors {
                a2a_agent_card: Some(discovered::A2aAgentCardDescriptor {
                    data: Some("card-payload".to_string()),
                    data_schema_version: Some("card-version".to_string()),
                    source: source.clone(),
                }),
                ..discovered::Descriptors::default()
            },
            vec![
                "card-payload",
                "card-version",
                "https://example.invalid/taken-from",
            ],
        ),
        (
            "agentSkillsDefinition",
            discovered::Descriptors {
                agent_skills_definition: Some(discovered::AgentSkillsDefinitionDescriptor {
                    data: Some("skills-payload".to_string()),
                    data_schema_version: Some("skills-version".to_string()),
                    additional_data: Some(discovered::AgentSkillsAdditionalData {
                        skill_md: Some(discovered::AgentSkillsMdDescriptor {
                            data: Some("md-payload".to_string()),
                            data_schema_version: Some("md-version".to_string()),
                            source: source.clone(),
                        }),
                    }),
                }),
                ..discovered::Descriptors::default()
            },
            vec![
                "skills-payload",
                "skills-version",
                "md-payload",
                "md-version",
                "https://example.invalid/taken-from",
            ],
        ),
        (
            "custom",
            discovered::Descriptors {
                custom: Some(discovered::CustomDescriptor {
                    data: Some("custom-payload".to_string()),
                }),
                ..discovered::Descriptors::default()
            },
            vec!["custom-payload"],
        ),
        (
            "http",
            discovered::Descriptors {
                http: Some(discovered::HttpDescriptor {
                    source: source.clone(),
                }),
                ..discovered::Descriptors::default()
            },
            vec!["https://example.invalid/taken-from"],
        ),
        (
            "agui",
            discovered::Descriptors {
                agui: Some(discovered::AgUiDescriptor {
                    source: source.clone(),
                }),
                ..discovered::Descriptors::default()
            },
            vec!["https://example.invalid/taken-from"],
        ),
        (
            "signatureAgentCard",
            discovered::Descriptors {
                signature_agent_card: Some(discovered::SignatureAgentCardDescriptor {
                    data: Some("signature-payload".to_string()),
                    data_schema_version: Some("signature-version".to_string()),
                    source: source.clone(),
                    additional_data: Some(discovered::SignatureAgentCardAdditionalData {
                        category: Some("signature-category".to_string()),
                    }),
                }),
                ..discovered::Descriptors::default()
            },
            vec![
                "signature-payload",
                "signature-version",
                "https://example.invalid/taken-from",
                "signature-category",
            ],
        ),
        (
            "a record carrying no descriptor entry at all",
            discovered::Descriptors::default(),
            vec![],
        ),
    ];
    for (entry, descriptors, expected) in rows {
        let found = descriptor_text(&descriptors);
        assert_eq!(
            found, expected,
            "case {entry:?}: expected {expected:?}, got {found:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// The order a search serves records its ranking does not separate.
//
// RULE: a search answers "ordered by relevance", and where its ranking separates two
// matching records by neither band nor similarity, the more recently updated record comes
// first — `SearchDiscoverableRegistryRecordsRequest$searchQuery` states it for the query
// that separates nothing at all ("If you specify an empty string, the operation returns the
// records that match the `filters`, most recently updated first, up to the result limit for
// the `searchType`", `smithy_query(query="doc",
// shape="SearchDiscoverableRegistryRecordsRequest", member="searchQuery")`), and a query
// carrying no term is exactly a ranking in which every record ties. The record id settles a
// remaining tie, so the order is total: a page bounded by `maxResults` carries the FIRST
// records of it — the most recently updated ones, not the lowest record ids — and a walk
// over the pages of one search serves every result once in it.
//
// The rows span the ranking method (every member `SearchType` declares and the absent
// member), the query that ranks nothing (the empty string and one carrying only
// separators), how recency relates to record-id order (its reverse, equal instants, and
// instants apart only in their sub-second part), the page size (one result per page up to
// one past the result set) and a query whose ranking DOES separate the records.
// ---------------------------------------------------------------------------

/// The registry whose records' recency order is the REVERSE of their record-id order, so an
/// answer in record-id order and an answer in recency order cannot be confused.
const RECENCY_REGISTRY: &str = "recency00001";

/// The records of [`RECENCY_REGISTRY`], in ascending record-id order, each with how many
/// seconds after [`CREATED_AT_SECS`] it was last updated.
const RECENCY_RECORDS: [(&str, i64); 5] = [
    ("rcy000000001", 400),
    ("rcy000000002", 300),
    ("rcy000000003", 200),
    ("rcy000000004", 100),
    ("rcy000000005", 0),
];

/// The registry whose records were all last updated at the SAME instant, so nothing but the
/// record id can order them.
const TIED_REGISTRY: &str = "tiedreg00001";

/// The registry whose records were last updated inside one second, apart only in the
/// sub-second part of the instant — which is part of the instant, and so part of the order.
const SUBSECOND_REGISTRY: &str = "subsecreg001";

/// The registry whose records a query really does rank: one carrying the term in its name
/// and three carrying it in the same description text, which is what makes relevance and
/// recency pull in different directions.
const RANKED_REGISTRY: &str = "rankedreg001";

/// The term the ranked rows query for, carried by the name of one record and the
/// description of the others.
const RANKED_TERM: &str = "widget";

/// The queries that rank nothing: the empty string the member's own doc speaks about, and
/// one carrying only separators, which carries no term either.
const UNRANKING_QUERIES: [&str; 2] = ["", " \t "];

/// Every ranking method a request may ask for: the members `SearchType` declares, and the
/// absent member a request may carry none of.
fn every_search_type() -> Vec<Option<&'static str>> {
    let mut requested: Vec<Option<&str>> = SEARCH_TYPE_VALUES.iter().copied().map(Some).collect();
    requested.push(None);
    requested
}

/// An `APPROVED` (so discoverable) record last updated at `updated_at`, carrying `name`
/// and, where the row gives one, `description`. Its name carries no repeated separator, so a
/// query of separators alone scores against it exactly as the empty query does: not at all.
fn recency_record(
    record_id: &str,
    name: &str,
    description: Option<&str>,
    updated_at: DateTime,
) -> Seeded {
    let seeded = Seeded::new(
        record_id,
        name,
        "CUSTOM",
        "1.0",
        "APPROVED",
        DateTime::from_secs(CREATED_AT_SECS),
    )
    .with_updated_at(updated_at);
    match description {
        Some(description) => seeded.with_description(description),
        None => seeded,
    }
}

/// The order a search must serve [`RECENCY_REGISTRY`]'s records in: most recently updated
/// first, which is the reverse of their record-id order.
fn recency_order() -> Vec<String> {
    let mut ordered: Vec<(&str, i64)> = RECENCY_RECORDS.to_vec();
    ordered.sort_by_key(|(_, after)| -*after);
    ordered
        .into_iter()
        .map(|(record_id, _)| record_id.to_string())
        .collect()
}

/// A router over a store holding the three registries the rows below read: the one whose
/// recency order reverses its record-id order, the one whose records share an update
/// instant, and the one whose records are apart only inside a second.
fn recency_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    for (record_id, after) in RECENCY_RECORDS {
        seed_record(
            &engine,
            RECENCY_REGISTRY,
            recency_record(
                record_id,
                &format!("service-{record_id}"),
                None,
                DateTime::from_secs(CREATED_AT_SECS + after),
            ),
        );
    }
    // Seeded in an order that is neither the record-id order nor any recency order, so
    // nothing about the answer can come from the order the store was written in.
    for record_id in ["tie000000003", "tie000000001", "tie000000002"] {
        seed_record(
            &engine,
            TIED_REGISTRY,
            recency_record(
                record_id,
                &format!("service-{record_id}"),
                None,
                DateTime::from_secs(CREATED_AT_SECS + 500),
            ),
        );
    }
    // Ascending record id with DESCENDING sub-second parts, so the two orders stay
    // distinguishable.
    for (record_id, nanos) in [
        ("sub000000001", 125_000_000_u32),
        ("sub000000002", 875_000_000),
    ] {
        seed_record(
            &engine,
            SUBSECOND_REGISTRY,
            recency_record(
                record_id,
                &format!("service-{record_id}"),
                None,
                DateTime::from_secs_and_nanos(CREATED_AT_SECS + 500, nanos),
            ),
        );
    }
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// The record ids ONE search answers with, asserting the search was served.
async fn searched_ids(router: &MultiServiceRouter, case: &str, body: &Value) -> Vec<String> {
    let (status, response) = post(router, SEARCH_PATH, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: a well-formed search is served, got {status}: {response}"
    );
    record_ids(case, &response)
}

#[tokio::test]
async fn a_query_that_ranks_nothing_is_answered_most_recently_updated_first() {
    let router = recency_router();
    let expected = recency_order();
    for search_type in every_search_type() {
        for query in UNRANKING_QUERIES {
            let case = format!("searchType={search_type:?} over query {query:?}");
            let mut body = search_body(RECENCY_REGISTRY, query, search_type);
            // 20 results: inside the page every method admits, and above the number of
            // records the registry holds, so one page carries the whole order.
            body["maxResults"] = json!(20);
            let found = searched_ids(&router, &case, &body).await;
            assert_eq!(
                found, expected,
                "case {case:?}: expected the records most recently updated first, got {found:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_page_of_a_query_that_ranks_nothing_carries_the_most_recently_updated_records() {
    let router = recency_router();
    let expected = recency_order();
    for search_type in every_search_type() {
        for max_results in 1..=(RECENCY_RECORDS.len() + 1) {
            let case = format!("searchType={search_type:?} at maxResults={max_results}");
            let mut body = search_body(RECENCY_REGISTRY, "", search_type);
            body["maxResults"] = json!(max_results);
            let found = searched_ids(&router, &case, &body).await;
            let wanted: Vec<String> = expected.iter().take(max_results).cloned().collect();
            assert_eq!(
                found, wanted,
                "case {case:?}: expected the first {max_results} records of the recency order, \
                 got {found:?}"
            );
        }
    }
}

#[tokio::test]
async fn every_page_of_a_query_that_ranks_nothing_walks_the_recency_order_once() {
    let router = recency_router();
    let expected = recency_order();
    // The methods whose result set the query decides are walked a page at a time; the
    // similarity-only method answers one page of at most `maxResults` results and carries no
    // token, which the page table above pins.
    for search_type in TERM_RANKED_SEARCH_TYPES {
        for max_results in [1_i64, 2, 3, 5, 6] {
            let case = format!("searchType={search_type:?} paged at maxResults={max_results}");
            let mut body = search_body(RECENCY_REGISTRY, "", search_type);
            body["maxResults"] = json!(max_results);
            let collected = search_every_page(&router, &case, &body).await;
            assert_eq!(
                collected, expected,
                "case {case:?}: expected every record once in the recency order, got \
                 {collected:?}"
            );
        }
    }
}

#[tokio::test]
async fn records_an_update_instant_does_not_separate_keep_record_id_order() {
    let router = recency_router();
    // (the registry, what its records' update instants leave to decide the order, the order
    // a search must answer in)
    let rows: [(&str, &str, Vec<&str>); 2] = [
        (
            TIED_REGISTRY,
            "equal update instants, so the record id decides",
            vec!["tie000000001", "tie000000002", "tie000000003"],
        ),
        (
            SUBSECOND_REGISTRY,
            "update instants apart only in their sub-second part",
            vec!["sub000000002", "sub000000001"],
        ),
    ];
    for (registry, rule, expected) in rows {
        for search_type in every_search_type() {
            let case = format!("{rule} under searchType={search_type:?}");
            let mut body = search_body(registry, "", search_type);
            body["maxResults"] = json!(20);
            let found = searched_ids(&router, &case, &body).await;
            assert_eq!(
                found, expected,
                "case {case:?}: expected {expected:?}, got {found:?}"
            );
        }
    }
}

#[tokio::test]
async fn relevance_decides_before_recency_and_recency_breaks_a_tie_inside_a_band() {
    // One record carries the term in its NAME and was updated longest ago; the other three
    // carry it in the same description text, so the ranking separates them from the first
    // record but not from each other. Their record-id order is neither the recency order nor
    // the order the answer must be in.
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    for (record_id, name, description, after) in [
        ("rlv000000001", "alpha-widget", None, 0_i64),
        ("rlv000000002", "beta-service", Some("a widget helper"), 100),
        ("rlv000000003", "delta-service", Some("a widget helper"), 300),
        ("rlv000000004", "zulu-service", Some("a widget helper"), 200),
    ] {
        seed_record(
            &engine,
            RANKED_REGISTRY,
            recency_record(
                record_id,
                name,
                description,
                DateTime::from_secs(CREATED_AT_SECS + after),
            ),
        );
    }
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));

    let expected = vec![
        // The name is the more specific field, so the oldest record is still first.
        "rlv000000001",
        // Then the three the query matches in their description alone, most recently
        // updated first.
        "rlv000000003",
        "rlv000000004",
        "rlv000000002",
    ];
    for search_type in TERM_RANKED_SEARCH_TYPES {
        let case = format!("searchType={search_type:?} over query {RANKED_TERM:?}");
        let mut body = search_body(RANKED_REGISTRY, RANKED_TERM, search_type);
        body["maxResults"] = json!(20);
        let found = searched_ids(&router, &case, &body).await;
        assert_eq!(
            found, expected,
            "case {case:?}: expected the keyword band to decide first and recency inside it, \
             got {found:?}"
        );
    }
}

