// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH requirement a zone-aware cluster's refused data-node count is
//! stated with: the one the number of Availability Zones it asks to be placed in publishes,
//! and not another zone count's.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The harness comes from [`super::domain_lifecycle`];
//! this suite adds no second copy of it.
//!
//! The rule under test: `ClusterConfig$ZoneAwarenessEnabled` "indicates whether multiple
//! Availability Zones are enabled", `ClusterConfig$InstanceCount` is the "number of data
//! nodes in the cluster" and `ZoneAwarenessConfig$AvailabilityZoneCount` is "the number of
//! zones that you want the domain to use. Valid values are `2` and `3`"
//! (`smithy_query(query="shape",shape="ClusterConfig,ZoneAwarenessConfig")`) — so a
//! zone-aware cluster's data nodes have to spread as whole nodes per zone, which means the
//! count has to be a whole MULTIPLE of the zone count, and a count that is not is refused
//! with the modelled `ValidationException` (HTTP 400) stating the requirement THAT ZONE
//! COUNT publishes: a two-zone deployment publishes only its evenness requirement, so every
//! count it cannot spread — a count below two among them — is told to choose an even number,
//! while a three-zone deployment publishes a floor of one node per zone as well and states
//! that minimum for a count short of it. A zone count the service does not place a cluster
//! in is refused for the count itself before any spread is judged.
//!
//! So what this suite spans is the ZONE COUNT and the node count together: every count a
//! two-zone deployment cannot spread (below the zone count and above it), the counts it can,
//! both bounds of the published zone range and one zone count on either side of them, on
//! both paths that configure a domain's cluster.

use serde_json::{json, Value};

use super::domain_lifecycle::{
    error_code, settled_domain, Answer, Emulator, PREFIX, RECORDED_NOT_FOUND_STATUS,
};

/// The instance type every row provisions its data nodes on — one the service offers, held
/// constant so the only things varying across rows are the zone count and the node count.
const INSTANCE_TYPE: &str = "m5.large.search";

/// The sentence a broken spread requirement is stated in: `requirement` is what the
/// deployment's data-node count has to be and `zones_word` the zone count in English words.
/// Restated here rather than imported from the service, so changing it in the service fails
/// this suite instead of being asserted against itself.
fn sentence(requirement: &str, zones_word: &str) -> String {
    format!(
        "You must choose {requirement} data nodes for a {zones_word} Availability Zone \
         deployment"
    )
}

/// The sentence a zone count outside the published range is refused with, naming the counts
/// the service does place a cluster in.
fn unsupported_zones(zones: i64) -> String {
    format!("Unsupported AvailabilityZoneCount: {zones}, allowed values are: [2, 3]")
}

/// A zone-aware `ClusterConfig` of `nodes` data nodes placed in `zones` Availability Zones,
/// naming the zone count where `zones` is `Some` and leaving it to the service otherwise.
fn cluster(zones: Option<i64>, nodes: i64) -> Value {
    let mut config = json!({
        "InstanceType": INSTANCE_TYPE,
        "InstanceCount": nodes,
        "ZoneAwarenessEnabled": true,
    });
    if let Some(zones) = zones {
        config["ZoneAwarenessConfig"] = json!({ "AvailabilityZoneCount": zones });
    }
    config
}

/// Assert one answer is the refusal of this class, stating `expected`.
fn assert_refused(answer: &Answer, case: &str, expected: &str) {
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
        "case {case}: expected the sentence the zone count publishes, got {actual:?}"
    );
}

/// Assert `name` was never minted: neither the domain's own reader nor the account's list of
/// domain names knows it.
async fn assert_absent(emulator: &Emulator, name: &str, case: &str) {
    let read = emulator.describe(name).await;
    assert_eq!(
        read.status, RECORDED_NOT_FOUND_STATUS,
        "case {case}: a refused create stores no domain, got {} {:?}",
        read.status, read.body
    );
    let listed = emulator
        .call("GET", &format!("{PREFIX}/domain"), None)
        .await;
    let names = listed.body["DomainNames"].as_array().cloned().unwrap_or_default();
    assert!(
        !names
            .iter()
            .any(|entry| entry["DomainName"].as_str() == Some(name)),
        "case {case}: a refused create leaves the name out of the account's domains, got \
         {names:?}"
    );
}

#[tokio::test]
async fn every_count_a_two_zone_deployment_cannot_spread_is_told_to_choose_an_even_number() {
    let emulator = Emulator::new();

    // Every count a two-zone deployment cannot spread, among the smallest a caller asks
    // for: the odd ones, which include the count BELOW the zone count. Each is run with the
    // zone count named and with it left to the service, which places a zone-aware cluster
    // in the fewest zones multiple zones can mean.
    for nodes in [1, 3, 5, 7, 9, 11] {
        for (label, zones) in [("named", Some(2)), ("defaulted", None)] {
            let name = format!("two-zone-{label}-{nodes}");
            let case = format!("CreateDomain({name}, {nodes} nodes over two {label} zones)");
            let answer = emulator
                .create(json!({ "DomainName": name, "ClusterConfig": cluster(zones, nodes) }))
                .await;
            assert_refused(&answer, &case, &sentence("an even number of", "two"));
            assert_absent(&emulator, &name, &case).await;
        }
    }
}

