// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH requirement the refusal of an under-provisioned
//! three-Availability-Zone cluster states: the FLOOR that topology takes, not the
//! divisibility requirement a count already at or above that floor is held to.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The harness comes from [`super::domain_lifecycle`];
//! this suite adds no second copy of it.
//!
//! The rule under test: a zone-aware cluster's data-node count
//! (`ClusterConfig$InstanceCount`, "number of data nodes in the cluster") is judged against
//! the requirements the number of Availability Zones it is placed in publishes
//! (`ZoneAwarenessConfig$AvailabilityZoneCount`, "valid values are `2` and `3`" —
//! `smithy_query(query="shape",shape="ClusterConfig,ZoneAwarenessConfig")`), and the
//! `ValidationException` (HTTP 400) states the requirement that count actually breaks. A
//! three-zone deployment asked for with fewer data nodes than one per zone is short of that
//! topology's FLOOR, so the sentence states the minimum it takes, with the zone count
//! spelled as an English word; a count at or above the floor that does not spread evenly
//! across the zones is short of a whole spread instead, so the sentence states the
//! divisibility requirement. The two sentences are not interchangeable: a client repairing
//! its request is told to raise the count to the floor in the first case and to a whole
//! multiple in the second.
//!
//! What this suite varies, which the spread table of [`super::zone_aware_data_node_spread`]
//! holds constant, is the REST of the request the topology is asked for inside: the bare
//! cluster alone, a named engine version with a volume, a cluster behind dedicated master
//! nodes, and a whole baseline configuration. The sentence follows from the topology, so no
//! other container of the request may change which requirement is stated. Across the counts
//! it spans every count below the floor, the floor itself (which is served and reads back),
//! and counts above it that do not divide — which must state the OTHER requirement — on
//! both paths that configure a domain's cluster.

use serde_json::{json, Value};

use super::domain_lifecycle::{
    baseline_create, error_code, settled_domain, Answer, Emulator, RECORDED_NOT_FOUND_STATUS,
};

/// The sentence AWS states the three-zone FLOOR in, as recorded for this error class:
/// fixed text with the zone count spelled out, and nothing of the request in it. Restated
/// here rather than imported from the service, so changing it in the service fails this
/// suite instead of being asserted against itself.
const FLOOR_SENTENCE: &str =
    "You must choose a minimum of three data nodes for a three Availability Zone deployment";

/// The sentence the OTHER requirement of the same topology is stated in — the one a count
/// at or above the floor that does not divide by the zone count breaks.
const SPREAD_SENTENCE: &str =
    "You must choose a multiple of three data nodes for a three Availability Zone deployment";

/// How many Availability Zones every cluster below asks to be placed in, and therefore how
/// many data nodes the deployment takes at the least: one per zone.
const ZONES: i64 = 3;

/// The instance type the rows provision their data nodes on where they do not name their
/// own — one the service offers for the engine release a request naming no version runs.
const INSTANCE_TYPE: &str = "m5.large.search";

/// A three-zone, zone-aware `ClusterConfig` of `nodes` data nodes on `instance_type`.
fn three_zone_cluster(instance_type: &str, nodes: i64) -> Value {
    json!({
        "InstanceType": instance_type,
        "InstanceCount": nodes,
        "ZoneAwarenessEnabled": true,
        "ZoneAwarenessConfig": { "AvailabilityZoneCount": ZONES },
    })
}

/// One row: what makes it differ from its siblings, and the whole `CreateDomain` body it
/// asks the topology for — the dimension this suite spans is everything in that body OTHER
/// than the cluster's topology.
struct Row {
    case: &'static str,
    body: Value,
}

/// The requests asking for a three-zone deployment with fewer data nodes than it takes,
/// each inside a different surrounding configuration.
///
/// `nodes` is the count the row asks for; the rows below cover EVERY count below the floor
/// of three — one data node and two — so none of them is a single recorded shape.
fn under_provisioned_rows() -> Vec<Row> {
    vec![
        Row {
            case: "the bare cluster alone, two data nodes",
            body: json!({
                "DomainName": "floor-bare",
                "ClusterConfig": three_zone_cluster(INSTANCE_TYPE, 2),
            }),
        },
        Row {
            case: "a named engine version and a volume, one data node",
            body: json!({
                "DomainName": "floor-volume",
                "EngineVersion": "OpenSearch_2.11",
                "ClusterConfig": three_zone_cluster("t3.small.search", 1),
                "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 20 },
            }),
        },
        Row {
            case: "data nodes behind dedicated master nodes, two data nodes",
            body: json!({
                "DomainName": "floor-masters",
                "ClusterConfig": {
                    "InstanceType": INSTANCE_TYPE,
                    "InstanceCount": 2,
                    "ZoneAwarenessEnabled": true,
                    "ZoneAwarenessConfig": { "AvailabilityZoneCount": ZONES },
                    "DedicatedMasterEnabled": true,
                    "DedicatedMasterType": INSTANCE_TYPE,
                    "DedicatedMasterCount": 3,
                },
            }),
        },
        Row {
            case: "a whole baseline configuration, one data node",
            body: {
                let mut body = baseline_create("floor-baseline");
                body["ClusterConfig"] = three_zone_cluster("r6g.large.search", 1);
                body
            },
        },
    ]
}

