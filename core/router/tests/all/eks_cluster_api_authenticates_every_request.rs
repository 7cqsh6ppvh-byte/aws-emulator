// SPDX-License-Identifier: CC0-1.0

//! The cluster Kubernetes API an Amazon EKS cluster publishes AUTHENTICATES every
//! request it serves.
//!
//! RULE: the Kubernetes API server a cluster publishes
//! (`Cluster$endpoint`, reached under `Cluster$certificateAuthority.data`) decides
//! WHO a request speaks for from the bearer token the request carries and from
//! nothing else, before it routes anything — so a request that presents no token, or
//! one no credential can be read out of, speaks for nobody and is refused HTTP 401
//! carrying the Kubernetes `Status` object of that class (`kind` `Status`,
//! `apiVersion` `v1`, `status` `Failure`, `reason` `Unauthorized`, `message`
//! `Unauthorized`, `code` 401), whatever path it addresses, whether the server routes
//! that path at all, and whether the path is one a cluster of stock Kubernetes would
//! hand an anonymous caller. HTTP 403 `Forbidden` belongs to a request that DID
//! authenticate and whose identity the authorizer then refused; an unauthenticated
//! caller is never answered 2xx and never answered 403.
//!
//! Three services have to agree for that to hold, which is why this suite lives here
//! rather than in the EKS crate: the token a client presents is a presigned
//! `sts:GetCallerIdentity` request, so the credential it is built from is resolved by
//! STS — a long-term key to the IAM user that holds it, a session key to the role the
//! session was minted on — and only then does EKS's own mapping (the cluster's access
//! entries) decide which Kubernetes identity the request is served as.
//!
//! The rows differ along what the rule generalises over: the PATH addressed (the
//! server's own version document, with and without the trailing slash; the health
//! paths a stock cluster binds to `system:unauthenticated`; the discovery documents; a
//! published OpenAPI document; a cluster-scoped collection; a path the server serves
//! nothing at), the METHOD (a read and a create), and — on the authenticated side —
//! the CLASS of credential the token is built from (the account's own published key,
//! an IAM user's long-term key, and a session key STS minted on a role), beside a
//! credential the cluster maps to no Kubernetes identity at all.
//!
//! The AWS-side harness is the test crate's own `eks_wire`; the kubeconfig reader and
//! the CA-pinned client come from
//! `eks_pod_identity_credentials_are_scoped_to_the_role.rs`, so nothing is written
//! twice. What is this suite's own is the dialler below, which can address the
//! published endpoint carrying NO `Authorization` header at all.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::eks_pod_identity_credentials_are_scoped_to_the_role::{
    kubernetes_client, provisioned_kubeconfig, served_origin,
};
use crate::eks_wire::{eks, iam, kubernetes_bearer_token, role_arn, sts, DEFAULT_ACCESS_KEY_ID};
use crate::query_wire::element;

/// Keep the assembly and the requests on a thread with room: the cluster's data plane
/// opens a listener of the emulator's own, and the service crates' futures are deep.
const STACK_SIZE: usize = 64 * 1024 * 1024;

/// The subnets a `CreateCluster` names here. No EC2 is mounted on this engine, so these
/// are ids rather than subnets read back from a VPC: what the rule is about is the
/// cluster's API server, not where its control plane is placed.
const SUBNETS: [&str; 2] = ["subnet-0a1b2c3d", "subnet-1a2b3c4d"];

/// One answer from the published Kubernetes API address.
#[derive(Debug)]
struct ApiAnswer {
    status: u16,
    body: Value,
}

/// One request a row addresses at the published endpoint.
struct Addressed {
    case: &'static str,
    method: &'static str,
    path: &'static str,
    /// The base name of the namespace a creating row writes, and `None` for a row that
    /// only reads. The row's own suffix is appended, so each caller creates its own.
    creates: Option<&'static str>,
    /// What the CLUSTER CREATOR — an identity the cluster maps to cluster-admin — is
    /// answered on the same request, and `None` for a path this server routes nothing
    /// at, where the only requirement is that the answer is not the refusal of an
    /// unauthenticated caller.
    served: Option<u16>,
}

