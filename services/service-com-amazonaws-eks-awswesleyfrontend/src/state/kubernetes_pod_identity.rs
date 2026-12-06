// SPDX-License-Identifier: CC0-1.0

//! The MUTATING ADMISSION a cluster's Kubernetes API server applies to a Pod it
//! admits: the credential-delivery environment and the projected token volume the
//! cluster's identity features put on the containers of a pod that runs as an
//! identity one of them binds.
//!
//! # The rule this module implements
//!
//! A pod gets AWS credentials through the SERVICE ACCOUNT it runs as, and both
//! features Amazon EKS publishes for that deliver them the same way: a mutating
//! admission webhook of the cluster rewrites the pod as it is created, so every
//! container of it carries the variables an AWS SDK resolves a credential source
//! from, and the pod carries a PROJECTED service account token volume the token
//! those variables point at is mounted from. Nothing is asked of the manifest: a
//! client that creates a plain pod reads it back carrying what the admission
//! wrote, which is the whole point of a webhook rather than a template.
//!
//! Two identities bind a service account, and each one decides its own half:
//!
//! * EKS POD IDENTITY — an association the control plane holds for
//!   `(namespace, serviceAccount)` ([`super::PodIdentityAssociationRecord`]), which
//!   is delivered by the agent the `eks-pod-identity-agent` add-on runs on every
//!   node. The agent is what serves the credential, so the admission writes its
//!   environment only for a cluster where that add-on is APPLIED
//!   ([`PodIdentityAdmission::credential_delivery`]) — a cluster holding an
//!   association but running no agent has nothing to deliver the credential, so
//!   nothing is written and the pod reads back as submitted. The variables are the
//!   SDKs' container credential-source family: the one naming the whole URI the
//!   agent answers at ([`CREDENTIAL_URI_MEMBER`]) and the one naming the file the
//!   request to it is authorized with ([`AUTHORIZATION_TOKEN_FILE_MEMBER`]), and
//!   the token is projected for the audience that exchange accepts
//!   (`::service_com_amazonaws_eksauth_eksauthfrontend::state::PODS_AUDIENCE`,
//!   which the EKS Auth model documents as "always" that value).
//! * IAM ROLES FOR SERVICE ACCOUNTS — a ROLE the service account object itself
//!   names, through the annotation Amazon EKS publishes for it
//!   ([`role_arn_annotation`]). That one needs no add-on: the webhook is part of
//!   every cluster's control plane, so an annotated account is enough. Its
//!   variables are the ones the SDKs resolve a web identity from — the role to
//!   assume, the file the web identity token is read from, and the Region and
//!   endpoint mode the exchange is made under — and the token is projected for the
//!   audience `sts:AssumeRoleWithWebIdentity` accepts ([`STS_AUDIENCE`]).
//!
//! Both halves can apply to one pod, which is what a cluster with both features in
//! force does to it; they write different variables and different volumes, so
//! neither hides the other.
//!
//! # What the admission never overwrites
//!
//! A variable the manifest ALREADY declares on a container is left exactly as
//! declared, and so is a volume the manifest already names: a webhook adds what is
//! missing rather than replacing what the client sent, so a client that set a
//! credential source itself keeps it. Nothing else of the spec is touched.
//!
//! # Values this emulator does not choose
//!
//! The agent's address, the names of the credential-source variables and the
//! directory a projected token is mounted under are FIXED TEXT of those two AWS
//! features rather than anything this emulator picks — a client reads exactly these
//! values on a real cluster, which is why an SDK inside the pod finds its
//! credentials at all. Each is held here in the form the thing itself has, and
//! composed in ONE function, which is also how the rest of this workspace holds the
//! same kinds of value:
//!
//! * the agent's address is an ADDRESS ([`::std::net::Ipv4Addr`]) rather than text,
//!   so the URI's text form is produced by the standard formatter at the single
//!   place the URI is built ([`agent_credential_uri`]) — the way the shared
//!   instance-metadata module and the Amazon ECS task endpoints hold the link-local
//!   addresses they report to a workload
//!   (`::service_common::instance_metadata_service`,
//!   `::service_com_amazonaws_ecs_amazonec2containerservicev20141113::state::task_metadata_endpoint`);
//! * the two credential-source variables are MEMBERS of one family of the AWS SDKs'
//!   environment, so the family they share is named once and each member beside it
//!   ([`credential_uri_variable`], [`authorization_token_file_variable`]) — the way
//!   the Amazon ECS crate names the member of that family its own tasks carry
//!   (`::service_com_amazonaws_ecs_amazonec2containerservicev20141113::state::container_credentials_endpoint`);
//! * a projected token's directory differs between the two features only in the
//!   DOMAIN inside it, so one composer builds both from the directory a system
//!   keeps its transient run-time state in, the credentials directory inside it,
//!   the feature's own domain and the account leaf ([`projected_mount_directory`]),
//!   and the file each feature's variable points at is built from that same
//!   directory ([`pod_identity_token_path`], [`web_identity_token_path`]) — so the
//!   variable and the volume mount behind it cannot drift apart.
//!
//! None of the three is REACHED from anywhere: this module has no HTTP client, no
//! socket, no resolver and no filesystem call, so the address is never dialled and
//! the directory never opened. They are spec data a pod carries, the way the
//! cluster-side webhook of each feature writes it, and the exchange behind them is
//! one this emulator answers (below).
//!
//! # No socket, no host, nothing claimed to have run
//!
//! This module writes a pod's own spec and nothing else: it opens no socket, reads
//! no host file and starts nothing. The credential the written environment points
//! at is served by the plane this control plane programs
//! ([`super::pod_identity_plane`]) — `AssumeRoleForPodIdentity` for an
//! association's role, `sts:AssumeRoleWithWebIdentity` for an annotated role — so
//! what the pod carries names an exchange this emulator really answers.

