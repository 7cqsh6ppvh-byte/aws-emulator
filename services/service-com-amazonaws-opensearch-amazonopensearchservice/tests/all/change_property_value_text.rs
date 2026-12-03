// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the value TEXT a configuration change states for each property it
//! is applying: `ChangeProgressStatusDetails$PendingProperties` while the change is in
//! flight, and `$CompletedProperties` once the clock has made it due.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees. The harness comes from [`super::domain_lifecycle`]; this suite adds no second copy
//! of it.
//!
//! The rule under test: a change states each property it applies as `<Name> : <value>`,
//! where the value of a LEAF property of the cluster's topology is the one-property JSON
//! DOCUMENT the service applies for that property — the single-member object keyed by the
//! leaf member's own name for a direct value, the member's own document where its value is
//! one, and the EMPTY document for a leaf the domain holds no value for — and the value of a
//! container the domain holds nothing in is that same empty document rather than empty text.
//! So a client that splits an entry on `" : "` and JSON-parses the right-hand side reads an
//! object for every leaf of the topology, and can tell a leaf with no value from one set to
//! an empty text. `CompletedProperties` is composed the same way, so the entries a change
//! reported as pending are the entries it reports as completed.
//!
//! The leaf names are `ClusterConfig`'s own modelled members
//! (`smithy_query(query="shape",shape="com.amazonaws.opensearch#ClusterConfig")`); the rows
//! below exercise a set of topologies rather than one, because the rule is about how a
//! property's value is composed whatever the domain holds: a single-node cluster that leaves
//! most leaves unset, a dedicated-master cluster with zone awareness, a warm-tier cluster
//! that sets the leaves the others leave unset, and a cluster with a tag beside one with
//! none.

use serde_json::{json, Value};

use super::domain_lifecycle::{
    provisioning_in_flight, settled_domain, Emulator, PREFIX,
};

/// What separates a property's name from the value it is being set to.
const SEPARATOR: &str = " : ";

/// The JSON document with nothing in it, as a change states it for a property the domain
/// holds no value for.
const EMPTY_DOCUMENT: &str = "{}";

/// The block whose leaves a change states as one-property documents, and the path separator
/// it names them by.
const CLUSTER_BLOCK: &str = "ClusterConfig.";

/// The leaves of the cluster's topology whose values are themselves structures
/// (`ClusterConfig$ColdStorageOptions` is the one member of that shape that is), so their
/// one-property document is the member's own document rather than an object naming the
/// member.
const STRUCTURE_LEAVES: [&str; 1] = ["ColdStorageOptions"];

/// One create to make: the case it stands for and the body to send, less the domain name.
///
/// The rows differ along the topology the change applies — which leaves hold a value and
/// which hold none — and along whether the domain carries a tag, because the empty-document
/// rule covers a container the domain holds nothing in as well as a leaf it holds no value
/// for.
fn rows() -> Vec<(&'static str, Value)> {
    vec![
        (
            "a single-node cluster with no tag",
            json!({
                "ClusterConfig": {
                    "InstanceType": "t3.small.search",
                    "InstanceCount": 1,
                    "DedicatedMasterEnabled": false,
                    "ZoneAwarenessEnabled": false,
                },
                "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp2", "VolumeSize": 10 },
            }),
        ),
        (
            "a dedicated-master cluster with zone awareness and a tag",
            json!({
                "ClusterConfig": {
                    "InstanceType": "r6g.large.search",
                    "InstanceCount": 2,
                    "DedicatedMasterEnabled": true,
                    "DedicatedMasterType": "r6g.large.search",
                    "DedicatedMasterCount": 3,
                    "ZoneAwarenessEnabled": true,
                    "ZoneAwarenessConfig": { "AvailabilityZoneCount": 2 },
                },
                "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 20 },
                "TagList": [{ "Key": "team", "Value": "search" }],
            }),
        ),
        (
            "a cluster with a warm tier and a cold tier",
            json!({
                "ClusterConfig": {
                    "InstanceType": "r6g.large.search",
                    "InstanceCount": 2,
                    "DedicatedMasterEnabled": true,
                    "DedicatedMasterType": "r6g.large.search",
                    "DedicatedMasterCount": 3,
                    "WarmEnabled": true,
                    "WarmType": "ultrawarm1.medium.search",
                    "WarmCount": 2,
                    "ColdStorageOptions": { "Enabled": true },
                    "ZoneAwarenessEnabled": false,
                },
                "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 20 },
            }),
        ),
    ]
}

