// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHICH error shape the connected-cluster gate carries.
//!
//! The gate itself — a cluster `RegisterCluster` connected has no Amazon
//! EKS-managed plane, so an operation whose subject is a resource of that plane
//! does not apply to it — is covered by `connected_cluster_gate`. What this suite
//! pins is the one thing a generated client can branch on: the gate answers each
//! operation it guards with the error shape THAT operation's own error channel
//! declares for a cluster whose state puts it out of reach. The EKS Pod Identity
//! association operations model `InvalidRequestException` and no `ClientException`
//! at all, so their refusal is an `InvalidRequestException`, while the sibling
//! access-entry and access-policy operations keep `ClientException` — the two
//! families differ in shape and agree on the status and the sentence.
//!
//! Each suite asserts that over a TABLE whose rows differ along what the rule
//! generalises over — which operation of the family is called, with which optional
//! members, filters, page size and child id — rather than over one recorded
//! request, and every assertion names its case and prints the actual value.
//!
//! The wire harness is the crate's one copy in `tests/all/wire.rs`, the cluster
//! calls are `cluster_lifecycle`'s and the registration is `connected_clusters`':
//! no suite grows its own client.

use service_com_amazonaws_eks_awswesleyfrontend::state::CONNECTED_CLUSTER_REFUSAL_MESSAGE;
use smithy_server_runtime::MultiServiceRouter;

use crate::cluster_lifecycle::{describe, describe_when_active, create, minimal_request, REGION};
use crate::connected_clusters::{minimal_registration, register, PASSABLE_ROLE};
use crate::wire::{call, emulator, encode_label, error_code, Answer};

/// The shape the EKS Pod Identity association operations model for a cluster whose
/// state puts the whole family out of reach: `InvalidRequestException`, "The request
/// is invalid given the state of the cluster." Their modelled errors are
/// `InvalidParameterException`, `InvalidRequestException`, `ResourceNotFoundException`
/// and `ServerException` (the create also `ResourceInUseException` and
/// `ResourceLimitExceededException`) — never `ClientException` — per `smithy_query
/// query="operation" operation="CreatePodIdentityAssociation,\
/// ListPodIdentityAssociations,DescribePodIdentityAssociation,\
/// UpdatePodIdentityAssociation,DeletePodIdentityAssociation"`.
const POD_IDENTITY_GATE_CODE: &str = "InvalidRequestException";

/// The shape the access-entry and access-policy operations of the same plane carry
/// for the same cluster state.
const ACCESS_ENTRY_GATE_CODE: &str = "ClientException";

/// Two well-formed EKS Pod Identity association ids (`^a-[0-9a-z]{17}$`), so an
/// association-scoped call is refused for the CLUSTER it names rather than for the
/// shape of its id.
const ASSOCIATION_IDS: [&str; 2] = ["a-abcdefghij1234567", "a-0123456789abcdefg"];

/// One call of the EKS Pod Identity family against the cluster `cluster`.
struct Call {
    case: &'static str,
    method: &'static str,
    uri: String,
    body: String,
}

fn request(case: &'static str, method: &'static str, uri: String, body: String) -> Call {
    Call {
        case,
        method,
        uri,
        body,
    }
}

/// Every operation of the EKS Pod Identity association family, each in more than one
/// request shape: the rows differ along the operation, along which optional members
/// the body carries, along which filters and page size a listing asks for, and along
/// which association id a child-scoped call names — because the refusal is a fact
/// about the CLUSTER and none of those can change it.
fn pod_identity_calls(cluster: &str) -> Vec<Call> {
    let label = encode_label(cluster);
    let base = format!("/clusters/{label}/pod-identity-associations");
    let [first_id, second_id] = ASSOCIATION_IDS;
    vec![
        request(
            "CreatePodIdentityAssociation, required members only",
            "POST",
            base.clone(),
            serde_json::json!({
                "namespace": "default",
                "serviceAccount": "shape-probe-sa",
                "roleArn": PASSABLE_ROLE,
            })
            .to_string(),
        ),
        request(
            "CreatePodIdentityAssociation with every optional member",
            "POST",
            base.clone(),
            serde_json::json!({
                "namespace": "kube-system",
                "serviceAccount": "shape-probe-other-sa",
                "roleArn": PASSABLE_ROLE,
                "clientRequestToken": "f0a1b2c3-d4e5-4678-9abc-def012345678",
                "disableSessionTags": true,
                "targetRoleArn": PASSABLE_ROLE,
                "tags": { "owner": "shape-probe" },
            })
            .to_string(),
        ),
        request(
            "ListPodIdentityAssociations, unfiltered",
            "GET",
            base.clone(),
            String::new(),
        ),
        request(
            "ListPodIdentityAssociations filtered by namespace and service account",
            "GET",
            format!("{base}?namespace=default&serviceAccount=shape-probe-sa"),
            String::new(),
        ),
        request(
            "ListPodIdentityAssociations with a page size",
            "GET",
            format!("{base}?maxResults=1"),
            String::new(),
        ),
        request(
            "DescribePodIdentityAssociation",
            "GET",
            format!("{base}/{first_id}"),
            String::new(),
        ),
        request(
            "DescribePodIdentityAssociation, another association id",
            "GET",
            format!("{base}/{second_id}"),
            String::new(),
        ),
        request(
            "UpdatePodIdentityAssociation changing the role",
            "POST",
            format!("{base}/{first_id}"),
            serde_json::json!({ "roleArn": PASSABLE_ROLE }).to_string(),
        ),
        request(
            "UpdatePodIdentityAssociation changing the session tagging",
            "POST",
            format!("{base}/{second_id}"),
            serde_json::json!({ "disableSessionTags": false }).to_string(),
        ),
        request(
            "DeletePodIdentityAssociation",
            "DELETE",
            format!("{base}/{first_id}"),
            String::new(),
        ),
    ]
}

