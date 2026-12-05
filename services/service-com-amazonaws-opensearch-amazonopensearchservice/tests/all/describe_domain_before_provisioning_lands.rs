// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the descriptor `DescribeDomain` answers with while a domain's
//! provisioning is still in flight, driven over the real wire path — a `restJson1` request
//! through the multi-service router into the mounted service — so what is asserted is what a
//! client sees.
//!
//! ONE rule:
//!
//! > a read of a domain whose provisioning has not fallen due answers ONE COHERENT in-progress
//! > descriptor — every member that says where the domain is reports the in-flight state
//! > together: the domain is processing configuration changes under the lifecycle status of a
//! > domain being created, the change establishing it is in the pre-terminal status of a change
//! > waiting for the cluster it will be applied to, no data endpoint is published for a cluster
//! > that is not up, the properties that change is applying are enumerated with the value each
//! > is moving to and that value's `PropertyValueType` classification, and a cluster with no
//! > node reports no service software version — and the same read answers the settled
//! > descriptor, endpoint and service software release included, only once the span the clock
//! > owes that provisioning has passed.
//!
//! What a client does with it is why the members have to AGREE: a waiter polls
//! `Processing` / `DomainProcessingStatus` / `ChangeProgressDetails$ConfigChangeStatus` until
//! they are terminal and only then reads `Endpoint`, so a descriptor mixing a settled member
//! into an in-progress one tells that waiter the domain is ready before the service would say
//! it is, and a change-tracking client reading `ModifyingProperties` concludes no change was
//! requested.
//!
//! The rows span what the rule generalises over — the engine version the domain runs, which
//! decides the service software release it comes up on, across both engine lines, and what the
//! create CARRIES, which decides which properties the change is applying.
//!
//! [`super::provisioning_is_observable_after_a_create`] pins the SPAN itself (that the first
//! poll after a create still sees the domain being created) and the other readers of a domain
//! in that state; this suite is about the ONE read being coherent across every member of it at
//! once, the service software version included. The harness comes from
//! [`super::domain_lifecycle`]; neither adds a second copy of the other.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::service::domain_configuration::CONFIG_CHANGE_PENDING;
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    CONFIG_CHANGE_COMPLETED, PROCESSING_STATUS_ACTIVE, PROCESSING_STATUS_CREATING,
};

use super::domain_lifecycle::{
    baseline_create, provisioning_in_flight, settled_domain, string_member, Emulator,
};

/// `PropertyValueType`'s two values, as `ModifyingProperties$ValueType` reports them
/// (`smithy_query(query="shape",shape="com.amazonaws.opensearch#PropertyValueType")`):
/// `STRINGIFIED_JSON` is "content in JSON format" and `PLAIN_TEXT` a "direct value".
const STRINGIFIED_JSON: &str = "STRINGIFIED_JSON";
const PLAIN_TEXT: &str = "PLAIN_TEXT";

/// One create a client makes: the name a failure reports it by, the domain it mints, the
/// engine version it runs, the service software release built for that engine version, and
/// the `CreateDomain` body it sends.
struct Row {
    case: &'static str,
    domain: &'static str,
    engine_version: &'static str,
    release: &'static str,
    body: Value,
}