/// `CreateDomain` with `body` under `name`, asserting it was accepted.
async fn created(emulator: &Emulator, name: &str, body: &Value) {
    let mut request = body.clone();
    request["DomainName"] = json!(name);
    let answer = emulator.create(request.clone()).await;
    assert_eq!(
        answer.status, 200,
        "case CreateDomain({name:?}, {request}): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    // What this suite reads is the change the create is APPLYING, in flight for as long as
    // the domain's provisioning is: the record is left resting in that state rather than
    // racing the call that settles it.
    provisioning_in_flight(emulator, name);
}

/// The `ChangeProgressStatus` `DescribeDomainChangeProgress` reports for `name`.
async fn progress(emulator: &Emulator, name: &str) -> Value {
    let answer = emulator
        .call(
            "GET",
            &format!("{PREFIX}/opensearch/domain/{name}/progress"),
            None,
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case DescribeDomainChangeProgress({name:?}): expected 200, got {} with {:?}",
        answer.status, answer.body
    );
    answer.body["ChangeProgressStatus"].clone()
}

/// The `<Name> : <value>` entries the property list `member` of `progress` carries.
fn entries(progress: &Value, member: &str, case: &str) -> Vec<String> {
    progress[member]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: expected a list {member}, got {progress:?}"))
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case}: expected strings in {member}, got {progress:?}")
                })
                .to_owned()
        })
        .collect()
}

/// Assert every entry of `listed` composes its value the way the rule states, naming the
/// case and the entry on each failure.
fn assert_value_texts(listed: &[String], case: &str) {
    assert!(
        !listed.is_empty(),
        "case {case}: the change a create starts reports the properties it applies, got \
         {listed:?}"
    );
    for entry in listed {
        let (name, text) = entry.split_once(SEPARATOR).unwrap_or_else(|| {
            panic!("case {case}: expected a `<Name> : <value>` entry, got {entry:?}")
        });
        let Some(leaf) = name.strip_prefix(CLUSTER_BLOCK) else {
            // A container the domain holds nothing in is the empty document, never empty
            // text: a caller cannot tell the two apart from a blank right-hand side.
            assert!(
                !text.is_empty(),
                "case {case} ({name}): expected a value, or the empty document where the \
                 domain holds nothing, got {entry:?}"
            );
            continue;
        };
        // Every leaf of the topology JSON-parses to an object, which is what the sibling
        // `PropertyValueType` classification invites a client to do.
        let document: Value = serde_json::from_str(text).unwrap_or_else(|error| {
            panic!("case {case} ({name}): expected a JSON document, got {entry:?} ({error})")
        });
        let members = document.as_object().unwrap_or_else(|| {
            panic!("case {case} ({name}): expected a JSON object, got {entry:?}")
        });
        if members.is_empty() {
            // The domain holds no value for the leaf: the empty document says so.
            assert_eq!(
                text, EMPTY_DOCUMENT,
                "case {case} ({name}): expected the empty document, got {entry:?}"
            );
            continue;
        }
        if STRUCTURE_LEAVES.contains(&leaf) {
            // The member's value is itself a document, which states what is applied for it.
            continue;
        }
        let named: Vec<&String> = members.keys().collect();
        assert_eq!(
            named,
            vec![&leaf.to_string()],
            "case {case} ({name}): expected the one-member object naming the leaf, got \
             {entry:?}"
        );
    }
}

