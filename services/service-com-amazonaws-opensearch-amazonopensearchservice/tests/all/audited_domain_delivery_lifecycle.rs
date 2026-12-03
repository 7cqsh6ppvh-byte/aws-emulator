// SPDX-License-Identifier: CC0-1.0

//! The lifecycle a client walks to get an AUDIT TRAIL out of a domain it created itself:
//! grant the log group, create the domain with fine-grained access control and the
//! `AUDIT_LOGS` option, wait for the cluster, drive the published endpoint, switch the
//! security plugin's auditing on and read the records back out of the log group through the
//! CloudWatch Logs service's OWN `FilterLogEvents` — so what is asserted is what such a
//! client sees, step by step, with nothing of the emulator's internals read.
//!
//! The RULE, one level above any single call:
//!
//! > a domain an accepted `CreateDomain` leaves behind becomes a usable cluster within the
//! > span its creation owes: it then reports `Processing=false` with the `Endpoint` it
//! > publishes (and publishes none while it is still being provisioned), that endpoint
//! > serves the signed REST data plane including the security plugin's audit-configuration
//! > resource, and once that configuration records a layer, EVERY decision the cluster takes
//! > about a request leaves ONE record of that decision — and nothing of the answer the
//! > caller got — in the log group the `AUDIT_LOGS` option names.
//!
//! The rows span what the rule generalises over on its own axis: whether the audit
//! configuration records the decision at all (nothing is delivered before it does), what the
//! request DOES (a document written, a document read) and whether the read FOUND what it
//! addressed (200 and 404 leave the same record). WHICH request type each privilege is
//! carried in, over the whole table of this plane's operations, is
//! [`crate::audit_record_transport_requests`]'s axis, and what the configuration's own
//! switches gate is
//! `tests/all/domain_rest_data_plane/security_audit_configuration.rs`'s; neither is restated
//! here.
//!
//! Every harness here is a sibling suite's — the control-plane one
//! ([`crate::domain_lifecycle`]), the signed data-plane one
//! ([`crate::domain_rest_data_plane`]) and the record reader
//! ([`crate::log_publishing_delivery::events`], which excludes the two streams the create's
//! own destination probe opens) — so this suite adds no second copy of any of them.

use serde_json::{json, Value};

use crate::domain_lifecycle::{log_group_arn, poll_until, Answer, Emulator, DEFAULT_ACCESS_KEY_ID};
use crate::domain_rest_data_plane::{endpoint_of, rest};
use crate::log_publishing_delivery::events;

/// The log group the domain publishes `AUDIT_LOGS` to, named the way the service's own
/// console names a domain's audit destination.
const AUDIT_GROUP: &str = "/aws/opensearch/domains/audited-estate/audit-logs";

/// The domain this suite creates.
const DOMAIN: &str = "audited-estate";

/// The index its documents live in.
const INDEX: &str = "changesets";

/// The document the index is seeded with, and an id it never holds.
const SEEDED: &str = "changeset-seeded";
const ABSENT: &str = "changeset-absent";

/// The security plugin's audit-configuration resource, under the prefix a client's own setup
/// step addresses it by.
const AUDIT_PATH: &str = "/_opendistro/_security/api/audit";

/// The categories of a decision this suite reads records of, and the layers they are stated
/// at — the plugin's own names for them.
const CATEGORY_AUTHENTICATED: &str = "AUTHENTICATED";
const CATEGORY_GRANTED_PRIVILEGES: &str = "GRANTED_PRIVILEGES";
const LAYER_REST: &str = "REST";
const LAYER_TRANSPORT: &str = "TRANSPORT";

/// The master user of the audited domain: the principal this emulator's own long-term
/// credential speaks for, which is what every request below signs as.
fn master_user_arn() -> String {
    ::service_common::caller_principal::ambient_user_arn()
}

/// One request this suite drives on the domain's own endpoint, as the master user.
async fn as_master(
    emulator: &Emulator,
    host: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    rest(emulator, DEFAULT_ACCESS_KEY_ID, host, method, path, body).await
}

