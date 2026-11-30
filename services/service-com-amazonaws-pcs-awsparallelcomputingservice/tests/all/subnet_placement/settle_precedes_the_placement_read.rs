// SPDX-License-Identifier: CC0-1.0

//! WHAT a placement inside a cluster is compared against once that cluster's removal is
//! already DUE.
//!
//! The rule under test: a handler materialises every lifecycle transition this service
//! already owed BEFORE it reads anything out of this store, so no answer is built from a
//! record a previous request already obliged this service to have forgotten. A cluster whose
//! `DeleteCluster` has been accepted is such a record, and the placement comparison a
//! compute node group create or update makes — "The subnets must be in the same VPC as the
//! cluster" (`CreateComputeNodeGroupRequest$subnetIds`,
//! `UpdateComputeNodeGroupRequest$subnetIds`) — reads the cluster's own control-plane
//! subnets to make it. So that comparison has nothing to judge against: the request is
//! answered about the CLUSTER, by the form of the identifier it named — the modelled
//! not-found for a generated cluster id, the permissions failure for a cluster NAME — and
//! never with a VPC refusal naming a cluster that is gone.
//!
//! The rows span what the rule generalises over: which operation named the placement (the
//! create and the update), which form of `ClusterIdentifier` the request used, how many
//! subnets it named and which VPC each one is in (another VPC, the cluster's own, a mix),
//! and whether EC2 holds every id at all — existence is the earlier question and EC2 alone
//! decides it, so an id it holds no subnet for is still answered with the absent sentence.
//! The last case holds the other side of the invariant: settling first materialises the
//! transition a cluster that is merely PROVISIONING was owed, so such a cluster still bounds
//! its groups to its own VPC rather than being treated as absent.
//!
//! Driven over the awsJson1_0 wire through the router the emulator serves from, on the
//! harness the parent suite builds — PCS beside Amazon EC2, the owner of the account's
//! subnets, on one engine.

use serde_json::{json, Value};
use service_com_amazonaws_pcs_awsparallelcomputingservice::service::wire::CLIENT_ERROR_STATUS;

use super::cluster_vpc_placement::{
    create_group, stored_subnets, update_group, OTHER_VPC_CIDR, SUBNETS_OUTSIDE_CLUSTER_VPC,
};
use super::{
    cluster_names, create_cluster, create_subnet, create_vpc, emulator_with_ec2,
    unresolvable_subnet, SUBNETS_ABSENT, VPC_CIDR,
};
use crate::cluster_lifecycle::call;
use crate::cluster_scoped_refusals::{assert_cluster_not_found, error_code, not_authorized};

/// Assert `refused` is the refusal the FORM of `identifier` earns for a cluster that cannot
/// be resolved: the modelled not-found for a generated cluster id (`by_id`), the IAM
/// permissions failure for a cluster NAME — and in neither case a word about a VPC.
fn assert_cluster_refusal(
    case: &str,
    operation: &str,
    by_id: bool,
    status: u16,
    refused: &Value,
    identifier: &str,
) {
    if by_id {
        assert_cluster_not_found(case, status, refused, identifier);
    } else {
        assert_eq!(
            (status, error_code(refused).as_str()),
            (CLIENT_ERROR_STATUS, "AccessDeniedException"),
            "case {case}: expected the permissions failure a cluster NAME earns, got {status} \
             with {refused}"
        );
        assert_eq!(
            refused["Message"].as_str(),
            Some(not_authorized(operation, identifier).as_str()),
            "case {case}: expected the IAM sentence in the Message member, got {refused}"
        );
    }
    assert_ne!(
        refused["message"].as_str(),
        Some(SUBNETS_OUTSIDE_CLUSTER_VPC),
        "case {case}: a cluster this service no longer holds has no VPC to judge a placement \
         against, got {refused}"
    );
}

/// Assert `refused` is the absent-subnet sentence, the question EC2 alone decides.
fn assert_subnets_absent(case: &str, status: u16, refused: &Value) {
    assert_eq!(
        (status, error_code(refused).as_str()),
        (CLIENT_ERROR_STATUS, "ValidationException"),
        "case {case}: expected the subnet-existence refusal, got {status} with {refused}"
    );
    assert_eq!(
        refused["message"],
        json!(SUBNETS_ABSENT),
        "case {case}: got {refused}"
    );
}