use ::std::collections::BTreeSet;

use super::*;

/// The add-on that runs the EKS Pod Identity agent on every node of a cluster.
///
/// "The EKS Pod Identity Agent add-on" is what delivers the credential a pod
/// identity association binds, so it is the add-on whose presence decides whether
/// the credential environment is written at all.
pub const POD_IDENTITY_AGENT_ADDON: &str = "eks-pod-identity-agent";

/// The annotation a client puts on a ServiceAccount object to bind it to an IAM
/// role for IAM roles for service accounts, whose value is the role ARN a pod of
/// that account assumes: the member `role-arn` under the domain Amazon EKS keys its
/// own object annotations with ([`WEB_IDENTITY_MOUNT_DOMAIN`]).
#[must_use]
pub fn role_arn_annotation() -> String {
    format!("{WEB_IDENTITY_MOUNT_DOMAIN}/role-arn")
}

/// The audience a web identity token is projected for: `sts.amazonaws.com`, the
/// audience `sts:AssumeRoleWithWebIdentity` accepts a cluster's projected token
/// under (the client id an account registers with the cluster's OpenID Connect
/// provider for IAM roles for service accounts).
pub const STS_AUDIENCE: &str = "sts.amazonaws.com";

/// The PREFIX every variable of the AWS SDKs' credential-source family begins
/// with, and the two members of it this admission writes: the one whose value is
/// the WHOLE URI a credential is fetched from, and the one naming the file whose
/// contents authorize that fetch. The family is named once because both members
/// share it, and each member is composed onto it where it is written
/// ([`credential_uri_variable`], [`authorization_token_file_variable`]).
const CREDENTIAL_SOURCE_FAMILY: &str = "AWS_CONTAINER_";
/// See [`CREDENTIAL_SOURCE_FAMILY`].
const CREDENTIAL_URI_MEMBER: &str = "CREDENTIALS_FULL_URI";
/// See [`CREDENTIAL_SOURCE_FAMILY`].
const AUTHORIZATION_TOKEN_FILE_MEMBER: &str = "AUTHORIZATION_TOKEN_FILE";

/// The variables the SDKs resolve a WEB IDENTITY from: the role to assume and the
/// file the identity token is read from.
pub const ROLE_ARN_VARIABLE: &str = "AWS_ROLE_ARN";
/// See [`ROLE_ARN_VARIABLE`].
pub const WEB_IDENTITY_TOKEN_FILE_VARIABLE: &str = "AWS_WEB_IDENTITY_TOKEN_FILE";
/// The Region the exchange is made in, under both names the SDKs read it from, and
/// the endpoint mode the webhook sets — "regional", which is what makes the
/// exchange a call to the Region's own token-service endpoint.
const DEFAULT_REGION_VARIABLE: &str = "AWS_DEFAULT_REGION";
/// See [`DEFAULT_REGION_VARIABLE`].
const REGION_VARIABLE: &str = "AWS_REGION";
/// See [`DEFAULT_REGION_VARIABLE`].
const STS_REGIONAL_ENDPOINTS_VARIABLE: &str = "AWS_STS_REGIONAL_ENDPOINTS";
/// See [`DEFAULT_REGION_VARIABLE`].
const STS_REGIONAL_ENDPOINTS_VALUE: &str = "regional";

