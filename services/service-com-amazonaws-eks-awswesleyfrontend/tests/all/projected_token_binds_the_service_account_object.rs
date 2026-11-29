// SPDX-License-Identifier: CC0-1.0

//! WHICH ServiceAccount object a projected token is bound to.
//!
//! RULE: the `kubernetes.io.serviceaccount` claim of a token issued through the
//! `token` subresource of a ServiceAccount names that account's own stored identity —
//! its `name` and the `metadata.uid` the same API server reports when the object is
//! read — so a token is bound to the object the name resolved to at the instant it was
//! issued, and not to every account that ever carried the name. The uid is the only
//! claim that tells a token of an account from a token of an account recreated under
//! the same name, and it is what a controller, an admission webhook or an audit
//! consumer matches a token against.
//!
//! The per-run uid VALUE is not the requirement: the member being present and equal to
//! what the API server reports for that namespace and name is, which is what every row
//! here asserts by reading the object back.
//!
//! The rows span what the rule generalises over: the namespace (the one Kubernetes
//! creates with the cluster, and one the client created), whose account it is (one the
//! client created, and the `default` account Kubernetes creates in every namespace),
//! the audience asked for, and whether the `TokenRequest` binds the token to a pod as
//! well. The recreated-account case is a test of its own, because it is the invariant
//! the claim exists for.
//!
//! The harness is the crate's own: the emulator with both EKS planes, the cluster
//! provision and the raw kubeconfig-built client that dials the published endpoint
//! (`kubernetes_api.rs`).

use serde_json::json;

use crate::certificate_authority::{str_member, REGION};
use crate::kubernetes_api::{
    dial, emulator_with_pod_identity, provisioned_cluster, Kubeconfig, PODS_AUDIENCE,
};

/// The namespace Kubernetes creates with a cluster.
const DEFAULT_NAMESPACE: &str = "default";

/// The account Kubernetes creates in every namespace, which no client created.
const DEFAULT_ACCOUNT: &str = "default";

/// The audience the token exchange asks for, so the rows differ along it too.
const STS_AUDIENCE: &str = "sts.amazonaws.com";

/// One row: the namespace and account the token is minted for, whether the client has
/// to create either of them, the audience it asks for, and whether the request binds
/// the token to a pod.
struct Row {
    case: &'static str,
    namespace: &'static str,
    create_namespace: bool,
    service_account: &'static str,
    create_service_account: bool,
    audience: &'static str,
    bound_to_a_pod: bool,
}

/// The rows, in the order they are driven.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an account the client created, in the namespace Kubernetes creates",
            namespace: DEFAULT_NAMESPACE,
            create_namespace: false,
            service_account: "bound-reader",
            create_service_account: true,
            audience: STS_AUDIENCE,
            bound_to_a_pod: false,
        },
        Row {
            case: "the account Kubernetes creates in every namespace",
            namespace: DEFAULT_NAMESPACE,
            create_namespace: false,
            service_account: DEFAULT_ACCOUNT,
            create_service_account: false,
            audience: PODS_AUDIENCE,
            bound_to_a_pod: false,
        },
        Row {
            case: "an account in a namespace the client created",
            namespace: "tenant-a",
            create_namespace: true,
            service_account: "bound-writer",
            create_service_account: true,
            audience: PODS_AUDIENCE,
            bound_to_a_pod: false,
        },
        Row {
            case: "a token bound to a pod as well",
            namespace: "tenant-b",
            create_namespace: true,
            service_account: "bound-worker",
            create_service_account: true,
            audience: PODS_AUDIENCE,
            bound_to_a_pod: true,
        },
        Row {
            case: "the default account of a namespace the client created",
            namespace: "tenant-c",
            create_namespace: true,
            service_account: DEFAULT_ACCOUNT,
            create_service_account: false,
            audience: STS_AUDIENCE,
            bound_to_a_pod: true,
        },
    ]
}

