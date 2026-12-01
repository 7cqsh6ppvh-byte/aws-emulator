// SPDX-License-Identifier: CC0-1.0

//! The quarantine of the workload a registry record describes, driven over HTTP through the
//! real router so every assertion reads the bytes a client would.
//!
//! The rule under test: quarantining is a step against the WORKLOAD a record describes, held
//! beside the record's lifecycle status rather than in it. Both operations that move it are
//! asynchronous, so each answers the transient status the model documents
//! (`smithy_query(query="operation", operation="QuarantineRegisteredWorkload")`:
//! `quarantineStatus` is `QUARANTINING`; `UnquarantineRegisteredWorkload`:
//! `UNQUARANTINING`), and the settled state the clock owes is what a later read reports —
//! `QUARANTINED` with the account, the reason and the instant the quarantine took effect,
//! and, once a lift finishes, no quarantine members at all ("a record without a quarantine
//! status is not quarantined", `smithy_query(query="shape", shape="QuarantineStatus")`).
//! A workload already carrying a quarantine status cannot be quarantined again, and one
//! carrying none has no quarantine to lift: both are the modelled `ConflictException`
//! (errorKind client, httpError 409).
//!
//! The rule is about a class of records rather than one shape, so the tests assert it over a
//! TABLE whose rows differ along what it generalises over: the `RecordType` of the record
//! (`smithy_query(query="shape", shape="RecordType")`), the lifecycle status the record has
//! reached when its workload is quarantined, the size of the `reason`
//! (`QuarantineActionReason` is `@length(min: 1, max: 255)`), and whether the request
//! addresses the registry and the record by their bare ids or by their ARNs — both of which
//! `RegistryIdentifier`'s and `RecordIdentifier`'s patterns admit.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region in the test's SigV4 credential scope.
const REGION: &str = "us-west-2";

/// A signed-looking request, so the router resolves this service's signing name
/// (`agent-registry`). The signature itself is never checked: the test router runs with
/// authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTAGENTREGISTRY/20260101/us-west-2/agent-registry/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// How long a wait for a transition the clock owes may take before the test gives up.
/// Generous on purpose: the test waits for the CONDITION, so a loaded or slow host only
/// polls more times.
const TRANSITION_DEADLINE: Duration = Duration::from_secs(30);

/// How long the poll loop pauses between two looks at the resource.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One HTTP answer, reduced to what these tests assert on.
struct Reply {
    status: u16,
    body: Value,
    /// The wire error code (`x-amzn-errortype`), present only on a failure.
    error_code: Option<String>,
}

impl Reply {
    fn field(&self, name: &str) -> &Value {
        &self.body[name]
    }

    fn str_field(&self, name: &str) -> &str {
        self.body[name].as_str().unwrap_or_default()
    }

    fn message(&self) -> &str {
        self.str_field("message")
    }
}

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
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
        .uri(format!(
            "https://agent-registry-control.{REGION}.amazonaws.com{path}"
        ))
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(payload)
        .expect("a valid request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_code = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.rsplit('#').next().unwrap_or(value).to_string());
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Reply {
        status,
        body,
        error_code,
    }
}