/// The link-local ADDRESS the EKS Pod Identity agent answers a credential fetch
/// at, held as an address rather than as text ([`agent_credential_uri`] is where it
/// becomes a URI) — the way the shared instance-metadata module and the Amazon ECS
/// task endpoints hold the link-local addresses they report to a workload.
pub const AGENT_ADDRESS: ::std::net::Ipv4Addr = ::std::net::Ipv4Addr::new(169, 254, 170, 23);

/// The version segment and collection the agent serves a pod's credentials at,
/// under [`AGENT_ADDRESS`].
const AGENT_CREDENTIAL_PATH: &str = "/v1/credentials";

/// The directory a system keeps its TRANSIENT RUN-TIME state in, as the path
/// components it is made of, and the credentials directory inside it: together they
/// are the root of the tree a projected token volume is mounted under inside the
/// pod, which [`projected_mount_directory`] joins with the feature's own domain and
/// the account leaf. It is a path INSIDE the container's filesystem: nothing here
/// opens a file, on the host or anywhere else.
const RUN_STATE_COMPONENTS: [&str; 2] = ["var", "run"];
/// See [`RUN_STATE_COMPONENTS`].
const CREDENTIALS_COMPONENT: &str = "secrets";

/// The last segment of that directory, which both features mount their token under.
const MOUNT_DIRECTORY_LEAF: &str = "serviceaccount";

/// The domain the EKS Pod Identity token is mounted under, which is the audience
/// its exchange accepts, and the domain the web identity token is mounted under,
/// which is the one Amazon EKS keys its cluster-side names with.
pub const POD_IDENTITY_MOUNT_DOMAIN: &str =
    ::service_com_amazonaws_eksauth_eksauthfrontend::state::PODS_AUDIENCE;
/// See [`POD_IDENTITY_MOUNT_DOMAIN`].
pub const WEB_IDENTITY_MOUNT_DOMAIN: &str = "eks.amazonaws.com";

/// The volume the EKS Pod Identity token is projected into, and the file name it is
/// projected under inside it — one name, as the agent's own documentation states it.
pub const POD_IDENTITY_TOKEN_VOLUME: &str = "eks-pod-identity-token";

/// The volume the web identity token is projected into, and the file name inside it.
pub const WEB_IDENTITY_TOKEN_VOLUME: &str = "aws-iam-token";
/// See [`WEB_IDENTITY_TOKEN_VOLUME`].
pub const WEB_IDENTITY_TOKEN_FILE: &str = "token";

/// How long a projected token of either volume is minted for, in seconds: one day,
/// which is what both webhooks ask the kubelet to project and the longest lifetime
/// this API server issues a service account token for
/// ([`super::kubernetes_objects::MAX_TOKEN_LIFETIME`]).
pub const PROJECTED_TOKEN_SECONDS: u64 = 24 * 60 * 60;

/// The file mode a projected volume is mounted with: the one both webhooks set,
/// which is read-only for everyone (0644 as a decimal, the form the Kubernetes API
/// reports a mode in).
const PROJECTED_DEFAULT_MODE: u64 = 420;

/// The NAME of the variable whose value is the whole URI a container fetches its
/// credentials from.
#[must_use]
pub fn credential_uri_variable() -> String {
    format!("{CREDENTIAL_SOURCE_FAMILY}{CREDENTIAL_URI_MEMBER}")
}

/// The NAME of the variable naming the file whose contents authorize that fetch.
#[must_use]
pub fn authorization_token_file_variable() -> String {
    format!("{CREDENTIAL_SOURCE_FAMILY}{AUTHORIZATION_TOKEN_FILE_MEMBER}")
}

/// The URI the EKS Pod Identity agent answers a pod's credential fetch at.
#[must_use]
pub fn agent_credential_uri() -> String {
    format!("http://{AGENT_ADDRESS}{AGENT_CREDENTIAL_PATH}")
}

/// The directory the token of the feature keyed under `domain` is mounted under
/// inside the pod.
#[must_use]
pub fn projected_mount_directory(domain: &str) -> String {
    format!(
        "/{}/{CREDENTIALS_COMPONENT}/{domain}/{MOUNT_DIRECTORY_LEAF}",
        RUN_STATE_COMPONENTS.join("/")
    )
}

/// The path the EKS Pod Identity token is readable at inside the pod, which is what
/// the authorization-token-file variable names.
#[must_use]
pub fn pod_identity_token_path() -> String {
    format!(
        "{}/{POD_IDENTITY_TOKEN_VOLUME}",
        projected_mount_directory(POD_IDENTITY_MOUNT_DOMAIN)
    )
}