/// The requests every credential class below is driven over.
///
/// The health paths carry a SOURCE: Kubernetes binds `/healthz`, `/livez`, `/readyz`
/// and `/version` to `system:unauthenticated` through its `system:public-info-viewer`
/// ClusterRole, which is exactly what EKS does not do — it disables anonymous
/// authentication on the cluster API server — so those paths are rows of this table
/// rather than exceptions to it.
fn addressed() -> Vec<Addressed> {
    vec![
        Addressed {
            case: "the server's own version document",
            method: "GET",
            path: "/version",
            creates: None,
            served: Some(200),
        },
        Addressed {
            case: "the version document addressed with a trailing slash",
            method: "GET",
            path: "/version/",
            creates: None,
            served: Some(200),
        },
        Addressed {
            case: "the server's liveness path",
            method: "GET",
            path: "/healthz",
            creates: None,
            served: None,
        },
        Addressed {
            case: "the server's livez path",
            method: "GET",
            path: "/livez",
            creates: None,
            served: None,
        },
        Addressed {
            case: "the server's readiness path",
            method: "GET",
            path: "/readyz",
            creates: None,
            served: None,
        },
        Addressed {
            case: "the core group's version list",
            method: "GET",
            path: "/api",
            creates: None,
            served: Some(200),
        },
        Addressed {
            case: "the group list",
            method: "GET",
            path: "/apis",
            creates: None,
            served: Some(200),
        },
        Addressed {
            case: "the core group's discovery document",
            method: "GET",
            path: "/api/v1",
            creates: None,
            served: Some(200),
        },
        Addressed {
            case: "a published OpenAPI document",
            method: "GET",
            path: "/openapi/v2",
            creates: None,
            served: Some(200),
        },
        Addressed {
            case: "a cluster-scoped collection",
            method: "GET",
            path: "/api/v1/namespaces",
            creates: None,
            served: Some(200),
        },
        Addressed {
            case: "a cluster-scoped create",
            method: "POST",
            path: "/api/v1/namespaces",
            creates: Some("authenticated-by"),
            served: Some(201),
        },
        Addressed {
            case: "a path the server serves nothing at",
            method: "GET",
            path: "/api/v1/nowhere",
            creates: None,
            served: Some(404),
        },
    ]
}

/// The manifest a creating row carries, named for the caller that sends it so each
/// caller addresses an object of its own.
fn manifest(row: &Addressed, caller: &str) -> Option<Value> {
    row.creates
        .map(|base| json!({ "metadata": { "name": format!("{base}-{caller}") } }))
}

/// One request to the cluster's published Kubernetes API address, presenting `bearer`
/// — and, for `None`, carrying NO `Authorization` header at all, which is the request
/// an anonymous client makes.
fn dial(
    client: &reqwest::blocking::Client,
    origin: &str,
    case: &str,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    body: Option<&Value>,
) -> ApiAnswer {
    let verb = reqwest::Method::from_bytes(method.as_bytes())
        .unwrap_or_else(|error| panic!("case {case:?}: {method:?} must be a method: {error}"));
    let mut request = client
        .request(verb, format!("{origin}{path}"))
        .header("content-type", "application/json");
    if let Some(bearer) = bearer {
        request = request.header("authorization", format!("Bearer {bearer}"));
    }
    if let Some(body) = body {
        request = request.body(body.to_string());
    }
    let response = request.send().unwrap_or_else(|error| {
        panic!("case {case:?}: {method} {path} must reach the published endpoint: {error}")
    });
    let status = response.status().as_u16();
    let text = response.text().unwrap_or_default();
    ApiAnswer {
        status,
        body: serde_json::from_str(&text).unwrap_or(Value::Null),
    }
}

/// Assert `answered` is the refusal an API server answers a request it could not
/// authenticate with: HTTP 401 carrying the Kubernetes `Status` object of that class.
fn assert_unauthorized(case: &str, answered: &ApiAnswer) {
    assert_eq!(
        answered.status, 401,
        "case {case:?}: expected 401 Unauthorized, got {answered:?}"
    );
    for (member, expected) in [
        ("kind", json!("Status")),
        ("apiVersion", json!("v1")),
        ("status", json!("Failure")),
        ("reason", json!("Unauthorized")),
        ("message", json!("Unauthorized")),
        ("code", json!(401)),
    ] {
        assert_eq!(
            answered.body[member], expected,
            "case {case:?}: the Status member {member:?} must be {expected:?}, got {:?}",
            answered.body
        );
    }
}

/// The three services the rule spans, over ONE engine: EKS publishes the cluster's
/// Kubernetes API and holds its access entries, IAM holds the users and roles, STS says
/// which principal a credential speaks for.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These rows exercise handler behaviour, not request signing.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_eks_awswesleyfrontend::EmulatedService::new(engine),
    );
    router
}

/// A runtime carrying the IO driver the cluster's own listener is opened on.
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(STACK_SIZE)
        .enable_all()
        .build()
        .expect("a runtime with the IO driver")
}

/// Create the cluster `name`, wait for the clock-owed provisioning, and answer the
/// client and origin a kubeconfig-built caller reaches its Kubernetes API with.
fn provisioned_cluster(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
) -> (reqwest::blocking::Client, String) {
    let created = eks(
        router,
        runtime,
        "POST",
        "/clusters",
        Some(json!({
            "name": name,
            "roleArn": role_arn("eksClusterRole"),
            "resourcesVpcConfig": {
                "subnetIds": SUBNETS,
                "endpointPublicAccess": true,
            },
            "accessConfig": {
                "authenticationMode": "API_AND_CONFIG_MAP",
                "bootstrapClusterCreatorAdminPermissions": true,
            },
        })),
    );
    assert_eq!(
        created.status, 200,
        "setup: the cluster {name:?} must be created, got {created:?}"
    );
    let config = provisioned_kubeconfig(router, runtime, name);
    let origin = served_origin(&config);
    (kubernetes_client(&config), origin)
}

