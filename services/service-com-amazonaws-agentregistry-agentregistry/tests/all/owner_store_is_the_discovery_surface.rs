// SPDX-License-Identifier: CC0-1.0

//! The Agent Registry DISCOVERY reads report the registries and records the Agent Registry
//! CONTROL plane holds — driven end to end over the real wire path, both planes mounted on
//! one router over one shared engine, exactly as `core/router/src/lib.rs` mounts them.
//!
//! THE RULE UNDER TEST: this model binds three discovery READS and no operation that
//! creates, updates or deletes anything, so the registries and records they report are the
//! control plane's resources and are resolved in the store that owns them. A record
//! created through `CreateRegistryRecord` and moved to `APPROVED` through the control
//! plane's own approval workflow is what a discovery read answers with — "a record is
//! `APPROVED` once it is approved and discoverable", while "`REJECTED` and `DEPRECATED`
//! records are not discoverable" and `DRAFT` / `PENDING_APPROVAL` describe one that has not
//! become discoverable yet (`RegistryRecordStatus`, `smithy_query(query="shape")`) — and a
//! registry the control plane does not hold is `ResourceNotFoundException` for every one of
//! them.
//!
//! The table spans what that rule generalises over: every status a record reaches through
//! the control plane's own operations, each of the three discovery reads, and both forms
//! `RegistryIdentifier` admits. Nothing here seeds a store directly: each row's record is
//! driven in through the control plane's operations and read back through the discovery
//! plane, so neither plane is asserted against a copy of the other's state.
//!
//! Two shapes of the ANSWER are pinned beside it: a successful search carries the
//! `searchType` it ranked by (`HYBRID` for a request that names none, the default of a
//! Region that supports semantic search), and a batch-get always carries both required
//! members, with `errors` PRESENT and EMPTY when every requested record was returned.
//!
//! The last three suites follow that rule through the three answers a discovery read owes a
//! registry the control plane holds: a list read's `registryRecords` is present at every
//! position of that registry's lifetime and paginated by the `maxResults`/`nextToken` pair
//! it is `@paginated` over; a `filters` entry carrying any number of values other than one
//! is refused with its own 400 `ValidationException` BEFORE the registry is resolved, so
//! what the store holds cannot turn that refusal into a 404; and a batch-get entry that
//! only partly resolves answers 200 with the records it can return beside one
//! `RESOURCE_NOT_FOUND` error per requested id it cannot, each echoing the entry's ids.
//!
//! The last two suites follow the one member of `RegistryRecordSummary` the model returns
//! from a batch-get alone: a record's skill package, uploaded through the control plane and
//! reported by a batch-get as the checksum of the archive stored for the revision the
//! discovery surface serves — absent where that revision has no package, and absent from
//! every search answer.
//!
//! The last suite of all follows the one value this model declares a member for and states
//! the data plane does not return: a descriptor source URL in the scheme its discovery
//! operations never return, which reaches neither a discovery answer's `descriptors` nor
//! the record text a search ranks a query against, while the owning plane goes on holding
//! it.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_agentregistry_agentregistry::ops::types::{
    RECORD_TYPE_VALUES, REGISTRY_RECORD_FILTER_NAME_VALUES,
};
use service_com_amazonaws_agentregistry_agentregistry::state::owner::{
    is_publishable_url, WITHHELD_SOURCE_URL_SCHEME,
};
use service_com_amazonaws_agentregistry_agentregistry::state::DESCRIPTOR_TYPE_KEYS;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below signs for.
const REGION: &str = "us-west-2";

/// A signed-looking request: its credential scope names the signing name BOTH Agent
/// Registry services answer on, so the route decides which one serves it. The signature is
/// never checked — the test router runs with authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTAGENTREGISTRY/20260101/us-west-2/agent-registry/aws4_request, \
     SignedHeaders=host, Signature=0123456789abcdef";

/// How long a wait for a transition the clock owes may take before a test gives up.
/// Generous on purpose: the wait is on the CONDITION, so a loaded host only polls more.
const TRANSITION_DEADLINE: Duration = Duration::from_secs(30);

/// How long a poll loop pauses between two looks at a resource.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The `searchType` a search that names none is ranked by and reports, which the discovery
/// suite's own table walks every member of `SearchType` over
/// (`tests/all/discovery_read_path.rs`).
const SEARCH_TYPE: &str = "HYBRID";

/// The `BatchGetDiscoverableRegistryRecordErrorCode` reported for a record a batch-get
/// could not retrieve (`smithy_query(query="shape")` lists the whole enum:
/// RESOURCE_NOT_FOUND, ACCESS_DENIED, INTERNAL_ERROR).
const RESOURCE_NOT_FOUND_CODE: &str = "RESOURCE_NOT_FOUND";

/// One HTTP answer, reduced to what these tests assert on.
struct Reply {
    status: u16,
    content_type: String,
    error_type: String,
    body: Value,
}

impl Reply {
    fn str_field(&self, name: &str) -> &str {
        self.body[name].as_str().unwrap_or_default()
    }

    /// The `recordId`s of the answer's `registryRecords`, in response order, or `None`
    /// when the answer carries no such member at all.
    fn record_ids(&self) -> Option<Vec<String>> {
        Some(
            self.body
                .get("registryRecords")?
                .as_array()?
                .iter()
                .map(|record| record["recordId"].as_str().unwrap_or_default().to_string())
                .collect(),
        )
    }
}

/// Both Agent Registry services on one router over ONE shared engine.
fn both_planes() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_agentregistry_agentregistry::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_agentregistrycontrol_agentregistrycontrol::EmulatedService::new(
            engine,
        ),
    );
    router
}

