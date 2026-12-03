// SPDX-License-Identifier: CC0-1.0

//! The MUTATING ADMISSION a cluster's Kubernetes API server applies to a Pod it
//! admits, over the address the cluster publishes as its `endpoint`.
//!
//! The RULE under test: **a pod is admitted carrying the credential-delivery
//! environment and the projected service account token volume of every identity
//! feature in force for the SERVICE ACCOUNT it runs as — EKS Pod Identity where the
//! control plane holds an association for `(namespace, serviceAccount)` and the
//! cluster runs the agent add-on that serves it, and IAM roles for service accounts
//! where the account object itself names a role — and a pod of an identity neither
//! feature binds reads back exactly as it was submitted.** Each feature writes its
//! own variables on EVERY container of the pod and mounts its own projected token
//! volume, neither overwrites a variable the manifest already declares, and an
//! add-on's own workload is subject to the same admission because it runs as the
//! service account that add-on's install creates for it.
//!
//! The rows differ along what the rule generalises over: whether the cluster runs
//! the credential-delivery agent at all, whether the identity is bound by an
//! association, by a role the account object names, by both or by neither, how many
//! containers the pod declares, whether a container already declares one of the
//! variables, and — for the add-on workloads — which `apps/v1` resource the
//! workload is and whether its own account is the associated one.
//!
//! The values each feature delivers (the variable names, the agent's URI, each
//! feature's mount directory and projected volume) are the ones the service
//! PUBLISHES for them, so a case states what a pod carries rather than restating a
//! value; what those values have to BE is asserted separately, over their shape and
//! over how they relate to one another — an http URI under a link-local address, two
//! members of one environment family, and a token file inside the directory the
//! volume holding it is mounted at. Every wait is for a CONDITION, re-read until it
//! holds or a generous deadline passes; nothing here measures elapsed time.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_pod_spec::MAX_CONTAINERS_PER_POD;
use smithy_server_runtime::MultiServiceRouter;

use crate::addon_lifecycle::{create_addon, describe_addon};
use crate::certificate_authority::REGION;
use crate::kubernetes_api::{dial, ApiAnswer, Kubeconfig};
use crate::kubernetes_cluster_resources::{
    active_nodegroup, instance, published_cluster, register_nodes,
};
use crate::pod_identity_associations::create_association;

/// How long a polled condition is given before the case fails. Generous: the spans
/// these cases wait out are the service's own, and nothing here measures elapsed
/// time.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often a polled condition is looked at again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The namespace an EKS-managed add-on is installed into.
const KUBE_SYSTEM: &str = "kube-system";

/// The status an installed add-on settles in.
const ACTIVE: &str = "ACTIVE";

/// The role an association in these cases binds a service account to, and the role
/// an annotated service account names. Two different roles, so a case can tell the
/// variable one feature writes from the other's.
const ASSOCIATION_ROLE: &str = "arn:aws:iam::000000000000:role/PodIdentityRole";
/// See [`ASSOCIATION_ROLE`].
const WEB_IDENTITY_ROLE: &str = "arn:aws:iam::000000000000:role/IrsaRole";

/// The add-on that runs the agent delivering an EKS Pod Identity credential.
const AGENT_ADDON: &str = "eks-pod-identity-agent";

/// The values each feature's delivery is made of are the ones the SERVICE publishes
/// for it — the variable names, the agent's URI, the mount directory of each
/// feature's projected token and the volume each is projected into — so a case
/// states what a pod carries rather than restating one of those values.
///
/// What they have to BE is asserted on its own, over their shape and over how they
/// relate to each other, by
/// [`the_published_delivery_values_have_the_shape_each_feature_requires`]: a URI
/// under a link-local address, two members of one environment family, and a token
/// file inside the directory the volume for it is mounted at. The cases below then
/// assert that the pods carry exactly those, consistently with the volumes the same
/// pod projects.
use service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_pod_identity::{
    agent_credential_uri, authorization_token_file_variable, credential_uri_variable,
    pod_identity_token_path, projected_mount_directory, role_arn_annotation,
    web_identity_token_path, AGENT_ADDRESS, POD_IDENTITY_MOUNT_DOMAIN, POD_IDENTITY_TOKEN_VOLUME,
    STS_AUDIENCE, WEB_IDENTITY_MOUNT_DOMAIN, WEB_IDENTITY_TOKEN_FILE, WEB_IDENTITY_TOKEN_VOLUME,
};