/// The path the web identity token is readable at inside the pod, which is what the
/// web-identity-token-file variable names.
#[must_use]
pub fn web_identity_token_path() -> String {
    format!(
        "{}/{WEB_IDENTITY_TOKEN_FILE}",
        projected_mount_directory(WEB_IDENTITY_MOUNT_DOMAIN)
    )
}

/// What one cluster's mutating admission knows at the instant it admits a pod: the
/// identities its EKS Pod Identity associations bind, whether the agent that
/// delivers their credentials is applied in the cluster, and the Region the cluster
/// is in — which is the Region a web identity exchange is made in.
///
/// It is the cluster's own configuration rather than a request's, so it is written
/// onto the cluster's objects by the pass that settles everything the cluster is
/// owed ([`super::kubernetes_api`]) and read by every pod create; a cluster whose
/// control plane holds neither feature carries the default, which writes nothing.
#[derive(Debug, Default, Clone)]
pub struct PodIdentityAdmission {
    /// Whether the agent that delivers a pod identity credential runs in the
    /// cluster, which is whether the `eks-pod-identity-agent` add-on is applied.
    pub credential_delivery: bool,
    /// The `(namespace, service account)` identities the cluster's associations
    /// bind. Bounded by the associations the control plane holds for the cluster.
    pub associated: BTreeSet<(String, String)>,
    /// The Region the cluster is in.
    pub region: String,
}

impl PodIdentityAdmission {
    /// What the cluster keyed `(region, cluster_name)` admits pods with: the
    /// identities its associations name, and whether `managed` — the workloads the
    /// cluster's applied add-ons own — includes the agent's.
    #[must_use]
    pub fn of(
        store: &ComAmazonawsEksAwswesleyfrontendState,
        region: &str,
        cluster_name: &str,
        managed: &[super::kubernetes_workloads::ManagedWorkload],
    ) -> Self {
        Self {
            // The add-on OWNS its workload only while its resources are applied in
            // the cluster, so the workload list is the one reading of "the agent
            // runs here" rather than a second reading of the add-on records.
            credential_delivery: managed
                .iter()
                .any(|workload| workload.addon == POD_IDENTITY_AGENT_ADDON),
            associated: store
                .pod_identity_associations_in(region, cluster_name)
                .map(|record| (record.namespace.clone(), record.service_account.clone()))
                .collect(),
            region: region.to_string(),
        }
    }

    /// Whether the cluster delivers an EKS Pod Identity credential to a pod of the
    /// service account `service_account` in `namespace`: it holds an association
    /// for that identity AND runs the agent that serves it.
    #[must_use]
    pub fn delivers_pod_identity(&self, namespace: &str, service_account: &str) -> bool {
        self.credential_delivery
            && self
                .associated
                .contains(&(namespace.to_string(), service_account.to_string()))
    }

    /// Mutate the `spec` of a pod this cluster is admitting, which runs as the
    /// service account `service_account` of `namespace` whose object carries
    /// `annotations`.
    ///
    /// Writes the credential-delivery environment and the projected token volume of
    /// each feature in force for that identity, and NOTHING for a pod of an
    /// identity neither binds — which reads back exactly as submitted.
    pub fn mutate(
        &self,
        spec: &mut ::serde_json::Value,
        namespace: &str,
        service_account: &str,
        annotations: &BTreeMap<String, String>,
    ) {
        if self.delivers_pod_identity(namespace, service_account) {
            self.deliver_pod_identity(spec);
        }
        // The role an annotated account names, as the annotation carries it. An
        // annotation holding no value names no role, so nothing is written for it.
        if let Some(role_arn) = annotations
            .get(&role_arn_annotation())
            .map(String::as_str)
            .filter(|role_arn| !role_arn.is_empty())
        {
            self.deliver_web_identity(spec, role_arn);
        }
    }

    /// The EKS Pod Identity half: the agent's credential URI and the file the fetch
    /// is authorized with, on every container, and the projected token volume that
    /// file is mounted from.
    fn deliver_pod_identity(&self, spec: &mut ::serde_json::Value) {
        let directory = projected_mount_directory(POD_IDENTITY_MOUNT_DOMAIN);
        inject_variables(
            spec,
            &[
                (credential_uri_variable(), agent_credential_uri()),
                (
                    authorization_token_file_variable(),
                    pod_identity_token_path(),
                ),
            ],
        );
        mount_projected_token(
            spec,
            POD_IDENTITY_TOKEN_VOLUME,
            ::service_com_amazonaws_eksauth_eksauthfrontend::state::PODS_AUDIENCE,
            POD_IDENTITY_TOKEN_VOLUME,
            &directory,
        );
    }

