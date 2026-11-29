// SPDX-License-Identifier: CC0-1.0

//! The core/v1 ResourceQuotas a cluster's own API server serves, and the admission
//! that holds a namespace to them.
//!
//! RULE: `resourcequotas` is a served, namespaced resource of the core group — so a
//! client resolves the kind against the discovery document and applies a manifest —
//! the object reports in `status.hard` the limits it states and in `status.used` what
//! the namespace holds against each of them, counted off the namespace's own objects,
//! and a create whose usage would take the namespace past one of those limits is
//! refused `403 Forbidden` naming the quota, what was requested, what is used and what
//! the limit is.
//!
//! The rows span what the rule generalises over: WHICH resource a limit names (the pod
//! count, the two compute resources in their request and limit forms, the older
//! spelling of a request limit, and the object count of another resource), the FORM the
//! quantity is written in (a whole number, a milli-unit, a binary suffix and a
//! fraction), and whether the create fits inside the limit or exceeds it. A limit a
//! create charges nothing against is a row too, because a quota on one resource must
//! not refuse a create of another.
//!
//! The harness is the crate's own: the emulator with both EKS planes, the cluster
//! provision and the raw kubeconfig-built client that dials the published endpoint
//! (`kubernetes_api.rs`).

use serde_json::json;

use crate::certificate_authority::REGION;
use crate::kubernetes_api::{dial, emulator_with_pod_identity, provisioned_cluster, Kubeconfig};

/// The container image every pod here declares. Nothing is pulled or run by these
/// cases: what a quota charges is what the pod ASKS FOR.
const IMAGE: &str = "public.ecr.aws/docker/library/nginx:1.27";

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

