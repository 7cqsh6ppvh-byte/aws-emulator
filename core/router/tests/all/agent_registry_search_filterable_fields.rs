// SPDX-License-Identifier: CC0-1.0

//! Every field an Agent Registry metadata filter may name resolves to the value the record
//! carries for it, on the assembled emulator.
//!
//! The rule under test: the fields `SearchDiscoverableRegistryRecords` admits in a metadata
//! filter and the value each of them resolves to are ONE table, so a name the operation
//! accepts always selects on the member the record reports for it — `$eq` holds for exactly
//! the records whose member equals the operand, `$in` for exactly those whose member is
//! among the operands, and `$ne` for every other record, a record carrying no value for
//! that field included — while a name outside the table is refused `400
//! ValidationException` enumerating the table in its declared order.
//!
//! The rows span every filterable field, the scalar members of `RegistryRecordSummary`
//! (`smithy_query(query="shape", shape="RegistryRecordSummary")`), over records that differ
//! in each member a record can differ in, one of them carrying neither `displayName` nor
//! `description`, plus the `customMetadata.{key}` form the `filters` member's own doc
//! documents. The refusal rows span names outside the table: the published members that are
//! no scalar (`descriptors`, `customMetadata`, `artifact`), the two timestamp members, the
//! custom-metadata prefix with no key behind it, and a filterable name in another case.
//!
//! Both Agent Registry planes are mounted on one engine because a discovery read reports the
//! CONTROL plane's resources: the registry and the records every row reads are created
//! through the control plane's own operations.
//!
//! Every wait here is a wait on the CONDITION — a poll loop up to a generous deadline — so a
//! loaded host only polls more times.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Percent-encode one URI path segment the way an SDK encodes a non-greedy `@httpLabel`.
/// This crate's one encoder, shared rather than copied.
use crate::cloudfront_key_value_store_handshake::segment as encode_label;

/// A SigV4 `Authorization` header whose credential scope names the signing name both Agent
/// Registry models publish. The signature is never checked: this router runs with request
/// authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTAGENTREGISTRY/20260101/us-west-2/agent-registry/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// The hosts that name the two planes' endpoints — the `endpointPrefix` each model
/// publishes.
const CONTROL_HOST: &str = "agent-registry-control.us-west-2.amazonaws.com";
const DATA_HOST: &str = "agent-registry.us-west-2.amazonaws.com";

/// The data plane's registry-less search route, from the model's `http` binding.
const SEARCH_PATH: &str = "/discoverable-records-search";

/// How long a wait for a transition the clock owes (a registry becoming `READY`, a record
/// becoming `DRAFT` and then `APPROVED`) may take before a test gives up. Generous on
/// purpose: the wait is on the CONDITION, so a loaded host only polls more times.
const TRANSITION_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll loop pauses between two looks at a resource.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The largest page a search that names no `searchType` may ask for: `maxResults`' own doc
/// states "1 through 20 when it is `HYBRID` or `SEMANTIC`", and `HYBRID` is the type a
/// request naming none is answered with.
const MOST_RESULTS: usize = 20;

/// The record fields a metadata filter may name, in the order the service's refusal
/// enumerates them: every scalar member of `RegistryRecordSummary`, the shape a search
/// answers with (`smithy_query(query="shape", shape="RegistryRecordSummary")`) — its two
/// timestamps, its descriptor structure, its metadata document and its artifact structure
/// are no scalars and are among the refusal rows below.
const FILTERABLE_FIELDS: [&str; 9] = [
    "registryArn",
    "recordArn",
    "recordId",
    "name",
    "displayName",
    "description",
    "recordType",
    "recordVersion",
    "status",
];

/// The `customMetadata.{key}` prefix the `filters` member's own doc documents.
const CUSTOM_METADATA_PREFIX: &str = "customMetadata.";

/// The custom metadata key and value the one record carrying metadata was created with.
const METADATA_KEY: &str = "environment";
const METADATA_VALUE: &str = "production";

/// One HTTP answer, reduced to what these rows assert on.
struct Reply {
    status: u16,
    /// The wire error code, from `x-amzn-errortype` or the body's `__type`.
    code: String,
    body: Value,
}

impl Reply {
    fn str_field(&self, name: &str) -> &str {
        self.body[name].as_str().unwrap_or_default()
    }
}

/// A router carrying both Agent Registry planes over one shared engine.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_agentregistrycontrol_agentregistrycontrol::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_agentregistry_agentregistry::EmulatedService::new(engine),
    );
    router
}