/// The rows: the engine version the domain runs and what its create carries.
///
/// The release labels are the service's own per-engine-version catalog
/// (`crate::state::SERVICE_SOFTWARE_RELEASES`, keyed by the engine versions
/// `crate::state::SUPPORTED_ENGINE_VERSIONS` publishes), and the rows span both engine lines —
/// including releases the report that asked for this suite did not cite.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a create that names nothing but the domain",
            domain: "in-flight-default",
            // `CreateDomainRequest$EngineVersion` "defaults to the latest version of
            // OpenSearch", which is the newest OpenSearch release of the published catalog —
            // the version the settled read below asserts this domain runs.
            engine_version: "OpenSearch_3.7",
            release: "OpenSearch_3_7_R20270525",
            body: json!({}),
        },
        Row {
            case: "a create carrying every option container",
            domain: "in-flight-baseline",
            engine_version: "OpenSearch_2.11",
            release: "OpenSearch_2_11_R20260127",
            body: baseline_create("in-flight-baseline"),
        },
        Row {
            case: "a multi-node cluster with dedicated masters",
            domain: "in-flight-cluster",
            engine_version: "OpenSearch_2.19",
            release: "OpenSearch_2_19_R20260929",
            body: json!({
                "EngineVersion": "OpenSearch_2.19",
                "ClusterConfig": {
                    "InstanceType": "r6g.large.search",
                    "InstanceCount": 3,
                    "DedicatedMasterEnabled": true,
                    "DedicatedMasterType": "r6g.large.search",
                    "DedicatedMasterCount": 3,
                },
                "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 20 },
            }),
        },
        Row {
            case: "a domain on the legacy Elasticsearch line",
            domain: "in-flight-legacy",
            engine_version: "Elasticsearch_7.10",
            release: "R20240723",
            body: json!({
                "EngineVersion": "Elasticsearch_7.10",
                "SnapshotOptions": { "AutomatedSnapshotStartHour": 7 },
            }),
        },
    ]
}

/// Everything a `DomainStatus` says about WHERE the domain is: whether it is processing
/// configuration changes, the lifecycle status it is in, the status of the change in flight,
/// whether a data address is published, whether the properties being applied are enumerated,
/// and the service software release its nodes run.
#[derive(Debug, PartialEq, Eq)]
struct Descriptor {
    processing: Option<bool>,
    processing_status: Option<String>,
    config_change_status: Option<String>,
    endpoint_published: bool,
    properties_enumerated: bool,
    service_software_version: Option<String>,
}

/// The [`Descriptor`] view of a `DomainStatus`.
fn descriptor(status: &Value) -> Descriptor {
    Descriptor {
        processing: status["Processing"].as_bool(),
        processing_status: status["DomainProcessingStatus"].as_str().map(str::to_string),
        config_change_status: status["ChangeProgressDetails"]["ConfigChangeStatus"]
            .as_str()
            .map(str::to_string),
        endpoint_published: status["Endpoint"]
            .as_str()
            .is_some_and(|address| !address.is_empty())
            || status["Endpoints"]
                .as_object()
                .is_some_and(|hosts| !hosts.is_empty()),
        properties_enumerated: status["ModifyingProperties"]
            .as_array()
            .is_some_and(|list| !list.is_empty()),
        service_software_version: status["ServiceSoftwareOptions"]["CurrentVersion"]
            .as_str()
            .map(str::to_string),
    }
}

/// What a read taken while the provisioning is in flight reports: the domain processing its
/// configuration under the `Creating` status, the change accepted and waiting for the cluster,
/// no address published, the properties being applied enumerated, and no service software
/// version for a cluster that has no node to run any.
fn being_provisioned() -> Descriptor {
    Descriptor {
        processing: Some(true),
        processing_status: Some(PROCESSING_STATUS_CREATING.to_string()),
        config_change_status: Some(CONFIG_CHANGE_PENDING.to_string()),
        endpoint_published: false,
        properties_enumerated: true,
        service_software_version: Some(String::new()),
    }
}

/// What the same read reports once the span has passed: nothing in flight, the change landed,
/// an address published, nothing being modified any more, and the release built for the engine
/// version the domain runs.
fn provisioned(release: &str) -> Descriptor {
    Descriptor {
        processing: Some(false),
        processing_status: Some(PROCESSING_STATUS_ACTIVE.to_string()),
        config_change_status: Some(CONFIG_CHANGE_COMPLETED.to_string()),
        endpoint_published: true,
        properties_enumerated: false,
        service_software_version: Some(release.to_string()),
    }
}

/// `CreateDomain` for a row, asserting it was accepted.
async fn create(emulator: &Emulator, row: &Row) {
    let mut body = row.body.clone();
    body["DomainName"] = json!(row.domain);
    let answer = emulator.create(body).await;
    assert_eq!(
        answer.status, 200,
        "case {}: expected 200 from CreateDomain, got {} with {:?}",
        row.case, answer.status, answer.body
    );
}