/// Assert one answer is the refusal of this class, stating `expected` and nothing of the
/// count the caller sent.
fn assert_states(answer: &Answer, case: &str, expected: &str) {
    assert_eq!(
        answer.status, 400,
        "case {case}: expected HTTP 400, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        error_code(answer),
        "ValidationException",
        "case {case}: expected the modelled validation refusal, got {:?}",
        answer.body
    );
    let actual = answer.body["message"].as_str().unwrap_or_default();
    assert_eq!(
        actual, expected,
        "case {case}: expected the sentence stating the broken requirement, got {actual:?}"
    );
    // The zone count is named in words and the count the caller sent is not restated, so no
    // figure of the request reaches the sentence.
    assert!(
        !actual.chars().any(|ch| ch.is_ascii_digit()),
        "case {case}: expected a sentence interpolating no count, got {actual:?}"
    );
}

#[tokio::test]
async fn a_three_zone_cluster_below_its_floor_is_held_to_the_minimum_whatever_else_it_asks_for() {
    let emulator = Emulator::new();

    for row in under_provisioned_rows() {
        let name = row.body["DomainName"]
            .as_str()
            .expect("every row names its domain")
            .to_owned();
        let case = format!("CreateDomain({name}, {})", row.case);
        let answer = emulator.create(row.body).await;
        assert_states(&answer, &case, FLOOR_SENTENCE);

        // The requirement a count below the floor breaks is the floor, so the sentence may
        // not state the divisibility requirement of the same topology.
        let actual = answer.body["message"].as_str().unwrap_or_default();
        assert_ne!(
            actual, SPREAD_SENTENCE,
            "case {case}: a count short of one node per zone is short of the floor, not of a \
             whole spread, got {actual:?}"
        );

        // A refused create mints nothing: the name is still free of any record.
        let read = emulator.describe(&name).await;
        assert_eq!(
            read.status, RECORDED_NOT_FOUND_STATUS,
            "case {case}: a refused create stores no domain, got {} {:?}",
            read.status, read.body
        );
    }
}

#[tokio::test]
async fn the_floor_itself_is_served_and_reads_back() {
    let emulator = Emulator::new();

    // One node per zone is the floor: the smallest count the topology admits, and the
    // bound the counts above refuse for the other reason. Read back through the service's
    // own `DescribeDomain`, so the topology is the stored one and not the echoed request.
    let name = "floor-exactly";
    let cluster = three_zone_cluster(INSTANCE_TYPE, ZONES);
    let answer = emulator
        .create(json!({ "DomainName": name, "ClusterConfig": cluster.clone() }))
        .await;
    assert_eq!(
        answer.status, 200,
        "case CreateDomain({name}, one node per zone): expected the topology to be \
         provisioned, got {} {:?}",
        answer.status, answer.body
    );

    let stored = emulator.describe(name).await.body["DomainStatus"]["ClusterConfig"].clone();
    for member in ["InstanceCount", "ZoneAwarenessEnabled", "ZoneAwarenessConfig"] {
        assert_eq!(
            &stored[member], &cluster[member],
            "case DescribeDomain({name}): expected the stored cluster to carry {member}, got \
             {stored:?}"
        );
    }
}

#[tokio::test]
async fn a_count_above_the_floor_that_does_not_spread_states_the_other_requirement() {
    let emulator = Emulator::new();

    // Just past the floor, and past the next whole spread: the counts above the bound that
    // are not a whole multiple of the zone count.
    for nodes in [ZONES + 1, ZONES + 2, ZONES * 2 + 1, ZONES * 2 + 2] {
        let name = format!("floor-above-{nodes}");
        let case = format!("CreateDomain({name}, {nodes} nodes over {ZONES} zones)");
        let answer = emulator
            .create(json!({
                "DomainName": name,
                "ClusterConfig": three_zone_cluster(INSTANCE_TYPE, nodes),
            }))
            .await;
        assert_states(&answer, &case, SPREAD_SENTENCE);
    }
}

#[tokio::test]
async fn an_update_below_the_floor_is_held_to_the_same_minimum_and_keeps_the_stored_cluster() {
    let emulator = Emulator::new();

    // The same rule governs the other path that configures a domain's cluster, judged on
    // the record the update would leave behind.
    let name = "floor-update";
    let created = emulator
        .create(json!({
            "DomainName": name,
            "ClusterConfig": three_zone_cluster(INSTANCE_TYPE, ZONES * 2),
        }))
        .await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({name}): expected 200, got {} {:?}",
        created.status, created.body
    );
    // The service applies one change of a domain at a time, so the change the create
    // started has to have landed before an update can start another: this waits for THAT
    // condition rather than for a fixed stretch of time.
    settled_domain(&emulator, name).await;

    for nodes in [1, 2] {
        let case = format!("UpdateDomainConfig({name}, {nodes} nodes over {ZONES} zones)");
        let answer = emulator
            .update_config(
                name,
                json!({ "ClusterConfig": three_zone_cluster(INSTANCE_TYPE, nodes) }),
            )
            .await;
        assert_states(&answer, &case, FLOOR_SENTENCE);

        let stored = emulator.describe_config(name).await;
        assert_eq!(
            stored.body["DomainConfig"]["ClusterConfig"]["Options"]["InstanceCount"],
            json!(ZONES * 2),
            "case {case}: a refused update leaves the stored cluster alone, got {:?}",
            stored.body["DomainConfig"]["ClusterConfig"]
        );
    }
}