/// The directory the projected token of the feature keyed under `domain` is mounted
/// under inside the pod.
fn mount_directory(domain: &str) -> String {
    projected_mount_directory(domain)
}

/// The audience an EKS Pod Identity token is projected for, which is also the
/// domain its volume is mounted under. SOURCE: the EKS Auth service's own model,
/// which documents the audience of the token `AssumeRoleForPodIdentity` accepts as
/// always that value.
const PODS_DOMAIN: &str = POD_IDENTITY_MOUNT_DOMAIN;

/// The volumes each feature projects its token into, and the file name inside the
/// web identity one.
const POD_IDENTITY_VOLUME: &str = POD_IDENTITY_TOKEN_VOLUME;
/// See [`POD_IDENTITY_VOLUME`].
const WEB_IDENTITY_VOLUME: &str = WEB_IDENTITY_TOKEN_VOLUME;
/// See [`POD_IDENTITY_VOLUME`].
const WEB_IDENTITY_FILE: &str = WEB_IDENTITY_TOKEN_FILE;

/// The published values of both features are the ones those features define: the
/// agent's credential URI addresses a LINK-LOCAL address — an address a pod reaches
/// only inside itself, never a host off the machine — under a path of its own; the
/// two credential-source variables are two MEMBERS of one environment family, so
/// they share the family's leading words and differ after them; and each feature's
/// token file sits inside the directory its own projected volume is mounted at,
/// under a domain of its own, which is what makes the variable and the mount agree.
#[test]
fn the_published_delivery_values_have_the_shape_each_feature_requires() {
    assert!(
        AGENT_ADDRESS.is_link_local(),
        "the agent is reached at a link-local address, got {AGENT_ADDRESS}"
    );
    let uri = agent_credential_uri();
    let address = AGENT_ADDRESS.to_string();
    assert_eq!(
        uri.split('/').nth(2),
        Some(address.as_str()),
        "the credential URI addresses the agent's own address, got {uri:?}"
    );
    assert!(
        uri.starts_with("http://") && uri.ends_with(|last: char| last.is_ascii_alphanumeric()),
        "the credential URI is an http URL with a path, got {uri:?}"
    );

    let family = |variable: &str| -> String {
        variable
            .split('_')
            .take(2)
            .collect::<Vec<&str>>()
            .join("_")
    };
    let (fetch, authorize) = (credential_uri_variable(), authorization_token_file_variable());
    assert_eq!(
        family(&fetch),
        family(&authorize),
        "the two variables are members of one family, got {fetch:?} and {authorize:?}"
    );
    assert_ne!(
        fetch, authorize,
        "the member naming the URI is not the member naming the token file, got {fetch:?}"
    );
    for variable in [&fetch, &authorize] {
        assert!(
            variable
                .chars()
                .all(|character| character.is_ascii_uppercase() || character == '_'),
            "an environment variable the SDKs read is upper case, got {variable:?}"
        );
    }

    // (the feature's domain, the file its variable points at, the file its volume
    // projects the token under) — each file is inside that feature's own mount
    // directory, and the two features' directories differ.
    let rows = [
        (
            PODS_DOMAIN,
            pod_identity_token_path(),
            POD_IDENTITY_VOLUME.to_string(),
        ),
        (
            WEB_IDENTITY_MOUNT_DOMAIN,
            web_identity_token_path(),
            WEB_IDENTITY_FILE.to_string(),
        ),
    ];
    for (domain, path, file) in &rows {
        let directory = mount_directory(domain);
        assert_eq!(
            path.as_str(),
            format!("{directory}/{file}"),
            "case {domain:?}: the token file is the projected file inside the mount \
             directory, got {path:?}"
        );
        assert!(
            directory.starts_with('/') && directory.contains(domain),
            "case {domain:?}: the mount directory is an absolute path under the feature's \
             domain, got {directory:?}"
        );
    }
    assert_ne!(
        mount_directory(rows[0].0),
        mount_directory(rows[1].0),
        "each feature mounts its token under a directory of its own"
    );
}