#[tokio::test]
async fn a_count_a_two_zone_deployment_spreads_is_served_and_reads_back() {
    let emulator = Emulator::new();

    // The counterparts of the refused counts: the even ones, which spread as whole nodes per
    // zone. Read back through the service's own `DescribeDomain`, so the topology asserted is
    // the stored one and not the echoed request.
    for nodes in [2, 4, 6] {
        let name = format!("two-zone-served-{nodes}");
        let case = format!("CreateDomain({name}, {nodes} nodes over two zones)");
        let requested = cluster(Some(2), nodes);
        let answer = emulator
            .create(json!({ "DomainName": name, "ClusterConfig": requested.clone() }))
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected the topology to be provisioned, got {} {:?}",
            answer.status, answer.body
        );

        let stored = emulator.describe(&name).await.body["DomainStatus"]["ClusterConfig"].clone();
        for member in ["InstanceCount", "ZoneAwarenessEnabled", "ZoneAwarenessConfig"] {
            assert_eq!(
                &stored[member], &requested[member],
                "case DescribeDomain({name}): expected the stored cluster to carry {member}, \
                 got {stored:?}"
            );
        }
    }
}

/// One row of the per-zone-count table: the zone count, the node count asked for, and the
/// sentence that pairing is refused with.
struct Row {
    zones: i64,
    nodes: i64,
    expected: String,
}

/// The sentence each zone count publishes, over the counts it cannot spread and over zone
/// counts the service does not place a cluster in at all.
///
/// The zone counts are the published values of `ZoneAwarenessConfig$AvailabilityZoneCount`
/// ("valid values are `2` and `3`") — both bounds of that range — plus one count below the
/// lower bound and one above the upper, which name no supported placement.
fn rows() -> Vec<Row> {
    let mut rows = Vec::new();
    for nodes in [1, 3] {
        rows.push(Row {
            zones: 2,
            nodes,
            expected: sentence("an even number of", "two"),
        });
    }
    for (nodes, requirement) in [
        (1, "a minimum of three"),
        (2, "a minimum of three"),
        (4, "a multiple of three"),
        (5, "a multiple of three"),
    ] {
        rows.push(Row {
            zones: 3,
            nodes,
            expected: sentence(requirement, "three"),
        });
    }
    for zones in [1, 4] {
        rows.push(Row {
            zones,
            nodes: 1,
            expected: unsupported_zones(zones),
        });
    }
    rows
}

#[tokio::test]
async fn each_zone_count_states_the_requirement_it_publishes() {
    let emulator = Emulator::new();

    for row in rows() {
        let name = format!("zone-rule-{}-{}", row.zones, row.nodes);
        let case = format!(
            "CreateDomain({name}, {} nodes over {} zones)",
            row.nodes, row.zones
        );
        let answer = emulator
            .create(json!({
                "DomainName": name,
                "ClusterConfig": cluster(Some(row.zones), row.nodes),
            }))
            .await;
        assert_refused(&answer, &case, &row.expected);
        assert_absent(&emulator, &name, &case).await;
    }
}

#[tokio::test]
async fn an_update_of_a_two_zone_cluster_states_the_same_requirement_and_changes_nothing() {
    let emulator = Emulator::new();

    let name = "two-zone-update";
    let created = emulator
        .create(json!({ "DomainName": name, "ClusterConfig": cluster(Some(2), 4) }))
        .await;
    assert_eq!(
        created.status, 200,
        "case CreateDomain({name}): expected 200, got {} {:?}",
        created.status, created.body
    );
    // The service applies one change of a domain at a time, so the change the create started
    // has to have landed before an update can start another: this waits for THAT condition
    // rather than for a fixed stretch of time.
    settled_domain(&emulator, name).await;

    for nodes in [1, 3, 5] {
        let case = format!("UpdateDomainConfig({name}, {nodes} nodes over two zones)");
        let answer = emulator
            .update_config(name, json!({ "ClusterConfig": cluster(Some(2), nodes) }))
            .await;
        assert_refused(&answer, &case, &sentence("an even number of", "two"));

        let stored = emulator.describe_config(name).await;
        assert_eq!(
            stored.body["DomainConfig"]["ClusterConfig"]["Options"]["InstanceCount"],
            json!(4),
            "case {case}: a refused update leaves the stored cluster alone, got {:?}",
            stored.body["DomainConfig"]["ClusterConfig"]
        );
    }
}