/// Create the IAM user `name` with a long-term access key of its own; answers
/// `(the user's ARN, the access key id)`.
fn user_with_key(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
) -> (String, String) {
    let created = iam(router, runtime, "CreateUser", &[("UserName", name)]);
    assert_eq!(
        created.status, 200,
        "setup: CreateUser {name:?} must succeed, got {created:?}"
    );
    let arn = element(&created.text, "Arn");
    let key = iam(router, runtime, "CreateAccessKey", &[("UserName", name)]);
    assert_eq!(
        key.status, 200,
        "setup: CreateAccessKey for {name:?} must succeed, got {key:?}"
    );
    (arn, element(&key.text, "AccessKeyId"))
}

/// Create the role `name`, assume it, and answer `(the role's ARN, the session's access
/// key id)` — the credential class a kubeconfig's credential plugin is handed when the
/// caller is a role session rather than a user.
fn role_session_key(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    name: &str,
) -> (String, String) {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {
                "AWS": format!("arn:aws:iam::{}:root", engine::emulator_account_id()),
            },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        router,
        runtime,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", trust.as_str())],
    );
    assert_eq!(
        created.status, 200,
        "setup: CreateRole {name:?} must succeed, got {created:?}"
    );
    let arn = element(&created.text, "Arn");
    let assumed = sts(
        router,
        runtime,
        "AssumeRole",
        &[("RoleArn", arn.as_str()), ("RoleSessionName", "cluster-api")],
    );
    assert_eq!(
        assumed.status, 200,
        "setup: AssumeRole on {name:?} must succeed, got {assumed:?}"
    );
    (arn, element(&assumed.text, "AccessKeyId"))
}

/// Map `principal_arn` into the cluster as `username`, which is what makes a credential
/// that speaks for it an identity of this cluster.
fn access_entry(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    cluster: &str,
    principal_arn: &str,
    username: &str,
) {
    let created = eks(
        router,
        runtime,
        "POST",
        &format!("/clusters/{cluster}/access-entries"),
        Some(json!({ "principalArn": principal_arn, "username": username })),
    );
    assert_eq!(
        created.status, 200,
        "setup: CreateAccessEntry for {principal_arn:?} must succeed, got {created:?}"
    );
}

/// RULE: a request to the published cluster API that carries no `Authorization` header
/// is refused 401 with the Kubernetes `Status` object of that class, whatever it
/// addresses — the health and version paths a stock cluster hands an anonymous caller
/// included — and before anything is routed, so it leaves no object behind.
#[test]
fn an_anonymous_request_to_the_published_cluster_api_is_refused_unauthorized() {
    std::thread::Builder::new()
        .name("eks-cluster-api-anonymous".to_string())
        .stack_size(STACK_SIZE)
        .spawn(|| {
            let router = emulator();
            let runtime = runtime();
            let cluster = "anonymous-at-the-endpoint";
            let (client, origin) = provisioned_cluster(&router, &runtime, cluster);
            let creator = kubernetes_bearer_token(DEFAULT_ACCESS_KEY_ID);

            // The authenticated read of the same path first, so the refusal below is
            // the authentication and not the endpoint: this is the order a client that
            // reads a 200 as proof its token was accepted makes the two calls in.
            let before = dial(
                &client,
                &origin,
                "the version document, authenticated",
                "GET",
                "/version",
                Some(&creator),
                None,
            );
            assert_eq!(
                before.status, 200,
                "case the version document, authenticated: expected 200, got {before:?}"
            );
            assert!(
                before.body["gitVersion"].is_string(),
                "case the version document, authenticated: expected the version document, got \
                 {before:?}"
            );

            for row in addressed() {
                let case = format!("{} addressed anonymously", row.case);
                let body = manifest(&row, "anonymous");
                let answered = dial(
                    &client,
                    &origin,
                    &case,
                    row.method,
                    row.path,
                    None,
                    body.as_ref(),
                );
                assert_unauthorized(&case, &answered);
            }

            // Refused before anything was routed: the create the anonymous row made
            // left no object for an admitted caller to read.
            let read_back = dial(
                &client,
                &origin,
                "the read-back of the anonymous create",
                "GET",
                "/api/v1/namespaces/authenticated-by-anonymous",
                Some(&creator),
                None,
            );
            assert_eq!(
                read_back.status, 404,
                "case the read-back of the anonymous create: a refused create stores nothing, \
                 got {read_back:?}"
            );

            // And the refusals changed nothing about the credential that does
            // authenticate: the same read is served afterwards as before.
            let after = dial(
                &client,
                &origin,
                "the version document, authenticated again",
                "GET",
                "/version",
                Some(&creator),
                None,
            );
            assert_eq!(
                after.status, 200,
                "case the version document, authenticated again: expected 200, got {after:?}"
            );
            assert_eq!(
                after.body, before.body,
                "case the version document, authenticated again: expected the same document as \
                 before the anonymous requests, got {after:?}"
            );
        })
        .expect("the suite thread must spawn")
        .join()
        .expect("the suite must not panic");
}

