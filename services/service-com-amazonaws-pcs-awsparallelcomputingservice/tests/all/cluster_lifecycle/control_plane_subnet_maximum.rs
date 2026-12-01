// SPDX-License-Identifier: CC0-1.0

//! How many subnets a cluster's control plane may be placed in, driven over the awsJson1_0
//! wire through the same router the emulator serves from, on the harness
//! [`crate::cluster_lifecycle`] builds.
//!
//! RULE under test: a maximum a member's own DOCUMENTATION states is one the service
//! enforces, even when the member's modelled `@length` declares no upper bound. "PCS
//! currently supports only 1 subnet in this list"
//! (`smithy_query(query="shape",shape="NetworkingRequest")`, member `subnetIds`, whose
//! output counterpart `Networking$subnetIds` is worded in the singular too), while
//! `SubnetIdList` is modelled `@length(min: 1)` with no maximum — so a `CreateCluster`
//! naming more than one control-plane subnet is refused the modelled `ValidationException`
//! naming that member, in the framing every length ceiling of this service is stated in,
//! and persists nothing.
//!
//! The rows span what the rule generalises over: HOW MANY subnets a request names — the
//! documented maximum, one past it, a few past it, the generic stored-list ceiling and one
//! past that — and the member a list of ids is carried on, because the rule holds only where
//! the documentation states a maximum: a compute node group's `subnetIds` documents none
//! ("The list of subnet IDs where the compute node group launches instances",
//! `CreateComputeNodeGroupRequest$subnetIds`) and a cluster's `networking.securityGroupIds`
//! documents none either, so both still take many ids.
//!
//! Each test builds its own engine, and nothing here waits on the wall clock.

