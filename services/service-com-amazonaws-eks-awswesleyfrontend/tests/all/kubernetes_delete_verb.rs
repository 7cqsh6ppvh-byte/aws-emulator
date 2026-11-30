// SPDX-License-Identifier: CC0-1.0

//! The DELETE verb of the Kubernetes API server a cluster publishes, over the
//! address the cluster itself publishes.
//!
//! The RULE under test: the API server served at `Cluster$endpoint` ROUTES the
//! delete verb for every resource whose published row advertises it — a namespace
//! and every object inside one — so a delete is answered with what the Kubernetes
//! API answers a delete (the `Success` `Status` naming what was given up, or the
//! object that was given up), after which the object is GONE and reads back as the
//! API server's not-found `Status` (`<resource> "<name>" not found`); a namespace is
//! answered in the phase a namespace being torn down is in and is given up with its
//! content once that teardown is due. Because the verb is routed, it is the
//! AUTHORIZER that decides it: an identity whose bound rules do not grant `delete`
//! is refused `403 Forbidden` with the authorizer's own sentence and the object
//! survives — never `405 MethodNotAllowed`, which answers only a verb no row
//! advertises and tells a client the resource cannot be deleted at all.
//!
//! The rows differ along what the rule generalises over: the API group (the core
//! one and a named one), the resource, whether the object is namespaced or
//! cluster-scoped, what a delete of that resource answers with (a `Status` or the
//! object), and — in the second suite — whether the caller's bound rules grant the
//! verb.
//!
//! The client is the raw kubeconfig-built one [`crate::kubernetes_api::dial`] dials
//! with, so nothing but what the emulator published is used to reach the API.

use std::time::{Duration, Instant};

use serde_json::json;
use service_com_amazonaws_eks_awswesleyfrontend::state::{
    access_policy_arn, ACCESS_SCOPE_TYPE_CLUSTER,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::certificate_authority::REGION;
use crate::kubernetes_api::{dial, kubeconfig_of, poll_until_active, ApiAnswer, Kubeconfig};
use crate::wire::{call, emulator, encode_label, Answer};

/// How long a suite waits for the teardown a namespace delete makes due: far above
/// the span the service owes that move, so the deadline is reached only when the
/// teardown is not coming at all.
const TEARDOWN_DEADLINE: Duration = Duration::from_secs(60);

/// How often the condition is looked at again while waiting for it.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The namespace the first suite's objects live in.
const NAMESPACE: &str = "teardown-team";

/// Create one object through the API and assert it was.
async fn must_create(
    config: &Kubeconfig,
    case: &str,
    collection: &str,
    manifest: &serde_json::Value,
) -> ApiAnswer {
    let created = dial(config, case, "POST", collection, Some(manifest)).await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: expected 201 Created from {collection}, got {created:?}"
    );
    created
}

/// What the Kubernetes API answers a delete of one resource with.
#[derive(Debug)]
enum Answers {
    /// The `Success` `Status`, which is what a delete of most resources answers.
    Status,
    /// The object that was given up, of this `kind` — what a delete of a resource
    /// whose object the server reports back answers.
    Object(&'static str),
}

/// One resource of the served catalog, created and then deleted.
struct DeleteRow {
    label: &'static str,
    /// The resource token the `Status` of a delete names it by.
    resource: &'static str,
    /// The same resource QUALIFIED by its API group, which is how the API server's
    /// sentences name it: the bare token in the core group, `<resource>.<group>`
    /// outside it.
    qualified: &'static str,
    /// Where the create is addressed.
    collection: String,
    /// Where the object itself is addressed.
    object: String,
    manifest: serde_json::Value,
    answers: Answers,
}

impl DeleteRow {
    /// The `metadata.name` the manifest names, which is the name every sentence
    /// about this object carries.
    fn name(&self) -> &str {
        self.manifest["metadata"]["name"].as_str().unwrap_or_default()
    }