/// The sibling family of the same plane, which keeps `ClientException`: the
/// access-entry reads and writes and the access-policy ones made through them.
fn access_entry_calls(cluster: &str) -> Vec<Call> {
    let label = encode_label(cluster);
    let principal = encode_label(PASSABLE_ROLE);
    let entries = format!("/clusters/{label}/access-entries");
    vec![
        request(
            "CreateAccessEntry",
            "POST",
            entries.clone(),
            serde_json::json!({ "principalArn": PASSABLE_ROLE }).to_string(),
        ),
        request(
            "DescribeAccessEntry",
            "GET",
            format!("{entries}/{principal}"),
            String::new(),
        ),
        request(
            "AssociateAccessPolicy",
            "POST",
            format!("{entries}/{principal}/access-policies"),
            serde_json::json!({
                "policyArn": "arn:aws:eks::aws:cluster-access-policy/AmazonEKSViewPolicy",
                "accessScope": { "type": "cluster" },
            })
            .to_string(),
        ),
        request(
            "ListAssociatedAccessPolicies",
            "GET",
            format!("{entries}/{principal}/access-policies"),
            String::new(),
        ),
    ]
}

async fn run(router: &MultiServiceRouter, call_: &Call) -> Answer {
    call(router, REGION, call_.method, &call_.uri, &call_.body).await
}