async fn call(
    router: &MultiServiceRouter,
    host: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Reply {
    let payload = match &body {
        Some(value) => Bytes::from(serde_json::to_vec(value).expect("serializable body")),
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(payload)
        .expect("a valid request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header_code = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = response.into_body();
    let body: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    let code = if header_code.is_empty() {
        body.get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    } else {
        header_code
    };
    let code = code.rsplit(['#', '/']).next().unwrap_or_default().to_string();
    Reply { status, code, body }
}

/// The id at the end of a minted ARN.
fn id_of(arn: &str) -> &str {
    arn.rsplit('/').next().unwrap_or(arn)
}

/// Create a registry that approves every submission and declares the custom metadata field
/// one of its records carries, then wait for the creation the clock owes so it is `READY`.
/// Returns its id.
async fn ready_registry(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = call(
        router,
        CONTROL_HOST,
        "POST",
        "/registries",
        // `APPROVE_ALL` is the one `AutoApprovalRule` the model declares, and it approves a
        // record on submission (`smithy_query(query="shape", shape="ApprovalConfiguration")`).
        // `defaultSchema` is "[a] JSON Schema with the common attributes: fields that records
        // of every record type can carry".
        Some(json!({
            "name": name,
            "approvalConfiguration": { "autoApprovalRules": ["APPROVE_ALL"] },
            "customMetadataSchemaConfiguration": {
                "defaultSchema": format!(
                    "{{\"type\":\"object\",\"properties\":{{\"{METADATA_KEY}\":{{\"type\":\"string\"}}}}}}"
                ),
            },
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: CreateRegistry answers 202, got {} {:?} with {:?}",
        created.status, created.code, created.body
    );
    let registry_id = id_of(created.str_field("registryArn")).to_string();

    let started = std::time::Instant::now();
    loop {
        let got = call(
            router,
            CONTROL_HOST,
            "GET",
            &format!("/registries/{}", encode_label(&registry_id)),
            None,
        )
        .await;
        if got.str_field("status") == "READY" {
            return registry_id;
        }
        assert!(
            started.elapsed() < TRANSITION_DEADLINE,
            "case {case:?}: a created registry becomes READY, last answer {} {:?} with {:?}",
            got.status,
            got.code,
            got.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The creates every row reads back: records differing in each member a record of one
/// registry can differ in — `name`, `displayName`, `description`, `recordType`,
/// `recordVersion` — one of them carrying neither `displayName` nor `description`, so a
/// field a record holds nothing for is among the rows, and one carrying the custom metadata
/// the `customMetadata.{key}` row selects on.
///
/// Descriptor member names are `Descriptors`' own
/// (`smithy_query(query="shape", shape="Descriptors")`), each payload the protocol document
/// its descriptor carries.
fn creates() -> Vec<Value> {
    vec![
        json!({
            "name": "payments-mcp",
            "displayName": "Payments MCP",
            "description": "Processes payment intents",
            "recordType": "MCP",
            "recordVersion": "1.0.0",
            "descriptors": { "mcpServer": {
                "data": "{\"name\":\"com.example/payments\",\"description\":\"Payment tools\",\"version\":\"1.4.2\"}",
                "dataSchemaVersion": "2025-06-18",
            } },
            "customMetadata": { METADATA_KEY: METADATA_VALUE },
        }),
        json!({
            "name": "support-agent",
            "displayName": "Support Agent",
            "description": "Handles support conversations",
            "recordType": "AGENT",
            "recordVersion": "2.1",
            "descriptors": { "a2aAgentCard": {
                "data": "{\"name\":\"support-agent\",\"version\":\"2.1\"}",
            } },
        }),
        json!({
            "name": "skills-pack",
            "recordType": "SKILL",
            "recordVersion": "3.0",
            "descriptors": { "agentSkillsDefinition": {
                "data": "{\"skills\":[\"summarize\"]}",
            } },
        }),
    ]
}

/// Look at a record through the control plane until it reports `wanted`, or give up at the
/// deadline.
async fn record_reaching(
    router: &MultiServiceRouter,
    case: &str,
    registry_id: &str,
    record_id: &str,
    wanted: &str,
) {
    let started = std::time::Instant::now();
    loop {
        let got = call(
            router,
            CONTROL_HOST,
            "GET",
            &format!(
                "/registries/{}/records/{}",
                encode_label(registry_id),
                encode_label(record_id)
            ),
            None,
        )
        .await;
        if got.str_field("status") == wanted {
            return;
        }
        assert!(
            started.elapsed() < TRANSITION_DEADLINE,
            "case {case:?}: the record never reached {wanted}, last answer {} {:?} with {:?}",
            got.status,
            got.code,
            got.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create every record of [`creates`] in `registry_id` and take each through the registry's
/// approval workflow, which approves it on submission — the status that puts it on the
/// discovery surface. Returns their record ids, in creation order.
///
/// The creates are all issued before the first status is waited on, and so are the
/// submissions, so the transitions the clock owes the three records run together.
async fn approved_records(
    router: &MultiServiceRouter,
    case: &str,
    registry_id: &str,
) -> Vec<String> {
    let mut record_ids = Vec::new();
    for body in creates() {
        let name = body["name"].as_str().unwrap_or_default().to_string();
        let created = call(
            router,
            CONTROL_HOST,
            "POST",
            &format!("/registries/{}/records", encode_label(registry_id)),
            Some(body),
        )
        .await;
        assert_eq!(
            created.status, 202,
            "case {case:?}: CreateRegistryRecord answers 202 for {name:?}, got {} {:?} with {:?}",
            created.status, created.code, created.body
        );
        record_ids.push(id_of(created.str_field("recordArn")).to_string());
    }
    for record_id in &record_ids {
        record_reaching(router, case, registry_id, record_id, "DRAFT").await;
    }
    for record_id in &record_ids {
        let submitted = call(
            router,
            CONTROL_HOST,
            "POST",
            &format!(
                "/registries/{}/records/{}/submit-for-approval",
                encode_label(registry_id),
                encode_label(record_id)
            ),
            None,
        )
        .await;
        assert_eq!(
            submitted.status, 202,
            "case {case:?}: SubmitRegistryRecordForApproval answers 202 for {record_id:?}, got \
             {} {:?} with {:?}",
            submitted.status, submitted.code, submitted.body
        );
    }
    for record_id in &record_ids {
        record_reaching(router, case, registry_id, record_id, "APPROVED").await;
    }
    record_ids
}

/// Every summary a search of `registry_id` reports, narrowed by `filters` when a row gives
/// one.
async fn search(
    router: &MultiServiceRouter,
    case: &str,
    registry_id: &str,
    filters: Option<Value>,
) -> Vec<Value> {
    let mut body = json!({
        "searchQuery": "",
        "registryIds": [registry_id],
        "maxResults": MOST_RESULTS,
    });
    if let Some(filters) = filters {
        body["filters"] = filters;
    }
    let reply = call(router, DATA_HOST, "POST", SEARCH_PATH, Some(body)).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: a well-formed search is served, got {} {:?} with {:?}",
        reply.status, reply.code, reply.body
    );
    reply.body["registryRecords"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: registryRecords is a list, got {:?}",
                reply.body
            )
        })
}

/// The `recordId`s of the summaries whose `field` satisfies `held`, sorted: a row's
/// expectation is a SET, and the order a search ranks its results in is another rule's.
fn ids_where(summaries: &[Value], field: &str, held: impl Fn(Option<&str>) -> bool) -> Vec<String> {
    let mut ids: Vec<String> = summaries
        .iter()
        .filter(|summary| held(summary[field].as_str()))
        .map(|summary| summary["recordId"].as_str().unwrap_or_default().to_string())
        .collect();
    ids.sort();
    ids
}

/// The `recordId`s of every summary given, sorted.
fn ids(summaries: &[Value]) -> Vec<String> {
    ids_where(summaries, "recordId", |value| value.is_some())
}

#[tokio::test]
async fn every_filterable_field_selects_on_the_value_its_records_report() {
    let case = "filterable fields";
    let router = router();
    let registry_id = ready_registry(&router, case, "searchfilterfields").await;
    let created = approved_records(&router, case, &registry_id).await;

    // What every row's expectation is derived from: the summaries the unfiltered search
    // reports, so each row compares a filtered answer against the SERVED state rather than
    // against values this test spelled.
    let summaries = search(&router, case, &registry_id, None).await;
    assert_eq!(
        ids(&summaries).len(),
        created.len(),
        "case {case:?}: every approved record is on the discovery surface, got {summaries:#?}"
    );
    // Two fields no record of the set is required to carry, so the `$ne` row of each covers
    // a record the filter resolves no value at all for.
    for absent in ["displayName", "description"] {
        assert!(
            summaries.iter().any(|summary| summary[absent].is_null()),
            "case {case:?}: a record carrying no {absent:?} is one of the rows, got \
             {summaries:#?}"
        );
    }

    for field in FILTERABLE_FIELDS {
        // The operand: the value the first record carrying this field reports for it.
        let operand = summaries
            .iter()
            .find_map(|summary| summary[field].as_str())
            .unwrap_or_else(|| {
                panic!("case {case:?}: no record reports {field:?}, got {summaries:#?}")
            })
            .to_string();
        let carrying = ids_where(&summaries, field, |value| value == Some(operand.as_str()));
        let others = ids_where(&summaries, field, |value| value != Some(operand.as_str()));
        assert!(
            !carrying.is_empty(),
            "case {field:?}: the operand is a value some record reports, got {summaries:#?}"
        );

        let rows: [(&str, Value, &Vec<String>); 3] = [
            ("$eq", json!({ field: { "$eq": &operand } }), &carrying),
            (
                "$in",
                // One operand the records report and one no record does: `$in` holds for a
                // record whose value is among the operands.
                json!({ field: { "$in": [&operand, "no-record-carries-this-value"] } }),
                &carrying,
            ),
            ("$ne", json!({ field: { "$ne": &operand } }), &others),
        ];
        for (operator, filters, expected) in rows {
            let row = format!("{field} {operator} {operand}");
            let found = ids(&search(&router, &row, &registry_id, Some(filters)).await);
            assert_eq!(
                &found, expected,
                "case {row:?}: expected {expected:?}, got {found:?}"
            );
        }
    }

    // The other half of the same lookup: a `customMetadata.{key}` field resolves to the
    // value that key holds in the record's own metadata, and holds for no record whose
    // metadata carries none.
    let metadata_field = format!("{CUSTOM_METADATA_PREFIX}{METADATA_KEY}");
    let holder = created
        .first()
        .expect("the first create carries the custom metadata")
        .clone();
    let rows: [(&str, Value, Vec<String>); 2] = [
        (
            "$eq",
            json!({ &metadata_field: { "$eq": METADATA_VALUE } }),
            vec![holder.clone()],
        ),
        (
            "$ne",
            json!({ &metadata_field: { "$ne": METADATA_VALUE } }),
            ids_where(&summaries, "recordId", |value| value != Some(&holder)),
        ),
    ];
    for (operator, filters, expected) in rows {
        let row = format!("{metadata_field} {operator}");
        let found = ids(&search(&router, &row, &registry_id, Some(filters)).await);
        assert_eq!(
            found, expected,
            "case {row:?}: expected {expected:?}, got {found:?}"
        );
    }
}

#[tokio::test]
async fn a_field_outside_the_filterable_set_is_refused_naming_that_set_in_order() {
    let case = "unfilterable fields";
    let router = router();
    let registry_id = ready_registry(&router, case, "searchunfilterable").await;

    // Names a metadata filter may not name: the published members that are no scalar, the
    // two timestamp members, the custom-metadata prefix with no key behind it, a filterable
    // name in another case, and a name the model publishes nowhere.
    let rows = [
        "descriptors",
        "customMetadata",
        "artifact",
        "createdAt",
        "updatedAt",
        CUSTOM_METADATA_PREFIX,
        "RecordType",
        "recordtype",
        "nope",
    ];
    for field in rows {
        let reply = call(
            &router,
            DATA_HOST,
            "POST",
            SEARCH_PATH,
            Some(json!({
                "searchQuery": "",
                "registryIds": [&registry_id],
                "maxResults": MOST_RESULTS,
                "filters": { field: { "$eq": "x" } },
            })),
        )
        .await;
        assert_eq!(
            reply.status, 400,
            "case {field:?}: a field no filter may name is refused 400, got {} {:?} with {:?}",
            reply.status, reply.code, reply.body
        );
        assert_eq!(
            reply.code, "ValidationException",
            "case {field:?}: expected ValidationException, got {:?} with {:?}",
            reply.code, reply.body
        );
        let message = reply.str_field("message").to_string();
        assert!(
            message.contains(field),
            "case {field:?}: the refusal names the field it refused, got {message:?}"
        );
        // The refusal enumerates the whole filterable set, in the order that set declares,
        // and the custom-metadata form beside it.
        let mut cursor = 0;
        for name in FILTERABLE_FIELDS {
            let at = message[cursor..].find(name).unwrap_or_else(|| {
                panic!(
                    "case {field:?}: the refusal enumerates {name:?} after the fields before \
                     it, got {message:?}"
                )
            });
            cursor += at + name.len();
        }
        assert!(
            message.contains(&format!("{CUSTOM_METADATA_PREFIX}{{key}}")),
            "case {field:?}: the refusal names the custom-metadata form too, got {message:?}"
        );
    }

    // The contrast: every name that set does hold is accepted, and a search carrying it is
    // served — over a registry holding no record, so what is admitted cannot depend on what
    // the store holds.
    for field in FILTERABLE_FIELDS {
        let served = search(
            &router,
            field,
            &registry_id,
            Some(json!({ field: { "$eq": "x" } })),
        )
        .await;
        assert!(
            served.is_empty(),
            "case {field:?}: a registry holding no record answers with none, got {served:#?}"
        );
    }
}