#[tokio::test]
async fn a_group_create_on_a_cluster_whose_removal_is_due_is_refused_about_the_cluster() {
    let (router, ec2) = emulator_with_ec2();
    let cluster_vpc = create_vpc(&ec2, VPC_CIDR).await;
    let inside_one = create_subnet(&ec2, &cluster_vpc, "10.42.20.0/24").await;
    let other_vpc = create_vpc(&ec2, OTHER_VPC_CIDR).await;
    let outside_one = create_subnet(&ec2, &other_vpc, "10.99.20.0/24").await;
    let outside_two = create_subnet(&ec2, &other_vpc, "10.99.21.0/24").await;

    // (case, whether the create names the cluster by its GENERATED ID rather than by NAME,
    // the subnets it names, whether EC2 holds every one of them)
    let rows: Vec<(&str, bool, Vec<String>, bool)> = vec![
        (
            "the id form, one subnet of another VPC",
            true,
            vec![outside_one.clone()],
            true,
        ),
        (
            "the name form, one subnet of another VPC",
            false,
            vec![outside_one.clone()],
            true,
        ),
        (
            "the id form, two subnets of another VPC",
            true,
            vec![outside_one.clone(), outside_two.clone()],
            true,
        ),
        (
            "the name form, a subnet of another VPC ahead of the cluster's own",
            false,
            vec![outside_two.clone(), inside_one.clone()],
            true,
        ),
        (
            "the id form, the cluster's own subnet",
            true,
            vec![inside_one.clone()],
            true,
        ),
        (
            "the name form, the cluster's own subnet",
            false,
            vec![inside_one.clone()],
            true,
        ),
        (
            "the id form, an id EC2 holds no subnet for",
            true,
            vec![unresolvable_subnet(61)],
            false,
        ),
        (
            "the name form, an unresolvable id beside a subnet of another VPC",
            false,
            vec![unresolvable_subnet(62), outside_one.clone()],
            false,
        ),
    ];

    for (index, (case, by_id, subnets, resolves)) in rows.iter().enumerate() {
        let name = format!("doomed-{index}");
        let (status, created) = call(
            &router,
            "CreateCluster",
            &create_cluster(&name, "24.11", std::slice::from_ref(&inside_one)),
        )
        .await;
        assert_eq!(status, 200, "case {case}: setup CreateCluster got {created}");
        let cluster_id = created["cluster"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        // Accepted, so the removal is owed from this instant on. The child create below is
        // the NEXT request, which is the one that owes it.
        let (status, deleted) = call(
            &router,
            "DeleteCluster",
            &json!({"clusterIdentifier": &cluster_id}),
        )
        .await;
        assert_eq!(status, 200, "case {case}: setup DeleteCluster got {deleted}");

        let identifier = if *by_id { cluster_id } else { name.clone() };
        let (status, refused) = call(
            &router,
            "CreateComputeNodeGroup",
            &create_group(&identifier, "nodes", subnets),
        )
        .await;
        if *resolves {
            assert_cluster_refusal(
                case,
                "CreateComputeNodeGroup",
                *by_id,
                status,
                &refused,
                &identifier,
            );
        } else {
            assert_subnets_absent(case, status, &refused);
        }

        // The cluster really is gone, and the refused create persisted nothing under it.
        let held = cluster_names(&router).await;
        assert!(
            !held.contains(&name),
            "case {case}: expected the deleted cluster to have been forgotten, got {held:?}"
        );
    }
}

#[tokio::test]
async fn a_group_update_on_a_cluster_whose_removal_is_due_is_refused_about_the_cluster() {
    let (router, ec2) = emulator_with_ec2();
    let cluster_vpc = create_vpc(&ec2, VPC_CIDR).await;
    let inside_one = create_subnet(&ec2, &cluster_vpc, "10.42.22.0/24").await;
    let inside_two = create_subnet(&ec2, &cluster_vpc, "10.42.23.0/24").await;
    let other_vpc = create_vpc(&ec2, OTHER_VPC_CIDR).await;
    let outside = create_subnet(&ec2, &other_vpc, "10.99.22.0/24").await;

    let (status, created) = call(
        &router,
        "CreateCluster",
        &create_cluster("update-doomed", "24.11", std::slice::from_ref(&inside_one)),
    )
    .await;
    assert_eq!(status, 200, "setup: CreateCluster got {created}");
    let cluster_id = created["cluster"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (status, created) = call(
        &router,
        "CreateComputeNodeGroup",
        &create_group("update-doomed", "movers", std::slice::from_ref(&inside_one)),
    )
    .await;
    assert_eq!(status, 200, "setup: CreateComputeNodeGroup got {created}");

    // While the cluster is there, the VPC comparison is what decides the update: one row it
    // serves and one it refuses, so the sentence the cases below must NOT see is shown to be
    // reachable on this very group.
    let (status, served) = call(
        &router,
        "UpdateComputeNodeGroup",
        &update_group(
            "update-doomed",
            "movers",
            Some(std::slice::from_ref(&inside_two)),
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "case an update inside the cluster's VPC: expected it served, got {served}"
    );
    assert_eq!(
        stored_subnets(&router, "update-doomed", "movers").await,
        json!([inside_two.clone()]),
        "case an update inside the cluster's VPC: expected the new placement stored"
    );
    let (status, refused) = call(
        &router,
        "UpdateComputeNodeGroup",
        &update_group(
            "update-doomed",
            "movers",
            Some(std::slice::from_ref(&outside)),
        ),
    )
    .await;
    assert_eq!(
        (status, refused["message"].clone()),
        (CLIENT_ERROR_STATUS, json!(SUBNETS_OUTSIDE_CLUSTER_VPC)),
        "case an update outside the cluster's VPC, while the cluster is there: expected the \
         VPC refusal, got {status} with {refused}"
    );

    // The group goes first, because a cluster that still holds one cannot be deleted; then
    // the cluster, whose removal is owed from that instant on.
    for (operation, request) in [
        (
            "DeleteComputeNodeGroup",
            json!({
                "clusterIdentifier": "update-doomed",
                "computeNodeGroupIdentifier": "movers",
            }),
        ),
        (
            "DeleteCluster",
            json!({"clusterIdentifier": "update-doomed"}),
        ),
    ] {
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(status, 200, "setup: {operation} got {body}");
    }

    // (case, whether the update names the cluster by its GENERATED ID, the subnets it names,
    // whether EC2 holds every one of them)
    let rows: Vec<(&str, bool, Vec<String>, bool)> = vec![
        (
            "the id form, a subnet of another VPC",
            true,
            vec![outside.clone()],
            true,
        ),
        (
            "the name form, a subnet of another VPC",
            false,
            vec![outside.clone()],
            true,
        ),
        (
            "the id form, two of the cluster's own subnets",
            true,
            vec![inside_one.clone(), inside_two.clone()],
            true,
        ),
        (
            "the name form, the cluster's own subnet and one outside it",
            false,
            vec![inside_two.clone(), outside.clone()],
            true,
        ),
        (
            "the name form, an id EC2 holds no subnet for",
            false,
            vec![unresolvable_subnet(71)],
            false,
        ),
    ];

    for (case, by_id, subnets, resolves) in &rows {
        let identifier = if *by_id {
            cluster_id.clone()
        } else {
            "update-doomed".to_string()
        };
        let (status, refused) = call(
            &router,
            "UpdateComputeNodeGroup",
            &update_group(&identifier, "movers", Some(subnets)),
        )
        .await;
        if *resolves {
            assert_cluster_refusal(
                case,
                "UpdateComputeNodeGroup",
                *by_id,
                status,
                &refused,
                &identifier,
            );
        } else {
            assert_subnets_absent(case, status, &refused);
        }
    }

    let held = cluster_names(&router).await;
    assert!(
        !held.contains(&"update-doomed".to_string()),
        "expected the deleted cluster to have been forgotten, got {held:?}"
    );
}

#[tokio::test]
async fn a_cluster_still_provisioning_bounds_its_groups_to_its_own_vpc() {
    let (router, ec2) = emulator_with_ec2();
    let cluster_vpc = create_vpc(&ec2, VPC_CIDR).await;
    let inside_one = create_subnet(&ec2, &cluster_vpc, "10.42.24.0/24").await;
    let inside_two = create_subnet(&ec2, &cluster_vpc, "10.42.25.0/24").await;
    let other_vpc = create_vpc(&ec2, OTHER_VPC_CIDR).await;
    let outside = create_subnet(&ec2, &other_vpc, "10.99.24.0/24").await;

    let (status, created) = call(
        &router,
        "CreateCluster",
        &create_cluster("fresh-host", "24.11", std::slice::from_ref(&inside_one)),
    )
    .await;
    assert_eq!(status, 200, "setup: CreateCluster got {created}");

    // The very next request: the transition this cluster was owed is materialised, and what
    // it leaves behind is the cluster itself — so the placement is compared against the VPC
    // it was created over rather than against nothing.
    let (status, refused) = call(
        &router,
        "CreateComputeNodeGroup",
        &create_group("fresh-host", "outsiders", std::slice::from_ref(&outside)),
    )
    .await;
    assert_eq!(
        (status, refused["message"].clone()),
        (CLIENT_ERROR_STATUS, json!(SUBNETS_OUTSIDE_CLUSTER_VPC)),
        "case a group outside the VPC of a cluster that had just been created: expected the \
         VPC refusal, got {status} with {refused}"
    );

    // And the cluster it settled is the one that takes the group: a transition that was owed
    // is materialised, not the removal nothing owed.
    let (status, served) = call(
        &router,
        "CreateComputeNodeGroup",
        &create_group("fresh-host", "insiders", std::slice::from_ref(&inside_two)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case a group inside the VPC of that cluster: expected it served, got {served}"
    );
    assert_eq!(
        stored_subnets(&router, "fresh-host", "insiders").await,
        json!([inside_two.clone()]),
        "case a group inside the VPC of that cluster: expected the placement to persist"
    );
}
