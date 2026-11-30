// SPDX-License-Identifier: CC0-1.0

//! The wording of `ClusterNotFoundFault`, per KIND of path that raises it.
//!
//! One fault shape answers three different kinds of request on this service, and each
//! kind keeps its own message template. A request that addresses a cluster through a
//! tagging operation's `ResourceName` ARN — the only three operations the model gives an
//! `InvalidARNFault` to, `ListTags`, `TagResource` and `UntagResource` — is answered
//! "<the identifier the ARN carried> is either not present or not available", so a caller
//! holding several ARNs is told which one resolved to nothing. A request naming a cluster
//! as one element of a requested LIST is answered "Cluster <name> not found.", and a
//! request addressing one cluster by its `ClusterName` is answered "Cluster not found.",
//! naming no identifier because the request already carries the only name it could mean.
//!
//! The identifier in the ARN template is the one the REQUEST spelled, never a value
//! written out here: the account holds no cluster of that name, so there is no stored
//! identity to report in its place. The refusal itself comes from the STORE — an ARN whose
//! id resolves to a cluster this account does hold is served, whatever its casing.

use serde_json::{json, Value};
use service_com_amazonaws_dax_amazondaxv3::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::dax_account_network::{
    call, cluster_in_status, emulator, error_code, error_message, REGION,
};

/// The status this service's `awsJson1_1` wire puts on every modelled client fault.
const CLIENT_FAULT_STATUS: u16 = 400;

/// The canonical emulator account id every ARN carries.
const ACCOUNT: &str = "000000000000";

/// A role ARN to pass as the required `IamRoleArn`.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/DAXRole";

/// A node type to pass as the required `NodeType`.
const NODE_TYPE: &str = "dax.t3.small";

/// The ARN a cluster of this account is addressed by, with `id` written into it exactly as
/// the case under test spells it.
fn cluster_arn(id: &str) -> String {
    format!("arn:aws:dax:{REGION}:{ACCOUNT}:cache/{id}")
}

/// The message the ARN-addressed paths answer for an `id` that resolves to no cluster.
///
/// The fixed text is the suffix; the only variable part is the identifier the request's
/// ARN carried.
fn unresolved_arn_message(id: &str) -> String {
    format!("{id} is either not present or not available")
}

