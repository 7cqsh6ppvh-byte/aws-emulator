// SPDX-License-Identifier: CC0-1.0

//! The publisher association a read of a registry record reports, driven over HTTP through
//! the real router so every assertion reads the bytes a client would.
//!
//! The rule under test: a read of a record reports the association that binds it to a
//! publisher, "present only when the registry record is associated with a publisher"
//! (`smithy_query(query="shape", shape="RegistryRecordSummary")`), and what it reports is the
//! one association the publisher surface holds for that record — its public identifier, the
//! publisher's ARN and the status a curator's decision left it in
//! (`smithy_query(query="shape", shape="RegistryRecordPublisherAssociation")`). So the
//! record's own read and the record's summary in a listing cannot disagree with
//! `ListPublisherAssociations`, and a record whose association is released reports none
//! again.
//!
//! The tests assert it over a TABLE whose rows differ along what it generalises over: the
//! `RecordType` of the record, whether the association carries a subdomain and categories
//! (which decide the public identifier it is assigned), and which decision the curator
//! records for it (`smithy_query(query="shape", shape="AssociationApprovalStatus")`).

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

/// How long the poll loop pauses between two looks at a resource.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One HTTP answer, reduced to what these tests assert on.
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    fn field(&self, name: &str) -> &Value {
        &self.body[name]
    }

    fn str_field(&self, name: &str) -> &str {
        self.body[name].as_str().unwrap_or_default()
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
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Reply { status, body }
}

/// Percent-encode a path segment the way an SDK encodes a non-greedy `@httpLabel`.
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

/// An MCP server definition a supported MCP server schema version accepts.
const MCP_SERVER_DEFINITION: &str =
    r#"{"name":"com.example/checkout","description":"Checkout tools","version":"1.4.2"}"#;