    /// The IAM roles for service accounts half: the role the account names, the
    /// file the web identity token is read from, and the Region and endpoint mode
    /// the exchange is made under — with the projected token volume behind the file.
    fn deliver_web_identity(&self, spec: &mut ::serde_json::Value, role_arn: &str) {
        let directory = projected_mount_directory(WEB_IDENTITY_MOUNT_DOMAIN);
        inject_variables(
            spec,
            &[
                (
                    STS_REGIONAL_ENDPOINTS_VARIABLE.to_string(),
                    STS_REGIONAL_ENDPOINTS_VALUE.to_string(),
                ),
                (DEFAULT_REGION_VARIABLE.to_string(), self.region.clone()),
                (REGION_VARIABLE.to_string(), self.region.clone()),
                (ROLE_ARN_VARIABLE.to_string(), role_arn.to_string()),
                (
                    WEB_IDENTITY_TOKEN_FILE_VARIABLE.to_string(),
                    web_identity_token_path(),
                ),
            ],
        );
        mount_projected_token(
            spec,
            WEB_IDENTITY_TOKEN_VOLUME,
            STS_AUDIENCE,
            WEB_IDENTITY_TOKEN_FILE,
            &directory,
        );
    }
}

/// Put `variables` on every container of `spec` — its own containers and its init
/// containers, both of which a webhook mutates — leaving a variable a container
/// already declares exactly as it declared it.
fn inject_variables(spec: &mut ::serde_json::Value, variables: &[(String, String)]) {
    for member in ["initContainers", "containers"] {
        let Some(containers) = spec
            .get_mut(member)
            .and_then(::serde_json::Value::as_array_mut)
        else {
            continue;
        };
        for container in containers {
            let environment = container
                .as_object_mut()
                .map(|container| {
                    container
                        .entry("env")
                        .or_insert_with(|| ::serde_json::json!([]))
                })
                .and_then(::serde_json::Value::as_array_mut);
            let Some(environment) = environment else {
                continue;
            };
            for (name, value) in variables {
                if environment.iter().any(|declared| {
                    declared.get("name").and_then(::serde_json::Value::as_str) == Some(name.as_str())
                }) {
                    continue;
                }
                environment.push(::serde_json::json!({ "name": name, "value": value }));
            }
        }
    }
}

/// Put the projected token volume `volume` on `spec` — a service account token
/// projected for `audience` under the file name `path` — and mount it under
/// `directory`, read-only, in every container of the pod.
///
/// A volume the manifest already names is left as the client declared it, and so is
/// a mount a container already carries for that volume: the webhook adds what is
/// missing.
fn mount_projected_token(
    spec: &mut ::serde_json::Value,
    volume: &str,
    audience: &str,
    path: &str,
    directory: &str,
) {
    let volumes = spec
        .as_object_mut()
        .map(|spec| {
            spec.entry("volumes")
                .or_insert_with(|| ::serde_json::json!([]))
        })
        .and_then(::serde_json::Value::as_array_mut);
    if let Some(volumes) = volumes {
        if !volumes.iter().any(|declared| {
            declared.get("name").and_then(::serde_json::Value::as_str) == Some(volume)
        }) {
            volumes.push(::serde_json::json!({
                "name": volume,
                "projected": {
                    "defaultMode": PROJECTED_DEFAULT_MODE,
                    "sources": [{
                        "serviceAccountToken": {
                            "audience": audience,
                            "expirationSeconds": PROJECTED_TOKEN_SECONDS,
                            "path": path,
                        },
                    }],
                },
            }));
        }
    }
    for member in ["initContainers", "containers"] {
        let Some(containers) = spec
            .get_mut(member)
            .and_then(::serde_json::Value::as_array_mut)
        else {
            continue;
        };
        for container in containers {
            let mounts = container
                .as_object_mut()
                .map(|container| {
                    container
                        .entry("volumeMounts")
                        .or_insert_with(|| ::serde_json::json!([]))
                })
                .and_then(::serde_json::Value::as_array_mut);
            let Some(mounts) = mounts else {
                continue;
            };
            if mounts.iter().any(|declared| {
                declared.get("name").and_then(::serde_json::Value::as_str) == Some(volume)
            }) {
                continue;
            }
            mounts.push(::serde_json::json!({
                "name": volume,
                "mountPath": directory,
                "readOnly": true,
            }));
        }
    }
}