async fn call(router: &MultiServiceRouter, method: &str, path: &str, body: Option<Value>) -> Reply {
    let payload = match &body {
        Some(value) => bytes::Bytes::from(serde_json::to_vec(value).expect("serializable body")),
        None => bytes::Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://agent-registry.{REGION}.amazonaws.com{path}"))
        .header("host", format!("agent-registry.{REGION}.amazonaws.com"))
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(payload)
        .expect("a valid request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    let content_type = header("content-type");
    let error_type = header("x-amzn-errortype");
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Reply {
        status,
        content_type,
        error_type,
        body,
    }
}

/// Percent-encode a path segment the way an SDK encodes a non-greedy `@httpLabel`.
fn encode_label(value: &str) -> String {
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

/// The last `/`-separated segment of an ARN: a registry id, or a record id.
fn id_of(arn: &str) -> &str {
    arn.rsplit('/').next().unwrap_or(arn)
}

// --- the control plane's own operations, as a client calls them -----------------------

async fn create_registry(router: &MultiServiceRouter, name: &str, auto_approve: bool) -> Reply {
    let mut body = json!({ "name": name });
    if auto_approve {
        // `ApprovalConfiguration.autoApprovalRules`: "the rules that determine which
        // registry records are automatically approved on submission"; `APPROVE_ALL` is the
        // one rule the model declares (`AUTO_APPROVAL_RULE_VALUES`).
        body["approvalConfiguration"] = json!({ "autoApprovalRules": ["APPROVE_ALL"] });
    }
    call(router, "POST", "/registries", Some(body)).await
}

async fn get_registry(router: &MultiServiceRouter, registry_id: &str) -> Reply {
    call(
        router,
        "GET",
        &format!("/registries/{}", encode_label(registry_id)),
        None,
    )
    .await
}

async fn create_record(
    router: &MultiServiceRouter,
    registry_id: &str,
    name: &str,
    description: &str,
) -> Reply {
    call(
        router,
        "POST",
        &format!("/registries/{}/records", encode_label(registry_id)),
        Some(json!({
            "name": name,
            "description": description,
            "recordType": "CUSTOM",
            "recordVersion": "1.0.0",
            "descriptors": { "custom": { "data": "{\"kind\":\"probe\"}" } },
        })),
    )
    .await
}

async fn get_record(router: &MultiServiceRouter, registry_id: &str, record_id: &str) -> Reply {
    call(
        router,
        "GET",
        &format!(
            "/registries/{}/records/{}",
            encode_label(registry_id),
            encode_label(record_id)
        ),
        None,
    )
    .await
}

async fn submit_record(router: &MultiServiceRouter, registry_id: &str, record_id: &str) -> Reply {
    call(
        router,
        "POST",
        &format!(
            "/registries/{}/records/{}/submit-for-approval",
            encode_label(registry_id),
            encode_label(record_id)
        ),
        None,
    )
    .await
}

async fn set_record_status(
    router: &MultiServiceRouter,
    registry_id: &str,
    record_id: &str,
    status: &str,
) -> Reply {
    call(
        router,
        "PATCH",
        &format!(
            "/registries/{}/records/{}/status",
            encode_label(registry_id),
            encode_label(record_id)
        ),
        Some(json!({ "status": status, "statusReason": "driven by the suite" })),
    )
    .await
}

// --- the discovery plane's three reads ------------------------------------------------

async fn list_discoverable(router: &MultiServiceRouter, registry: &str) -> Reply {
    list_discoverable_with(router, registry, json!({})).await
}

/// The same list read carrying `body`: the page members and the filters a caller may put
/// on it.
async fn list_discoverable_with(
    router: &MultiServiceRouter,
    registry: &str,
    body: Value,
) -> Reply {
    call(
        router,
        "POST",
        &format!(
            "/registries/{}/discoverable-records-list",
            encode_label(registry)
        ),
        Some(body),
    )
    .await
}

/// The search read as a request that names no `searchType` sends it, ranked by the method
/// the Region defaults to.
async fn search_discoverable(router: &MultiServiceRouter, registry: &str, query: &str) -> Reply {
    search_discoverable_by(router, registry, query, None).await
}

/// The same search read, naming the ranking method when the case decides one.
async fn search_discoverable_by(
    router: &MultiServiceRouter,
    registry: &str,
    query: &str,
    search_type: Option<&str>,
) -> Reply {
    let mut body = json!({ "searchQuery": query, "registryIds": [registry] });
    if let Some(search_type) = search_type {
        body["searchType"] = json!(search_type);
    }
    call(router, "POST", "/discoverable-records-search", Some(body)).await
}

async fn batch_get_discoverable(
    router: &MultiServiceRouter,
    registry: &str,
    record_ids: &[&str],
) -> Reply {
    call(
        router,
        "POST",
        "/discoverable-records-batch",
        Some(json!({ "entries": [{ "registryId": registry, "recordIds": record_ids }] })),
    )
    .await
}

/// Look at a registry until it reports `wanted`, or give up at the deadline. The wait is on
/// the CONDITION — a transition the clock owes — never on a fixed span.
async fn registry_reaching(router: &MultiServiceRouter, case: &str, registry_id: &str, wanted: &str) {
    let started = Instant::now();
    loop {
        let reply = get_registry(router, registry_id).await;
        if reply.str_field("status") == wanted {
            return;
        }
        assert!(
            started.elapsed() < TRANSITION_DEADLINE,
            "case {case:?}: the registry never reached {wanted}, last answer {} {:?}",
            reply.status,
            reply.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look at a record until it reports `wanted`, or give up at the deadline.
async fn record_reaching(
    router: &MultiServiceRouter,
    case: &str,
    registry_id: &str,
    record_id: &str,
    wanted: &str,
) {
    let started = Instant::now();
    loop {
        let reply = get_record(router, registry_id, record_id).await;
        if reply.str_field("status") == wanted {
            return;
        }
        assert!(
            started.elapsed() < TRANSITION_DEADLINE,
            "case {case:?}: the record never reached {wanted}, last answer {} {:?}",
            reply.status,
            reply.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A registry the control plane holds, READY, with the records of `names` created in it and
/// left in `DRAFT`. Returns the registry id and one record id per name, in order.
async fn registry_with_records(
    router: &MultiServiceRouter,
    case: &str,
    auto_approve: bool,
    names: &[&str],
) -> (String, Vec<String>) {
    let registry_name: String = case
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect();
    let created = create_registry(router, &registry_name, auto_approve).await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: CreateRegistry answers 202, got {} {:?}",
        created.status, created.body
    );
    let registry_id = id_of(created.str_field("registryArn")).to_string();
    registry_reaching(router, case, &registry_id, "READY").await;

    let mut record_ids = Vec::with_capacity(names.len());
    for name in names {
        let record = create_record(router, &registry_id, name, &format!("{name} description")).await;
        assert_eq!(
            record.status, 202,
            "case {case:?}: CreateRegistryRecord answers 202, got {} {:?}",
            record.status, record.body
        );
        let record_id = id_of(record.str_field("recordArn")).to_string();
        // Creation is asynchronous: the record is CREATING and the clock owes it DRAFT.
        record_reaching(router, case, &registry_id, &record_id, "DRAFT").await;
        record_ids.push(record_id);
    }
    (registry_id, record_ids)
}

#[tokio::test]
async fn a_record_is_discoverable_exactly_while_the_control_plane_holds_it_approved() {
    let router = both_planes();

    // (case, how far through the control plane's workflow the record is taken, the status
    // it then reports, whether a discovery read may report it). The statuses are the ones
    // reachable through the control plane's own operations; `RegistryRecordStatus`' own
    // doc is what says which of them is discoverable.
    enum Workflow {
        /// Created and not submitted.
        Draft,
        /// Submitted to a registry that auto-approves submissions.
        Approved,
        /// Submitted to a registry that does not, so it waits for a curator.
        PendingApproval,
        /// Approved, then taken out of the discovery surface by the curation workflow.
        Deprecated,
        /// Submitted, then turned down by the curation workflow.
        Rejected,
    }
    let rows: [(&str, Workflow, &str, bool); 5] = [
        ("a created record", Workflow::Draft, "DRAFT", false),
        ("an approved record", Workflow::Approved, "APPROVED", true),
        (
            "a record awaiting manual review",
            Workflow::PendingApproval,
            "PENDING_APPROVAL",
            false,
        ),
        (
            "a record deprecated after approval",
            Workflow::Deprecated,
            "DEPRECATED",
            false,
        ),
        ("a rejected record", Workflow::Rejected, "REJECTED", false),
    ];

    for (case, workflow, status, discoverable) in rows {
        let name = format!("probe-{}", status.to_lowercase().replace('_', "-"));
        let auto_approve = !matches!(workflow, Workflow::PendingApproval);
        let (registry_id, record_ids) =
            registry_with_records(&router, case, auto_approve, &[name.as_str()]).await;
        let record_id = record_ids[0].clone();
        match workflow {
            Workflow::Draft => {}
            Workflow::Approved | Workflow::PendingApproval => {
                let submitted = submit_record(&router, &registry_id, &record_id).await;
                assert_eq!(
                    submitted.status, 202,
                    "case {case:?}: SubmitRegistryRecordForApproval answers 202, got {} {:?}",
                    submitted.status, submitted.body
                );
            }
            Workflow::Deprecated | Workflow::Rejected => {
                submit_record(&router, &registry_id, &record_id).await;
                let target = if matches!(workflow, Workflow::Rejected) {
                    "REJECTED"
                } else {
                    "DEPRECATED"
                };
                let updated = set_record_status(&router, &registry_id, &record_id, target).await;
                assert_eq!(
                    (updated.status, updated.str_field("status")),
                    (202, target),
                    "case {case:?}: UpdateRegistryRecordStatus answers 202 with the status it \
                     wrote, got {} {:?}",
                    updated.status,
                    updated.body
                );
            }
        }
        record_reaching(&router, case, &registry_id, &record_id, status).await;

        let expected: Vec<String> = if discoverable {
            vec![record_id.clone()]
        } else {
            Vec::new()
        };

        let listed = list_discoverable(&router, &registry_id).await;
        assert_eq!(
            (listed.status, listed.record_ids()),
            (200, Some(expected.clone())),
            "case {case:?} ({status}): the list reports exactly the discoverable records, \
             got {} {:?}",
            listed.status,
            listed.body
        );

        let searched = search_discoverable(&router, &registry_id, &name).await;
        assert_eq!(
            (searched.status, searched.record_ids()),
            (200, Some(expected.clone())),
            "case {case:?} ({status}): the search reports exactly the discoverable records, \
             got {} {:?}",
            searched.status,
            searched.body
        );

        let fetched = batch_get_discoverable(&router, &registry_id, &[record_id.as_str()]).await;
        assert_eq!(
            (fetched.status, fetched.record_ids()),
            (200, Some(expected.clone())),
            "case {case:?} ({status}): the batch-get reports exactly the discoverable \
             records, got {} {:?}",
            fetched.status,
            fetched.body
        );
        let errors = fetched.body["errors"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: errors must be a list, got {:?}", fetched.body));
        assert_eq!(
            errors.len(),
            usize::from(!discoverable),
            "case {case:?} ({status}): a record the batch-get could not return is reported \
             once in errors, got {errors:?}"
        );
        if !discoverable {
            assert_eq!(
                (
                    errors[0]["errorCode"].as_str().unwrap_or_default(),
                    errors[0]["registryId"].as_str().unwrap_or_default(),
                    errors[0]["recordId"].as_str().unwrap_or_default(),
                ),
                (RESOURCE_NOT_FOUND_CODE, registry_id.as_str(), record_id.as_str()),
                "case {case:?} ({status}): the error echoes the entry's ids under \
                 {RESOURCE_NOT_FOUND_CODE}, got {errors:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_discovery_read_resolves_a_registry_by_id_and_by_arn() {
    let router = both_planes();
    let case = "approved-record-by-either-identifier";
    let (registry_id, record_ids) =
        registry_with_records(&router, case, true, &["payments-mcp"]).await;
    let record_id = record_ids[0].clone();
    submit_record(&router, &registry_id, &record_id).await;
    record_reaching(&router, case, &registry_id, &record_id, "APPROVED").await;

    // `RegistryIdentifier`: "You can provide either the full Amazon Web Services Resource
    // Name (ARN) or the registry ID" — both name the same registry, so both reach the same
    // record. The ARN is the one the control plane minted and reported.
    let registry_arn = get_registry(&router, &registry_id)
        .await
        .str_field("registryArn")
        .to_string();
    assert!(
        registry_arn.ends_with(&format!("registry/{registry_id}")),
        "case {case:?}: the control plane reports the registry's ARN, got {registry_arn:?}"
    );

    for identifier in [registry_id.as_str(), registry_arn.as_str()] {
        for (read, reply) in [
            ("list", list_discoverable(&router, identifier).await),
            (
                "search",
                search_discoverable(&router, identifier, "payments").await,
            ),
            (
                "batch-get",
                batch_get_discoverable(&router, identifier, &[record_id.as_str()]).await,
            ),
        ] {
            assert_eq!(
                (reply.status, reply.record_ids()),
                (200, Some(vec![record_id.clone()])),
                "case {case:?}: the {read} read resolves {identifier:?} and reports the \
                 approved record, got {} {:?}",
                reply.status,
                reply.body
            );
        }
    }

    // Both planes report the same instants for the same record, in the ONE wire form the
    // model declares for them: `createdAt` / `updatedAt` target `DateTimestamp`, which
    // carries `@timestampFormat("date-time")`, so each is an RFC 3339 STRING and not the
    // epoch-seconds number `restJson1` defaults to.
    let held = get_record(&router, &registry_id, &record_id).await;
    let fetched = batch_get_discoverable(&router, &registry_id, &[record_id.as_str()]).await;
    let summary = &fetched.body["registryRecords"][0];
    for member in ["createdAt", "updatedAt"] {
        let reported = summary[member].as_str();
        assert_eq!(
            reported,
            held.body[member].as_str(),
            "case {case:?}: the discovery read reports the instant the control plane holds \
             for {member}, got {:?} against {:?}",
            summary[member],
            held.body[member]
        );
        assert!(
            reported.is_some_and(|text| ::aws_smithy_types::DateTime::from_str(
                text,
                ::aws_smithy_types::date_time::Format::DateTime
            )
            .is_ok()),
            "case {case:?}: {member} is an RFC 3339 date-time string, got {:?}",
            summary[member]
        );
    }

    // A registry id of the modelled shape that the control plane holds no registry under
    // is the modelled 404 for every read — the other side of the same rule.
    let absent = "zzz999999999";
    for (read, reply) in [
        ("list", list_discoverable(&router, absent).await),
        ("search", search_discoverable(&router, absent, "payments").await),
        (
            "batch-get",
            batch_get_discoverable(&router, absent, &[record_id.as_str()]).await,
        ),
    ] {
        assert_eq!(
            (reply.status, reply.str_field("__type")),
            (404, "ResourceNotFoundException"),
            "case \"a registry the control plane does not hold\": the {read} read answers \
             the modelled 404, got {} {:?}",
            reply.status,
            reply.body
        );
    }
}

#[tokio::test]
async fn the_search_answer_carries_its_search_type_and_the_batch_answer_both_members() {
    let router = both_planes();
    let case = "answer-shape";
    let (registry_id, record_ids) =
        registry_with_records(&router, case, true, &["alpha-agent", "beta-agent"]).await;
    for record_id in &record_ids {
        submit_record(&router, &registry_id, record_id).await;
        record_reaching(&router, case, &registry_id, record_id, "APPROVED").await;
    }

    // `searchType` is reported on EVERY successful search, whatever the query matched, so
    // the rows differ along how many records the answer carries: both, one, none.
    let rows: [(&str, &str, usize); 3] = [
        ("a query both records match", "agent", 2),
        ("a query one record matches", "alpha", 1),
        ("a query no record matches", "nothing-matches-this", 0),
    ];
    for (row, query, matched) in rows {
        let searched = search_discoverable(&router, &registry_id, query).await;
        assert_eq!(
            searched.status, 200,
            "case {row:?}: a search over an existing registry answers 200, got {} {:?}",
            searched.status, searched.body
        );
        assert_eq!(
            searched.record_ids().map(|ids| ids.len()),
            Some(matched),
            "case {row:?}: expected {matched} matching record(s), got {:?}",
            searched.body
        );
        assert_eq!(
            searched.str_field("searchType"),
            SEARCH_TYPE,
            "case {row:?}: every successful search reports its search type, got {:?}",
            searched.body
        );
        assert!(
            searched.content_type.starts_with("application/json"),
            "case {row:?}: restJson1 frames the answer as application/json, got {:?}",
            searched.content_type
        );
    }

    // `errors` is REQUIRED on the batch answer and "is empty when all requested records
    // were returned": the rows differ along how many of the requested ids resolve.
    let present: Vec<&str> = record_ids.iter().map(String::as_str).collect();
    let absent = "zzz999999999";
    let rows: [(&str, Vec<&str>, usize, usize); 3] = [
        ("every id resolves", present.clone(), present.len(), 0),
        (
            "one id of two resolves",
            vec![present[0], absent],
            1,
            1,
        ),
        ("no id resolves", vec![absent], 0, 1),
    ];
    for (row, requested, returned, failed) in rows {
        let fetched = batch_get_discoverable(&router, &registry_id, &requested).await;
        assert_eq!(
            fetched.status, 200,
            "case {row:?}: a per-entry miss is never the whole call's failure, got {} {:?}",
            fetched.status, fetched.body
        );
        assert_eq!(
            fetched.record_ids().map(|ids| ids.len()),
            Some(returned),
            "case {row:?}: expected {returned} record(s) in registryRecords, got {:?}",
            fetched.body
        );
        assert_eq!(
            fetched.body["errors"].as_array().map(Vec::len),
            Some(failed),
            "case {row:?}: errors is present and carries one entry per id that did not \
             resolve, got {:?}",
            fetched.body
        );
    }
}

#[tokio::test]
async fn a_request_this_endpoint_binds_no_route_for_is_refused_as_validation() {
    let router = both_planes();

    // Rows span the ways a request addressed to this endpoint can name none of its routes:
    // an `@httpLabel` that collapsed out of the path, one that expanded it (an ARN whose
    // `/` separators were not encoded), a method no route carries on a path a model does
    // bind, a path depth neither model reaches, and a path space neither publishes.
    let rows: [(&str, &str, &str); 6] = [
        (
            "the registry label collapsed out of the path",
            "POST",
            "/registries/discoverable-records-list",
        ),
        (
            "an unencoded registry ARN expanded the path",
            "POST",
            "/registries/arn:aws:agent-registry:us-west-2:000000000000:registry/aaaaaaaaaaaa/discoverable-records-list",
        ),
        (
            "a method no route carries on the search path",
            "GET",
            "/discoverable-records-search",
        ),
        (
            "a method no route carries on the registries path",
            "GET",
            "/registries",
        ),
        (
            "a path depth neither model reaches",
            "POST",
            "/registries/aaaaaaaaaaaa/records/bbbbbbbbbbbb/nothing-here",
        ),
        ("a path space neither model publishes", "POST", "/nothing-here"),
    ];

    for (case, method, path) in rows {
        let reply = call(&router, method, path, Some(json!({}))).await;
        assert_eq!(
            (reply.status, reply.str_field("__type"), reply.str_field("message")),
            (400, "ValidationException", "Request invalid"),
            "case {case:?} ({method} {path}): expected the modelled 400 ValidationException \
             with its fixed text, got {} {:?}",
            reply.status,
            reply.body
        );
        assert!(
            reply.content_type.starts_with("application/json"),
            "case {case:?}: restJson1 frames every answer as application/json, got {:?}",
            reply.content_type
        );
        assert_eq!(
            reply.error_type, "ValidationException",
            "case {case:?}: restJson1 names the error shape in x-amzn-errortype, got {:?}",
            reply.error_type
        );
    }

    // And a request either model DOES bind a route for is served by that plane, never by
    // this refusal: the control plane's create and the data plane's search.
    let created = create_registry(&router, "bound-route-probe", true).await;
    assert_eq!(
        created.status, 202,
        "case \"a route the control plane binds\": it is served by the control plane, got \
         {} {:?}",
        created.status, created.body
    );
    let registry_id = id_of(created.str_field("registryArn")).to_string();
    registry_reaching(&router, "bound-route-probe", &registry_id, "READY").await;
    let searched = search_discoverable(&router, &registry_id, "anything").await;
    assert_eq!(
        (searched.status, searched.record_ids()),
        (200, Some(Vec::new())),
        "case \"a route the data plane binds\": it is served by the data plane, got {} {:?}",
        searched.status,
        searched.body
    );
}

// --- the page, the filter refusal and the batch answer, over one control-plane registry --

/// The `ValidationExceptionReason` the model defaults `ValidationException$reason` to.
const FIELD_VALIDATION_FAILED: &str = "FieldValidationFailed";

/// A registry id of the shape `RegistryIdentifier` admits (`[a-zA-Z0-9]{12,16}`) that the
/// control plane holds no registry under, so a read of it is about a registry that is not
/// there and nothing else.
const UNHELD_REGISTRY_ID: &str = "zz00noregistry";

/// A record id of the shape `RecordIdentifier` admits (`[a-zA-Z0-9]{12}`) that no registry
/// below holds. Distinct from [`UNHELD_REGISTRY_ID`], so a failed row says which identifier
/// it was exercising.
const UNHELD_RECORD_ID: &str = "zz00norecord";

/// The record type the control plane creates every record of this suite with
/// (`create_record`), and one of `RECORD_TYPE_VALUES`.
const CREATED_RECORD_TYPE: &str = "CUSTOM";

/// The descriptor entry key every record of this suite carries, and one of
/// `DESCRIPTOR_TYPE_KEYS`.
const CARRIED_DESCRIPTOR_KEY: &str = "custom";

/// `ids` sorted: a list read reports a registry's records in record-id order, which the
/// order they were created in does not determine.
fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

/// The record ids `names` stand for, in the order a read reports them.
fn sorted_ids(ids: &HashMap<&str, String>, names: &[&str]) -> Vec<String> {
    sorted(names.iter().map(|name| ids[*name].clone()).collect())
}

/// `count` values the dimension `filter_name` narrows, cycling that dimension's declared
/// set — which the sibling refusal suite already reads out of the model
/// ([`crate::registry_read_refusals::dimension_values`]).
fn filter_values(filter_name: &str, count: usize) -> Vec<&'static str> {
    crate::registry_read_refusals::dimension_values(filter_name)
        .into_iter()
        .cycle()
        .take(count)
        .collect()
}

/// `ListDiscoverableRegistryRecords` answers a PAGE of the registry the control plane
/// holds: HTTP 200 whose `registryRecords` is PRESENT at every position of that registry's
/// lifetime — empty while nothing is discoverable, never absent — carrying exactly its
/// `APPROVED` records, and walked a page at a time through the `maxResults`/`nextToken`
/// pair the operation is `@paginated` over.
#[tokio::test]
async fn a_list_read_carries_a_page_of_the_registry_the_control_plane_holds() {
    let router = both_planes();
    let case = "list-page-over-a-registry-lifetime";
    // A registry the control plane just created and nothing more: it holds no record at all.
    let (registry_id, _) = registry_with_records(&router, case, true, &[]).await;

    /// What is done to the registry before a row's list read.
    enum Step {
        /// Nothing: the registry is read exactly as the control plane left it.
        AsCreated,
        /// A record is created in it and left where creation leaves it (`DRAFT`).
        Create(&'static str),
        /// A record is submitted and reaches `APPROVED`.
        Approve(&'static str),
        /// An approved record is taken off the discovery surface by curation.
        Deprecate(&'static str),
    }

    // (case, what happens first, the records a list read reports afterwards). The rows span
    // what the rule generalises over: how many records the registry holds, how many of them
    // are discoverable (none, one, two, one again) and whether it holds any at all.
    let rows: [(&str, Step, &[&str]); 8] = [
        ("a registry holding no record at all", Step::AsCreated, &[]),
        (
            "one record, created and not submitted",
            Step::Create("alpha"),
            &[],
        ),
        ("that record approved", Step::Approve("alpha"), &["alpha"]),
        ("a second record created", Step::Create("beta"), &["alpha"]),
        (
            "the second record approved",
            Step::Approve("beta"),
            &["alpha", "beta"],
        ),
        (
            "the first record deprecated",
            Step::Deprecate("alpha"),
            &["beta"],
        ),
        ("a third record created", Step::Create("gamma"), &["beta"]),
        (
            "the third record approved",
            Step::Approve("gamma"),
            &["beta", "gamma"],
        ),
    ];

    let mut ids: HashMap<&str, String> = HashMap::new();
    for (row, step, discoverable) in rows {
        match step {
            Step::AsCreated => {}
            Step::Create(name) => {
                let created =
                    create_record(&router, &registry_id, name, &format!("{name} probe")).await;
                assert_eq!(
                    created.status, 202,
                    "case {row:?}: CreateRegistryRecord answers 202, got {} {:?}",
                    created.status, created.body
                );
                let record_id = id_of(created.str_field("recordArn")).to_string();
                record_reaching(&router, row, &registry_id, &record_id, "DRAFT").await;
                ids.insert(name, record_id);
            }
            Step::Approve(name) => {
                let record_id = ids[name].clone();
                submit_record(&router, &registry_id, &record_id).await;
                record_reaching(&router, row, &registry_id, &record_id, "APPROVED").await;
            }
            Step::Deprecate(name) => {
                let record_id = ids[name].clone();
                set_record_status(&router, &registry_id, &record_id, "DEPRECATED").await;
                record_reaching(&router, row, &registry_id, &record_id, "DEPRECATED").await;
            }
        }

        let expected = sorted_ids(&ids, discoverable);
        let listed = list_discoverable(&router, &registry_id).await;
        assert_eq!(
            (listed.status, listed.record_ids().map(sorted)),
            (200, Some(expected)),
            "case {row:?}: registryRecords is present and carries exactly the discoverable \
             records, got {} {:?}",
            listed.status,
            listed.body
        );
        assert_eq!(
            listed.body.get("nextToken"),
            None,
            "case {row:?}: a page carrying every match is not truncated, so it names no \
             nextToken, got {:?}",
            listed.body
        );
    }

    // The `@paginated` pair over the same records: `maxResults` 1 walks them one page at a
    // time, each page naming a `nextToken` while more match and none on the last, and no
    // record repeated or skipped across the walk.
    let expected = sorted_ids(&ids, &["beta", "gamma"]);
    let mut collected: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    // Bounded by the number of records that match: one page each, plus the page that ends
    // the walk.
    for page_number in 1..=expected.len() + 1 {
        let row = format!("page {page_number} of a maxResults=1 walk");
        let mut body = json!({ "maxResults": 1 });
        if let Some(resume) = &token {
            body["nextToken"] = json!(resume);
        }
        let page = list_discoverable_with(&router, &registry_id, body).await;
        assert_eq!(
            page.status, 200,
            "case {row:?}: a page of a registry the control plane holds answers 200, got {} {:?}",
            page.status, page.body
        );
        let on_page = page.record_ids().unwrap_or_else(|| {
            panic!(
                "case {row:?}: registryRecords is present on every page, got {:?}",
                page.body
            )
        });
        assert!(
            on_page.len() <= 1,
            "case {row:?}: a page holds at most the requested 1 record, got {on_page:?}"
        );
        collected.extend(on_page);
        match page.body.get("nextToken").and_then(Value::as_str) {
            Some(next) => token = Some(next.to_string()),
            None => break,
        }
    }
    let walked = sorted(collected);
    assert_eq!(
        walked, expected,
        "case \"a maxResults=1 walk\": the pages together report every discoverable record \
         exactly once, got {walked:?}"
    );
}

/// Whether a filter is well formed is a property of the REQUEST: a `filters` entry carrying
/// any number of values other than one is refused with its own 400 `ValidationException`
/// before the registry the path names is resolved — so whatever that registry holds, and
/// whether the control plane holds it at all, never turns the refusal into a 404. A filter
/// carrying one value the dimension it names has narrows the page instead.
#[tokio::test]
async fn a_malformed_filter_is_refused_before_the_registry_is_resolved() {
    let router = both_planes();
    let case = "filter-validation-precedes-registry-resolution";
    let (registry_id, record_ids) =
        registry_with_records(&router, case, true, &["alpha-agent"]).await;
    let record_id = record_ids[0].clone();
    submit_record(&router, &registry_id, &record_id).await;
    record_reaching(&router, case, &registry_id, &record_id, "APPROVED").await;

    // Both members of `RegistryRecordFilterName`, each carrying a value count
    // `DiscoverableFilterValues` (@length 1..10) admits but a filter does not — every count
    // other than one, at the modelled maximum and just above one — against a registry the
    // control plane holds a discoverable record in and one it holds nothing under. The
    // values are admissible for the dimension the filter names, so their NUMBER is the only
    // defect.
    for filter_name in REGISTRY_RECORD_FILTER_NAME_VALUES {
        for count in [2, 10] {
            let values = filter_values(filter_name, count);
            for (target, registry) in [
                ("a registry the control plane holds", registry_id.as_str()),
                (
                    "a registry the control plane does not hold",
                    UNHELD_REGISTRY_ID,
                ),
            ] {
                let row = format!("{filter_name} carrying {count} values, against {target}");
                let expected_message =
                    format!("Filter {filter_name} must specify exactly one value.");
                let reply = list_discoverable_with(
                    &router,
                    registry,
                    json!({ "filters": [{ "name": filter_name, "values": values }] }),
                )
                .await;
                assert_eq!(
                    (
                        reply.status,
                        reply.error_type.as_str(),
                        reply.str_field("__type"),
                        reply.str_field("message"),
                        reply.str_field("reason"),
                    ),
                    (
                        400,
                        "ValidationException",
                        "ValidationException",
                        expected_message.as_str(),
                        FIELD_VALIDATION_FAILED,
                    ),
                    "case {row:?}: the filter's own refusal is what is reported, got {} {:?}",
                    reply.status,
                    reply.body
                );
            }
        }
    }

    // The other direction: one value the dimension has narrows the page. The rows span both
    // dimensions and both answers — the record matches, or nothing does and the page is
    // present and empty.
    let other_record_type = RECORD_TYPE_VALUES
        .iter()
        .copied()
        .find(|value| *value != CREATED_RECORD_TYPE)
        .expect("RecordType declares more than one value");
    let other_descriptor_key = DESCRIPTOR_TYPE_KEYS
        .iter()
        .copied()
        .find(|key| *key != CARRIED_DESCRIPTOR_KEY)
        .expect("Descriptors declares more than one entry key");
    let rows: [(&str, &str, &str, bool); 4] = [
        (
            "the record's own type",
            "recordType",
            CREATED_RECORD_TYPE,
            true,
        ),
        (
            "another type the enum declares",
            "recordType",
            other_record_type,
            false,
        ),
        (
            "the descriptor entry key the record carries",
            "descriptorType",
            CARRIED_DESCRIPTOR_KEY,
            true,
        ),
        (
            "a descriptor entry key it does not carry",
            "descriptorType",
            other_descriptor_key,
            false,
        ),
    ];
    for (row, filter_name, value, matches) in rows {
        let reply = list_discoverable_with(
            &router,
            &registry_id,
            json!({ "filters": [{ "name": filter_name, "values": [value] }] }),
        )
        .await;
        let expected = if matches {
            vec![record_id.clone()]
        } else {
            Vec::new()
        };
        assert_eq!(
            (reply.status, reply.record_ids()),
            (200, Some(expected)),
            "case {row:?}: a well-formed filter narrows the page of the registry, got {} {:?}",
            reply.status,
            reply.body
        );
    }
}

/// One batch-get case: the entry it sends, and the answer that entry is owed.
struct BatchRow<'a> {
    case: &'a str,
    /// The `RegistryIdentifier` the entry names.
    registry: &'a str,
    /// The `RecordIdentifier`s the entry asks for.
    requested: Vec<&'a str>,
    /// The record ids `registryRecords` carries, in response order.
    returned: Vec<&'a str>,
    /// The requested ids `errors` reports, in the order they were asked for.
    failed: Vec<&'a str>,
}

/// `BatchGetDiscoverableRegistryRecord` answers HTTP 200 with BOTH required members for an
/// entry that only partly resolves: the records it can return in `registryRecords`, and one
/// `RESOURCE_NOT_FOUND` error per requested id it cannot, echoing the entry's `registryId`
/// and that `recordId` in the format the request supplied it in. A record the registry does
/// not expose is never the whole call's failure.
#[tokio::test]
async fn a_batch_get_answers_both_members_for_an_entry_that_only_partly_resolves() {
    let router = both_planes();
    let case = "batch-get-partial-results";
    let (registry_id, record_ids) =
        registry_with_records(&router, case, true, &["alpha-agent", "beta-agent"]).await;
    let approved = record_ids[0].clone();
    // Created and never submitted, so the control plane holds it and the discovery surface
    // does not expose it.
    let draft = record_ids[1].clone();
    submit_record(&router, &registry_id, &approved).await;
    record_reaching(&router, case, &registry_id, &approved, "APPROVED").await;

    let held = get_record(&router, &registry_id, &approved).await;
    let approved_arn = held.str_field("recordArn").to_string();
    let registry_arn = get_registry(&router, &registry_id)
        .await
        .str_field("registryArn")
        .to_string();

    // The rows span how much of one entry resolves — all of it, part of it, none of it —
    // why an id does not resolve (held but not discoverable, held by no registry), the order
    // the ids are asked in, and both forms `RecordIdentifier` and `RegistryIdentifier` admit.
    let rows: [BatchRow; 6] = [
        BatchRow {
            case: "only the approved record",
            registry: registry_id.as_str(),
            requested: vec![approved.as_str()],
            returned: vec![approved.as_str()],
            failed: vec![],
        },
        BatchRow {
            case: "the approved record named by its ARN",
            registry: registry_id.as_str(),
            requested: vec![approved_arn.as_str()],
            returned: vec![approved.as_str()],
            failed: vec![],
        },
        BatchRow {
            case: "the approved record beside one the control plane holds unapproved",
            registry: registry_id.as_str(),
            requested: vec![approved.as_str(), draft.as_str()],
            returned: vec![approved.as_str()],
            failed: vec![draft.as_str()],
        },
        BatchRow {
            case: "the same pair asked for in the other order",
            registry: registry_id.as_str(),
            requested: vec![draft.as_str(), approved.as_str()],
            returned: vec![approved.as_str()],
            failed: vec![draft.as_str()],
        },
        BatchRow {
            case: "the approved record beside an id no registry holds",
            registry: registry_id.as_str(),
            requested: vec![approved.as_str(), UNHELD_RECORD_ID],
            returned: vec![approved.as_str()],
            failed: vec![UNHELD_RECORD_ID],
        },
        BatchRow {
            case: "no requested id resolves, the entry naming the registry by ARN",
            registry: registry_arn.as_str(),
            requested: vec![draft.as_str(), UNHELD_RECORD_ID],
            returned: vec![],
            failed: vec![draft.as_str(), UNHELD_RECORD_ID],
        },
    ];

    for BatchRow {
        case: row,
        registry,
        requested,
        returned,
        failed,
    } in rows
    {
        let reply = batch_get_discoverable(&router, registry, &requested).await;
        assert_eq!(
            reply.status, 200,
            "case {row:?}: an id that does not resolve is never the whole call's failure, \
             got {} {:?}",
            reply.status, reply.body
        );
        let reported = reply.record_ids().unwrap_or_else(|| {
            panic!(
                "case {row:?}: registryRecords is present on every answer, got {:?}",
                reply.body
            )
        });
        let expected_records: Vec<String> = returned.iter().map(|id| (*id).to_string()).collect();
        assert_eq!(
            reported, expected_records,
            "case {row:?}: expected exactly {expected_records:?} in registryRecords, got \
             {reported:?}"
        );

        let errors = reply.body["errors"].as_array().unwrap_or_else(|| {
            panic!(
                "case {row:?}: errors is present on every answer, got {:?}",
                reply.body
            )
        });
        let echoed: Vec<(String, String, String)> = errors
            .iter()
            .map(|error| {
                (
                    error["errorCode"].as_str().unwrap_or_default().to_string(),
                    error["registryId"].as_str().unwrap_or_default().to_string(),
                    error["recordId"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let expected_errors: Vec<(String, String, String)> = failed
            .iter()
            .map(|id| {
                (
                    RESOURCE_NOT_FOUND_CODE.to_string(),
                    registry.to_string(),
                    (*id).to_string(),
                )
            })
            .collect();
        assert_eq!(
            echoed, expected_errors,
            "case {row:?}: one error per id that did not resolve, each echoing the entry's \
             registryId and recordId as supplied under {RESOURCE_NOT_FOUND_CODE}, got \
             {errors:?}"
        );

        // What a returned summary carries is the approved content the control plane holds
        // for that record, whichever form the request named it in.
        for summary in reply.body["registryRecords"].as_array().into_iter().flatten() {
            assert_eq!(
                (
                    summary["status"].as_str(),
                    summary["recordArn"].as_str(),
                    summary["registryArn"].as_str(),
                    summary["name"].as_str(),
                    summary["recordType"].as_str(),
                ),
                (
                    Some("APPROVED"),
                    Some(approved_arn.as_str()),
                    Some(registry_arn.as_str()),
                    held.body["name"].as_str(),
                    held.body["recordType"].as_str(),
                ),
                "case {row:?}: the summary reports the record the control plane holds, got \
                 {summary:?} against {:?}",
                held.body
            );
            let carried = summary["descriptors"][CARRIED_DESCRIPTOR_KEY]["data"].as_str();
            assert!(
                carried.is_some()
                    && carried == held.body["descriptors"][CARRIED_DESCRIPTOR_KEY]["data"].as_str(),
                "case {row:?}: the summary carries the descriptor the control plane holds, \
                 got {carried:?} against {:?}",
                held.body["descriptors"]
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// The skill package of the record revision the discovery surface serves: uploaded through
// the control plane, reported by a batch-get as the package's checksum, and reported by no
// search.
// ---------------------------------------------------------------------------------------

/// The `recordType` the packaged records below are created as, with the descriptor entry a
/// record of that type carries (`Descriptors`' own member names,
/// `smithy_query(query="shape", shape="Descriptors")`).
const PACKAGED_RECORD_TYPE: &str = "SKILL";

/// The SHA-256 checksum of `content`, "as 64 lowercase hexadecimal characters" — the form
/// `Sha256Hash` declares (`smithy_query(query="shape", shape="Sha256Hash")`). Computed here
/// from the bytes the test uploaded, so the expectation is the documented rule rather than
/// anything the emulator stored.
fn artifact_checksum(content: &[u8]) -> String {
    use sha2::Digest;

    hex::encode(sha2::Sha256::digest(content))
}

/// A skill package as a JSON request carries it: `content` is a blob, so it travels
/// base64-encoded — "In a JSON request, the content is base64-encoded. The Amazon Web
/// Services SDKs encode it for you" (`RegistryRecordArtifactUpload$content`).
fn artifact_upload(content: &[u8]) -> Value {
    json!({ "content": aws_smithy_types::base64::encode(content) })
}

/// Create a record through the control plane, uploading `content` as its skill package where
/// the row has one.
async fn create_packaged_record(
    router: &MultiServiceRouter,
    registry_id: &str,
    name: &str,
    content: Option<&[u8]>,
) -> Reply {
    let mut body = json!({
        "name": name,
        "description": format!("{name} skill"),
        "recordType": PACKAGED_RECORD_TYPE,
        "recordVersion": "1.0.0",
        "descriptors": { "agentSkillsDefinition": { "data": "{\"skills\":[]}" } },
    });
    if let Some(content) = content {
        body["artifact"] = artifact_upload(content);
    }
    call(
        router,
        "POST",
        &format!("/registries/{}/records", encode_label(registry_id)),
        Some(body),
    )
    .await
}

/// Edit a record through the control plane with `body`.
async fn patch_record(
    router: &MultiServiceRouter,
    registry_id: &str,
    record_id: &str,
    body: Value,
) -> Reply {
    call(
        router,
        "PATCH",
        &format!(
            "/registries/{}/records/{}",
            encode_label(registry_id),
            encode_label(record_id)
        ),
        Some(body),
    )
    .await
}

/// The `artifact` member a batch-get reports for `record_id`, or `Value::Null` where the
/// answer carries none.
fn reported_artifact(reply: &Reply, record_id: &str) -> Value {
    reply.body["registryRecords"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|summary| summary["recordId"].as_str() == Some(record_id))
        .map(|summary| summary["artifact"].clone())
        .unwrap_or(Value::Null)
}

/// THE RULE: `RegistryRecordSummary$artifact` is "[t]he skill package of the record's latest
/// approved revision, as the package's SHA-256 checksum and a download URL", "[a]bsent when
/// the record has no skill package" — so a batch-get reports the checksum of the package the
/// owning plane stored for the revision it serves, and nothing for a revision that carries
/// none.
///
/// The rows differ along the package's bytes — none at all, text, every byte value, a single
/// byte — because what the member reports is a checksum of whatever archive was uploaded. The
/// same answer is read back through the control plane's own `GetRegistryRecord`, so neither
/// plane is asserted against a copy of the other's state.
#[tokio::test]
async fn a_batch_get_reports_the_stored_skill_package_of_the_record_it_serves() {
    let router = both_planes();
    let case = "approved-records-with-and-without-a-package";
    let (registry_id, _) = registry_with_records(&router, case, true, &[]).await;

    // (row, the bytes uploaded with the record, or None for a record created with no package)
    let rows: [(&str, Option<Vec<u8>>); 4] = [
        ("no package at all", None),
        (
            "a short archive",
            Some(b"PK\x03\x04 a tiny skill".to_vec()),
        ),
        ("every byte value", Some((0_u8..=255).collect())),
        ("a single byte", Some(vec![7])),
    ];

    for (index, (row, content)) in rows.into_iter().enumerate() {
        let name = format!("packaged-skill-{index}");
        let created =
            create_packaged_record(&router, &registry_id, &name, content.as_deref()).await;
        assert_eq!(
            created.status, 202,
            "case {row:?}: CreateRegistryRecord answers 202, got {} {:?}",
            created.status, created.body
        );
        let record_id = id_of(created.str_field("recordArn")).to_string();
        record_reaching(&router, row, &registry_id, &record_id, "DRAFT").await;
        submit_record(&router, &registry_id, &record_id).await;
        record_reaching(&router, row, &registry_id, &record_id, "APPROVED").await;

        let expected = content.as_deref().map(artifact_checksum);

        // The control plane holds the package for the record, which is what the discovery
        // surface reports it from.
        let held = get_record(&router, &registry_id, &record_id).await;
        assert_eq!(
            held.body["artifact"]["sha256"].as_str(),
            expected.as_deref(),
            "case {row:?}: the owning plane reports the checksum of the package it stored, \
             got {:?}",
            held.body["artifact"]
        );

        let fetched = batch_get_discoverable(&router, &registry_id, &[record_id.as_str()]).await;
        assert_eq!(
            fetched.status, 200,
            "case {row:?}: the batch-get answers 200, got {} {:?}",
            fetched.status, fetched.body
        );
        let artifact = reported_artifact(&fetched, &record_id);
        assert_eq!(
            artifact["sha256"].as_str(),
            expected.as_deref(),
            "case {row:?}: expected sha256 {expected:?}, got {artifact:?}"
        );
        match expected.as_deref() {
            // "Absent when the record has no skill package": the member itself is absent,
            // not an empty structure.
            None => assert_eq!(
                artifact,
                Value::Null,
                "case {row:?}: a record with no package carries no artifact member, got \
                 {artifact:?}"
            ),
            // "Responses never include the package bytes", and this emulator serves no
            // location the archive can be fetched from, so it claims no download URL.
            Some(_) => assert_eq!(
                (
                    artifact["downloadUrl"].clone(),
                    artifact["content"].clone(),
                ),
                (Value::Null, Value::Null),
                "case {row:?}: the answer carries neither the bytes nor a download location, \
                 got {artifact:?}"
            ),
        }

        // "Only BatchGetDiscoverableRegistryRecord returns this member, not
        // SearchDiscoverableRegistryRecords": the same record in a search answer carries no
        // artifact, whatever it was packaged with.
        let searched = search_discoverable(&router, &registry_id, &name).await;
        assert_eq!(
            (searched.status, searched.record_ids()),
            (200, Some(vec![record_id.clone()])),
            "case {row:?}: the search reports the approved record, got {} {:?}",
            searched.status,
            searched.body
        );
        let searched_artifact = reported_artifact(&searched, &record_id);
        assert_eq!(
            searched_artifact,
            Value::Null,
            "case {row:?}: a search answers no artifact member, got {searched_artifact:?}"
        );
    }
}

/// THE RULE again, on the REVISION it names: the package a batch-get reports is the one the
/// revision it serves was approved with, so an edit that uploads another package publishes
/// nothing until it is approved in turn — while the control plane's own read reports the
/// record as it stands.
///
/// The rows walk one record through the edits the package patch wrapper declares (omitted,
/// a new upload, an empty wrapper that removes it — `UpdatedRegistryRecordArtifact`), each
/// read both before and after the edit is approved.
#[tokio::test]
async fn a_batch_get_reports_the_package_of_the_revision_it_serves() {
    let router = both_planes();
    let case = "packaged-record-edited-after-approval";
    let (registry_id, _) = registry_with_records(&router, case, true, &[]).await;

    let first = b"PK\x03\x04 the approved package".to_vec();
    let created = create_packaged_record(&router, &registry_id, "edited-skill", Some(&first)).await;
    assert_eq!(
        created.status, 202,
        "CreateRegistryRecord answers 202, got {} {:?}",
        created.status, created.body
    );
    let record_id = id_of(created.str_field("recordArn")).to_string();
    record_reaching(&router, case, &registry_id, &record_id, "DRAFT").await;
    submit_record(&router, &registry_id, &record_id).await;
    record_reaching(&router, case, &registry_id, &record_id, "APPROVED").await;

    let replacement = b"PK\x03\x04 the replacement package".to_vec();
    // (row, the edit's body, the package the record holds after it, the package the
    // published revision still carries while that edit waits for approval)
    let rows: Vec<(&str, Value, Option<String>, Option<String>)> = vec![
        (
            "an edit that names no package",
            json!({ "displayName": { "optionalValue": "Edited skill" } }),
            Some(artifact_checksum(&first)),
            Some(artifact_checksum(&first)),
        ),
        (
            "an edit that uploads another package",
            json!({ "artifact": { "optionalValue": artifact_upload(&replacement) } }),
            Some(artifact_checksum(&replacement)),
            Some(artifact_checksum(&first)),
        ),
        (
            "an edit that removes the package",
            json!({ "artifact": {} }),
            None,
            Some(artifact_checksum(&replacement)),
        ),
    ];

    for (row, body, after_edit, published) in rows {
        let edited = patch_record(&router, &registry_id, &record_id, body).await;
        assert_eq!(
            edited.status, 202,
            "case {row:?}: UpdateRegistryRecord answers 202, got {} {:?}",
            edited.status, edited.body
        );
        // An edit of an approved record takes it back out of the approval workflow, so it
        // settles at DRAFT; the revision the workflow published stays as it was.
        record_reaching(&router, row, &registry_id, &record_id, "DRAFT").await;

        let held = get_record(&router, &registry_id, &record_id).await;
        assert_eq!(
            held.body["artifact"]["sha256"].as_str(),
            after_edit.as_deref(),
            "case {row:?}: the owning plane reports the package the edit left on the record, \
             got {:?}",
            held.body["artifact"]
        );

        let fetched = batch_get_discoverable(&router, &registry_id, &[record_id.as_str()]).await;
        let artifact = reported_artifact(&fetched, &record_id);
        assert_eq!(
            artifact["sha256"].as_str(),
            published.as_deref(),
            "case {row:?}: the discovery surface reports the package of the revision it \
             serves ({published:?}), got {artifact:?}"
        );

        // Approving the edit publishes it, and the discovery surface moves to the package
        // that revision carries.
        submit_record(&router, &registry_id, &record_id).await;
        record_reaching(&router, row, &registry_id, &record_id, "APPROVED").await;
        let fetched = batch_get_discoverable(&router, &registry_id, &[record_id.as_str()]).await;
        let artifact = reported_artifact(&fetched, &record_id);
        assert_eq!(
            artifact["sha256"].as_str(),
            after_edit.as_deref(),
            "case {row:?}: once the edit is approved the surface reports its package \
             ({after_edit:?}), got {artifact:?}"
        );
        if after_edit.is_none() {
            assert_eq!(
                artifact,
                Value::Null,
                "case {row:?}: an approved revision with no package carries no artifact \
                 member, got {artifact:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------
// The DESCRIPTOR SET of the record revision the discovery surface serves: every entry the
// two models both declare, carried value by value from the plane that owns the record.
// ---------------------------------------------------------------------------------------

/// An MCP server descriptor payload the owning plane admits: a server definition's name,
/// description and version ("The content is validated against the MCP protocol schema",
/// `McpServerDescriptor`).
const MCP_SERVER_PAYLOAD: &str =
    r#"{"name":"discovery-probe","description":"a probe server","version":"1.2.3"}"#;

/// The URL a descriptor of the rows below is synchronized from, as
/// `DescriptorSourceFromUrl$url` admits one (`^(https|s3)://.*$`).
const DESCRIPTOR_URL: &str = "https://example.invalid/descriptors/probe.json";

/// A value of `BotCategory`, the enum `SignatureAgentCardAdditionalData$category` targets
/// (`smithy_query(query="shape", shape="BotCategory")` lists the whole set; this is one of
/// them that no other suite names).
const BOT_CATEGORY: &str = "page_preview";

/// The term every record of the rows below carries in its name, so they are told apart from
/// the records the other suites of this file seed.
const DESCRIPTOR_RECORD_PREFIX: &str = "descriptor-entry";

/// One descriptor row: the record type its record is created as, the `descriptors` the
/// owning plane is given, and the `descriptors` a discovery read owes for them.
struct DescriptorRow {
    /// What a failed assertion of this row reports.
    case: &'static str,
    /// The `recordType` the record is created with, one of `RECORD_TYPE_VALUES`.
    record_type: &'static str,
    /// The descriptor set `CreateRegistryRecord` is handed.
    stored: Value,
    /// The descriptor set a discovery read must report for it.
    published: Value,
}

impl DescriptorRow {
    /// A row whose stored descriptor set this model declares every member of, so a
    /// discovery read reports it unchanged.
    fn carried(case: &'static str, record_type: &'static str, stored: Value) -> Self {
        Self {
            case,
            record_type,
            published: stored.clone(),
            stored,
        }
    }

    /// A row whose stored set carries a member the discovery model declares none for, so
    /// the published set is the narrower one spelled out here.
    fn narrowed(
        case: &'static str,
        record_type: &'static str,
        stored: Value,
        published: Value,
    ) -> Self {
        Self {
            case,
            record_type,
            stored,
            published,
        }
    }
}

/// The descriptor rows: one per entry key `Descriptors` declares, plus rows that vary how
/// much of a single entry is filled and a row carrying every entry at once.
fn descriptor_rows() -> Vec<DescriptorRow> {
    let source = json!({ "fromUrl": { "url": DESCRIPTOR_URL } });
    vec![
        DescriptorRow::carried(
            "mcpServer, with its tool definitions and its source",
            "MCP",
            json!({ "mcpServer": {
                "data": MCP_SERVER_PAYLOAD,
                "dataSchemaVersion": "2025-09-29",
                "additionalData": {
                    "tools": { "data": "{\"tools\":[]}", "dataSchemaVersion": "2025-09-29" },
                },
                "source": source,
            }}),
        ),
        DescriptorRow::carried(
            "a2aAgentCard, with its payload and its source",
            "AGENT",
            json!({ "a2aAgentCard": {
                "data": "{\"name\":\"probe agent\"}",
                "dataSchemaVersion": "0.2.1",
                "source": source,
            }}),
        ),
        DescriptorRow::carried(
            "agentSkillsDefinition, with the skill markdown nested under it",
            "SKILL",
            json!({ "agentSkillsDefinition": {
                "data": "{\"skills\":[]}",
                "dataSchemaVersion": "1.0",
                "additionalData": {
                    "skillMd": {
                        "data": "{\"md\":\"# probe\"}",
                        "dataSchemaVersion": "1.0",
                        "source": source,
                    },
                },
            }}),
        ),
        DescriptorRow::carried(
            "custom, which carries its payload alone",
            "CUSTOM",
            json!({ "custom": { "data": "{\"kind\":\"probe\"}" } }),
        ),
        DescriptorRow::carried(
            "http, which is source-only",
            "CUSTOM",
            json!({ "http": { "source": source } }),
        ),
        DescriptorRow::carried(
            "agui, which is source-only",
            "CUSTOM",
            json!({ "agui": { "source": source } }),
        ),
        DescriptorRow::carried(
            "signatureAgentCard, with its bot category and its source",
            "WEB_BOT",
            json!({ "signatureAgentCard": {
                "data": "{\"jwks\":{\"keys\":[]}}",
                "dataSchemaVersion": "1.0",
                "source": source,
                "additionalData": { "category": BOT_CATEGORY },
            }}),
        ),
        DescriptorRow::carried(
            "signatureAgentCard carrying its payload alone",
            "WEB_BOT",
            json!({ "signatureAgentCard": { "data": "{\"jwks\":{\"keys\":[]}}" } }),
        ),
        // The credential providers name the credentials used to FETCH the descriptor, and
        // `DescriptorSourceFromUrl` of the discovery model declares no member for them, so a
        // discovery read reports the URL alone.
        DescriptorRow::narrowed(
            "signatureAgentCard whose source names a credential provider",
            "WEB_BOT",
            json!({ "signatureAgentCard": {
                "data": "{\"jwks\":{\"keys\":[]}}",
                "source": { "fromUrl": {
                    "url": DESCRIPTOR_URL,
                    "credentialProviderConfigurations": [{
                        "credentialProviderType": "IAM",
                        "credentialProvider": { "iamCredentialProvider": {
                            "service": "agent-registry",
                            "region": REGION,
                        }},
                    }],
                }},
            }}),
            json!({ "signatureAgentCard": {
                "data": "{\"jwks\":{\"keys\":[]}}",
                "source": { "fromUrl": { "url": DESCRIPTOR_URL } },
            }}),
        ),
        DescriptorRow::carried(
            "every descriptor entry at once",
            "CUSTOM",
            json!({
                "mcpServer": { "data": MCP_SERVER_PAYLOAD },
                "a2aAgentCard": { "data": "{\"name\":\"probe agent\"}" },
                "agentSkillsDefinition": { "data": "{\"skills\":[]}" },
                "custom": { "data": "{\"kind\":\"probe\"}" },
                "http": { "source": source },
                "agui": { "source": source },
                "signatureAgentCard": { "data": "{\"jwks\":{\"keys\":[]}}" },
            }),
        ),
    ]
}

/// The descriptor entry keys a record created with `stored` is owed, in the order
/// `Descriptors` declares its members (`DESCRIPTOR_TYPE_KEYS`): a projection carries every
/// entry the owning plane holds, so the keys are the ones the create request named.
fn expected_descriptor_types(stored: &Value) -> Vec<&'static str> {
    DESCRIPTOR_TYPE_KEYS
        .iter()
        .filter(|key| stored.get(*key).is_some())
        .copied()
        .collect()
}

/// The summary `reply` carries for `record_id`, or `Value::Null` where it carries none.
fn summary_of(reply: &Reply, record_id: &str) -> Value {
    reply.body["registryRecords"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|summary| summary["recordId"].as_str() == Some(record_id))
        .cloned()
        .unwrap_or(Value::Null)
}

/// THE RULE: a discovery read reports the descriptor content the plane that OWNS registry
/// records holds for the revision it serves — every descriptor entry, and every value of
/// one, that both models declare — so nothing the owning store holds is dropped on the read
/// path; the entry keys a list summary carries and the values a `descriptorType` filter
/// matches are exactly those entries
/// (`DiscoverableRegistryRecordSummary$descriptorTypes`: "The descriptor types that are
/// present on this registry record. Each value corresponds to a descriptor entry key on the
/// approved record"). The only thing a projection drops is a member the discovery model
/// declares none for, which no read of it could report.
///
/// The rows span what that rule generalises over: every entry key of `Descriptors`
/// (`DESCRIPTOR_TYPE_KEYS`, the member names of `smithy_query(query="shape",
/// shape="Descriptors")`), how much of one entry is filled (a whole descriptor with its
/// nested data and source, one carrying its payload alone), an entry whose source carries
/// the credential providers this model declares no member for, and one record carrying every
/// entry at once. Each row is driven in through the control plane and read back through all
/// three discovery reads, so neither plane is asserted against a copy of the other's state.
#[tokio::test]
async fn a_discovery_read_reports_every_descriptor_entry_the_owning_plane_holds() {
    let router = both_planes();
    let case = "descriptor-entry-projection";
    let (registry_id, _) = registry_with_records(&router, case, true, &[]).await;
    let rows = descriptor_rows();

    // Every record is created before any of them is waited on: the transition a creation
    // owes is due on the clock, so the records settle alongside one another.
    let mut record_ids: Vec<String> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let created = call(
            &router,
            "POST",
            &format!("/registries/{}/records", encode_label(&registry_id)),
            Some(json!({
                "name": format!("{DESCRIPTOR_RECORD_PREFIX}-{index}"),
                "description": format!("the {} row", row.case),
                "recordType": row.record_type,
                "recordVersion": "1.0.0",
                "descriptors": row.stored,
            })),
        )
        .await;
        assert_eq!(
            created.status,
            202,
            "case {:?}: CreateRegistryRecord answers 202, got {} {:?}",
            row.case,
            created.status,
            created.body
        );
        record_ids.push(id_of(created.str_field("recordArn")).to_string());
    }
    for (row, record_id) in rows.iter().zip(&record_ids) {
        record_reaching(&router, row.case, &registry_id, record_id, "DRAFT").await;
        let submitted = submit_record(&router, &registry_id, record_id).await;
        assert_eq!(
            submitted.status,
            202,
            "case {:?}: SubmitRegistryRecordForApproval answers 202, got {} {:?}",
            row.case,
            submitted.status,
            submitted.body
        );
        record_reaching(&router, row.case, &registry_id, record_id, "APPROVED").await;
    }

    let identifiers: Vec<&str> = record_ids.iter().map(String::as_str).collect();
    let listed = list_discoverable(&router, &registry_id).await;
    assert_eq!(
        listed.status, 200,
        "the list read answers 200, got {} {:?}",
        listed.status, listed.body
    );
    let fetched = batch_get_discoverable(&router, &registry_id, &identifiers).await;
    assert_eq!(
        fetched.status, 200,
        "the batch-get answers 200, got {} {:?}",
        fetched.status, fetched.body
    );
    // A query with no terms ranks every discoverable record of the registry.
    let searched = search_discoverable(&router, &registry_id, "").await;
    assert_eq!(
        searched.status, 200,
        "the search answers 200, got {} {:?}",
        searched.status, searched.body
    );

    for (row, record_id) in rows.iter().zip(&record_ids) {
        let case = row.case;

        // The owning plane holds the descriptor set the record was created with, which is
        // what a discovery read reports it from.
        let held = get_record(&router, &registry_id, record_id).await;
        assert_eq!(
            held.body["descriptors"], row.stored,
            "case {case:?}: the owning plane holds the descriptors the record was created \
             with ({}), got {}",
            row.stored, held.body["descriptors"]
        );

        // The list answer carries the entry keys of that set, and no descriptor content:
        // "This summary does not include descriptors".
        let summary = summary_of(&listed, record_id);
        let expected_types = expected_descriptor_types(&row.stored);
        assert_eq!(
            summary["descriptorTypes"],
            json!(expected_types),
            "case {case:?}: expected descriptorTypes {expected_types:?}, got {}",
            summary["descriptorTypes"]
        );
        assert!(
            summary.get("descriptors").is_none(),
            "case {case:?}: a list summary carries no descriptors member, got {summary}"
        );

        for (read, answer) in [("batch-get", &fetched), ("search", &searched)] {
            let summary = summary_of(answer, record_id);
            assert_eq!(
                summary["descriptors"], row.published,
                "case {case:?}: the {read} reports the descriptor set the owning plane holds \
                 ({}), got {}",
                row.published, summary["descriptors"]
            );
        }
    }

    // A `descriptorType` filter narrows the page to the records carrying that entry key —
    // for every value the filter admits, since the keys a record's set is read out of and
    // the values the filter names are one and the same list.
    for key in DESCRIPTOR_TYPE_KEYS {
        let expected = sorted(
            rows.iter()
                .zip(&record_ids)
                .filter(|(row, _)| row.stored.get(key).is_some())
                .map(|(_, record_id)| record_id.clone())
                .collect(),
        );
        assert!(
            !expected.is_empty(),
            "case {key:?}: the rows must carry this entry key for the filter to be exercised"
        );
        let filtered = list_discoverable_with(
            &router,
            &registry_id,
            json!({ "filters": [{ "name": "descriptorType", "values": [key] }] }),
        )
        .await;
        assert_eq!(
            (filtered.status, filtered.record_ids().map(sorted)),
            (200, Some(expected.clone())),
            "case {key:?}: a descriptorType filter serves the records carrying that entry \
             ({expected:?}), got {} {:?}",
            filtered.status,
            filtered.body
        );
    }
}

// ---------------------------------------------------------------------------------------
// The ONE descriptor source URL this surface does not publish.
// ---------------------------------------------------------------------------------------

/// The `<scheme>://` prefix of a descriptor source URL the discovery surface withholds,
/// built from the scheme the crate names
/// (`state::owner::WITHHELD_SOURCE_URL_SCHEME`), so the rows below and the projection
/// cannot disagree about which scheme that is. `DescriptorSourceUrl`'s own `@pattern`
/// (`^(https|s3)://.*$`) admits it, the shape's doc states "The registry accepts `s3://`
/// URLs only for agent skill sources, and its discovery operations never return them", and
/// `DescriptorSourceFromUrl$url` repeats it ("The data plane doesn't return Amazon S3
/// (`s3://`) source URLs").
fn withheld_prefix() -> String {
    format!("{WITHHELD_SOURCE_URL_SCHEME}://")
}

/// A descriptor source URL in the withheld scheme, carrying `term` as a path segment, as
/// the owning plane accepts one.
fn withheld_url(term: &str) -> String {
    format!(
        "{}discovery-probe-bucket/{term}/descriptor.json",
        withheld_prefix()
    )
}

/// A descriptor source URL in the scheme this surface publishes, carrying `term` as a path
/// segment, on a host no request ever leaves this process for.
fn published_url(term: &str) -> String {
    format!("https://example.invalid/{term}/descriptor.json")
}

/// A published-scheme URL that SPELLS the withheld scheme inside its own path: the rule is
/// about the scheme a URL is in, so this one is published like any other.
fn url_naming_the_withheld_scheme(term: &str) -> String {
    format!(
        "https://example.invalid/mirror/{}{term}/descriptor.json",
        withheld_prefix()
    )
}

/// The term every record of the rows below carries in its name.
const SOURCE_RECORD_PREFIX: &str = "source-scheme";

/// The ranking methods whose result set the query's terms decide, so a term carried by a
/// descriptor source URL is looked for under each of them (the `HYBRID` default of a
/// request naming no `searchType` among them).
const TERM_RANKED_SEARCH_TYPES: [Option<&str>; 2] = [None, Some("KEYWORD")];

/// One row: a record whose descriptors carry source URLs, what the owning plane is handed,
/// what a discovery read owes for it, and the terms those URLs put in the record's text.
struct SourceRow {
    /// What a failed assertion of this row reports.
    case: &'static str,
    /// The `recordType` the record is created with, one of `RECORD_TYPE_VALUES`.
    record_type: &'static str,
    /// The descriptor set `CreateRegistryRecord` is handed.
    stored: Value,
    /// The descriptor set a discovery read must report for it.
    published: Value,
    /// Per term carried by exactly one source URL of this record: whether a search for it
    /// matches the record, which it does only while that URL is part of the published text.
    terms: Vec<(&'static str, bool)>,
}

/// The rows: every descriptor entry key that declares a source, each with a URL in the
/// withheld scheme or in the published one, an entry whose source carries both the withheld
/// URL and the credential providers this model declares no member for, a published URL that
/// spells the withheld scheme inside its path, and one record carrying one URL of each kind.
fn source_scheme_rows() -> Vec<SourceRow> {
    vec![
        SourceRow {
            case: "an agentSkillsDefinition skillMd synchronized from the withheld scheme — \
                   the source the owning plane documents accepting one for",
            record_type: "SKILL",
            stored: json!({ "agentSkillsDefinition": {
                "data": "{\"skills\":[]}",
                "dataSchemaVersion": "1.0",
                "additionalData": { "skillMd": {
                    "data": "{\"md\":\"# probe\"}",
                    "dataSchemaVersion": "1.0",
                    "source": { "fromUrl": { "url": withheld_url("sturgeon") } },
                }},
            }}),
            published: json!({ "agentSkillsDefinition": {
                "data": "{\"skills\":[]}",
                "dataSchemaVersion": "1.0",
                "additionalData": { "skillMd": {
                    "data": "{\"md\":\"# probe\"}",
                    "dataSchemaVersion": "1.0",
                }},
            }}),
            terms: vec![("sturgeon", false)],
        },
        SourceRow {
            case: "an agentSkillsDefinition skillMd synchronized over the published scheme",
            record_type: "SKILL",
            stored: json!({ "agentSkillsDefinition": {
                "data": "{\"skills\":[]}",
                "additionalData": { "skillMd": {
                    "data": "{\"md\":\"# probe\"}",
                    "source": { "fromUrl": { "url": published_url("manatee") } },
                }},
            }}),
            published: json!({ "agentSkillsDefinition": {
                "data": "{\"skills\":[]}",
                "additionalData": { "skillMd": {
                    "data": "{\"md\":\"# probe\"}",
                    "source": { "fromUrl": { "url": published_url("manatee") } },
                }},
            }}),
            terms: vec![("manatee", true)],
        },
        SourceRow {
            case: "an mcpServer whose source is in the withheld scheme",
            record_type: "MCP",
            stored: json!({ "mcpServer": {
                "data": MCP_SERVER_PAYLOAD,
                "dataSchemaVersion": "2025-09-29",
                "additionalData": {
                    "tools": { "data": "{\"tools\":[]}", "dataSchemaVersion": "2025-09-29" },
                },
                "source": { "fromUrl": { "url": withheld_url("quokka") } },
            }}),
            published: json!({ "mcpServer": {
                "data": MCP_SERVER_PAYLOAD,
                "dataSchemaVersion": "2025-09-29",
                "additionalData": {
                    "tools": { "data": "{\"tools\":[]}", "dataSchemaVersion": "2025-09-29" },
                },
            }}),
            terms: vec![("quokka", false)],
        },
        SourceRow {
            case: "an a2aAgentCard whose source is in the withheld scheme",
            record_type: "AGENT",
            stored: json!({ "a2aAgentCard": {
                "data": "{\"name\":\"probe agent\"}",
                "source": { "fromUrl": { "url": withheld_url("ibex") } },
            }}),
            published: json!({ "a2aAgentCard": { "data": "{\"name\":\"probe agent\"}" } }),
            terms: vec![("ibex", false)],
        },
        SourceRow {
            case: "http, which is source-only, in the withheld scheme",
            record_type: "CUSTOM",
            stored: json!({ "http": {
                "source": { "fromUrl": { "url": withheld_url("pangolin") } },
            }}),
            // The entry is still present — the store holds it — and carries no location at
            // all, since `fromUrl` is the only member `DescriptorSource` declares.
            published: json!({ "http": {} }),
            terms: vec![("pangolin", false)],
        },
        SourceRow {
            case: "agui, which is source-only, in the published scheme",
            record_type: "CUSTOM",
            stored: json!({ "agui": {
                "source": { "fromUrl": { "url": published_url("ocelot") } },
            }}),
            published: json!({ "agui": {
                "source": { "fromUrl": { "url": published_url("ocelot") } },
            }}),
            terms: vec![("ocelot", true)],
        },
        SourceRow {
            case: "a signatureAgentCard whose source is in the withheld scheme AND names a \
                   credential provider",
            record_type: "WEB_BOT",
            stored: json!({ "signatureAgentCard": {
                "data": "{\"jwks\":{\"keys\":[]}}",
                "source": { "fromUrl": {
                    "url": withheld_url("lynx"),
                    "credentialProviderConfigurations": [{
                        "credentialProviderType": "IAM",
                        "credentialProvider": { "iamCredentialProvider": {
                            "service": "agent-registry",
                            "region": REGION,
                        }},
                    }],
                }},
                "additionalData": { "category": BOT_CATEGORY },
            }}),
            published: json!({ "signatureAgentCard": {
                "data": "{\"jwks\":{\"keys\":[]}}",
                "additionalData": { "category": BOT_CATEGORY },
            }}),
            terms: vec![("lynx", false)],
        },
        SourceRow {
            case: "a signatureAgentCard whose published-scheme source URL spells the \
                   withheld scheme inside its path",
            record_type: "WEB_BOT",
            stored: json!({ "signatureAgentCard": {
                "data": "{\"jwks\":{\"keys\":[]}}",
                "source": { "fromUrl": {
                    "url": url_naming_the_withheld_scheme("tapir"),
                }},
            }}),
            published: json!({ "signatureAgentCard": {
                "data": "{\"jwks\":{\"keys\":[]}}",
                "source": { "fromUrl": {
                    "url": url_naming_the_withheld_scheme("tapir"),
                }},
            }}),
            terms: vec![("tapir", true)],
        },
        SourceRow {
            case: "one record carrying a source in each scheme",
            record_type: "CUSTOM",
            stored: json!({
                "http": { "source": { "fromUrl": { "url": published_url("badger") } } },
                "agui": { "source": { "fromUrl": { "url": withheld_url("civet") } } },
            }),
            published: json!({
                "http": { "source": { "fromUrl": { "url": published_url("badger") } } },
                "agui": {},
            }),
            terms: vec![("badger", true), ("civet", false)],
        },
        SourceRow {
            // `fromUrl` is the only member `DescriptorSource` declares, and it is
            // "populated when descriptor content is synchronized from a URL", so a stored
            // source naming no URL has no location for this surface to report — the same
            // answer a source whose URL is withheld gets.
            case: "a stored source that names no URL at all",
            record_type: "CUSTOM",
            stored: json!({ "http": { "source": {} } }),
            published: json!({ "http": {} }),
            terms: Vec::new(),
        },
    ]
}

/// Every `source.fromUrl.url` anywhere inside a descriptor set, however deeply the entry
/// carrying it nests the source.
fn source_urls(descriptors: &Value) -> Vec<String> {
    let mut found = Vec::new();
    collect_source_urls(descriptors, &mut found);
    found
}

fn collect_source_urls(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(members) => {
            if let Some(url) = members
                .get("fromUrl")
                .and_then(|from_url| from_url.get("url"))
                .and_then(Value::as_str)
            {
                found.push(url.to_string());
            }
            for member in members.values() {
                collect_source_urls(member, found);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_source_urls(item, found);
            }
        }
        _ => {}
    }
}

/// THE RULE: a discovery read publishes a descriptor source only as a location in a scheme
/// this surface returns — `DescriptorSourceUrl` admits two (`@pattern` `^(https|s3)://.*$`)
/// and states that "its discovery operations never return" the `s3://` one, which
/// `DescriptorSourceFromUrl$url` repeats ("The data plane doesn't return Amazon S3
/// (`s3://`) source URLs") — so a stored source URL in that scheme reaches neither the
/// `descriptors` of a discovery answer nor the record text a search ranks a query against,
/// whichever descriptor entry holds it, while every other member of that entry, and the
/// entry's own key, are reported as the owning plane holds them.
///
/// The rows span what that rule generalises over: each descriptor entry key that declares a
/// source (including the one nested under an agent skills definition), a URL in either
/// scheme on the same entry, an entry whose only content is the withheld source, a source
/// withheld beside the credential providers this model declares no member for, a published
/// URL that spells the withheld scheme inside its own path, and one record carrying a URL
/// of each kind — each driven in through the control plane and read back through all three
/// discovery reads, so neither plane is asserted against a copy of the other's state.
#[tokio::test]
async fn a_discovery_read_withholds_a_descriptor_source_url_in_the_scheme_the_model_withholds() {
    let router = both_planes();
    let case = "descriptor-source-scheme";
    let (registry_id, _) = registry_with_records(&router, case, true, &[]).await;
    let rows = source_scheme_rows();

    // Every record is created, then submitted, before any of them is waited on past its own
    // step: the transitions are due on the clock, so the records settle alongside one
    // another rather than one span after another.
    let mut record_ids: Vec<String> = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let created = call(
            &router,
            "POST",
            &format!("/registries/{}/records", encode_label(&registry_id)),
            Some(json!({
                "name": format!("{SOURCE_RECORD_PREFIX}-{index}"),
                "description": format!("row {index} of the source-scheme table"),
                "recordType": row.record_type,
                "recordVersion": "1.0.0",
                "descriptors": row.stored,
            })),
        )
        .await;
        assert_eq!(
            created.status,
            202,
            "case {:?}: CreateRegistryRecord answers 202, got {} {:?}",
            row.case,
            created.status,
            created.body
        );
        record_ids.push(id_of(created.str_field("recordArn")).to_string());
    }
    for (row, record_id) in rows.iter().zip(&record_ids) {
        record_reaching(&router, row.case, &registry_id, record_id, "DRAFT").await;
    }
    for (row, record_id) in rows.iter().zip(&record_ids) {
        let submitted = submit_record(&router, &registry_id, record_id).await;
        assert_eq!(
            submitted.status,
            202,
            "case {:?}: SubmitRegistryRecordForApproval answers 202, got {} {:?}",
            row.case,
            submitted.status,
            submitted.body
        );
    }
    for (row, record_id) in rows.iter().zip(&record_ids) {
        record_reaching(&router, row.case, &registry_id, record_id, "APPROVED").await;
    }

    let identifiers: Vec<&str> = record_ids.iter().map(String::as_str).collect();
    let listed = list_discoverable(&router, &registry_id).await;
    assert_eq!(
        listed.status, 200,
        "the list read answers 200, got {} {:?}",
        listed.status, listed.body
    );
    let fetched = batch_get_discoverable(&router, &registry_id, &identifiers).await;
    assert_eq!(
        fetched.status, 200,
        "the batch-get answers 200, got {} {:?}",
        fetched.status, fetched.body
    );
    // A query with no terms ranks every discoverable record of the registry.
    let searched = search_discoverable(&router, &registry_id, "").await;
    assert_eq!(
        searched.status, 200,
        "the search answers 200, got {} {:?}",
        searched.status, searched.body
    );

    for (row, record_id) in rows.iter().zip(&record_ids) {
        let case = row.case;

        // The owning plane holds every source URL the record was created with: what this
        // rule governs is what a DISCOVERY read publishes, not what the registry stores.
        let held = get_record(&router, &registry_id, record_id).await;
        assert_eq!(
            held.body["descriptors"], row.stored,
            "case {case:?}: the owning plane holds the descriptors the record was created \
             with ({}), got {}",
            row.stored, held.body["descriptors"]
        );

        // The entry keys are the stored set's, whatever a read withholds from inside an
        // entry: withholding a source URL does not remove the descriptor entry.
        let summary = summary_of(&listed, record_id);
        let expected_types = expected_descriptor_types(&row.stored);
        assert_eq!(
            summary["descriptorTypes"],
            json!(expected_types),
            "case {case:?}: expected descriptorTypes {expected_types:?}, got {}",
            summary["descriptorTypes"]
        );

        for (read, answer) in [("batch-get", &fetched), ("search", &searched)] {
            let summary = summary_of(answer, record_id);
            assert_eq!(
                summary["descriptors"], row.published,
                "case {case:?}: the {read} reports the descriptor set this surface publishes \
                 ({}), got {}",
                row.published, summary["descriptors"]
            );
            for url in source_urls(&summary["descriptors"]) {
                assert!(
                    !url.starts_with(&withheld_prefix()),
                    "case {case:?}: the {read} publishes no descriptor source URL in the \
                     withheld scheme, got {url:?}"
                );
            }
        }
    }

    // The URL is part of the record text a search ranks a query against only while it is
    // published, so a term carried by a withheld URL alone matches no record.
    for (row, record_id) in rows.iter().zip(&record_ids) {
        for (term, matches) in &row.terms {
            let expected: Vec<String> = if *matches {
                vec![record_id.clone()]
            } else {
                Vec::new()
            };
            for search_type in TERM_RANKED_SEARCH_TYPES {
                let case = format!(
                    "{}: searchType={search_type:?} over the term {term:?}",
                    row.case
                );
                let answer =
                    search_discoverable_by(&router, &registry_id, term, search_type).await;
                assert_eq!(
                    (answer.status, answer.record_ids()),
                    (200, Some(expected.clone())),
                    "case {case:?}: expected the records {expected:?}, got {} {:?}",
                    answer.status,
                    answer.body
                );
            }
        }
    }
}

/// What decides whether a stored source URL is published is its SCHEME, read as a URL
/// scheme is — the part before `://`, without regard to case (RFC 3986 reads a scheme
/// case-insensitively) — and never the rest of the URL.
///
/// The rows span the forms that reach the decision: both schemes
/// `DescriptorSourceUrl`'s `@pattern` (`^(https|s3)://.*$`) admits, the withheld one in
/// every casing, a published URL whose own path spells the withheld scheme, a scheme that
/// only begins like the withheld one, and a value carrying no scheme separator at all. The
/// mixed-case rows are here because the decision is about the scheme rather than the exact
/// bytes the pattern admits; the rows the owning plane does accept are driven end to end by
/// the table above.
#[test]
fn only_the_url_scheme_decides_whether_a_descriptor_source_url_is_published() {
    // (the stored URL, whether a discovery read may publish it)
    let rows: [(String, bool); 9] = [
        (published_url("published"), true),
        (withheld_url("withheld"), false),
        (url_naming_the_withheld_scheme("mirrored"), true),
        ("https://example.invalid/".to_string(), true),
        (format!("{WITHHELD_SOURCE_URL_SCHEME}://bucket"), false),
        ("S3://discovery-probe-bucket/key".to_string(), false),
        ("s3://discovery-probe-bucket/key".to_string(), false),
        // A scheme that merely begins with the withheld one is another scheme.
        ("s3x://example.invalid/key".to_string(), true),
        // No scheme separator at all: nothing names the withheld scheme.
        ("s3:/example.invalid/key".to_string(), true),
    ];
    for (url, publishable) in rows {
        assert_eq!(
            is_publishable_url(&url),
            publishable,
            "case {url:?}: expected publishable={publishable}, got {}",
            is_publishable_url(&url)
        );
    }
}