/// A `descriptors` value per `RecordType`.
fn descriptors_for(record_type: &str) -> Value {
    match record_type {
        "MCP" => {
            json!({ "mcpServer": { "data": MCP_SERVER_DEFINITION, "dataSchemaVersion": "2025-06-18" } })
        }
        "AGENT" => {
            json!({ "a2aAgentCard": { "data": "{\"name\":\"checkout\"}", "dataSchemaVersion": "0.2.1" } })
        }
        "SKILL" => json!({ "agentSkillsDefinition": { "data": "{\"skills\":[]}" } }),
        _ => json!({ "custom": { "data": "{\"anything\":true}" } }),
    }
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

/// The summary a listing reports for one record of a registry.
async fn listed_summary(router: &MultiServiceRouter, registry: &str, record_id: &str) -> Value {
    let listed = call(
        router,
        "POST",
        &format!("/registries/{}/records-list", encode_label(registry)),
        Some(json!({})),
    )
    .await;
    listed
        .field("registryRecords")
        .as_array()
        .and_then(|records| {
            records
                .iter()
                .find(|record| record["recordId"].as_str() == Some(record_id))
        })
        .cloned()
        .unwrap_or(Value::Null)
}

/// Look at a resource until `reached` holds for the answer, or give up at the deadline. The
/// wait is on the CONDITION — a transition the clock owes — never on a fixed span.
async fn waiting_for<F>(router: &MultiServiceRouter, case: &str, path: String, reached: F) -> Reply
where
    F: Fn(&Reply) -> bool,
{
    let started = Instant::now();
    loop {
        let reply = call(router, "GET", &path, None).await;
        if reached(&reply) {
            return reply;
        }
        assert!(
            started.elapsed() < TRANSITION_DEADLINE,
            "case {case:?}: the resource at {path} never got there, last answer {} {:?}",
            reply.status,
            reply.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create a registry that auto-approves submissions and wait for the creation the clock
/// owes. Returns its id.
async fn ready_registry(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = call(
        router,
        "POST",
        "/registries",
        Some(json!({
            "name": name,
            "approvalConfiguration": { "autoApprovalRules": ["APPROVE_ALL"] }
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: CreateRegistry answers 202, got {} {:?}",
        created.status, created.body
    );
    let registry_id = id_of(created.str_field("registryArn")).to_string();
    waiting_for(
        router,
        case,
        format!("/registries/{}", encode_label(&registry_id)),
        |reply| reply.str_field("status") == "READY",
    )
    .await;
    registry_id
}

/// Create a record, submit it, and wait until it is `APPROVED` — the status a record has to
/// be in to be associated with a publisher. Returns its id and ARN.
async fn approved_record(
    router: &MultiServiceRouter,
    case: &str,
    registry_id: &str,
    name: &str,
    record_type: &str,
) -> (String, String) {
    let created = call(
        router,
        "POST",
        &format!("/registries/{}/records", encode_label(registry_id)),
        Some(json!({
            "name": name,
            "recordType": record_type,
            "descriptors": descriptors_for(record_type),
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: CreateRegistryRecord answers 202, got {} {:?}",
        created.status, created.body
    );
    let record_arn = created.str_field("recordArn").to_string();
    let record_id = id_of(&record_arn).to_string();
    let record_path = format!(
        "/registries/{}/records/{}",
        encode_label(registry_id),
        encode_label(&record_id)
    );
    waiting_for(router, case, record_path.clone(), |reply| {
        reply.str_field("status") == "DRAFT"
    })
    .await;
    let submitted = call(
        router,
        "POST",
        &format!(
            "/registries/{}/records/{}/submit-for-approval",
            encode_label(registry_id),
            encode_label(&record_id)
        ),
        None,
    )
    .await;
    assert_eq!(
        submitted.status, 202,
        "case {case:?}: SubmitRegistryRecordForApproval answers 202, got {} {:?}",
        submitted.status, submitted.body
    );
    waiting_for(router, case, record_path, |reply| {
        reply.str_field("status") == "APPROVED"
    })
    .await;
    (record_id, record_arn)
}

/// Create a publisher for `domain` and wait for the domain verification the clock owes.
/// Returns its ARN.
async fn active_publisher(router: &MultiServiceRouter, case: &str, domain: &str) -> String {
    let created = call(
        router,
        "POST",
        "/publishers",
        Some(json!({ "value": { "domain": domain } })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: CreatePublisher answers 201, got {} {:?}",
        created.status, created.body
    );
    let publisher_arn = created.str_field("publisherArn").to_string();
    waiting_for(
        router,
        case,
        format!("/publishers/{}", encode_label(&publisher_arn)),
        |reply| reply.str_field("status") == "ACTIVE",
    )
    .await;
    publisher_arn
}

/// The association `ListPublisherAssociations` holds for `record_arn`.
async fn held_association(router: &MultiServiceRouter, record_arn: &str) -> Value {
    let listed = call(router, "GET", "/associations", None).await;
    listed
        .field("items")
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["recordArn"].as_str() == Some(record_arn))
        })
        .cloned()
        .unwrap_or(Value::Null)
}

/// The association a read of the record reports, as a value to compare: the members
/// `RegistryRecordPublisherAssociation` declares, taken from the association the publisher
/// surface holds.
fn expected_report(held: &Value) -> Value {
    let mut expected = json!({
        "publicIdentifier": held["publicIdentifier"].clone(),
        "publisherArn": held["publisher"].clone(),
        "status": held["status"].clone(),
    });
    if let Some(reason) = held["statusReason"].as_str() {
        expected["statusReason"] = json!(reason);
    }
    expected
}

/// One row of the table below.
struct Case {
    case: &'static str,
    name: &'static str,
    record_type: &'static str,
    /// The association's optional `subdomain` and `categories`, which decide the public
    /// identifier it is assigned.
    subdomain: Option<&'static str>,
    categories: Vec<&'static str>,
    /// The curator's decision and the reason given for it.
    decision: &'static str,
    reason: &'static str,
}

#[tokio::test]
async fn a_records_read_reports_the_association_the_publisher_surface_holds() {
    let router = router();
    let registry_id = ready_registry(&router, "association report", "association-report").await;
    let publisher_arn = active_publisher(&router, "association report", "example.test").await;

    // Rows differ along the record's type, whether the association carries a subdomain and
    // categories, and the decision the curator records for it.
    let cases = vec![
        Case {
            case: "an MCP record, no subdomain, approved",
            name: "checkout-tools",
            record_type: "MCP",
            subdomain: None,
            categories: vec![],
            decision: "APPROVED",
            reason: "reviewed by the catalog team",
        },
        Case {
            case: "an AGENT record under a subdomain and two categories, rejected",
            name: "checkout-agent",
            record_type: "AGENT",
            subdomain: Some("agents"),
            categories: vec!["financial", "money"],
            decision: "REJECTED",
            reason: "",
        },
    ];

    for Case {
        case,
        name,
        record_type,
        subdomain,
        categories,
        decision,
        reason,
    } in cases
    {
        let (record_id, record_arn) =
            approved_record(&router, case, &registry_id, name, record_type).await;

        // A record nobody associated reports no association, in its own read and in its
        // summary alike.
        let unassociated = get_record(&router, &registry_id, &record_id).await;
        assert!(
            unassociated.field("publisherAssociation").is_null(),
            "case {case:?}: a record with no association reports none, got {:?}",
            unassociated.body
        );
        let summary = listed_summary(&router, &registry_id, &record_id).await;
        assert!(
            summary["publisherAssociation"].is_null(),
            "case {case:?}: and neither does its summary, got {summary:?}"
        );

        let mut body = json!({ "recordArn": record_arn, "publisherArn": publisher_arn });
        if let Some(subdomain) = subdomain {
            body["subdomain"] = json!(subdomain);
        }
        if !categories.is_empty() {
            body["categories"] = json!(categories);
        }
        let associated = call(&router, "POST", "/associations", Some(body)).await;
        assert_eq!(
            associated.status, 201,
            "case {case:?}: AssociatePublisher answers 201, got {} {:?}",
            associated.status, associated.body
        );

        // What the record reports is the association the publisher surface holds for it, and
        // a new one "starts in PENDING_APPROVAL until a curator approves or rejects it".
        let held = held_association(&router, &record_arn).await;
        assert_eq!(
            held["status"].as_str(),
            Some("PENDING_APPROVAL"),
            "case {case:?}: a new association waits for a curator, got {held:?}"
        );
        let read = get_record(&router, &registry_id, &record_id).await;
        assert_eq!(
            read.field("publisherAssociation"),
            &expected_report(&held),
            "case {case:?}: the record reports the association the publisher surface holds \
             ({held:?}), got {:?}",
            read.body
        );
        let summary = listed_summary(&router, &registry_id, &record_id).await;
        assert_eq!(
            summary["publisherAssociation"],
            expected_report(&held),
            "case {case:?}: the record's summary reports it too, got {summary:?}"
        );
        assert_eq!(
            summary["publisherAssociation"]["publisherArn"].as_str(),
            Some(publisher_arn.as_str()),
            "case {case:?}: the report names the publisher by its ARN, got {summary:?}"
        );

        // The curator's decision is what the association reports, so it is what the record
        // reports as well.
        let decided = call(
            &router,
            "PATCH",
            &format!("/associations/{record_arn}"),
            Some(json!({ "approvalStatus": decision, "approvalStatusReason": reason })),
        )
        .await;
        assert_eq!(
            decided.status, 200,
            "case {case:?}: UpdatePublisherAssociationApprovalStatus answers 200, got {} {:?}",
            decided.status, decided.body
        );
        let held = held_association(&router, &record_arn).await;
        assert_eq!(
            held["status"].as_str(),
            Some(decision),
            "case {case:?}: the association reports the decision, got {held:?}"
        );
        let read = get_record(&router, &registry_id, &record_id).await;
        assert_eq!(
            read.field("publisherAssociation"),
            &expected_report(&held),
            "case {case:?}: the record follows the decision the association reports ({held:?}), \
             got {:?}",
            read.body
        );

        // And a released association leaves the record reporting none again.
        let released = call(
            &router,
            "DELETE",
            &format!("/associations/{record_arn}"),
            None,
        )
        .await;
        assert_eq!(
            released.status, 204,
            "case {case:?}: DisassociatePublisher answers 204, got {} {:?}",
            released.status, released.body
        );
        let read = get_record(&router, &registry_id, &record_id).await;
        assert!(
            read.field("publisherAssociation").is_null(),
            "case {case:?}: a record whose association was released reports none, got {:?}",
            read.body
        );
        let summary = listed_summary(&router, &registry_id, &record_id).await;
        assert!(
            summary["publisherAssociation"].is_null(),
            "case {case:?}: and neither does its summary, got {summary:?}"
        );
    }
}