/// RULE: the same requests, presented with a token built from a credential STS resolves
/// to a principal the cluster maps, are never the 401 of an unauthenticated caller — for
/// every class of credential a kubeconfig's plugin builds one from — while a credential
/// the cluster maps to no identity is that 401, and an identity that DID authenticate and
/// whose request the authorizer refuses is 403 `Forbidden` instead.
#[test]
fn the_same_requests_are_authenticated_for_every_credential_class_the_cluster_maps() {
    std::thread::Builder::new()
        .name("eks-cluster-api-authenticated".to_string())
        .stack_size(STACK_SIZE)
        .spawn(|| {
            let router = emulator();
            let runtime = runtime();
            let cluster = "credentials-at-the-endpoint";
            let (client, origin) = provisioned_cluster(&router, &runtime, cluster);

            // The three credential classes a client reaches a cluster with, each mapped
            // into the cluster — beside one the cluster maps to nobody.
            let (user_arn, user_key) = user_with_key(&router, &runtime, "cluster-api-user");
            let (role_principal_arn, session_key) =
                role_session_key(&router, &runtime, "cluster-api-role");
            let (_, unmapped_key) = user_with_key(&router, &runtime, "cluster-api-stranger");
            access_entry(&router, &runtime, cluster, &user_arn, "mapped-user");
            access_entry(&router, &runtime, cluster, &role_principal_arn, "mapped-role");

            // (the caller, the name its own objects carry, the credential its token is
            // built from) — the account's own published key, an IAM user's long-term
            // key, and a session key minted on a role.
            let callers = [
                (
                    "the cluster creator",
                    "creator",
                    DEFAULT_ACCESS_KEY_ID.to_string(),
                ),
                ("an IAM user the cluster maps", "user", user_key),
                ("a role session the cluster maps", "session", session_key),
            ];
            for (caller, slug, access_key_id) in &callers {
                let token = kubernetes_bearer_token(access_key_id);
                for row in addressed() {
                    let case = format!("{} presented by {caller}", row.case);
                    let body = manifest(&row, slug);
                    let answered = dial(
                        &client,
                        &origin,
                        &case,
                        row.method,
                        row.path,
                        Some(&token),
                        body.as_ref(),
                    );
                    assert_ne!(
                        answered.status, 401,
                        "case {case:?}: a credential the cluster maps authenticates, got \
                         {answered:?}"
                    );
                    // What the identity may DO is the authorizer's business; the creator
                    // is mapped to cluster-admin, so its answer is the served one.
                    if let (Some(expected), "the cluster creator") = (row.served, *caller) {
                        assert_eq!(
                            answered.status, expected,
                            "case {case:?}: expected HTTP {expected}, got {answered:?}"
                        );
                    }
                }
            }

            // A credential that speaks for a principal the cluster maps to NO Kubernetes
            // identity authenticates as nobody, whatever it addresses.
            let stranger = kubernetes_bearer_token(&unmapped_key);
            for path in ["/version", "/api/v1/namespaces"] {
                let case = format!("{path} presented by a principal the cluster maps to nobody");
                let answered = dial(
                    &client,
                    &origin,
                    &case,
                    "GET",
                    path,
                    Some(&stranger),
                    None,
                );
                assert_unauthorized(&case, &answered);
            }

            // And the refusal of an identity that DID authenticate is the other class:
            // 403 Forbidden, naming the username it was taken for — the mapped user
            // carries no Kubernetes group, so nothing admits it to the collection.
            let case = "a mapped identity the authorizer does not admit";
            let refused = dial(
                &client,
                &origin,
                case,
                "GET",
                "/api/v1/namespaces",
                Some(&kubernetes_bearer_token(&callers[1].2)),
                None,
            );
            assert_eq!(
                refused.status, 403,
                "case {case:?}: an authenticated identity is refused 403, got {refused:?}"
            );
            assert_eq!(
                refused.body["reason"],
                json!("Forbidden"),
                "case {case:?}: the Status reason must be Forbidden, got {:?}",
                refused.body
            );
        })
        .expect("the suite thread must spawn")
        .join()
        .expect("the suite must not panic");
}