#[tokio::test]
async fn every_leaf_of_the_topology_a_change_applies_is_a_one_property_document() {
    let emulator = Emulator::new();
    for (index, (case, body)) in rows().into_iter().enumerate() {
        let name = format!("change-text-{index}");
        created(&emulator, &name, &body).await;
        let in_flight = progress(&emulator, &name).await;
        let pending = entries(&in_flight, "PendingProperties", case);
        assert_value_texts(&pending, case);

        // The leaf the request SET carries the value it set, inside that document; the
        // leaves it left out are the empty document. Both are read off the request, so no
        // row names a value of its own.
        let cluster = body["ClusterConfig"].as_object().cloned().unwrap_or_default();
        for (leaf, value) in &cluster {
            if STRUCTURE_LEAVES.contains(&leaf.as_str()) || leaf == "ZoneAwarenessConfig" {
                // The cold-storage document is asserted above, and the zone-awareness
                // configuration travels with the topology rather than as a property of its
                // own.
                continue;
            }
            let expected = format!(
                "{CLUSTER_BLOCK}{leaf}{SEPARATOR}{}",
                json!({ leaf.as_str(): value })
            );
            assert!(
                pending.contains(&expected),
                "case {case} ({leaf}): expected {expected:?} among {pending:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_leaf_the_domain_holds_no_value_for_is_the_empty_document() {
    let emulator = Emulator::new();
    for (index, (case, body)) in rows().into_iter().enumerate() {
        let name = format!("change-unset-{index}");
        created(&emulator, &name, &body).await;
        let in_flight = progress(&emulator, &name).await;
        let pending = entries(&in_flight, "PendingProperties", case);
        let cluster = body["ClusterConfig"].as_object().cloned().unwrap_or_default();

        // Every leaf of the topology the request did NOT name, and that the service does not
        // fill in for it, is reported as the empty document — not as empty text. The leaves
        // the service does fill in (whether a dedicated master, a warm tier or
        // zone awareness is on) carry the toggle it set.
        for leaf in ["DedicatedMasterCount", "DedicatedMasterType", "WarmCount", "WarmType"] {
            if cluster.contains_key(leaf) {
                continue;
            }
            let expected = format!("{CLUSTER_BLOCK}{leaf}{SEPARATOR}{EMPTY_DOCUMENT}");
            assert!(
                pending.contains(&expected),
                "case {case} ({leaf}): expected {expected:?} among {pending:?}"
            );
        }

        // And the tag set of a domain created with no tag is the empty document too, where a
        // domain carrying one states the map of the tags the create carried.
        let tags = body["TagList"].as_array().cloned().unwrap_or_default();
        let expected_tags = if tags.is_empty() {
            EMPTY_DOCUMENT.to_string()
        } else {
            let mut map = serde_json::Map::new();
            for tag in &tags {
                map.insert(
                    tag["Key"].as_str().unwrap_or_default().to_string(),
                    tag["Value"].clone(),
                );
            }
            Value::Object(map).to_string()
        };
        let entry = format!("TAGS{SEPARATOR}{expected_tags}");
        assert!(
            pending.contains(&entry),
            "case {case} (TAGS): expected {entry:?} among {pending:?}"
        );
    }
}

#[tokio::test]
async fn the_entries_a_change_reported_as_pending_are_the_ones_it_reports_completed() {
    let emulator = Emulator::new();
    for (index, (case, body)) in rows().into_iter().enumerate() {
        let name = format!("change-settled-text-{index}");
        created(&emulator, &name, &body).await;
        let pending = entries(&progress(&emulator, &name).await, "PendingProperties", case);

        // The clock, not the reader, lands the change: wait for the condition.
        settled_domain(&emulator, &name).await;
        let settled = progress(&emulator, &name).await;
        let completed = entries(&settled, "CompletedProperties", case);
        assert_value_texts(&completed, case);
        assert_eq!(
            completed, pending,
            "case {case}: the entries reported as pending are the entries reported as \
             completed, got {settled:?}"
        );
    }
}