    /// The sentence the API server words a read of this object once it is gone with.
    fn not_found(&self) -> String {
        format!("{} \"{}\" not found", self.qualified, self.name())
    }
}

/// The rows: one per resource, spanning the two kinds of answer a delete carries,
/// the core group and two named ones, and both shapes of namespaced object.
fn delete_rows() -> Vec<DeleteRow> {
    let core = format!("/api/v1/namespaces/{NAMESPACE}");
    let apps = format!("/apis/apps/v1/namespaces/{NAMESPACE}");
    let rbac = format!("/apis/rbac.authorization.k8s.io/v1/namespaces/{NAMESPACE}");
    vec![
        DeleteRow {
            label: "a ConfigMap, the object a client stores its settings in",
            resource: "configmaps",
            qualified: "configmaps",
            collection: format!("{core}/configmaps"),
            object: format!("{core}/configmaps/teardown-settings"),
            manifest: json!({
                "metadata": { "name": "teardown-settings" },
                "data": { "log-level": "debug" },
            }),
            answers: Answers::Status,
        },
        DeleteRow {
            label: "a service account",
            resource: "serviceaccounts",
            qualified: "serviceaccounts",
            collection: format!("{core}/serviceaccounts"),
            object: format!("{core}/serviceaccounts/teardown-builder"),
            manifest: json!({ "metadata": { "name": "teardown-builder" } }),
            answers: Answers::Status,
        },
        DeleteRow {
            label: "a Service, which holds an address of the cluster's service block",
            resource: "services",
            qualified: "services",
            collection: format!("{core}/services"),
            object: format!("{core}/services/teardown-front"),
            manifest: json!({
                "metadata": { "name": "teardown-front" },
                "spec": { "selector": { "app": "front" }, "ports": [{ "port": 80 }] },
            }),
            answers: Answers::Status,
        },
        DeleteRow {
            label: "a resource quota, the limits the namespace is held to",
            resource: "resourcequotas",
            qualified: "resourcequotas",
            collection: format!("{core}/resourcequotas"),
            object: format!("{core}/resourcequotas/teardown-quota"),
            manifest: json!({
                "metadata": { "name": "teardown-quota" },
                "spec": { "hard": { "configmaps": "16" } },
            }),
            answers: Answers::Status,
        },
        DeleteRow {
            label: "a pod, whose delete answers the pod it gave up",
            resource: "pods",
            qualified: "pods",
            collection: format!("{core}/pods"),
            object: format!("{core}/pods/teardown-worker"),
            manifest: json!({
                "metadata": { "name": "teardown-worker" },
                "spec": {
                    "containers": [{
                        "name": "app",
                        "image": "public.ecr.aws/docker/library/nginx:1.27",
                    }],
                },
            }),
            answers: Answers::Object("Pod"),
        },
        DeleteRow {
            label: "a Deployment of a named API group, whose delete answers it too",
            resource: "deployments",
            // Outside the core group every sentence about the resource names it by
            // that group, the way apimachinery renders a qualified resource.
            qualified: "deployments.apps",
            collection: format!("{apps}/deployments"),
            object: format!("{apps}/deployments/teardown-web"),
            manifest: json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": { "name": "teardown-web" },
                "spec": {
                    "selector": { "matchLabels": { "app": "teardown-web" } },
                    "template": {
                        "metadata": { "labels": { "app": "teardown-web" } },
                        "spec": {
                            "containers": [{
                                "name": "app",
                                "image": "public.ecr.aws/docker/library/nginx:1.27",
                            }],
                        },
                    },
                },
            }),
            answers: Answers::Object("Deployment"),
        },
        DeleteRow {
            label: "a Role, an object of the group that decides the requests",
            resource: "roles",
            qualified: "roles.rbac.authorization.k8s.io",
            collection: format!("{rbac}/roles"),
            object: format!("{rbac}/roles/teardown-reader"),
            manifest: json!({
                "metadata": { "name": "teardown-reader" },
                "rules": [{ "apiGroups": [""], "resources": ["configmaps"], "verbs": ["get"] }],
            }),
            answers: Answers::Status,
        },
    ]
}