/// The variables IAM roles for service accounts writes, beside the role and the
/// token file: the Region the exchange is made in, under both names the SDKs read
/// it from, and the endpoint mode the webhook sets.
fn web_identity_region_variables() -> Vec<(String, String)> {
    vec![
        (
            "AWS_STS_REGIONAL_ENDPOINTS".to_string(),
            "regional".to_string(),
        ),
        ("AWS_DEFAULT_REGION".to_string(), REGION.to_string()),
        ("AWS_REGION".to_string(), REGION.to_string()),
    ]
}

/// Create the namespace `name` through the published address.
async fn create_namespace(config: &Kubeconfig, case: &str, name: &str) {
    let created = dial(
        config,
        case,
        "POST",
        "/api/v1/namespaces",
        Some(&json!({ "metadata": { "name": name } })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: the namespace must be created, got {created:?}"
    );
}

/// Create the service account `name` of `namespace`, carrying the role annotation
/// when `role_arn` names one — which is how a client binds an account to a role for
/// IAM roles for service accounts.
async fn create_service_account(
    config: &Kubeconfig,
    case: &str,
    namespace: &str,
    name: &str,
    role_arn: Option<&str>,
) {
    let mut metadata = json!({ "name": name });
    if let Some(role_arn) = role_arn {
        metadata["annotations"] = json!({ role_arn_annotation(): role_arn });
    }
    let created = dial(
        config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{namespace}/serviceaccounts"),
        Some(&json!({ "metadata": metadata })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: the service account must be created, got {created:?}"
    );
}

/// Install `addon` on `cluster` and wait until the control plane reports it
/// `ACTIVE`, which is when its resources are applied in the cluster.
async fn installed_addon(router: &MultiServiceRouter, cluster: &str, addon: &str) {
    let installed = create_addon(router, cluster, &json!({ "addonName": addon })).await;
    assert_eq!(
        installed.status, 200,
        "setup {addon:?}: the add-on must install, got {installed:?}"
    );
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = describe_addon(router, cluster, addon).await;
        if described.body["addon"]["status"] == json!(ACTIVE) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "setup {addon:?}: the clock owes this install {ACTIVE}, got {described:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Bind `(namespace, service_account)` of `cluster` to `role_arn`.
async fn associate(
    router: &MultiServiceRouter,
    cluster: &str,
    namespace: &str,
    service_account: &str,
    role_arn: &str,
) {
    let associated = create_association(
        router,
        REGION,
        cluster,
        &json!({
            "namespace": namespace,
            "serviceAccount": service_account,
            "roleArn": role_arn,
        }),
    )
    .await;
    assert_eq!(
        associated.status, 200,
        "setup {service_account:?}: the association must be created, got {associated:?}"
    );
}

/// The environment of one container of `pod`, as a map of the variables it carries.
fn container_environment(case: &str, container: &Value) -> BTreeMap<String, String> {
    container["env"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            (
                entry["name"].as_str().unwrap_or_default().to_string(),
                entry["value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .inspect(|(name, _)| {
            assert!(
                !name.is_empty(),
                "case {case:?}: every variable of a container is named, got {container:?}"
            );
        })
        .collect()
}

/// The containers of the pod `pod`.
fn containers(case: &str, pod: &Value) -> Vec<Value> {
    pod["spec"]["containers"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the pod carries its containers, got {pod:?}"))
        .clone()
}

/// The volume of `pod` named `name`, or `Value::Null` for a pod carrying none.
fn volume(pod: &Value, name: &str) -> Value {
    pod["spec"]["volumes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .find(|volume| volume["name"] == json!(name))
        .cloned()
        .unwrap_or(Value::Null)
}

/// The mount of one container for the volume `name`, or `Value::Null` for a
/// container carrying none.
fn mount(container: &Value, name: &str) -> Value {
    container["volumeMounts"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .find(|mount| mount["name"] == json!(name))
        .cloned()
        .unwrap_or(Value::Null)
}

/// Assert that every container of `pod` carries the EKS Pod Identity environment,
/// and that the pod projects and mounts the token behind it.
fn carries_pod_identity(case: &str, pod: &Value) {
    for container in containers(case, pod) {
        let environment = container_environment(case, &container);
        assert_eq!(
            environment.get(&credential_uri_variable()).cloned(),
            Some(agent_credential_uri()),
            "case {case:?}: expected the agent's credential URI on every container, got \
             {environment:?}"
        );
        assert_eq!(
            environment
                .get(&authorization_token_file_variable())
                .cloned(),
            Some(format!(
                "{}/{POD_IDENTITY_VOLUME}",
                mount_directory(PODS_DOMAIN)
            )),
            "case {case:?}: expected the authorization token file on every container, got \
             {environment:?}"
        );
        let mounted = mount(&container, POD_IDENTITY_VOLUME);
        assert_eq!(
            mounted["mountPath"],
            json!(mount_directory(PODS_DOMAIN)),
            "case {case:?}: the token is mounted where the variable names it, got {mounted:?}"
        );
        assert_eq!(
            mounted["readOnly"],
            json!(true),
            "case {case:?}: a projected credential is mounted read-only, got {mounted:?}"
        );
    }
    let projected = volume(pod, POD_IDENTITY_VOLUME);
    let source = &projected["projected"]["sources"][0]["serviceAccountToken"];
    assert_eq!(
        source["audience"],
        json!(PODS_DOMAIN),
        "case {case:?}: the token is projected for the audience the exchange accepts, got \
         {projected:?}"
    );
    assert_eq!(
        source["path"],
        json!(POD_IDENTITY_VOLUME),
        "case {case:?}: the token is projected under the file the variable names, got \
         {projected:?}"
    );
    assert!(
        source["expirationSeconds"].as_u64().unwrap_or_default() > 0,
        "case {case:?}: a projected token is minted for a lifetime, got {projected:?}"
    );
}

/// Assert that no container of `pod` carries the EKS Pod Identity environment and
/// that the pod projects no token for it.
fn carries_no_pod_identity(case: &str, pod: &Value) {
    for container in containers(case, pod) {
        let environment = container_environment(case, &container);
        for variable in [
            credential_uri_variable(),
            authorization_token_file_variable(),
        ] {
            assert!(
                !environment.contains_key(&variable),
                "case {case:?}: expected no {variable} on an unassociated pod, got \
                 {environment:?}"
            );
        }
    }
    assert_eq!(
        volume(pod, POD_IDENTITY_VOLUME),
        Value::Null,
        "case {case:?}: an unassociated pod projects no pod identity token, got {pod:?}"
    );
}

/// Assert that every container of `pod` carries the web identity environment for
/// `role_arn`, and that the pod projects and mounts the token behind it.
fn carries_web_identity(case: &str, pod: &Value, role_arn: &str) {
    for container in containers(case, pod) {
        let environment = container_environment(case, &container);
        assert_eq!(
            environment.get("AWS_ROLE_ARN").cloned(),
            Some(role_arn.to_string()),
            "case {case:?}: expected the annotated role on every container, got {environment:?}"
        );
        assert_eq!(
            environment.get("AWS_WEB_IDENTITY_TOKEN_FILE").cloned(),
            Some(format!(
                "{}/{WEB_IDENTITY_FILE}",
                mount_directory(WEB_IDENTITY_MOUNT_DOMAIN)
            )),
            "case {case:?}: expected the web identity token file on every container, got \
             {environment:?}"
        );
        for (variable, value) in web_identity_region_variables() {
            assert_eq!(
                environment.get(&variable).cloned(),
                Some(value.clone()),
                "case {case:?}: expected {variable}={value}, got {environment:?}"
            );
        }
        let mounted = mount(&container, WEB_IDENTITY_VOLUME);
        assert_eq!(
            mounted["mountPath"],
            json!(mount_directory(WEB_IDENTITY_MOUNT_DOMAIN)),
            "case {case:?}: the token is mounted where the variable names it, got {mounted:?}"
        );
    }
    let projected = volume(pod, WEB_IDENTITY_VOLUME);
    let source = &projected["projected"]["sources"][0]["serviceAccountToken"];
    assert_eq!(
        source["audience"],
        json!(STS_AUDIENCE),
        "case {case:?}: the token is projected for the audience the exchange accepts, got \
         {projected:?}"
    );
    assert_eq!(
        source["path"],
        json!(WEB_IDENTITY_FILE),
        "case {case:?}: the token is projected under the file the variable names, got \
         {projected:?}"
    );
}

/// Assert that no container of `pod` carries the web identity environment.
fn carries_no_web_identity(case: &str, pod: &Value) {
    for container in containers(case, pod) {
        let environment = container_environment(case, &container);
        for variable in ["AWS_ROLE_ARN", "AWS_WEB_IDENTITY_TOKEN_FILE"] {
            assert!(
                !environment.contains_key(variable),
                "case {case:?}: expected no {variable} on a pod of an unannotated account, got \
                 {environment:?}"
            );
        }
    }
    assert_eq!(
        volume(pod, WEB_IDENTITY_VOLUME),
        Value::Null,
        "case {case:?}: a pod of an unannotated account projects no web identity token, got \
         {pod:?}"
    );
}

/// One row: the identity a pod runs as, and what each feature is to write on it.
struct Row {
    case: &'static str,
    /// The service account the pod runs as, created in the case's own namespace.
    service_account: &'static str,
    /// The role the account's annotation names, for a row that binds one that way.
    annotated_role: Option<&'static str>,
    /// Whether the control plane holds an association for the account.
    associated: bool,
    /// The containers the manifest declares.
    containers: Value,
}

/// Create the pod of `row` in `namespace` and answer what the create admitted.
async fn admit(config: &Kubeconfig, namespace: &str, row: &Row) -> ApiAnswer {
    let created = dial(
        config,
        row.case,
        "POST",
        &format!("/api/v1/namespaces/{namespace}/pods"),
        Some(&json!({
            "metadata": { "name": row.service_account },
            "spec": {
                "serviceAccountName": row.service_account,
                "containers": row.containers,
            },
        })),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {:?}: the pod must be admitted, got {created:?}",
        row.case
    );
    created
}

/// The rows every cluster of this suite admits, whatever its features: one per way
/// an identity can be bound, over one container and over several.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an account nothing binds",
            service_account: "plain-sa",
            annotated_role: None,
            associated: false,
            containers: json!([{ "name": "app", "image": "public.ecr.aws/app:1" }]),
        },
        Row {
            case: "an associated account",
            service_account: "associated-sa",
            annotated_role: None,
            associated: true,
            containers: json!([{ "name": "app", "image": "public.ecr.aws/app:1" }]),
        },
        Row {
            case: "an annotated account",
            service_account: "annotated-sa",
            annotated_role: Some(WEB_IDENTITY_ROLE),
            associated: false,
            containers: json!([
                { "name": "app", "image": "public.ecr.aws/app:1" },
                {
                    "name": "sidecar",
                    "image": "public.ecr.aws/sidecar:1",
                    "env": [{ "name": "SIDECAR", "value": "yes" }],
                },
            ]),
        },
        Row {
            case: "an account both features bind",
            service_account: "both-sa",
            annotated_role: Some(WEB_IDENTITY_ROLE),
            associated: true,
            containers: json!([
                { "name": "app", "image": "public.ecr.aws/app:1" },
                { "name": "sidecar", "image": "public.ecr.aws/sidecar:1" },
            ]),
        },
    ]
}

/// A cluster running the credential-delivery agent writes each feature's
/// environment on a pod of the identity that feature binds, and nothing on a pod of
/// an identity neither binds.
#[tokio::test]
async fn a_pod_is_admitted_with_the_environment_of_every_identity_feature_that_binds_it() {
    let cluster = "pod-identity-admission";
    let namespace = "workloads";
    let (router, _engine, config) = published_cluster(cluster).await;
    installed_addon(&router, cluster, AGENT_ADDON).await;
    create_namespace(&config, "setup", namespace).await;

    let rows = rows();
    for row in &rows {
        create_service_account(
            &config,
            row.case,
            namespace,
            row.service_account,
            row.annotated_role,
        )
        .await;
        if row.associated {
            associate(
                &router,
                cluster,
                namespace,
                row.service_account,
                ASSOCIATION_ROLE,
            )
            .await;
        }
    }

    for row in &rows {
        let created = admit(&config, namespace, row).await;
        let case = row.case;
        if row.associated {
            carries_pod_identity(case, &created.body);
        } else {
            carries_no_pod_identity(case, &created.body);
        }
        match row.annotated_role {
            Some(role_arn) => carries_web_identity(case, &created.body, role_arn),
            None => carries_no_web_identity(case, &created.body),
        }
        // Every container the manifest declared is still there, with what it
        // declared for itself: the admission adds, it does not replace.
        let admitted = containers(case, &created.body);
        let declared = row.containers.as_array().cloned().unwrap_or_default();
        assert_eq!(
            admitted.len(),
            declared.len(),
            "case {case:?}: every declared container is admitted, got {created:?}"
        );
        for (admitted, declared) in admitted.iter().zip(&declared) {
            assert_eq!(
                admitted["image"], declared["image"],
                "case {case:?}: the admitted container runs the declared image, got {admitted:?}"
            );
            for variable in declared["env"].as_array().map(Vec::as_slice).unwrap_or_default() {
                let name = variable["name"].as_str().unwrap_or_default();
                assert_eq!(
                    container_environment(case, admitted).get(name).cloned(),
                    variable["value"].as_str().map(str::to_string),
                    "case {case:?}: a variable the manifest declared is kept, got {admitted:?}"
                );
            }
        }
        // And a read of the pod reports the spec the create admitted.
        let read = dial(
            &config,
            case,
            "GET",
            &format!(
                "/api/v1/namespaces/{namespace}/pods/{}",
                row.service_account
            ),
            None,
        )
        .await;
        assert_eq!(
            read.body["spec"], created.body["spec"],
            "case {case:?}: the spec a read reports is the one the create admitted"
        );
    }
}

/// WITHOUT the agent add-on there is nothing to deliver an EKS Pod Identity
/// credential, so an association writes nothing — while a role the account object
/// names still does, because that feature needs no add-on. A variable the manifest
/// declares itself is kept whatever either feature would have written.
#[tokio::test]
async fn an_association_writes_nothing_on_a_cluster_that_runs_no_credential_agent() {
    let cluster = "pod-identity-no-agent";
    let namespace = "workloads";
    let (router, _engine, config) = published_cluster(cluster).await;
    create_namespace(&config, "setup", namespace).await;

    let rows = rows();
    for row in &rows {
        create_service_account(
            &config,
            row.case,
            namespace,
            row.service_account,
            row.annotated_role,
        )
        .await;
        if row.associated {
            associate(
                &router,
                cluster,
                namespace,
                row.service_account,
                ASSOCIATION_ROLE,
            )
            .await;
        }
        let created = admit(&config, namespace, row).await;
        carries_no_pod_identity(row.case, &created.body);
        match row.annotated_role {
            Some(role_arn) => carries_web_identity(row.case, &created.body, role_arn),
            None => carries_no_web_identity(row.case, &created.body),
        }
    }

    // A container that declares one of the variables ITSELF keeps the value it
    // declared: the admission adds what is missing rather than replacing what the
    // client sent.
    let case = "a container that declares the role itself";
    let own_role = "arn:aws:iam::000000000000:role/DeclaredByTheClient";
    create_service_account(&config, case, namespace, "declaring-sa", Some(WEB_IDENTITY_ROLE))
        .await;
    let created = dial(
        &config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{namespace}/pods"),
        Some(&json!({
            "metadata": { "name": "declaring" },
            "spec": {
                "serviceAccountName": "declaring-sa",
                "containers": [{
                    "name": "app",
                    "image": "public.ecr.aws/app:1",
                    "env": [{ "name": "AWS_ROLE_ARN", "value": own_role }],
                }],
            },
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: the pod must be admitted, got {created:?}"
    );
    let environment = container_environment(case, &containers(case, &created.body)[0]);
    assert_eq!(
        environment.get("AWS_ROLE_ARN").cloned(),
        Some(own_role.to_string()),
        "case {case:?}: the variable the client declared is kept, got {environment:?}"
    );
}

/// An INITIALIZATION container is a container of the pod too: the admission writes
/// on it as well — and both lists together are held to the ceiling one pod's
/// containers are held to, so a manifest past it is refused rather than admitted and
/// expanded.
#[tokio::test]
async fn the_admission_writes_on_initialization_containers_and_both_lists_are_bounded() {
    let cluster = "pod-identity-init-containers";
    let namespace = "workloads";
    let (router, _engine, config) = published_cluster(cluster).await;
    installed_addon(&router, cluster, AGENT_ADDON).await;
    create_namespace(&config, "setup", namespace).await;
    create_service_account(&config, "setup", namespace, "init-sa", Some(WEB_IDENTITY_ROLE)).await;
    associate(&router, cluster, namespace, "init-sa", ASSOCIATION_ROLE).await;

    let case = "a pod with initialization containers";
    let created = dial(
        &config,
        case,
        "POST",
        &format!("/api/v1/namespaces/{namespace}/pods"),
        Some(&json!({
            "metadata": { "name": "with-init" },
            "spec": {
                "serviceAccountName": "init-sa",
                "initContainers": [
                    { "name": "setup", "image": "public.ecr.aws/setup:1" },
                    { "name": "migrate", "image": "public.ecr.aws/migrate:1" },
                ],
                "containers": [{ "name": "app", "image": "public.ecr.aws/app:1" }],
            },
        })),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: the pod must be admitted, got {created:?}"
    );
    let initialization = created.body["spec"]["initContainers"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: the init containers are admitted, got {created:?}"))
        .clone();
    assert_eq!(
        initialization.len(),
        2,
        "case {case:?}: every declared init container is admitted, got {created:?}"
    );
    for container in &initialization {
        let environment = container_environment(case, container);
        assert_eq!(
            environment.get(&credential_uri_variable()).cloned(),
            Some(agent_credential_uri()),
            "case {case:?}: an init container carries the credential URI too, got {environment:?}"
        );
        assert_eq!(
            environment.get("AWS_ROLE_ARN").cloned(),
            Some(WEB_IDENTITY_ROLE.to_string()),
            "case {case:?}: an init container carries the annotated role too, got {environment:?}"
        );
        for volume in [POD_IDENTITY_VOLUME, WEB_IDENTITY_VOLUME] {
            assert_eq!(
                mount(container, volume)["name"],
                json!(volume),
                "case {case:?}: an init container mounts each projected token, got {container:?}"
            );
        }
    }

    // (the case, how many containers, how many init containers, whether the manifest
    // is admitted) — the ceiling is on the two lists TOGETHER, so a row at it is
    // admitted and every row past it is refused, whichever list carries the excess.
    let ceiling = MAX_CONTAINERS_PER_POD;
    let rows = [
        ("at the ceiling, split across both lists", ceiling - 1, 1, true),
        ("one past the ceiling, in the init list", 1, ceiling, false),
        ("one past the ceiling, in both lists", ceiling / 2, ceiling / 2 + 1, false),
        ("far past the ceiling, in the init list", 1, ceiling * 4, false),
    ];
    for (case, containers, initialization, admitted) in rows {
        let list = |prefix: &str, count: usize| -> Value {
            (0..count)
                .map(|index| {
                    json!({
                        "name": format!("{prefix}-{index}"),
                        "image": "public.ecr.aws/app:1",
                    })
                })
                .collect()
        };
        let created = dial(
            &config,
            case,
            "POST",
            &format!("/api/v1/namespaces/{namespace}/pods"),
            Some(&json!({
                "metadata": { "name": format!("bounded-{containers}-{initialization}") },
                "spec": {
                    "serviceAccountName": "init-sa",
                    "initContainers": list("init", initialization),
                    "containers": list("app", containers),
                },
            })),
        )
        .await;
        if admitted {
            assert_eq!(
                created.status, 201,
                "case {case:?}: a manifest within the ceiling is admitted, got {created:?}"
            );
            continue;
        }
        assert_eq!(
            created.status, 422,
            "case {case:?}: a manifest past the ceiling is refused Invalid, got {created:?}"
        );
        assert_eq!(
            created.body["reason"],
            json!("Invalid"),
            "case {case:?}: the refusal is the validation Status, got {created:?}"
        );
        assert_eq!(
            created.body["message"],
            json!(format!(
                "Pod \"bounded-{containers}-{initialization}\" is invalid: spec.initContainers: \
                 Too many: {}: must have at most {ceiling} items",
                // A list that is past the ceiling on its own is refused for its own
                // length; otherwise it is the two lists TOGETHER that are too many.
                if initialization > ceiling {
                    initialization
                } else {
                    containers + initialization
                }
            )),
            "case {case:?}: the refusal names the member and the ceiling, got {created:?}"
        );
    }
}

/// One pod of the namespace `KUBE_SYSTEM` whose `k8s-app` label names `workload`,/// re-read until the workload runs one or the deadline passes.
async fn addon_pod(config: &Kubeconfig, case: &str, workload: &str) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let listed = dial(
            config,
            case,
            "GET",
            &format!("/api/v1/namespaces/{KUBE_SYSTEM}/pods?labelSelector=k8s-app%3D{workload}"),
            None,
        )
        .await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: the add-on namespace's pods must be served, got {listed:?}"
        );
        if let Some(pod) = listed.body["items"]
            .as_array()
            .and_then(|items| items.first())
            .cloned()
        {
            return pod;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the add-on's workload must run a pod, got {listed:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// An add-on's own workload is subject to the same admission: its pods run as the
/// service account its install creates, so the pods of the workload whose account
/// an association names carry the credential environment and the pods of the
/// workload whose account none names carry nothing.
#[tokio::test]
async fn an_addons_workload_pods_run_as_its_own_account_and_carry_what_binds_it() {
    let cluster = "addon-pod-identity";
    let (router, engine, config) = published_cluster(cluster).await;
    active_nodegroup(&router, cluster, "workers").await;
    register_nodes(
        &engine,
        cluster,
        "workers",
        &[
            instance("i-0dd81111dd81111dd", "us-west-2a", "t3.medium", "10.0.8.11"),
            instance("i-0ee92222ee92222ee", "us-west-2b", "t3.medium", "10.0.9.12"),
        ],
    );
    installed_addon(&router, cluster, AGENT_ADDON).await;
    installed_addon(&router, cluster, "aws-ebs-csi-driver").await;

    // (the workload, the account its install creates, whether an association names
    // that account) — one row per workload the driver installs, plus the agent's
    // own, so the rows span both `apps/v1` resources and both sides of the
    // association.
    //
    // SOURCE for each account: the account the add-on's published install creates,
    // which for the driver's controller is the account the add-on catalog
    // recommends a pod identity policy for (`DescribeAddonVersions` ->
    // `podIdentityConfiguration[].serviceAccount`).
    let rows = [
        ("ebs-csi-controller", "ebs-csi-controller-sa", true),
        ("ebs-csi-node", "ebs-csi-node-sa", false),
        (AGENT_ADDON, AGENT_ADDON, false),
    ];
    for (_, service_account, associated) in rows {
        if associated {
            associate(
                &router,
                cluster,
                KUBE_SYSTEM,
                service_account,
                ASSOCIATION_ROLE,
            )
            .await;
        }
    }

    for (workload, service_account, associated) in rows {
        let case = workload;
        // The account the add-on's install created is an object of the cluster, so a
        // client reads it back — and a pod naming an account the namespace does not
        // hold could not have been admitted at all.
        let account = dial(
            &config,
            case,
            "GET",
            &format!("/api/v1/namespaces/{KUBE_SYSTEM}/serviceaccounts/{service_account}"),
            None,
        )
        .await;
        assert_eq!(
            account.status, 200,
            "case {case:?}: the add-on's install creates its own service account, got {account:?}"
        );

        let pod = addon_pod(&config, case, workload).await;
        assert_eq!(
            pod["spec"]["serviceAccountName"],
            json!(service_account),
            "case {case:?}: the add-on's pods run as the account its install creates, got {pod:?}"
        );
        if associated {
            carries_pod_identity(case, &pod);
        } else {
            carries_no_pod_identity(case, &pod);
        }
        // No account of an add-on's install names a role the IRSA way here, so
        // nothing of that feature is written on any of these pods.
        carries_no_web_identity(case, &pod);
    }
}