/// `RegisterCluster` the cluster `name` as an external one, through the request
/// `connected_clusters` owns.
async fn connect(router: &MultiServiceRouter, name: &str, provider: &str) {
    let registered = register(router, &minimal_registration(name, provider)).await;
    assert_eq!(
        registered.status, 200,
        "setup: registering {name:?} as {provider:?} must succeed, got {registered:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE: the connected-cluster gate answers each operation it guards with the error
// shape that operation's own error channel declares for a cluster whose state puts
// it out of reach — `InvalidRequestException` for the EKS Pod Identity association
// operations, whose model carries no `ClientException`, and `ClientException` for
// the access-entry and access-policy operations — under one status (400) and one
// fixed sentence for both families.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_pod_identity_family_is_refused_with_its_own_modelled_shape() {
    let router = emulator();

    // The rows of the setup differ along the provider the registration names, which
    // the refusal does not depend on: a connected cluster is a connected cluster.
    for (cluster, provider) in [
        ("shape-connected-other", "OTHER"),
        ("shape-connected-anywhere", "EKS_ANYWHERE"),
    ] {
        connect(&router, cluster, provider).await;

        for probe in pod_identity_calls(cluster) {
            let refused = run(&router, &probe).await;
            assert_eq!(
                refused.status, 400,
                "case {:?} on {cluster:?}: expected HTTP 400, got {refused:?}",
                probe.case
            );
            assert_eq!(
                error_code(&refused),
                POD_IDENTITY_GATE_CODE,
                "case {:?} on {cluster:?}: expected {POD_IDENTITY_GATE_CODE}, got {:?} \
                 ({refused:?})",
                probe.case,
                error_code(&refused)
            );
            assert_eq!(
                refused.message(),
                CONNECTED_CLUSTER_REFUSAL_MESSAGE,
                "case {:?} on {cluster:?}: expected the connected-cluster sentence, got {:?}",
                probe.case,
                refused.message()
            );

            // The refusal is PERMANENT and wrote nothing, so the same call is
            // answered identically rather than conflicting with something the first
            // attempt left behind.
            let replayed = run(&router, &probe).await;
            assert_eq!(
                (replayed.status, error_code(&replayed), replayed.message()),
                (refused.status, error_code(&refused), refused.message()),
                "case {:?} on {cluster:?}: a replayed refusal must answer identically, got \
                 {replayed:?}",
                probe.case
            );
        }

        // And the registration itself survived every one of those calls: it still
        // describes and still reports the connector role it was registered with.
        let described = describe(&router, cluster).await;
        assert_eq!(
            described.status, 200,
            "{cluster:?}: a connected cluster still describes after the gate refused the \
             pod-identity family, got {described:?}"
        );
        assert_eq!(
            described.cluster()["connectorConfig"]["roleArn"],
            serde_json::json!(PASSABLE_ROLE),
            "{cluster:?}: the stored connector role must survive the refusals, got {:?}",
            described.cluster()
        );
    }
}

#[tokio::test]
async fn the_two_families_differ_in_shape_and_agree_on_status_and_sentence() {
    let router = emulator();

    let cluster = "shape-connected-families";
    connect(&router, cluster, "OTHER").await;

    for probe in access_entry_calls(cluster) {
        let refused = run(&router, &probe).await;
        assert_eq!(
            refused.status, 400,
            "case {:?}: expected HTTP 400, got {refused:?}",
            probe.case
        );
        assert_eq!(
            error_code(&refused),
            ACCESS_ENTRY_GATE_CODE,
            "case {:?}: expected {ACCESS_ENTRY_GATE_CODE}, got {:?} ({refused:?})",
            probe.case,
            error_code(&refused)
        );
        assert_eq!(
            refused.message(),
            CONNECTED_CLUSTER_REFUSAL_MESSAGE,
            "case {:?}: expected the connected-cluster sentence, got {:?}",
            probe.case,
            refused.message()
        );
    }

    // Side by side: the status and the sentence are the gate's and are shared, the
    // shape is the guarded operation's and is not.
    for pod_identity in pod_identity_calls(cluster) {
        let pod_refusal = run(&router, &pod_identity).await;
        for access_entry in access_entry_calls(cluster) {
            let access_refusal = run(&router, &access_entry).await;
            assert_eq!(
                (pod_refusal.status, pod_refusal.message()),
                (access_refusal.status, access_refusal.message()),
                "cases {:?} / {:?}: both families must share the gate's status and sentence, \
                 got {pod_refusal:?} and {access_refusal:?}",
                pod_identity.case,
                access_entry.case
            );
            assert_ne!(
                error_code(&pod_refusal),
                error_code(&access_refusal),
                "cases {:?} / {:?}: the two families must differ in error shape, both answered \
                 {:?}",
                pod_identity.case,
                access_entry.case,
                error_code(&pod_refusal)
            );
        }
    }
}

#[tokio::test]
async fn the_pod_identity_gate_is_only_for_a_connected_cluster() {
    let router = emulator();

    // CONTROL 1 — a cluster the region does not hold is still the missing resource,
    // whichever call of the family named it.
    for probe in pod_identity_calls("shape-no-such-cluster") {
        let answer = run(&router, &probe).await;
        assert_eq!(
            answer.status, 404,
            "case {:?}: an unknown cluster is still a 404, got {answer:?}",
            probe.case
        );
        assert_eq!(
            error_code(&answer),
            "ResourceNotFoundException",
            "case {:?}: expected ResourceNotFoundException, got {:?} ({answer:?})",
            probe.case,
            error_code(&answer)
        );
    }

    // CONTROL 2 — an Amazon EKS cluster is never answered the gate, whatever else a
    // call of the family is refused for (a child it does not hold, a body it cannot
    // act on).
    let managed = "shape-eks-cluster";
    let created = create(&router, &minimal_request(managed)).await;
    assert_eq!(
        created.status, 200,
        "setup: creating {managed:?} must succeed, got {created:?}"
    );
    describe_when_active(&router, managed).await;

    for probe in pod_identity_calls(managed) {
        let answer = run(&router, &probe).await;
        assert_ne!(
            answer.message(),
            CONNECTED_CLUSTER_REFUSAL_MESSAGE,
            "case {:?}: an Amazon EKS cluster must never carry the connected-cluster sentence, \
             got {answer:?}",
            probe.case
        );
    }

    // And the plane itself is SERVED for it rather than refused: the two creates in
    // the table above wrote real associations on this cluster, which the listing of
    // the same family reads back — the family is out of reach for a connected
    // cluster only.
    let listed = call(
        &router,
        REGION,
        "GET",
        &format!(
            "/clusters/{}/pod-identity-associations",
            encode_label(managed)
        ),
        "",
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "an Amazon EKS cluster serves ListPodIdentityAssociations, got {listed:?}"
    );
    let service_accounts: Vec<String> = listed.body["associations"]
        .as_array()
        .map(|associations| {
            associations
                .iter()
                .filter_map(|association| association["serviceAccount"].as_str())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    for expected in ["shape-probe-sa", "shape-probe-other-sa"] {
        assert!(
            service_accounts.iter().any(|account| account == expected),
            "case {expected:?}: the association the create wrote on an Amazon EKS cluster must \
             be listed back, got {service_accounts:?}"
        );
    }
}