/// Create the namespace `namespace`, as a client bootstrapping one does.
async fn create_namespace(config: &Kubeconfig, case: &str, namespace: &str) {
    let created = dial(
        config,
        case,
        "POST",
        "/api/v1/namespaces",
        Some(&json!({ "metadata": { "name": namespace } })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected the namespace to be created, got {created:?}"
    );
}

/// Create the service account `name` in `namespace`.
async fn create_service_account(config: &Kubeconfig, case: &str, namespace: &str, name: &str) {
    let created = dial(
        config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{namespace}/serviceaccounts"),
        Some(&json!({ "metadata": { "name": name } })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected the service account to be created, got {created:?}"
    );
}

/// The `metadata.uid` the API server reports for the service account `name` of
/// `namespace`, read the way a client reads it.
async fn stored_uid(config: &Kubeconfig, case: &str, namespace: &str, name: &str) -> String {
    let read = dial(
        config,
        case,
        "GET",
        &format!("/api/v1/namespaces/{namespace}/serviceaccounts/{name}"),
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the service account must read back, got {read:?}"
    );
    let uid = str_member(case, "metadata.uid", &read.body["metadata"]["uid"]);
    assert!(
        !uid.is_empty(),
        "case {case:?}: the stored account carries the uid the create minted, got {:?}",
        read.body
    );
    uid
}

/// Create the pod `name` in `namespace` running as `service_account`, and answer the
/// `metadata.uid` the create minted for it — what a `boundObjectRef` names.
async fn created_pod(
    config: &Kubeconfig,
    case: &str,
    namespace: &str,
    name: &str,
    service_account: &str,
) -> String {
    let created = dial(
        config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{namespace}/pods"),
        Some(&json!({
            "metadata": { "name": name },
            "spec": {
                "serviceAccountName": service_account,
                "containers": [{
                    "name": "app",
                    "image": "public.ecr.aws/docker/library/nginx:1.27",
                }],
            },
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected the pod to be created, got {created:?}"
    );
    str_member(case, "metadata.uid", &created.body["metadata"]["uid"])
}

/// The claim set of the token the `token` subresource of `service_account` mints,
/// read the way any holder of the token reads it.
async fn minted_claims(
    config: &Kubeconfig,
    case: &str,
    namespace: &str,
    service_account: &str,
    audience: &str,
    bound: Option<(&str, &str)>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut spec = json!({ "audiences": [audience] });
    if let Some((pod, uid)) = bound {
        spec["boundObjectRef"] = json!({ "kind": "Pod", "name": pod, "uid": uid });
    }
    let minted = dial(
        config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{namespace}/serviceaccounts/{service_account}/token"),
        Some(&json!({ "kind": "TokenRequest", "spec": spec })),
    )
    .await;
    assert_eq!(
        minted.status, 201,
        "case {case:?}: expected the token to be issued, got {minted:?}"
    );
    let token = str_member(case, "status.token", &minted.body["status"]["token"]);
    let read = ::service_common::jwt::read_unsecured(&token).unwrap_or_else(|defect| {
        panic!("case {case:?}: the minted token must be a compact JWS, got {defect:?}")
    });
    read.claims
}

/// The `kubernetes.io.serviceaccount.uid` claim of one claim set, as the member a
/// consumer reads — `None` for a claim set that carries no such member at all, which
/// is what leaves such a consumer with nothing to match the token against.
fn claimed_account_uid(claims: &serde_json::Map<String, serde_json::Value>) -> Option<&str> {
    claims
        .get("kubernetes.io")?
        .get("serviceaccount")?
        .get("uid")?
        .as_str()
}

/// RULE: every projected token names the stored uid of the ServiceAccount it was
/// issued for, beside that account's name and namespace.
#[tokio::test]
async fn a_projected_token_names_the_stored_uid_of_its_service_account() {
    let (router, _engine) = emulator_with_pod_identity();
    let config = provisioned_cluster(&router, REGION, "projected-token-account").await;

    for row in rows() {
        let Row {
            case,
            namespace,
            create_namespace: creates_namespace,
            service_account,
            create_service_account: creates_account,
            audience,
            bound_to_a_pod,
        } = row;
        if creates_namespace {
            create_namespace(&config, case, namespace).await;
        }
        if creates_account {
            create_service_account(&config, case, namespace, service_account).await;
        }
        let uid = stored_uid(&config, case, namespace, service_account).await;
        let bound = if bound_to_a_pod {
            let pod = format!("{service_account}-pod");
            let pod_uid = created_pod(&config, case, namespace, &pod, service_account).await;
            Some((pod, pod_uid))
        } else {
            None
        };
        let claims = minted_claims(
            &config,
            case,
            namespace,
            service_account,
            audience,
            bound
                .as_ref()
                .map(|(pod, pod_uid)| (pod.as_str(), pod_uid.as_str())),
        )
        .await;

        assert_eq!(
            claimed_account_uid(&claims),
            Some(uid.as_str()),
            "case {case:?}: expected the token's serviceaccount uid to be the stored \
             {uid:?}, got {claims:?}"
        );
        assert_eq!(
            claims["kubernetes.io"]["serviceaccount"]["name"],
            json!(service_account),
            "case {case:?}: the token names its service account, got {claims:?}"
        );
        assert_eq!(
            claims["kubernetes.io"]["namespace"],
            json!(namespace),
            "case {case:?}: the token names its namespace, got {claims:?}"
        );
        // A token bound to a pod names that pod's own identity as well, which the uid
        // claim of the account stands beside rather than replaces.
        if let Some((pod, pod_uid)) = &bound {
            assert_eq!(
                claims["kubernetes.io"]["pod"]["name"],
                json!(pod),
                "case {case:?}: the token names the pod it was bound to, got {claims:?}"
            );
            assert_eq!(
                claims["kubernetes.io"]["pod"]["uid"],
                json!(pod_uid),
                "case {case:?}: the token carries that pod's uid, got {claims:?}"
            );
        }
    }
}

/// RULE (what the claim is FOR): an account recreated under the same name is another
/// object, so a token minted for it carries that object's uid — the one claim that
/// tells the two apart.
#[tokio::test]
async fn a_token_of_a_recreated_account_names_the_new_objects_uid() {
    let (router, _engine) = emulator_with_pod_identity();
    let config = provisioned_cluster(&router, REGION, "projected-token-recreated").await;
    let case = "an account recreated under the same name";
    let account = "rotating-reader";

    create_service_account(&config, case, DEFAULT_NAMESPACE, account).await;
    let first_uid = stored_uid(&config, case, DEFAULT_NAMESPACE, account).await;
    let first = minted_claims(
        &config,
        case,
        DEFAULT_NAMESPACE,
        account,
        STS_AUDIENCE,
        None,
    )
    .await;
    assert_eq!(
        claimed_account_uid(&first),
        Some(first_uid.as_str()),
        "case {case:?}: the first token names the first object's uid, got {first:?}"
    );

    let deleted = dial(
        &config,
        case,
        "DELETE",
        &format!("/api/v1/namespaces/{DEFAULT_NAMESPACE}/serviceaccounts/{account}"),
        None,
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: expected 200 from the delete, got {deleted:?}"
    );
    create_service_account(&config, case, DEFAULT_NAMESPACE, account).await;
    let second_uid = stored_uid(&config, case, DEFAULT_NAMESPACE, account).await;
    assert_ne!(
        first_uid, second_uid,
        "case {case:?}: the recreated account is another object, so the API server minted \
         it another uid; got {second_uid:?} for both"
    );

    let second = minted_claims(
        &config,
        case,
        DEFAULT_NAMESPACE,
        account,
        STS_AUDIENCE,
        None,
    )
    .await;
    assert_eq!(
        claimed_account_uid(&second),
        Some(second_uid.as_str()),
        "case {case:?}: the second token names the second object's uid {second_uid:?}, got \
         {second:?}"
    );
    assert_ne!(
        claimed_account_uid(&first),
        claimed_account_uid(&second),
        "case {case:?}: the uid claim is what tells a token of the first object from a token \
         of the second, so the two must differ"
    );
}