/// The `DomainStatus` `DescribeDomain` reports for a row's domain.
async fn describe(emulator: &Emulator, row: &Row) -> Value {
    let answer = emulator.describe(row.domain).await;
    assert_eq!(
        answer.status, 200,
        "case {}: expected 200 from DescribeDomain, got {} with {:?}",
        row.case, answer.status, answer.body
    );
    answer.body["DomainStatus"].clone()
}

/// Whether `text` is content in JSON format — a document or a list — which is what decides
/// which `PropertyValueType` the property carrying it is classified as.
fn json_content(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .is_ok_and(|document| document.is_object() || document.is_array())
}

/// RULE: every member of the descriptor a read answers while a domain's provisioning is in
/// flight reports the in-flight state, and every one of them reports the settled state once
/// the span the clock owes that provisioning has passed.
#[tokio::test]
async fn one_read_of_a_domain_being_provisioned_is_coherent_across_every_member() {
    let emulator = Emulator::new();
    let rows = rows();

    // Every row's domain is created first, so the provisioning the clock owes them runs
    // alongside rather than one row after another.
    for row in &rows {
        create(&emulator, row).await;
        // The case is about the projection, not about how fast the host runs, so the record is
        // held resting in the state the create left it in — for the span work on a domain is
        // owed, which the wait below then lands.
        provisioning_in_flight(&emulator, row.domain);
    }

    for row in &rows {
        let case = row.case;
        let status = describe(&emulator, row).await;
        let read = descriptor(&status);
        assert_eq!(
            read,
            being_provisioned(),
            "case {case} ({}): expected one coherent in-progress descriptor, got {read:?}",
            row.engine_version
        );

        // "Information about the domain properties that are currently being modified": one
        // entry per property the change is establishing, each naming the value it is moving to,
        // carrying the empty active value a property that had none before reports, and
        // classified by the kind of value that text is.
        let properties = status["ModifyingProperties"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case}: expected ModifyingProperties, got {status:?}"));
        for entry in properties {
            let name = string_member(entry, "Name", case);
            let pending = string_member(entry, "PendingValue", case);
            let expected_type = if json_content(&pending) {
                STRINGIFIED_JSON
            } else {
                PLAIN_TEXT
            };
            assert_eq!(
                (
                    name.is_empty(),
                    string_member(entry, "ActiveValue", case).as_str(),
                    string_member(entry, "ValueType", case).as_str(),
                ),
                (false, "", expected_type),
                "case {case} ({name}): expected a named property with no active value and the \
                 classification of the value it is moving to, got {entry:?}"
            );
        }

        // A read reports the domain; it does not move it on: the next caller sees the same
        // in-progress descriptor and the same properties.
        let again = describe(&emulator, row).await;
        assert_eq!(
            descriptor(&again),
            read,
            "case {case}: expected a second read to report the same in-progress descriptor, got \
             {again:?}"
        );
        assert_eq!(
            again["ModifyingProperties"].as_array(),
            Some(properties),
            "case {case}: expected a second read to enumerate the same properties, got {:?}",
            again["ModifyingProperties"]
        );
    }

    // And the settled half of every row, read once the condition a client polls for has held.
    for row in &rows {
        let case = row.case;
        let settled = settled_domain(&emulator, row.domain).await;
        let read = descriptor(&settled);
        assert_eq!(
            read,
            provisioned(row.release),
            "case {case} ({}): once the span has passed the domain reports itself provisioned on \
             the release built for the engine version it runs, got {read:?}",
            row.engine_version
        );
        // The release reported is the one built for the engine version this domain RUNS, so
        // the version the row names has to be the version the domain came up on.
        assert_eq!(
            settled["EngineVersion"].as_str(),
            Some(row.engine_version),
            "case {case}: expected the domain to run {}, got {:?}",
            row.engine_version,
            settled["EngineVersion"]
        );
    }
}