/// Each tagging operation's request addressing `arn`, as `(operation, request)`.
fn tagging_requests(arn: &str) -> [(&'static str, Value); 3] {
    [
        ("ListTags", json!({ "ResourceName": arn })),
        (
            "TagResource",
            json!({
                "ResourceName": arn,
                "Tags": [{ "Key": "owner", "Value": "team" }],
            }),
        ),
        (
            "UntagResource",
            json!({ "ResourceName": arn, "TagKeys": ["owner"] }),
        ),
    ]
}

/// Call `operation` expecting `ClusterNotFoundFault`, and return the message it carried.
async fn not_found_message(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: Value,
) -> String {
    let (status, body) = call(router, operation, request).await;
    assert_eq!(
        status, CLIENT_FAULT_STATUS,
        "case {case:?} on {operation}: expected {CLIENT_FAULT_STATUS}, got {status} {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ClusterNotFoundFault",
        "case {case:?} on {operation}: expected ClusterNotFoundFault, got {body:?}"
    );
    error_message(&body)
}

// ---------------------------------------------------------------------------
// Rule: a request that addresses a cluster through a tagging operation's `ResourceName`
// ARN and whose ARN names a cluster this account does not hold is refused with
// `ClusterNotFoundFault` worded from the identifier that ARN carried followed by the fixed
// text " is either not present or not available" — whichever of those operations asked,
// and whatever else the request carries.
// Source: the recorded DAX answers on `ListTags` and `UntagResource` against an ARN naming
// a cluster nothing created, and the modelled `ClusterNotFoundFault` ("The requested
// cluster ID does not refer to an existing DAX cluster").
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_tagging_operation_names_the_cluster_its_arn_did_not_resolve() {
    let router = emulator();

    // Rows differ along what the template generalises over: the length of the identifier,
    // its casing, its hyphens and digits, and a probe-shaped name.
    let identifiers = [
        "ghost",
        "g",
        "MixedCaseGhost",
        "ghost-with-hyphens",
        "cluster2000",
        "sim2real-probe-dax-missing-cluster-23bbaef0",
    ];
    for id in identifiers {
        let arn = cluster_arn(id);
        let expected = unresolved_arn_message(id);
        for (operation, request) in tagging_requests(&arn) {
            let answered = not_found_message(&router, id, operation, request).await;
            assert_eq!(
                answered, expected,
                "case {id:?} on {operation}: expected {expected:?}, got {answered:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Rule: the same refusal is reached before anything else the request carries is validated
// — an `UntagResource` naming a cluster nothing holds is answered the cluster's not-found
// whatever `TagKeys` it carries, while a key a STORED cluster does not carry is answered
// `TagNotFoundFault` instead; and an ARN whose id resolves to a cluster this account DOES
// hold is served rather than refused, whatever case it is spelled in.
// Source: `UntagResource` ("Removes the association of tags from a DAX resource"), its
// modelled `TagNotFoundFault`, and `CreateCluster$ClusterName` ("This value is stored as a
// lowercase string").
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_cluster_lookup_is_refused_before_the_tag_keys_are_looked_at() {
    let router = emulator();
    let (status, created) = call(
        &router,
        "CreateCluster",
        json!({
            "ClusterName": "stored",
            "NodeType": NODE_TYPE,
            "ReplicationFactor": 1,
            "IamRoleArn": ROLE_ARN,
        }),
    )
    .await;
    assert_eq!(status, 200, "CreateCluster stored: got {status} {created:?}");
    cluster_in_status(&router, "stored", state::CLUSTER_AVAILABLE).await;

    // Rows differ in how many keys are named and whether any of them is a key the stored
    // cluster carries: none of it is reached, because the cluster the ARN names is absent.
    let absent = "ghost-cluster";
    let key_lists: [(&str, Value); 4] = [
        ("one-key", json!(["owner"])),
        ("three-keys", json!(["owner", "env", "team"])),
        ("a-key-the-stored-cluster-carries", json!(["kept"])),
        ("a-long-key", json!(["owner-of-this-cluster-and-its-nodes"])),
    ];
    for (case, tag_keys) in key_lists {
        let answered = not_found_message(
            &router,
            case,
            "UntagResource",
            json!({ "ResourceName": cluster_arn(absent), "TagKeys": tag_keys }),
        )
        .await;
        assert_eq!(
            answered,
            unresolved_arn_message(absent),
            "case {case:?}: the absent cluster is named, got {answered:?}"
        );
    }

    // The cluster that IS stored is served, not refused — whatever case its ARN spells the
    // id in — so the wording above belongs to the lookup failure alone.
    for spelling in ["stored", "STORED", "Stored"] {
        let (status, tagged) = call(
            &router,
            "TagResource",
            json!({
                "ResourceName": cluster_arn(spelling),
                "Tags": [{ "Key": "kept", "Value": spelling }],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {spelling:?}: the stored cluster is tagged, got {status} {tagged:?}"
        );
        let (status, listed) = call(
            &router,
            "ListTags",
            json!({ "ResourceName": cluster_arn(spelling) }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {spelling:?}: ListTags on the stored cluster got {status} {listed:?}"
        );
        assert_eq!(
            listed["Tags"][0]["Value"],
            json!(spelling),
            "case {spelling:?}: the stored tag reads back, got {listed:?}"
        );
    }

    // A key the STORED cluster does not carry is the tag's own refusal, which is what
    // being refused earlier for the absent cluster is being distinguished from.
    let (status, body) = call(
        &router,
        "UntagResource",
        json!({ "ResourceName": cluster_arn("stored"), "TagKeys": ["never-stored"] }),
    )
    .await;
    assert_eq!(
        status, CLIENT_FAULT_STATUS,
        "an absent key on a stored cluster is refused, got {status} {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "TagNotFoundFault",
        "an absent key on a stored cluster is the tag's own fault, got {body:?}"
    );
}

// ---------------------------------------------------------------------------
// Rule: each KIND of path raising `ClusterNotFoundFault` keeps its own template — a
// cluster addressed by a tagging operation's ARN is "<id> is either not present or not
// available", one element of a requested LIST of `ClusterNames` is "Cluster <name> not
// found." with the name as this service stores it, and one addressed by `ClusterName`
// alone is "Cluster not found." — so the same absent cluster is worded by the path that
// asked for it.
// Source: the recorded DAX answers on `ListTags`/`UntagResource` (by ARN), on
// `DescribeClusters` taking `ClusterNames`, and on the single-`ClusterName` paths.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn each_kind_of_cluster_lookup_keeps_its_own_template() {
    let router = emulator();

    // Rows differ in the casing and shape of the identifier, which is what separates the
    // ARN template (the request's spelling) from the list template (the stored spelling).
    for id in ["absent", "Absent-Cluster", "absent-2000"] {
        let addressed_by_arn =
            not_found_message(&router, id, "ListTags", json!({ "ResourceName": cluster_arn(id) }))
                .await;
        assert_eq!(
            addressed_by_arn,
            unresolved_arn_message(id),
            "case {id:?} by ARN: got {addressed_by_arn:?}"
        );

        let in_a_list = not_found_message(
            &router,
            id,
            "DescribeClusters",
            json!({ "ClusterNames": [id] }),
        )
        .await;
        assert_eq!(
            in_a_list,
            format!("Cluster {} not found.", id.to_lowercase()),
            "case {id:?} in a list: got {in_a_list:?}"
        );

        let by_name = not_found_message(
            &router,
            id,
            "DeleteCluster",
            json!({ "ClusterName": id }),
        )
        .await;
        assert_eq!(
            by_name, "Cluster not found.",
            "case {id:?} by name: this template names no identifier, got {by_name:?}"
        );
    }
}