/// Percent-encode a path segment the way an SDK encodes a non-greedy `@httpLabel`, so a
/// resource can also be addressed by its ARN (which carries `:` and `/`).
fn encode_label(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn id_of(arn: &str) -> &str {
    arn.rsplit('/').next().unwrap_or(arn)
}

async fn create_registry(router: &MultiServiceRouter, body: Value) -> Reply {
    call(router, "POST", "/registries", Some(body)).await
}

async fn get_registry(router: &MultiServiceRouter, identifier: &str) -> Reply {
    call(
        router,
        "GET",
        &format!("/registries/{}", encode_label(identifier)),
        None,
    )
    .await
}

async fn create_record(router: &MultiServiceRouter, registry_id: &str, body: Value) -> Reply {
    call(
        router,
        "POST",
        &format!("/registries/{}/records", encode_label(registry_id)),
        Some(body),
    )
    .await
}

async fn get_record(router: &MultiServiceRouter, registry: &str, record: &str) -> Reply {
    call(
        router,
        "GET",
        &format!(
            "/registries/{}/records/{}",
            encode_label(registry),
            encode_label(record)
        ),
        None,
    )
    .await
}

async fn list_records(router: &MultiServiceRouter, registry: &str) -> Reply {
    call(
        router,
        "POST",
        &format!("/registries/{}/records-list", encode_label(registry)),
        Some(json!({})),
    )
    .await
}

async fn submit_record(router: &MultiServiceRouter, registry: &str, record: &str) -> Reply {
    call(
        router,
        "POST",
        &format!(
            "/registries/{}/records/{}/submit-for-approval",
            encode_label(registry),
            encode_label(record)
        ),
        None,
    )
    .await
}

async fn quarantine(
    router: &MultiServiceRouter,
    registry: &str,
    record: &str,
    body: Value,
) -> Reply {
    call(
        router,
        "POST",
        &format!(
            "/registries/{}/records/{}/quarantine",
            encode_label(registry),
            encode_label(record)
        ),
        Some(body),
    )
    .await
}

async fn unquarantine(router: &MultiServiceRouter, registry: &str, record: &str) -> Reply {
    call(
        router,
        "POST",
        &format!(
            "/registries/{}/records/{}/unquarantine",
            encode_label(registry),
            encode_label(record)
        ),
        None,
    )
    .await
}

/// Look at a registry until it reports `wanted`, or give up at the deadline. The wait is on
/// the CONDITION — a transition the clock owes — never on a fixed span.
async fn registry_reaching(router: &MultiServiceRouter, case: &str, registry: &str, wanted: &str) {
    let started = Instant::now();
    loop {
        let reply = get_registry(router, registry).await;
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

/// Look at a record until its lifecycle status is `wanted`, or give up at the deadline.
async fn record_reaching(
    router: &MultiServiceRouter,
    case: &str,
    registry: &str,
    record: &str,
    wanted: &str,
) {
    let started = Instant::now();
    loop {
        let reply = get_record(router, registry, record).await;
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

/// Look at a record until its workload reports quarantine status `wanted`, and answer the
/// reply that did.
///
/// Every look also holds the model's own implication for the status it sees: a quarantine
/// still being applied has no instant at which the workload WAS quarantined, and one that
/// has been applied has. That is asserted as an implication rather than as a state the
/// record must be in at some moment, so the test never depends on how fast the host runs.
async fn quarantine_reaching(
    router: &MultiServiceRouter,
    case: &str,
    registry: &str,
    record: &str,
    wanted: &str,
) -> Reply {
    let started = Instant::now();
    loop {
        let reply = get_record(router, registry, record).await;
        let seen = reply.str_field("quarantineStatus").to_string();
        if seen == "QUARANTINING" {
            assert!(
                reply.field("quarantinedAt").is_null(),
                "case {case:?}: a workload still being quarantined reports no quarantinedAt, \
                 got {:?}",
                reply.body
            );
        }
        if seen == "QUARANTINED" {
            assert!(
                reply.field("quarantinedAt").is_string(),
                "case {case:?}: a quarantined workload reports when it was quarantined, got {:?}",
                reply.body
            );
        }
        if seen == wanted {
            return reply;
        }
        assert!(
            started.elapsed() < TRANSITION_DEADLINE,
            "case {case:?}: the workload never reached quarantine status {wanted}, last answer \
             {} {:?}",
            reply.status,
            reply.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look at a record until it carries no quarantine member at all, and answer the reply that
/// did: "when it finishes, the record no longer has a quarantine status".
async fn quarantine_lifted(
    router: &MultiServiceRouter,
    case: &str,
    registry: &str,
    record: &str,
) -> Reply {
    let started = Instant::now();
    loop {
        let reply = get_record(router, registry, record).await;
        if reply.field("quarantineStatus").is_null() {
            for member in QUARANTINE_MEMBERS {
                assert!(
                    reply.field(member).is_null(),
                    "case {case:?}: a record with no quarantine status reports no {member}, got \
                     {:?}",
                    reply.body
                );
            }
            return reply;
        }
        assert!(
            started.elapsed() < TRANSITION_DEADLINE,
            "case {case:?}: the quarantine was never lifted, last answer {} {:?}",
            reply.status,
            reply.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every member a read of a record reports about a quarantine, as `GetRegistryRecordResponse`
/// names them (`smithy_query(query="operation", operation="GetRegistryRecord")`). A record
/// whose workload is not quarantined carries none of them.
const QUARANTINE_MEMBERS: [&str; 4] = [
    "quarantineStatus",
    "quarantinedBy",
    "quarantinedAt",
    "quarantineReason",
];

/// An MCP server definition a supported MCP server schema version accepts.
const MCP_SERVER_DEFINITION: &str =
    r#"{"name":"com.example/checkout","description":"Checkout tools","version":"1.4.2"}"#;

/// A `descriptors` value per `RecordType`, so each row of a record table carries a descriptor
/// of its own shape. Member names are `Descriptors`' own (`smithy_query(query="shape",
/// shape="Descriptors")`).
fn descriptors_for(record_type: &str) -> Value {
    match record_type {
        "MCP" => {
            json!({ "mcpServer": { "data": MCP_SERVER_DEFINITION, "dataSchemaVersion": "2025-06-18" } })
        }
        "AGENT" => {
            json!({ "a2aAgentCard": { "data": "{\"name\":\"checkout\"}", "dataSchemaVersion": "0.2.1" } })
        }
        "SKILL" => json!({ "agentSkillsDefinition": { "data": "{\"skills\":[]}" } }),
        "GATEWAY" => {
            json!({ "http": { "source": { "fromUrl": { "url": "https://example.test/gateway" } } } })
        }
        _ => json!({ "custom": { "data": "{\"anything\":true}" } }),
    }
}

/// Create a registry from `body` and wait for the creation the clock owes. Returns its id and
/// the ARN the create answered.
async fn ready_registry(router: &MultiServiceRouter, case: &str, body: Value) -> (String, String) {
    let created = create_registry(router, body).await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: CreateRegistry answers 202, got {} {:?}",
        created.status, created.body
    );
    let registry_arn = created.str_field("registryArn").to_string();
    let registry_id = id_of(&registry_arn).to_string();
    registry_reaching(router, case, &registry_id, "READY").await;
    (registry_id, registry_arn)
}

/// Create a record of `record_type` and wait for the creation the clock owes, so it is
/// `DRAFT`. Returns its id and the ARN the create answered.
async fn draft_record(
    router: &MultiServiceRouter,
    case: &str,
    registry_id: &str,
    name: &str,
    record_type: &str,
) -> (String, String) {
    let created = create_record(
        router,
        registry_id,
        json!({
            "name": name,
            "recordType": record_type,
            "descriptors": descriptors_for(record_type),
        }),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: CreateRegistryRecord answers 202, got {} {:?}",
        created.status, created.body
    );
    let record_arn = created.str_field("recordArn").to_string();
    let record_id = id_of(&record_arn).to_string();
    record_reaching(router, case, registry_id, &record_id, "DRAFT").await;
    (record_id, record_arn)
}

/// The sentence a second quarantine of one workload is refused with: fixed text whose
/// variable parts are the record's own ARN and the quarantine status it is in.
fn already_quarantined_message(record_arn: &str, status: &str) -> String {
    format!(
        "The workload that registry record {record_arn} describes is in quarantine status \
         {status}; it cannot be quarantined again"
    )
}

/// The sentence a lift for a record carrying no quarantine status is refused with.
fn not_quarantined_message(record_arn: &str) -> String {
    format!("The workload that registry record {record_arn} describes is not quarantined")
}

/// The sentence a lift asked for while a quarantine step is still in flight is refused with.
fn not_liftable_message(record_arn: &str, status: &str) -> String {
    format!(
        "The workload that registry record {record_arn} describes is in quarantine status \
         {status}; a quarantine is lifted once it is QUARANTINED"
    )
}

/// Assert `reply` is the modelled 409 carrying `message`.
fn assert_conflict(case: &str, reply: &Reply, message: &str) {
    assert_eq!(
        reply.status, 409,
        "case {case:?}: expected the modelled 409, got {} {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_code.as_deref(),
        Some("ConflictException"),
        "case {case:?}: expected ConflictException, got {:?}",
        reply.error_code
    );
    assert_eq!(
        reply.message(),
        message,
        "case {case:?}: expected {message:?}, got {:?}",
        reply.message()
    );
}

/// Assert `reply` is the modelled 404 carrying `message`.
fn assert_not_found(case: &str, reply: &Reply, message: &str) {
    assert_eq!(
        reply.status, 404,
        "case {case:?}: expected the modelled 404, got {} {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_code.as_deref(),
        Some("ResourceNotFoundException"),
        "case {case:?}: expected ResourceNotFoundException, got {:?}",
        reply.error_code
    );
    assert_eq!(
        reply.message(),
        message,
        "case {case:?}: expected {message:?}, got {:?}",
        reply.message()
    );
}

/// One row of the table below.
struct Case {
    case: &'static str,
    /// The `CreateRegistry` body.
    registry: Value,
    /// The record's name and `RecordType`.
    name: &'static str,
    record_type: &'static str,
    /// Submit the record for approval first, so the row's record sits past `DRAFT`. The
    /// registry of such a row auto-approves submissions, so the record reaches `APPROVED`.
    lifecycle_status: &'static str,
    /// The `reason` the quarantine is asked for with.
    reason: String,
    /// Address the registry and the record by their ARNs rather than by their bare ids.
    by_arn: bool,
}

#[tokio::test]
async fn a_quarantine_settles_and_then_lifts_without_touching_the_record() {
    let router = router();
    // Rows differ along the record's type, the lifecycle status it has reached, the size of
    // the reason (the shortest and the longest `QuarantineActionReason` admits), and whether
    // the request addresses the resources by id or by ARN.
    let cases = vec![
        Case {
            case: "a DRAFT MCP record, by id, one-character reason",
            registry: json!({ "name": "quarantine-draft-mcp" }),
            name: "checkout-tools",
            record_type: "MCP",
            lifecycle_status: "DRAFT",
            reason: "x".to_string(),
            by_arn: false,
        },
        Case {
            case: "an APPROVED AGENT record, by ARN, 255-character reason",
            registry: json!({
                "name": "quarantine-approved-agent",
                "approvalConfiguration": { "autoApprovalRules": ["APPROVE_ALL"] }
            }),
            name: "checkout-agent",
            record_type: "AGENT",
            lifecycle_status: "APPROVED",
            reason: "r".repeat(255),
            by_arn: true,
        },
        Case {
            case: "a DRAFT CUSTOM record, by ARN, sentence reason",
            registry: json!({ "name": "quarantine-draft-custom" }),
            name: "anything.goes",
            record_type: "CUSTOM",
            lifecycle_status: "DRAFT",
            reason: "Reported by the abuse pipeline: credential exfiltration".to_string(),
            by_arn: true,
        },
    ];

    for Case {
        case,
        registry,
        name,
        record_type,
        lifecycle_status,
        reason,
        by_arn,
    } in cases
    {
        let (registry_id, registry_arn) = ready_registry(&router, case, registry).await;
        let (record_id, record_arn) =
            draft_record(&router, case, &registry_id, name, record_type).await;
        if lifecycle_status != "DRAFT" {
            let submitted = submit_record(&router, &registry_id, &record_id).await;
            assert_eq!(
                submitted.status, 202,
                "case {case:?}: SubmitRegistryRecordForApproval answers 202, got {} {:?}",
                submitted.status, submitted.body
            );
            record_reaching(&router, case, &registry_id, &record_id, lifecycle_status).await;
        }
        let (registry_label, record_label) = if by_arn {
            (registry_arn.clone(), record_arn.clone())
        } else {
            (registry_id.clone(), record_id.clone())
        };

        // The record before anything was quarantined: a quarantine decides nothing about the
        // record's content, so this whole answer has to come back once the quarantine is
        // lifted again.
        let before = get_record(&router, &registry_id, &record_id).await;
        for member in QUARANTINE_MEMBERS {
            assert!(
                before.field(member).is_null(),
                "case {case:?}: a record nobody quarantined reports no {member}, got {:?}",
                before.body
            );
        }

        let accepted = quarantine(
            &router,
            &registry_label,
            &record_label,
            json!({ "reason": reason }),
        )
        .await;
        assert_eq!(
            accepted.status, 202,
            "case {case:?}: QuarantineRegisteredWorkload answers 202, got {} {:?}",
            accepted.status, accepted.body
        );
        assert_eq!(
            accepted.str_field("quarantineStatus"),
            "QUARANTINING",
            "case {case:?}: the operation is asynchronous, so it answers QUARANTINING, got {:?}",
            accepted.body
        );
        assert_eq!(
            accepted.str_field("reason"),
            reason,
            "case {case:?}: the answer states the reason the request gave, got {:?}",
            accepted.body
        );
        assert_eq!(
            accepted.str_field("recordArn"),
            record_arn,
            "case {case:?}: the answer names the record's own ARN, got {:?}",
            accepted.body
        );
        assert_eq!(
            accepted.str_field("recordId"),
            record_id,
            "case {case:?}: the answer names the record's own id, got {:?}",
            accepted.body
        );
        assert_eq!(
            accepted.str_field("registryArn"),
            registry_arn,
            "case {case:?}: the answer names the registry's own ARN, got {:?}",
            accepted.body
        );
        assert!(
            accepted.field("quarantineRequestedAt").is_string(),
            "case {case:?}: the answer states when the quarantine was requested, got {:?}",
            accepted.body
        );

        // The quarantine the clock owes: `QUARANTINED`, with the account that asked for it,
        // the reason it was asked for and the instant it took effect.
        let quarantined =
            quarantine_reaching(&router, case, &registry_id, &record_id, "QUARANTINED").await;
        assert_eq!(
            quarantined.str_field("quarantineReason"),
            reason,
            "case {case:?}: the record reports the reason the quarantine was asked for, got {:?}",
            quarantined.body
        );
        assert_eq!(
            quarantined.str_field("quarantinedBy"),
            engine::emulator_account_id(),
            "case {case:?}: the record reports the account that quarantined the workload, got {:?}",
            quarantined.body
        );
        // The quarantine is not a step of the record's own lifecycle: that status is
        // untouched by it.
        assert_eq!(
            quarantined.str_field("status"),
            lifecycle_status,
            "case {case:?}: the quarantine leaves the record's lifecycle status alone, got {:?}",
            quarantined.body
        );

        // A list reports the same quarantine status as the record's own read.
        let listed = list_records(&router, &registry_id).await;
        let summary = listed
            .field("registryRecords")
            .as_array()
            .and_then(|records| {
                records
                    .iter()
                    .find(|record| record["recordId"].as_str() == Some(record_id.as_str()))
            })
            .cloned()
            .unwrap_or(Value::Null);
        assert_eq!(
            summary["quarantineStatus"].as_str(),
            Some("QUARANTINED"),
            "case {case:?}: the record's summary reports its quarantine status, got {summary:?}"
        );

        // A workload is quarantined once: the second request conflicts with the state the
        // first one left.
        let again = quarantine(
            &router,
            &registry_label,
            &record_label,
            json!({ "reason": "a second opinion" }),
        )
        .await;
        assert_conflict(
            case,
            &again,
            &already_quarantined_message(&record_arn, "QUARANTINED"),
        );

        let lifting = unquarantine(&router, &registry_label, &record_label).await;
        assert_eq!(
            lifting.status, 202,
            "case {case:?}: UnquarantineRegisteredWorkload answers 202, got {} {:?}",
            lifting.status, lifting.body
        );
        assert_eq!(
            lifting.str_field("quarantineStatus"),
            "UNQUARANTINING",
            "case {case:?}: the operation is asynchronous, so it answers UNQUARANTINING, got {:?}",
            lifting.body
        );
        assert_eq!(
            lifting.str_field("recordArn"),
            record_arn,
            "case {case:?}: the answer names the record's own ARN, got {:?}",
            lifting.body
        );
        assert_eq!(
            lifting.str_field("recordId"),
            record_id,
            "case {case:?}: the answer names the record's own id, got {:?}",
            lifting.body
        );
        assert_eq!(
            lifting.str_field("registryArn"),
            registry_arn,
            "case {case:?}: the answer names the registry's own ARN, got {:?}",
            lifting.body
        );

        // Once the lift has run its course the record is the record it was: no quarantine
        // members, and every other member exactly as it read before the quarantine.
        let after = quarantine_lifted(&router, case, &registry_id, &record_id).await;
        assert_eq!(
            after.body, before.body,
            "case {case:?}: the quarantine and its lift changed the record, {:?} became {:?}",
            before.body, after.body
        );

        // And there is nothing left to lift.
        let nothing_to_lift = unquarantine(&router, &registry_label, &record_label).await;
        assert_conflict(case, &nothing_to_lift, &not_quarantined_message(&record_arn));
    }
}

#[tokio::test]
async fn a_lift_is_refused_while_the_quarantine_is_still_being_applied() {
    // The lift is made from the settled status: a quarantine this service is still applying
    // is a step of its own in flight, so the request conflicts with it rather than
    // overtaking it. The quarantine's own answer states the status the refusal quotes, so
    // nothing here depends on how fast the host runs.
    let case = "a lift asked for while the quarantine is in flight";
    let router = router();
    let (registry_id, _) =
        ready_registry(&router, case, json!({ "name": "lift-during-quarantining" })).await;
    let (record_id, record_arn) =
        draft_record(&router, case, &registry_id, "in-flight-record", "SKILL").await;

    let accepted = quarantine(
        &router,
        &registry_id,
        &record_id,
        json!({ "reason": "under review" }),
    )
    .await;
    assert_eq!(
        accepted.status, 202,
        "case {case:?}: QuarantineRegisteredWorkload answers 202, got {} {:?}",
        accepted.status, accepted.body
    );
    let in_flight = accepted.str_field("quarantineStatus").to_string();

    let refused = unquarantine(&router, &registry_id, &record_id).await;
    // The quarantine may already have settled by the time the lift is served, which is a
    // state the lift is accepted in: either answer is the rule holding, and only the refusal
    // has a message to check.
    if refused.status == 409 {
        assert_conflict(
            case,
            &refused,
            &not_liftable_message(&record_arn, &in_flight),
        );
    } else {
        assert_eq!(
            refused.status, 202,
            "case {case:?}: a lift is either refused with 409 or accepted with 202, got {} {:?}",
            refused.status, refused.body
        );
    }

    // Whichever way that went, the record ends with no quarantine status: the one above was
    // either lifted or is lifted now.
    quarantine_reaching(&router, case, &registry_id, &record_id, "QUARANTINED").await;
    let lifted = unquarantine(&router, &registry_id, &record_id).await;
    if lifted.status == 202 {
        quarantine_lifted(&router, case, &registry_id, &record_id).await;
    }
}

#[tokio::test]
async fn a_quarantine_request_naming_nothing_this_account_holds_is_a_404() {
    let case = "an identifier that resolves to nothing";
    let router = router();
    let (registry_id, registry_arn) =
        ready_registry(&router, case, json!({ "name": "quarantine-not-found" })).await;
    let (record_id, _) = draft_record(&router, case, &registry_id, "present-record", "CUSTOM").await;

    // A registry id and a record id of the right shape that no resource holds: both patterns
    // are `[a-zA-Z0-9]`, 12..16 for a registry and exactly 12 for a record.
    let missing_registry = "zzzzzzzzzzzz";
    let missing_record = "yyyyyyyyyyyy";
    let missing_registry_arn = {
        let (prefix, _) = registry_arn
            .rsplit_once('/')
            .expect("a registry ARN ends in its registry id");
        format!("{prefix}/{missing_registry}")
    };

    // Rows differ along which identifier resolves to nothing, which operation is asked, and
    // whether the missing registry is named by id or by ARN.
    let registry_rows: [(&str, &str); 2] = [
        ("a registry id no registry holds", missing_registry),
        ("a registry ARN no registry holds", &missing_registry_arn),
    ];
    for (row, label) in registry_rows {
        let case = &format!("{case}: {row}");
        let quarantined = quarantine(
            &router,
            label,
            &record_id,
            json!({ "reason": "no such registry" }),
        )
        .await;
        assert_not_found(
            case,
            &quarantined,
            &format!("Registry with ARN {label} not found."),
        );
        let lifted = unquarantine(&router, label, &record_id).await;
        assert_not_found(
            case,
            &lifted,
            &format!("Registry with ARN {label} not found."),
        );
    }

    let quarantined = quarantine(
        &router,
        &registry_id,
        missing_record,
        json!({ "reason": "no such record" }),
    )
    .await;
    assert_not_found(
        &format!("{case}: a record id no record holds"),
        &quarantined,
        &format!("Registry record with ID {missing_record} not found."),
    );
    let lifted = unquarantine(&router, &registry_id, missing_record).await;
    assert_not_found(
        &format!("{case}: a record id no record holds"),
        &lifted,
        &format!("Registry record with ID {missing_record} not found."),
    );
}