/// Apply the quota `name` to `namespace` with the limits `hard` states, the way
/// `kubectl apply -f -` of a ResourceQuota manifest does.
async fn create_quota(
    config: &Kubeconfig,
    case: &str,
    namespace: &str,
    name: &str,
    hard: &serde_json::Value,
) -> crate::kubernetes_api::ApiAnswer {
    let created = dial(
        config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{namespace}/resourcequotas"),
        Some(&json!({
            "apiVersion": "v1",
            "kind": "ResourceQuota",
            "metadata": { "name": name },
            "spec": { "hard": hard },
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected the quota to be created, got {created:?}"
    );
    created
}

/// Create one pod of `namespace`, asking for `requests` and declaring `limits` where
/// the case states them.
async fn create_pod(
    config: &Kubeconfig,
    case: &str,
    namespace: &str,
    name: &str,
    requests: Option<&serde_json::Value>,
    limits: Option<&serde_json::Value>,
) -> crate::kubernetes_api::ApiAnswer {
    let mut resources = json!({});
    if let Some(requests) = requests {
        resources["requests"] = requests.clone();
    }
    if let Some(limits) = limits {
        resources["limits"] = limits.clone();
    }
    dial(
        config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{namespace}/pods"),
        Some(&json!({
            "metadata": { "name": name },
            "spec": {
                "containers": [{ "name": "app", "image": IMAGE, "resources": resources }],
            },
        })),
    )
    .await
}

/// Read the quota back, the way `kubectl get resourcequota -o json` does.
async fn read_quota(
    config: &Kubeconfig,
    case: &str,
    namespace: &str,
    name: &str,
) -> serde_json::Value {
    let read = dial(
        config,
        case,
        "GET",
        &format!("/api/v1/namespaces/{namespace}/resourcequotas/{name}"),
        None,
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: the quota must read back, got {read:?}"
    );
    read.body
}

/// RULE: the kind is served — discovery names it, the apply succeeds, the object reads
/// back and the collection carries it — and what it reports as used is counted off the
/// objects the namespace holds.
#[tokio::test]
async fn a_resource_quota_is_served_and_reports_what_the_namespace_holds() {
    let (router, _engine) = emulator_with_pod_identity();
    let config = provisioned_cluster(&router, REGION, "quota-served").await;
    let case = "a namespace bootstrap that applies a quota";
    let namespace = "quota-reporting";
    let quota = "compute-resources";

    // A client resolves the kind against the discovery document before it sends a
    // manifest: a resource the list does not name is one it reports the server as not
    // having.
    let listed = dial(&config, case, "GET", "/api/v1", None).await;
    let row = listed.body["resources"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|row| row["name"] == json!("resourcequotas"))
        .unwrap_or_else(|| {
            panic!("case {case:?}: the core group must name resourcequotas, got {listed:?}")
        });
    assert_eq!(
        row["kind"],
        json!("ResourceQuota"),
        "case {case:?}: the row carries the kind a client resolves, got {row:?}"
    );
    assert_eq!(
        row["namespaced"],
        json!(true),
        "case {case:?}: a quota lives in a namespace, got {row:?}"
    );

    create_namespace(&config, case, namespace).await;
    // The limits, in the four forms a quantity is written in: a whole number, a
    // milli-unit, a binary suffix and a fraction.
    let hard = json!({
        "pods": "4",
        "requests.cpu": "1500m",
        "requests.memory": "512Mi",
        "limits.cpu": "2.5",
        "count/configmaps": "2",
    });
    // The same limits as the API server reports them: a quantity reads back in the
    // canonical form of the suffix it was written in, so a fraction of a unit is
    // reported in milli-units.
    let canonical = json!({
        "pods": "4",
        "requests.cpu": "1500m",
        "requests.memory": "512Mi",
        "limits.cpu": "2500m",
        "count/configmaps": "2",
    });
    let created = create_quota(&config, case, namespace, quota, &hard).await;
    assert_eq!(
        created.body["spec"]["hard"], canonical,
        "case {case:?}: the quota is stored with the limits it states, got {:?}",
        created.body
    );
    assert_eq!(
        created.body["status"]["hard"], canonical,
        "case {case:?}: the quota reports the limits it was created with, got {:?}",
        created.body
    );

    // Nothing is used yet, and every limit is reported as used so a client can read
    // the pair.
    let read = read_quota(&config, case, namespace, quota).await;
    assert_eq!(
        used_of(&read),
        json!({
            "pods": "0",
            "requests.cpu": "0",
            "requests.memory": "0",
            "limits.cpu": "0",
            "count/configmaps": "0",
        }),
        "case {case:?}: an empty namespace uses none of its quota, got {read:?}"
    );

    // Two pods inside the quota, so the usage is a SUM rather than one pod's own.
    for (pod, cpu, memory) in [
        ("reporting-a", "250m", "128Mi"),
        ("reporting-b", "500m", "64Mi"),
    ] {
        let admitted = create_pod(
            &config,
            case,
            namespace,
            pod,
            Some(&json!({ "cpu": cpu, "memory": memory })),
            Some(&json!({ "cpu": "1" })),
        )
        .await;
        assert_eq!(
            admitted.status, 201,
            "case {case:?}: the pod {pod:?} is inside the quota, got {admitted:?}"
        );
    }
    let created_map = dial(
        &config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{namespace}/configmaps"),
        Some(&json!({ "metadata": { "name": "reporting-settings" } })),
    )
    .await;
    assert_eq!(
        created_map.status, 201,
        "case {case:?}: the ConfigMap is inside the quota, got {created_map:?}"
    );

    let read = read_quota(&config, case, namespace, quota).await;
    assert_eq!(
        used_of(&read),
        json!({
            "pods": "2",
            "requests.cpu": "750m",
            "requests.memory": "192Mi",
            "limits.cpu": "2",
            "count/configmaps": "1",
        }),
        "case {case:?}: the quota counts what the namespace holds, got {read:?}"
    );
    assert_eq!(
        read["status"]["hard"], canonical,
        "case {case:?}: the limits in force are the ones it states, got {read:?}"
    );

    // The collection carries it, and the object is given up by its own delete.
    let collection = dial(
        &config,
        case,
        "GET",
        &format!("/api/v1/namespaces/{namespace}/resourcequotas"),
        None,
    )
    .await;
    assert_eq!(
        collection.body["kind"],
        json!("ResourceQuotaList"),
        "case {case:?}: a listing is a ResourceQuotaList, got {collection:?}"
    );
    assert!(
        collection.body["items"]
            .as_array()
            .is_some_and(|items| items
                .iter()
                .any(|item| item["metadata"]["name"] == json!(quota))),
        "case {case:?}: the collection carries the quota, got {collection:?}"
    );
    let deleted = dial(
        &config,
        case,
        "DELETE",
        &format!("/api/v1/namespaces/{namespace}/resourcequotas/{quota}"),
        None,
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: expected 200 from the delete, got {deleted:?}"
    );
    let gone = dial(
        &config,
        case,
        "GET",
        &format!("/api/v1/namespaces/{namespace}/resourcequotas/{quota}"),
        None,
    )
    .await;
    assert_eq!(
        gone.status, 404,
        "case {case:?}: a deleted quota is gone, got {gone:?}"
    );
}

/// What one refusal row drives: the limit the quota states, what the pod asks for, and
/// the `<resource>=<quantity>` triple the refusal must name.
struct Refusal {
    case: &'static str,
    /// The namespace the row runs in, so no row is held to another row's usage.
    namespace: &'static str,
    /// The limits the quota states.
    hard: serde_json::Value,
    /// What the pod the namespace already holds asks for, when the row holds one.
    held: Option<(serde_json::Value, serde_json::Value)>,
    /// What the pod under test asks for and declares.
    requests: serde_json::Value,
    limits: serde_json::Value,
    /// The resource the refusal names, and the requested, used and limited quantities
    /// it reports for it.
    exceeded: &'static str,
    requested: &'static str,
    used: &'static str,
    limited: &'static str,
}

/// The refusal rows, in the order they are driven.
fn refusals() -> Vec<Refusal> {
    vec![
        Refusal {
            case: "the pod count",
            namespace: "quota-pod-count",
            hard: json!({ "pods": "1" }),
            held: Some((json!({}), json!({}))),
            requests: json!({}),
            limits: json!({}),
            exceeded: "pods",
            requested: "1",
            used: "1",
            limited: "1",
        },
        Refusal {
            case: "the cpu a pod asks for, in milli-units",
            namespace: "quota-requests-cpu",
            hard: json!({ "requests.cpu": "500m" }),
            held: None,
            requests: json!({ "cpu": "600m" }),
            limits: json!({}),
            exceeded: "requests.cpu",
            requested: "600m",
            used: "0",
            limited: "500m",
        },
        Refusal {
            case: "the memory a pod asks for, over what the namespace already holds",
            namespace: "quota-requests-memory",
            hard: json!({ "requests.memory": "256Mi" }),
            held: Some((json!({ "memory": "128Mi" }), json!({}))),
            requests: json!({ "memory": "200Mi" }),
            limits: json!({}),
            exceeded: "requests.memory",
            requested: "200Mi",
            used: "128Mi",
            limited: "256Mi",
        },
        Refusal {
            case: "the cpu a pod declares as its limit",
            namespace: "quota-limits-cpu",
            hard: json!({ "limits.cpu": "1" }),
            held: None,
            requests: json!({}),
            limits: json!({ "cpu": "1500m" }),
            exceeded: "limits.cpu",
            requested: "1500m",
            used: "0",
            limited: "1",
        },
        Refusal {
            case: "the older spelling of the cpu request limit",
            namespace: "quota-bare-cpu",
            hard: json!({ "cpu": "1" }),
            held: None,
            requests: json!({ "cpu": "2" }),
            limits: json!({}),
            exceeded: "cpu",
            requested: "2",
            used: "0",
            limited: "1",
        },
        Refusal {
            case: "a fraction as the limit",
            namespace: "quota-fraction",
            hard: json!({ "requests.cpu": "0.5" }),
            held: None,
            requests: json!({ "cpu": "750m" }),
            limits: json!({}),
            exceeded: "requests.cpu",
            requested: "750m",
            used: "0",
            limited: "500m",
        },
    ]
}

/// RULE (the refusal): a create a quota leaves no room for is refused `403 Forbidden`,
/// naming the quota that denied it and the quantities it was denied over — and nothing
/// of it is stored.
#[tokio::test]
async fn a_pod_a_quota_leaves_no_room_for_is_refused() {
    let (router, _engine) = emulator_with_pod_identity();
    let config = provisioned_cluster(&router, REGION, "quota-refusals").await;
    let quota = "namespace-limits";

    for row in refusals() {
        let Refusal {
            case,
            namespace,
            hard,
            held,
            requests,
            limits,
            exceeded,
            requested,
            used,
            limited,
        } = row;
        create_namespace(&config, case, namespace).await;
        create_quota(&config, case, namespace, quota, &hard).await;
        if let Some((held_requests, held_limits)) = &held {
            let admitted = create_pod(
                &config,
                case,
                namespace,
                "held",
                Some(held_requests),
                Some(held_limits),
            )
            .await;
            assert_eq!(
                admitted.status, 201,
                "case {case:?}: the pod the namespace already holds is inside the quota, got \
                 {admitted:?}"
            );
        }

        let refused = create_pod(
            &config,
            case,
            namespace,
            "over-quota",
            Some(&requests),
            Some(&limits),
        )
        .await;
        assert_eq!(
            refused.status, 403,
            "case {case:?}: a create the quota leaves no room for is forbidden, got {refused:?}"
        );
        assert_eq!(
            refused.body["reason"],
            json!("Forbidden"),
            "case {case:?}: the refusal is the Forbidden Status, got {:?}",
            refused.body
        );
        let expected = format!(
            "pods \"over-quota\" is forbidden: exceeded quota: {quota}, requested: \
             {exceeded}={requested}, used: {exceeded}={used}, limited: {exceeded}={limited}"
        );
        assert_eq!(
            refused.body["message"],
            json!(expected),
            "case {case:?}: expected the sentence {expected:?}, got {:?}",
            refused.body["message"]
        );

        // Nothing was stored: the namespace holds only what it held before.
        let pods = dial(
            &config,
            case,
            "GET",
            &format!("/api/v1/namespaces/{namespace}/pods"),
            None,
        )
        .await;
        let names: Vec<String> = pods.body["items"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|pod| pod["metadata"]["name"].as_str().map(str::to_string))
            .collect();
        assert!(
            !names.iter().any(|name| name == "over-quota"),
            "case {case:?}: a refused create stores nothing, got {names:?}"
        );
    }
}

/// RULE (the other side of it): a create a quota DOES leave room for is admitted, a
/// quota charges nothing against a resource it does not name, and a quota of one
/// namespace limits no other.
#[tokio::test]
async fn a_create_a_quota_leaves_room_for_is_admitted() {
    let (router, _engine) = emulator_with_pod_identity();
    let config = provisioned_cluster(&router, REGION, "quota-admitted").await;
    let case = "a quota with room left";
    let limited = "quota-room";
    let other = "quota-other-namespace";

    for namespace in [limited, other] {
        create_namespace(&config, case, namespace).await;
    }
    create_quota(
        &config,
        case,
        limited,
        "room",
        &json!({ "pods": "2", "requests.cpu": "1" }),
    )
    .await;

    // Inside the limit on both counts.
    let admitted = create_pod(
        &config,
        case,
        limited,
        "inside",
        Some(&json!({ "cpu": "900m" })),
        None,
    )
    .await;
    assert_eq!(
        admitted.status, 201,
        "case {case:?}: a pod inside the limits is admitted, got {admitted:?}"
    );
    // Exactly AT the limit is still inside it: a usage equal to the limit is not past
    // it.
    let at_the_limit = create_pod(
        &config,
        case,
        limited,
        "at-the-limit",
        Some(&json!({ "cpu": "100m" })),
        None,
    )
    .await;
    assert_eq!(
        at_the_limit.status, 201,
        "case {case:?}: a usage equal to the limit is within it, got {at_the_limit:?}"
    );

    // A resource the quota does not name is charged nothing: this quota says nothing
    // about ConfigMaps, so a ConfigMap create is not refused by it.
    let unrelated = dial(
        &config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{limited}/configmaps"),
        Some(&json!({ "metadata": { "name": "unrelated" } })),
    )
    .await;
    assert_eq!(
        unrelated.status, 201,
        "case {case:?}: a quota on pods and cpu does not limit a ConfigMap, got {unrelated:?}"
    );

    // And the OTHER namespace, which holds no quota, takes a pod the limited one
    // would now refuse.
    let elsewhere = create_pod(
        &config,
        case,
        other,
        "elsewhere",
        Some(&json!({ "cpu": "4" })),
        None,
    )
    .await;
    assert_eq!(
        elsewhere.status, 201,
        "case {case:?}: a quota of one namespace limits no other, got {elsewhere:?}"
    );
}

/// The `status.used` map of a quota document, as a client reads it.
fn used_of(quota: &serde_json::Value) -> serde_json::Value {
    quota["status"]["used"].clone()
}