// ---------------------------------------------------------------------------
// RULE: every resource whose published row advertises `delete` serves the verb —
// the object is given up and reads back as the API server's not-found `Status`, and
// a namespace is torn down with its content.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_routed_delete_gives_the_object_up() {
    let router = emulator();
    let config = crate::kubernetes_api::provisioned_cluster(&router, REGION, "k8s-deletes").await;

    must_create(
        &config,
        "the namespace the objects live in",
        "/api/v1/namespaces",
        &json!({ "metadata": { "name": NAMESPACE } }),
    )
    .await;

    for row in &delete_rows() {
        let label = row.label;
        must_create(&config, label, &row.collection, &row.manifest).await;

        let deleted = dial(&config, label, "DELETE", &row.object, None).await;
        assert_eq!(
            deleted.status, 200,
            "case {label:?}: the resource advertises the delete verb, so DELETE {} is served \
             with 200 rather than refused as a verb it does not serve (405), got {deleted:?}",
            row.object
        );
        match row.answers {
            Answers::Status => {
                assert_eq!(
                    deleted.body["kind"],
                    json!("Status"),
                    "case {label:?}: expected the Status a delete answers, got {:?}",
                    deleted.body
                );
                assert_eq!(
                    deleted.body["status"],
                    json!("Success"),
                    "case {label:?}: expected the Success Status, got {:?}",
                    deleted.body
                );
                assert_eq!(
                    deleted.body["details"]["kind"],
                    json!(row.resource),
                    "case {label:?}: the Status names what was given up, got {:?}",
                    deleted.body
                );
                assert_eq!(
                    deleted.body["details"]["name"],
                    json!(row.name()),
                    "case {label:?}: the Status names the object that was given up, got {:?}",
                    deleted.body
                );
            }
            Answers::Object(kind) => {
                assert_eq!(
                    deleted.body["kind"],
                    json!(kind),
                    "case {label:?}: expected the {kind} the delete gave up, got {:?}",
                    deleted.body
                );
                assert_eq!(
                    deleted.body["metadata"]["name"],
                    json!(row.name()),
                    "case {label:?}: the answered object is the one that was deleted, got {:?}",
                    deleted.body
                );
            }
        }

        // BACKED: the object is GONE — the read of it is the API server's not-found
        // `Status`, in the sentence it words one with, and so is a second delete.
        for (what, method) in [("a read", "GET"), ("a second delete", "DELETE")] {
            let answered = dial(&config, label, method, &row.object, None).await;
            assert_eq!(
                answered.status, 404,
                "case {label:?}: {what} of the deleted object must answer the not-found \
                 Status, got {answered:?}"
            );
            assert_eq!(
                answered.body["reason"],
                json!("NotFound"),
                "case {label:?}: {what} of the deleted object carries that reason, got {:?}",
                answered.body
            );
            assert_eq!(
                answered.body["message"],
                json!(row.not_found()),
                "case {label:?}: expected the sentence the API server words {what} of a gone \
                 object in, got {:?}",
                answered.body
            );
        }
    }

    // THE NAMESPACE ITSELF: its delete is answered with the namespace in the phase a
    // namespace being torn down is in, and the namespace is given up once that
    // teardown is due. The wait is for the CONDITION, re-read until it holds or a
    // generous deadline passes.
    //
    // One object is left inside it, so the teardown is shown to take the content
    // with it rather than only the namespace record.
    must_create(
        &config,
        "the object left inside the namespace",
        &format!("/api/v1/namespaces/{NAMESPACE}/configmaps"),
        &json!({ "metadata": { "name": "teardown-leftover" } }),
    )
    .await;
    let path = format!("/api/v1/namespaces/{NAMESPACE}");
    let deleted = dial(&config, "the namespace", "DELETE", &path, None).await;
    assert_eq!(
        deleted.status, 200,
        "case \"the namespace\": the namespaces row advertises the delete verb, so DELETE \
         {path} is served with 200 rather than refused as an unserved verb (405), got \
         {deleted:?}"
    );
    assert_eq!(
        deleted.body["kind"],
        json!("Namespace"),
        "case \"the namespace\": a delete of a namespace answers the namespace, got {:?}",
        deleted.body
    );
    assert_eq!(
        deleted.body["status"]["phase"],
        json!("Terminating"),
        "case \"the namespace\": expected the phase a namespace being torn down is in, got {:?}",
        deleted.body
    );
    assert!(
        deleted.body["metadata"]["deletionTimestamp"]
            .as_str()
            .is_some_and(|stamp| !stamp.is_empty()),
        "case \"the namespace\": the namespace carries the instant it was deleted, got {:?}",
        deleted.body
    );

    let deadline = Instant::now() + TEARDOWN_DEADLINE;
    loop {
        let read = dial(&config, "the namespace", "GET", &path, None).await;
        if read.status == 404 {
            assert_eq!(
                read.body["message"],
                json!(format!("namespaces \"{NAMESPACE}\" not found")),
                "case \"the namespace\": expected the sentence the API server words a read of a \
                 namespace it no longer holds in, got {:?}",
                read.body
            );
            break;
        }
        assert_eq!(
            read.body["status"]["phase"],
            json!("Terminating"),
            "case \"the namespace\": a namespace a delete reached stays in that phase until it \
             is given up, got {read:?}"
        );
        assert!(
            Instant::now() < deadline,
            "case \"the namespace\": the clock owes the namespace its teardown, got {read:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // And its content went with it: the object left inside the namespace is
    // unreachable rather than still served.
    let inside = dial(
        &config,
        "the object left inside the namespace",
        "GET",
        &format!("/api/v1/namespaces/{NAMESPACE}/configmaps/teardown-leftover"),
        None,
    )
    .await;
    assert_eq!(
        inside.status, 404,
        "case \"the object left inside the namespace\": the content went with the namespace, \
         got {inside:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE: a verb the server ROUTES is decided by the authorizer — refused 403
// Forbidden with the authorizer's sentence when the bound rules do not grant it,
// served when they do, and never refused as a verb the resource does not serve.
// ---------------------------------------------------------------------------

/// The access policy that grants the permissions of the Kubernetes `cluster-admin`
/// role, used to stand the objects up before the grant is taken away again.
const CLUSTER_ADMIN_POLICY: &str = "AmazonEKSClusterAdminPolicy";

/// The username the cluster's access entry maps its IAM principal to, which is the
/// user the refusal names.
const MAPPED_USERNAME: &str = "teardown-operator";

/// The Kubernetes group that entry puts the principal in, and which the bindings
/// below bind the roles to.
const OPERATORS_GROUP: &str = "teardown-operators";

/// The namespace whose bound `Role` grants the delete verb.
const GRANTED_NAMESPACE: &str = "teardown-granted";

/// The namespace whose bound `Role` grants everything but the delete verb.
const REFUSED_NAMESPACE: &str = "teardown-refused";

/// The `ClusterRole` the cluster-scoped row addresses, which nothing grants a
/// delete of.
const CLUSTER_ROLE: &str = "teardown-view";

/// The `Role` of each namespace that the named-API-group rows delete — a different
/// object from the Role those rows are decided by.
const SPARE_ROLE: &str = "teardown-spare";

/// Create the cluster this suite's identity is the only mapped principal of, and
/// wait for the clock-owed provisioning to be materialised.
async fn provisioned_cluster(router: &MultiServiceRouter, name: &str) -> Kubeconfig {
    let body = json!({
        "name": name,
        "roleArn": "arn:aws:iam::000000000000:role/eksClusterRole",
        "resourcesVpcConfig": { "subnetIds": ["subnet-aaaa1111", "subnet-bbbb2222"] },
        "accessConfig": {
            "authenticationMode": "API",
            // No bootstrap entry: the credential this suite dials with is mapped by
            // the access entry created below and by nothing else.
            "bootstrapClusterCreatorAdminPermissions": false,
        },
    });
    let created = call(router, REGION, "POST", "/clusters", &body.to_string()).await;
    assert_eq!(
        created.status, 200,
        "setup: expected 200 from CreateCluster({name}), got {created:?}"
    );
    let described = poll_until_active(router, REGION, name).await;
    kubeconfig_of(name, &described)
}

/// `CreateAccessEntry` for `principal_arn`, mapping it to [`MAPPED_USERNAME`] and
/// [`OPERATORS_GROUP`].
async fn create_access_entry(
    router: &MultiServiceRouter,
    cluster: &str,
    principal_arn: &str,
) -> Answer {
    let body = json!({
        "principalArn": principal_arn,
        "username": MAPPED_USERNAME,
        "kubernetesGroups": [OPERATORS_GROUP],
    });
    call(
        router,
        REGION,
        "POST",
        &format!("/clusters/{}/access-entries", encode_label(cluster)),
        &body.to_string(),
    )
    .await
}

/// `AssociateAccessPolicy` for the cluster-admin policy over the whole cluster: the
/// grant that lets the identity stand the objects up.
async fn associate_policy(
    router: &MultiServiceRouter,
    cluster: &str,
    principal_arn: &str,
) -> Answer {
    let body = json!({
        "policyArn": access_policy_arn(CLUSTER_ADMIN_POLICY),
        "accessScope": { "type": ACCESS_SCOPE_TYPE_CLUSTER },
    });
    call(
        router,
        REGION,
        "POST",
        &format!(
            "/clusters/{}/access-entries/{}/access-policies",
            encode_label(cluster),
            encode_label(principal_arn)
        ),
        &body.to_string(),
    )
    .await
}

/// `DisassociateAccessPolicy`: the removal of that grant, which leaves only the
/// bound roles.
async fn disassociate_policy(
    router: &MultiServiceRouter,
    cluster: &str,
    principal_arn: &str,
) -> Answer {
    call(
        router,
        REGION,
        "DELETE",
        &format!(
            "/clusters/{}/access-entries/{}/access-policies/{}",
            encode_label(cluster),
            encode_label(principal_arn),
            encode_label(&access_policy_arn(CLUSTER_ADMIN_POLICY))
        ),
        "",
    )
    .await
}

/// One delete the authorizer decides.
struct AuthorizedRow {
    label: &'static str,
    /// The namespace the request is in, and `None` for a cluster-scoped one.
    namespace: Option<&'static str>,
    /// Where the object is addressed.
    path: String,
    /// The resource token, as the `resource "…"` clause names it.
    resource: &'static str,
    /// The resource qualified by its API group, as the sentence opens.
    qualified: &'static str,
    api_group: &'static str,
    name: &'static str,
    /// Whether the identity's bound rules grant the delete verb here.
    granted: bool,
}

impl AuthorizedRow {
    /// The sentence the authorizer refuses this delete with.
    fn forbidden(&self) -> String {
        let scope = match self.namespace {
            Some(namespace) => format!("in the namespace \"{namespace}\""),
            None => "at the cluster scope".to_string(),
        };
        format!(
            "{} \"{}\" is forbidden: User \"{MAPPED_USERNAME}\" cannot delete resource \"{}\" \
             in API group \"{}\" {scope}",
            self.qualified, self.name, self.resource, self.api_group
        )
    }
}

/// A ConfigMap manifest of `name`.
fn config_map(name: &str) -> serde_json::Value {
    json!({ "metadata": { "name": name }, "data": { "color": "blue" } })
}

/// A Service manifest of `name`.
fn service(name: &str) -> serde_json::Value {
    json!({
        "metadata": { "name": name },
        "spec": { "selector": { "app": name }, "ports": [{ "port": 80 }] },
    })
}

#[tokio::test]
async fn a_routed_delete_is_decided_by_the_authorizer() {
    let router = emulator();
    let cluster = "k8s-delete-authorization";
    let config = provisioned_cluster(&router, cluster).await;

    // The IAM principal the dialling credential speaks for, read from the one
    // definition of it rather than written out here.
    let principal_arn = service_common::caller_principal::ambient_user_arn();
    let entry = create_access_entry(&router, cluster, &principal_arn).await;
    assert_eq!(
        entry.status, 200,
        "setup: expected 200 from CreateAccessEntry, got {entry:?}"
    );
    let associated = associate_policy(&router, cluster, &principal_arn).await;
    assert_eq!(
        associated.status, 200,
        "setup: expected 200 from AssociateAccessPolicy, got {associated:?}"
    );

    // With the cluster-admin policy associated, the identity stands the cluster up:
    // the two namespaces, an object of two resources in each, the cluster-scoped
    // object one row addresses, and the roles and bindings that leave the identity
    // able to delete in ONE of the namespaces and only to read in the other.
    for namespace in [GRANTED_NAMESPACE, REFUSED_NAMESPACE] {
        must_create(
            &config,
            "a namespace the rows address",
            "/api/v1/namespaces",
            &json!({ "metadata": { "name": namespace } }),
        )
        .await;
        must_create(
            &config,
            "the ConfigMap a row deletes",
            &format!("/api/v1/namespaces/{namespace}/configmaps"),
            &config_map("teardown-settings"),
        )
        .await;
        must_create(
            &config,
            "the Service a row deletes",
            &format!("/api/v1/namespaces/{namespace}/services"),
            &service("teardown-front"),
        )
        .await;
        // The object of a NAMED API group a row deletes, so the rows cover a granted
        // and a refused delete outside the core group too. It is not the Role the
        // rows are decided by: deleting that one would take the verdict away with it.
        must_create(
            &config,
            "the Role a row deletes",
            &format!("/apis/rbac.authorization.k8s.io/v1/namespaces/{namespace}/roles"),
            &json!({
                "metadata": { "name": SPARE_ROLE },
                "rules": [{ "apiGroups": [""], "resources": ["configmaps"], "verbs": ["get"] }],
            }),
        )
        .await;
    }
    must_create(
        &config,
        "the cluster-scoped object a row deletes",
        "/apis/rbac.authorization.k8s.io/v1/clusterroles",
        &json!({
            "metadata": { "name": CLUSTER_ROLE },
            "rules": [{ "apiGroups": [""], "resources": ["configmaps"], "verbs": ["get"] }],
        }),
    )
    .await;
    for (namespace, verbs) in [
        (GRANTED_NAMESPACE, json!(["get", "delete"])),
        (REFUSED_NAMESPACE, json!(["get"])),
    ] {
        must_create(
            &config,
            "the Role the namespace's rows are decided by",
            &format!("/apis/rbac.authorization.k8s.io/v1/namespaces/{namespace}/roles"),
            &json!({
                "metadata": { "name": "teardown-role" },
                "rules": [
                    {
                        "apiGroups": [""],
                        "resources": ["configmaps", "services"],
                        "verbs": verbs,
                    },
                    {
                        "apiGroups": ["rbac.authorization.k8s.io"],
                        "resources": ["roles"],
                        "verbs": verbs,
                    },
                ],
            }),
        )
        .await;
        must_create(
            &config,
            "the binding that names the entry's group",
            &format!("/apis/rbac.authorization.k8s.io/v1/namespaces/{namespace}/rolebindings"),
            &json!({
                "metadata": { "name": "teardown-binding" },
                "roleRef": {
                    "apiGroup": "rbac.authorization.k8s.io",
                    "kind": "Role",
                    "name": "teardown-role",
                },
                "subjects": [{ "kind": "Group", "name": OPERATORS_GROUP }],
            }),
        )
        .await;
    }
    // The cluster-scoped grants: reading a `ClusterRole` and reading or deleting a
    // namespace, which is how the cluster-scoped rows below are reached at all —
    // and the delete of a `ClusterRole` is granted by none of them.
    must_create(
        &config,
        "the ClusterRole the cluster-scoped rows are decided by",
        "/apis/rbac.authorization.k8s.io/v1/clusterroles",
        &json!({
            "metadata": { "name": "teardown-cluster-role" },
            "rules": [
                { "apiGroups": [""], "resources": ["namespaces"], "verbs": ["get", "delete"] },
                {
                    "apiGroups": ["rbac.authorization.k8s.io"],
                    "resources": ["clusterroles"],
                    "verbs": ["get"],
                },
            ],
        }),
    )
    .await;
    must_create(
        &config,
        "the cluster-wide binding that names the entry's group",
        "/apis/rbac.authorization.k8s.io/v1/clusterrolebindings",
        &json!({
            "metadata": { "name": "teardown-cluster-binding" },
            "roleRef": {
                "apiGroup": "rbac.authorization.k8s.io",
                "kind": "ClusterRole",
                "name": "teardown-cluster-role",
            },
            "subjects": [{ "kind": "Group", "name": OPERATORS_GROUP }],
        }),
    )
    .await;

    let revoked = disassociate_policy(&router, cluster, &principal_arn).await;
    assert!(
        revoked.status == 200 || revoked.status == 204,
        "setup: expected DisassociateAccessPolicy to be served, got {revoked:?}"
    );

    // The rows differ along the API group, the resource, whether the object is
    // namespaced or cluster-scoped, and whether the bound rules grant the verb.
    let rows = vec![
        AuthorizedRow {
            label: "a ConfigMap the bound Role may delete",
            namespace: Some(GRANTED_NAMESPACE),
            path: format!("/api/v1/namespaces/{GRANTED_NAMESPACE}/configmaps/teardown-settings"),
            resource: "configmaps",
            qualified: "configmaps",
            api_group: "",
            name: "teardown-settings",
            granted: true,
        },
        AuthorizedRow {
            label: "a Service the bound Role may delete",
            namespace: Some(GRANTED_NAMESPACE),
            path: format!("/api/v1/namespaces/{GRANTED_NAMESPACE}/services/teardown-front"),
            resource: "services",
            qualified: "services",
            api_group: "",
            name: "teardown-front",
            granted: true,
        },
        AuthorizedRow {
            label: "the same ConfigMap where the bound Role may only read it",
            namespace: Some(REFUSED_NAMESPACE),
            path: format!("/api/v1/namespaces/{REFUSED_NAMESPACE}/configmaps/teardown-settings"),
            resource: "configmaps",
            qualified: "configmaps",
            api_group: "",
            name: "teardown-settings",
            granted: false,
        },
        AuthorizedRow {
            label: "the same Service where the bound Role may only read it",
            namespace: Some(REFUSED_NAMESPACE),
            path: format!("/api/v1/namespaces/{REFUSED_NAMESPACE}/services/teardown-front"),
            resource: "services",
            qualified: "services",
            api_group: "",
            name: "teardown-front",
            granted: false,
        },
        AuthorizedRow {
            label: "an object of a NAMED API group the bound Role may delete",
            namespace: Some(GRANTED_NAMESPACE),
            path: format!(
                "/apis/rbac.authorization.k8s.io/v1/namespaces/{GRANTED_NAMESPACE}/roles/\
                 {SPARE_ROLE}"
            ),
            resource: "roles",
            qualified: "roles.rbac.authorization.k8s.io",
            api_group: "rbac.authorization.k8s.io",
            name: SPARE_ROLE,
            granted: true,
        },
        AuthorizedRow {
            label: "the same object of that group where the bound Role may only read it",
            namespace: Some(REFUSED_NAMESPACE),
            path: format!(
                "/apis/rbac.authorization.k8s.io/v1/namespaces/{REFUSED_NAMESPACE}/roles/\
                 {SPARE_ROLE}"
            ),
            resource: "roles",
            qualified: "roles.rbac.authorization.k8s.io",
            api_group: "rbac.authorization.k8s.io",
            name: SPARE_ROLE,
            granted: false,
        },
        AuthorizedRow {
            label: "a cluster-scoped object of a named API group, granted to nobody",
            namespace: None,
            path: format!("/apis/rbac.authorization.k8s.io/v1/clusterroles/{CLUSTER_ROLE}"),
            resource: "clusterroles",
            qualified: "clusterroles.rbac.authorization.k8s.io",
            api_group: "rbac.authorization.k8s.io",
            name: CLUSTER_ROLE,
            granted: false,
        },
    ];

    for row in &rows {
        let label = row.label;
        let deleted = dial(&config, label, "DELETE", &row.path, None).await;
        if row.granted {
            assert_eq!(
                deleted.status, 200,
                "case {label:?}: the bound rules grant the verb and the server routes it, so \
                 the delete is served with 200 rather than refused (403, or 405 for an \
                 unserved verb), got {deleted:?}"
            );
            let read = dial(&config, label, "GET", &row.path, None).await;
            assert_eq!(
                read.status, 404,
                "case {label:?}: the object the authorizer admitted the delete of is gone, got \
                 {read:?}"
            );
            assert_eq!(
                read.body["message"],
                json!(format!("{} \"{}\" not found", row.qualified, row.name)),
                "case {label:?}: expected the sentence the API server words a read of a gone \
                 object in, got {:?}",
                read.body
            );
        } else {
            assert_eq!(
                deleted.status, 403,
                "case {label:?}: the server routes the verb and the bound rules do not grant \
                 it, so the delete is forbidden with 403 rather than refused as an unserved \
                 verb (405), got {deleted:?}"
            );
            assert_eq!(
                deleted.body["reason"],
                json!("Forbidden"),
                "case {label:?}: expected the reason of an unauthorized request, got {:?}",
                deleted.body
            );
            let expected = row.forbidden();
            let message = deleted.body["message"].as_str().unwrap_or_default();
            assert_eq!(
                message, expected,
                "case {label:?}: expected the authorizer's sentence {expected:?}, got {message:?}"
            );
            // BACKED: a refused delete gave nothing up — the object is still there.
            let read = dial(&config, label, "GET", &row.path, None).await;
            assert_eq!(
                read.status, 200,
                "case {label:?}: a refused delete leaves the object where it was, got {read:?}"
            );
            assert_eq!(
                read.body["metadata"]["name"],
                json!(row.name),
                "case {label:?}: the object that survived is the one addressed, got {:?}",
                read.body
            );
        }
    }

    // The namespace the cluster-wide binding DOES grant the delete of: the whole
    // teardown runs under the authorizer's verdict rather than under the
    // cluster-admin grant, which was taken away above.
    let path = format!("/api/v1/namespaces/{GRANTED_NAMESPACE}");
    let deleted = dial(&config, "the granted namespace", "DELETE", &path, None).await;
    assert_eq!(
        deleted.status, 200,
        "case \"the granted namespace\": the cluster-wide binding grants the verb, so the \
         delete is served, got {deleted:?}"
    );
    assert_eq!(
        deleted.body["status"]["phase"],
        json!("Terminating"),
        "case \"the granted namespace\": expected the phase a namespace being torn down is in, \
         got {:?}",
        deleted.body
    );
    let deadline = Instant::now() + TEARDOWN_DEADLINE;
    loop {
        let read = dial(&config, "the granted namespace", "GET", &path, None).await;
        if read.status == 404 {
            assert_eq!(
                read.body["message"],
                json!(format!("namespaces \"{GRANTED_NAMESPACE}\" not found")),
                "case \"the granted namespace\": expected the sentence the API server words a \
                 read of a namespace it no longer holds in, got {:?}",
                read.body
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case \"the granted namespace\": the clock owes the namespace its teardown, got \
             {read:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