/// The records the audit group holds, each parsed back from the line it was delivered as.
async fn audit_records(emulator: &Emulator) -> Vec<Value> {
    events(emulator, AUDIT_GROUP)
        .await
        .iter()
        .map(|message| {
            ::serde_json::from_str(message).unwrap_or_else(|failed| {
                panic!("expected an audit record to be one JSON document, got {message:?}: {failed}")
            })
        })
        .collect()
}

/// The record among `records` taken at `layer`, of which one decision leaves exactly one.
fn at_layer(records: &[Value], layer: &str, case: &str) -> Value {
    let of_layer: Vec<&Value> = records
        .iter()
        .filter(|record| record["audit_request_layer"] == json!(layer))
        .collect();
    assert_eq!(
        of_layer.len(),
        1,
        "case {case:?}: expected exactly one record at the {layer} layer, got {records:#?}"
    );
    of_layer[0].clone()
}

/// The members of `record` that would report the ANSWER the caller got rather than the
/// decision the cluster took.
fn members_reporting_the_answer(record: &Value) -> Vec<String> {
    record
        .as_object()
        .map(|members| {
            members
                .keys()
                .filter(|member| {
                    member.contains("status") || member.contains("response") || *member == "code"
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// The `CreateDomain` body a client sends for an audited domain: the cheapest legal
/// single-node topology, the three encryption settings fine-grained access control requires,
/// an IAM master user, and `AUDIT_LOGS` publishing to the granted group.
fn audited_create() -> Value {
    json!({
        "DomainName": DOMAIN,
        "EngineVersion": "OpenSearch_2.11",
        "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
        "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
        "EncryptionAtRestOptions": { "Enabled": true },
        "NodeToNodeEncryptionOptions": { "Enabled": true },
        "DomainEndpointOptions": { "EnforceHTTPS": true },
        "AdvancedSecurityOptions": {
            "Enabled": true,
            "InternalUserDatabaseEnabled": false,
            "MasterUserOptions": { "MasterUserARN": master_user_arn() }
        },
        "LogPublishingOptions": {
            "AUDIT_LOGS": {
                "Enabled": true,
                "CloudWatchLogsLogGroupArn": log_group_arn(AUDIT_GROUP),
            }
        }
    })
}

/// The JSON Patch a client applies to the plugin's audit configuration to start recording:
/// the whole switch on, both layers on, no category excluded at either.
fn enabling_patch() -> Value {
    json!([
        { "op": "replace", "path": "/config/enabled", "value": true },
        { "op": "replace", "path": "/config/audit/enable_rest", "value": true },
        { "op": "replace", "path": "/config/audit/enable_transport", "value": true },
        { "op": "replace", "path": "/config/audit/disabled_rest_categories", "value": [] },
        { "op": "replace", "path": "/config/audit/disabled_transport_categories", "value": [] },
    ])
}

/// One audited request of the table: what the client sends, what it must be answered, and
/// which action the cluster's transport layer decided on to serve it.
struct Row {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    status: u16,
    privilege: &'static str,
    request_type: &'static str,
}

/// The rows: the write that seeds the document, the read that FINDS it, and the read that
/// does not — one decision pair each, the last two differing only in whether the id was
/// there.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a document written",
            method: "PUT",
            path: format!("/{INDEX}/_doc/{SEEDED}?refresh=true"),
            body: Some(json!({ "id": SEEDED, "status": "indexed" })),
            status: 201,
            privilege: "indices:data/write/index",
            request_type: "IndexRequest",
        },
        Row {
            case: "the document the index holds, read back",
            method: "GET",
            path: format!("/{INDEX}/_doc/{SEEDED}"),
            body: None,
            status: 200,
            privilege: "indices:data/read/get",
            request_type: "GetRequest",
        },
        Row {
            case: "an id the index does not hold",
            method: "GET",
            path: format!("/{INDEX}/_doc/{ABSENT}"),
            body: None,
            status: 404,
            privilege: "indices:data/read/get",
            request_type: "GetRequest",
        },
    ]
}

/// RULE: the whole lifecycle — an accepted create settles into a cluster that publishes an
/// endpoint, that endpoint serves the signed plane and the plugin's audit configuration, and
/// every decision the cluster takes once auditing is on reaches the granted log group as one
/// record of that decision and nothing of the answer.
#[tokio::test]
async fn an_audited_domain_a_client_created_delivers_a_record_of_every_decision() {
    let emulator = Emulator::with_log_groups();
    // The destination has to exist and to admit this service before an enabled option may
    // name it, which is the grant half this helper attaches.
    emulator.created_log_group(AUDIT_GROUP).await;

    // === the create, and what a caller acting straight after it sees ===
    let created = emulator.create(audited_create()).await;
    assert_eq!(
        created.status, 200,
        "case \"CreateDomain publishing AUDIT_LOGS\": expected 200, got {} with {:?}",
        created.status, created.body
    );
    let accepted = created.body["DomainStatus"].clone();
    assert_eq!(
        (
            accepted["Created"].as_bool(),
            accepted["Endpoint"].as_str(),
            accepted["LogPublishingOptions"]["AUDIT_LOGS"]["Enabled"].as_bool(),
        ),
        (Some(true), None, Some(true)),
        "case \"the accepted create\": expected a created domain that publishes the log type \
         and no address while its cluster is still being provisioned, got {accepted:#?}"
    );

    // === the wait every such client takes: the cluster the clock owes it ===
    poll_until("the created domain settles", || async {
        let read = emulator.describe(DOMAIN).await;
        assert_eq!(
            read.status, 200,
            "case \"DescribeDomain\": expected 200, got {} with {:?}",
            read.status, read.body
        );
        let status = read.body["DomainStatus"].clone();
        status["Processing"].as_bool() == Some(false)
            && status["Endpoint"]
                .as_str()
                .is_some_and(|address| !address.is_empty())
    })
    .await;
    // Read once the wait converged: what the client's next call is served from.
    let read = emulator.describe(DOMAIN).await;
    let settled = read.body["DomainStatus"].clone();
    assert_eq!(
        settled["DomainProcessingStatus"].as_str(),
        Some("Active"),
        "case \"the settled domain\": expected the active processing status, got {settled:#?}"
    );
    assert_eq!(
        settled["LogPublishingOptions"]["AUDIT_LOGS"]["CloudWatchLogsLogGroupArn"].as_str(),
        Some(log_group_arn(AUDIT_GROUP).as_str()),
        "case \"the settled domain\": expected the option to name the granted group, got \
         {settled:#?}"
    );

    // === the signed plane at the address the domain published ===
    let host = endpoint_of(&emulator, DOMAIN);
    let banner = as_master(&emulator, &host, "GET", "/", None).await;
    assert_eq!(
        (banner.status, banner.body["cluster_name"].as_str()),
        (200, Some(format!("000000000000:{DOMAIN}").as_str())),
        "case \"a signed GET / on the published endpoint\": got {} with {:?}",
        banner.status,
        banner.body
    );

    // === the plugin's audit configuration: OFF until a client turns it on ===
    let before = as_master(&emulator, &host, "GET", AUDIT_PATH, None).await;
    assert_eq!(
        (before.status, before.body["config"]["enabled"].as_bool()),
        (200, Some(false)),
        "case \"the audit configuration before it is written\": got {} with {:?}",
        before.status,
        before.body
    );

    // ... so the index and the document a client seeds leave NO record, however much the
    // domain publishes the log type.
    let index_created = as_master(&emulator, &host, "PUT", &format!("/{INDEX}"), None).await;
    assert_eq!(
        index_created.status, 200,
        "case \"the index created before auditing is on\": expected 200, got {} with {:?}",
        index_created.status, index_created.body
    );
    let unaudited = audit_records(&emulator).await;
    assert!(
        unaudited.is_empty(),
        "case \"before the configuration records a layer\": expected the group to hold no \
         record, got {unaudited:#?}"
    );

    let enabled = as_master(
        &emulator,
        &host,
        "PATCH",
        AUDIT_PATH,
        Some(enabling_patch()),
    )
    .await;
    assert_eq!(
        enabled.status, 200,
        "case \"enabling auditing through the plugin's API\": expected 200, got {} with {:?}",
        enabled.status, enabled.body
    );
    let reread = as_master(&emulator, &host, "GET", AUDIT_PATH, None).await;
    assert_eq!(
        (
            reread.status,
            reread.body["config"]["enabled"].as_bool(),
            reread.body["config"]["audit"]["disabled_rest_categories"].clone(),
            reread.body["config"]["audit"]["disabled_transport_categories"].clone(),
        ),
        (200, Some(true), json!([]), json!([])),
        "case \"the audit configuration read back\": got {} with {:?}",
        reread.status,
        reread.body
    );

    // === one decision pair per audited request ===
    let mut records_of_the_reads: Vec<(&'static str, Value, Value)> = Vec::new();
    for row in rows() {
        let taken = audit_records(&emulator).await.len();
        let answered = as_master(&emulator, &host, row.method, &row.path, row.body.clone()).await;
        assert_eq!(
            answered.status, row.status,
            "case {:?}: expected HTTP {}, got {} with {:?}",
            row.case, row.status, answered.status, answered.body
        );
        let records = audit_records(&emulator).await;
        let produced = &records[taken..];
        assert_eq!(
            produced.len(),
            2,
            "case {:?}: expected one REST and one transport record, got {produced:#?}",
            row.case
        );
        let rest_record = at_layer(produced, LAYER_REST, row.case);
        let transport_record = at_layer(produced, LAYER_TRANSPORT, row.case);
        let addressed = row.path.split('?').next().unwrap_or_default().to_string();
        assert_eq!(
            (
                rest_record["audit_category"].as_str(),
                rest_record["audit_rest_request_method"].as_str(),
                rest_record["audit_rest_request_path"].as_str(),
                rest_record["audit_request_effective_user"].as_str(),
            ),
            (
                Some(CATEGORY_AUTHENTICATED),
                Some(row.method),
                Some(addressed.as_str()),
                Some(master_user_arn().as_str()),
            ),
            "case {:?}: expected the REST record to state the admitted caller and the request \
             it sent, got {rest_record:#?}",
            row.case
        );
        assert_eq!(
            (
                transport_record["audit_category"].as_str(),
                transport_record["audit_request_privilege"].as_str(),
                transport_record["audit_transport_request_type"].as_str(),
                transport_record["audit_trace_resolved_indices"].clone(),
            ),
            (
                Some(CATEGORY_GRANTED_PRIVILEGES),
                Some(row.privilege),
                Some(row.request_type),
                json!([INDEX]),
            ),
            "case {:?}: expected the transport record to state the granted action, got \
             {transport_record:#?}",
            row.case
        );
        for (layer, record) in [(LAYER_REST, &rest_record), (LAYER_TRANSPORT, &transport_record)] {
            let leaking = members_reporting_the_answer(record);
            assert!(
                leaking.is_empty(),
                "case {:?}: expected no member of the {layer} record to report the answer, got \
                 {leaking:?} in {record:#?}",
                row.case
            );
        }
        if row.method == "GET" {
            records_of_the_reads.push((row.case, rest_record, transport_record));
        }
    }

    // === and the claim the trail rests on: the read that FOUND the document and the read
    // that did not left the same record, so no reader of the group can tell how either was
    // answered ===
    assert_eq!(
        records_of_the_reads.len(),
        2,
        "case \"the two reads\": expected a record pair for each, got {records_of_the_reads:#?}"
    );
    let volatile = ["@timestamp", "audit_rest_request_path", "audit_trace_doc_id"];
    let normalised = |record: &Value| {
        let mut copy = record.clone();
        if let Some(members) = copy.as_object_mut() {
            for member in volatile {
                members.remove(member);
            }
        }
        copy
    };
    let (found_case, found_rest, found_transport) = records_of_the_reads[0].clone();
    let (missed_case, missed_rest, missed_transport) = records_of_the_reads[1].clone();
    assert_eq!(
        normalised(&found_rest),
        normalised(&missed_rest),
        "case {found_case:?} against {missed_case:?}: expected the REST records to differ only \
         in the time and the id addressed, got {found_rest:#?} and {missed_rest:#?}"
    );
    assert_eq!(
        normalised(&found_transport),
        normalised(&missed_transport),
        "case {found_case:?} against {missed_case:?}: expected the transport records to differ \
         only in the time and the id addressed, got {found_transport:#?} and \
         {missed_transport:#?}"
    );
}