use serde_json::{json, Value};
use service_com_amazonaws_pcs_awsparallelcomputingservice::service::wire::CLIENT_ERROR_STATUS;
use service_com_amazonaws_pcs_awsparallelcomputingservice::state::{
    MAX_CONTROL_PLANE_SUBNET_IDS, MAX_STORED_LIST_ENTRIES,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::cluster_lifecycle::{call, create_cluster, create_compute_node_group, emulator};

/// A subnet id of the form `SubnetId`'s `@pattern` admits (`^subnet-\w{8,17}$`), distinct per
/// index so a list of them carries distinct values.
fn subnet(index: usize) -> String {
    format!("subnet-{index:017x}")
}

/// A security group id of the form `SecurityGroupId`'s `@pattern` admits (`^sg-\w{8,17}$`).
fn security_group(index: usize) -> String {
    format!("sg-{index:017x}")
}

/// `entries` distinct subnet ids.
fn subnets(entries: usize) -> Vec<String> {
    (0..entries).map(subnet).collect()
}

/// A `CreateCluster` request placing `name`'s control plane in `subnet_ids`.
fn create_cluster_over(name: &str, subnet_ids: &[String]) -> Value {
    let mut request = create_cluster(name, "SMALL");
    request["networking"]["subnetIds"] = json!(subnet_ids);
    request
}

/// The constraint clause a list longer than `maximum` failed, as this service states every
/// length ceiling.
fn length_clause(maximum: usize) -> String {
    format!("Member must have length less than or equal to {maximum}")
}

/// The names `ListClusters` reports, so a refused create can be shown to have stored
/// nothing.
async fn cluster_names(router: &MultiServiceRouter) -> Vec<String> {
    let (status, listed) = call(router, "ListClusters", &json!({"maxResults": 100})).await;
    assert_eq!(status, 200, "case ListClusters: got {status} with {listed}");
    listed["clusters"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| row["name"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: a control-plane subnet list at the documented maximum is served and persists, and
/// every longer list is refused, whatever its length.
#[tokio::test]
async fn a_cluster_is_created_over_at_most_the_documented_number_of_subnets() {
    let router = emulator();

    // (case, how many subnets the create names, whether it is served). The documented
    // maximum, one past it, a few past it, the generic stored-list ceiling and one past that.
    let rows: Vec<(String, usize, bool)> = vec![
        (
            format!("the documented maximum of {MAX_CONTROL_PLANE_SUBNET_IDS}"),
            MAX_CONTROL_PLANE_SUBNET_IDS,
            true,
        ),
        (
            "one subnet past the documented maximum".to_string(),
            MAX_CONTROL_PLANE_SUBNET_IDS + 1,
            false,
        ),
        ("three subnets".to_string(), 3, false),
        (
            "the generic stored-list ceiling".to_string(),
            MAX_STORED_LIST_ENTRIES,
            false,
        ),
        (
            "one past the generic stored-list ceiling".to_string(),
            MAX_STORED_LIST_ENTRIES + 1,
            false,
        ),
    ];

    let mut served: Vec<String> = Vec::new();
    for (index, (case, entries, is_served)) in rows.iter().enumerate() {
        let name = format!("Control-Plane-{index}");
        let placement = subnets(*entries);
        let (status, body) = call(
            &router,
            "CreateCluster",
            &create_cluster_over(&name, &placement),
        )
        .await;
        if *is_served {
            served.push(name.clone());
            assert_eq!(
                status, 200,
                "case {case:?}: expected the create to be served, got {status} with {body}"
            );
            assert_eq!(
                body["cluster"]["networking"]["subnetIds"],
                json!(placement),
                "case {case:?}: expected the placement to persist, got {body}"
            );
            // The create answers from the stored record, so the placement reads back.
            let (status, read) =
                call(&router, "GetCluster", &json!({"clusterIdentifier": &name})).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the cluster to read back, got {status} with {read}"
            );
            assert_eq!(
                read["cluster"]["networking"]["subnetIds"],
                json!(placement),
                "case {case:?}: expected the stored placement on the read back, got {read}"
            );
        } else {
            assert_eq!(
                (status, body["__type"].as_str()),
                (CLIENT_ERROR_STATUS, Some("ValidationException")),
                "case {case:?}: expected the create to be refused, got {status} with {body}"
            );
            let expected = format!(
                "1 validation error(s) detected: Value at 'networking.subnetIds' failed to \
                 satisfy constraint: {}",
                length_clause(MAX_CONTROL_PLANE_SUBNET_IDS)
            );
            assert_eq!(
                body["message"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected {expected:?}, got {body}"
            );
            // The same detail, structurally, for a client that does not parse the sentence.
            assert_eq!(
                body["reason"].as_str(),
                Some("fieldValidationFailed"),
                "case {case:?}: expected the field-validation reason, got {body}"
            );
            assert_eq!(
                body["fieldList"],
                json!([{
                    "name": "networking.subnetIds",
                    "message": length_clause(MAX_CONTROL_PLANE_SUBNET_IDS),
                }]),
                "case {case:?}: expected one fieldList entry naming the member, got {body}"
            );
            // Nothing the refused create named was stored.
            let (status, read) =
                call(&router, "GetCluster", &json!({"clusterIdentifier": &name})).await;
            assert_eq!(
                (status, read["__type"].as_str()),
                (CLIENT_ERROR_STATUS, Some("ResourceNotFoundException")),
                "case {case:?}: expected the cluster to be absent, got {status} with {read}"
            );
        }
        let held = cluster_names(&router).await;
        assert_eq!(
            held, served,
            "case {case:?}: expected only the served creates to have persisted, got {held:?}"
        );
    }
}

/// RULE, the other way round: a list member whose documentation states NO maximum is still
/// held only to the generic stored-list ceiling, so the documented bound is not applied
/// where it was not documented.
#[tokio::test]
async fn a_member_documenting_no_maximum_still_takes_many_ids() {
    let router = emulator();

    // A cluster's control-plane ENI membership: `NetworkingRequest$securityGroupIds` is "a
    // list of security group IDs associated with the Elastic Network Interface (ENI) created
    // in subnets" and states no count.
    let groups: Vec<String> = (0..4).map(security_group).collect();
    let mut request = create_cluster_over("Many-Groups", &subnets(MAX_CONTROL_PLANE_SUBNET_IDS));
    request["networking"]["securityGroupIds"] = json!(groups);
    let (status, created) = call(&router, "CreateCluster", &request).await;
    assert_eq!(
        status, 200,
        "case many security groups: expected the create to be served, got {status} with {created}"
    );
    assert_eq!(
        created["cluster"]["networking"]["securityGroupIds"],
        json!(groups),
        "case many security groups: expected every id to persist, got {created}"
    );

    // A compute node group's placement: `CreateComputeNodeGroupRequest$subnetIds` states no
    // count either, so the cluster's documented maximum does not reach it.
    let cluster = created["cluster"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let group_subnets = subnets(3);
    let mut group = create_compute_node_group(&cluster, "many-subnets");
    group["subnetIds"] = json!(group_subnets);
    let (status, served) = call(&router, "CreateComputeNodeGroup", &group).await;
    assert_eq!(
        status, 200,
        "case many group subnets: expected the create to be served, got {status} with {served}"
    );
    assert_eq!(
        served["computeNodeGroup"]["subnetIds"],
        json!(group_subnets),
        "case many group subnets: expected every id to persist, got {served}"
    );
}
