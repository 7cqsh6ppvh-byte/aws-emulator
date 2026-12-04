// SPDX-License-Identifier: CC0-1.0

//! Applying a CHANGED `AWS::EKS::Cluster` declaration to the cluster the stack ALREADY has:
//! the Amazon EKS call each property of that type takes a new value through, and the tag
//! reconciliation its `Tags` property is applied by.
//!
//! The cluster's own arms — the create, the readiness walk, the delete and the drift read —
//! live beside the other Amazon EKS types in
//! [`super::network_and_delivery`]; this is the in-place half, which is a concern of its own
//! for the reason every other in-place module here is: it reads the DIFFERENCE between the
//! configuration in force and the one declared now, and sends only that.
//!
//! The cluster keeps its identity through such a change — the same name, and so the same ARN,
//! API server endpoint, certificate authority and OIDC issuer URL — so a client that read one
//! of those values out of the stack before the deployment reaches the same cluster after it.
//! That is what makes the issuer the control plane published a locator that stays usable: it
//! is minted once, when the cluster is created, and an in-place change neither re-mints nor
//! invalidates it.

use super::*;

/// The path `UpdateClusterConfig` is bound to under a cluster:
/// `POST /clusters/{name}/update-config`
/// (`smithy_query(query="operation",operation="UpdateClusterConfig")` on that service's
/// model).
const EKS_UPDATE_CONFIG_PATH: &str = "update-config";

/// The path `UpdateClusterVersion` is bound to under a cluster:
/// `POST /clusters/{name}/updates`
/// (`smithy_query(query="operation",operation="UpdateClusterVersion")`).
const EKS_CLUSTER_UPDATES_PATH: &str = "updates";

/// The URI Amazon EKS binds its tagging calls to: `POST /tags/{resourceArn}` writes tags on
/// the resource that ARN names and `DELETE /tags/{resourceArn}?tagKeys=…` removes them
/// (`smithy_query(query="operation",operation="TagResource,UntagResource")`).
const EKS_TAGS_URI: &str = "/tags";

/// The one member of the type's `AccessConfig` that `UpdateAccessConfigRequest` takes:
/// "the desired authentication mode for the cluster" is the only part of a cluster's access
/// configuration `UpdateClusterConfig` can change — its other property, the bootstrap
/// permission for the principal that created the cluster, is settled by the create alone.
const EKS_UPDATE_ACCESS_CONFIG_PROPERTY: &str = "AuthenticationMode";

/// The `AWS::EKS::Cluster` properties the cluster can take a new value for while it goes on
/// existing, each against the Amazon EKS call that writes it on a cluster that already
/// exists:
///
/// * `Logging`, `ResourcesVpcConfig`, `UpgradePolicy`, `ZonalShiftConfig`,
///   `DeletionProtection` and the authentication mode of `AccessConfig` — all members of
///   `UpdateClusterConfig`, which "updates an Amazon EKS cluster configuration. Your cluster
///   continues to function during the update";
/// * `Version`, which `UpdateClusterVersion` puts in force;
/// * `Tags`, applied in [`retag_eks_cluster`] rather than here, where every tag the cluster
///   is to carry is reconciled at once.
///
/// Every other property of the type is left out, so a deployment that changes one is
/// reported as not applied rather than as a success that dropped the caller's change:
/// `RoleArn`, `EncryptionConfig`, `BootstrapSelfManagedAddons` and `OutpostConfig` are each a
/// member of `CreateCluster` and of no call that changes a cluster that exists, and
/// `KubernetesNetworkConfig` states the address families and the service CIDR a cluster's
/// Kubernetes services are assigned from, which are fixed when the control plane is created —
/// `UpdateClusterConfig` carries the member, but not a value that moves the network a running
/// cluster's services already hold addresses in. `Name` is in neither list: the name IS this
/// resource's physical id, so a changed one is a different resource and never reaches
/// [`update_eks_cluster`] at all.
pub(crate) const EKS_CLUSTER_IN_PLACE_PROPERTIES: &[&str] = &[
    "AccessConfig",
    "DeletionProtection",
    EKS_LOGGING_PROPERTY,
    "ResourcesVpcConfig",
    "Tags",
    "UpgradePolicy",
    "Version",
    "ZonalShiftConfig",
];

/// Apply a CHANGED `AWS::EKS::Cluster` declaration to the cluster the stack already has,
/// through the two calls Amazon EKS changes a live cluster with — `UpdateClusterConfig` for
/// its configuration and `UpdateClusterVersion` for the Kubernetes version it runs.
///
/// Only the properties this deployment states differently are sent, so a member neither
/// revision changed reaches that service not at all. The cluster keeps its name, and so its
/// ARN, its API server endpoint, its certificate authority and the OIDC issuer URL it
/// published: this arm reports no attribute of its own, and the values the stack publishes
/// for the resource are re-read off the cluster once Amazon EKS reports the update finished
/// ([`eks_cluster_readiness`], [`Provisioner::ready_attributes`]).
///
/// `Ok(None)` is a change no Amazon EKS call makes to a cluster that exists — a property
/// outside [`EKS_CLUSTER_IN_PLACE_PROPERTIES`], a nested member only the create takes, or a
/// property this revision no longer declares and whose previous value no documented default
/// puts back — which the deployment then reports as not applied rather than as a success
/// that dropped the caller's change. Nothing is sent before that is decided, so a refused
/// change leaves the cluster exactly as it was.
///
/// Both calls start an ASYNCHRONOUS update ("cluster updates are asynchronous… during an
/// update, the cluster status moves to UPDATING"), and a cluster takes ONE at a time, so a
/// deployment that changes the Kubernetes version together with the configuration reaches
/// that service as two updates and that service's own rule decides the second: its refusal
/// is what the stack reports, exactly as any other refusal of this call is.
pub(crate) async fn update_eks_cluster(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let changed = changed_properties(&resource.properties, declared);
    if changed
        .iter()
        .any(|property| !EKS_CLUSTER_IN_PLACE_PROPERTIES.contains(&property.as_str()))
    {
        return Ok(None);
    }
    let is_changed = |property: &str| changed.iter().any(|changed| changed == property);
    let properties = match declared {
        Value::Object(object) => object.clone(),
        _ => Map::new(),
    };

    // The configuration half, assembled before anything is sent: a change this arm cannot
    // make must leave the cluster untouched, so every reason to report it as not applied is
    // read first.
    let mut config = Map::new();
    for (property, member, pairs) in [
        (
            "ResourcesVpcConfig",
            "resourcesVpcConfig",
            EKS_VPC_CONFIG_MEMBERS,
        ),
        ("UpgradePolicy", "upgradePolicy", EKS_UPGRADE_POLICY_MEMBERS),
        (
            "ZonalShiftConfig",
            "zonalShiftConfig",
            EKS_ZONAL_SHIFT_MEMBERS,
        ),
    ] {
        if !is_changed(property) {
            continue;
        }
        // A declaration that no longer states the configuration at all asks for the
        // cluster's previous value to be undone, and `UpdateClusterConfig` takes no value
        // that expresses "whatever a cluster created without it would have": there is
        // nothing to send, so the change is reported as not applied.
        let Some(stated) = properties.get(property) else {
            return Ok(None);
        };
        config.insert(member.to_string(), mapped_members(stated, pairs));
    }
    // "The access configuration for the cluster" that `UpdateClusterConfig` takes carries
    // the authentication mode alone, so that is the only part of the declaration's
    // `AccessConfig` a change can be applied from; a revision that changes the bootstrap
    // permission instead changes something only the create decides.
    if is_changed("AccessConfig") {
        let authentication_mode = access_config_member(declared, EKS_UPDATE_ACCESS_CONFIG_PROPERTY);
        if authentication_mode
            == access_config_member(&resource.properties, EKS_UPDATE_ACCESS_CONFIG_PROPERTY)
        {
            return Ok(None);
        }
        let Some(mode) = authentication_mode else {
            return Ok(None);
        };
        config.insert(
            "accessConfig".to_string(),
            serde_json::json!({ "authenticationMode": mode }),
        );
    }
    // "By default, cluster control plane logs aren't exported to CloudWatch Logs"
    // (`UpdateClusterConfig$logging`), and the type's own property declares exactly the
    // ENABLED types — so a revision that enables none asks for every type disabled, which is
    // a `logging` carrying no setup at all rather than no `logging` member.
    if is_changed(EKS_LOGGING_PROPERTY) {
        config.insert(
            "logging".to_string(),
            eks_cluster_logging(&properties)
                .unwrap_or_else(|| serde_json::json!({ "clusterLogging": [] })),
        );
    }
    // "When disabled (false), the cluster can be deleted normally"
    // (`UpdateClusterConfig$deletionProtection`), which is also the documented default of the
    // type's own property — so a revision that stops declaring it asks for it off.
    if is_changed("DeletionProtection") {
        config.insert(
            "deletionProtection".to_string(),
            properties
                .get("DeletionProtection")
                .cloned()
                .unwrap_or(Value::Bool(false)),
        );
    }
    // The Kubernetes version the control plane runs, which is a call of its own.
    let version = if is_changed("Version") {
        match properties.get("Version").and_then(scalar_text) {
            Some(version) if !version.is_empty() => Some(version),
            // A revision that no longer declares a version asks for no version in
            // particular, and `UpdateClusterVersion$version` is required: there is nothing to
            // send, so the change is reported as not applied.
            _ => return Ok(None),
        }
    } else {
        None
    };

    let name = percent_encoded(&resource.physical_resource_id);
    if !config.is_empty() {
        call_rest_json(
            ctx,
            EKS_SIGNING_NAME,
            region,
            "POST",
            &format!("{EKS_CLUSTERS_URI}/{name}/{EKS_UPDATE_CONFIG_PATH}"),
            Some(&Value::Object(config)),
        )
        .await?;
    }
    if let Some(version) = version {
        call_rest_json(
            ctx,
            EKS_SIGNING_NAME,
            region,
            "POST",
            &format!("{EKS_CLUSTERS_URI}/{name}/{EKS_CLUSTER_UPDATES_PATH}"),
            Some(&serde_json::json!({ "version": version })),
        )
        .await?;
    }
    Ok(Some(Created::default()))
}

/// One member of a declaration's `AccessConfig` as text, and `None` for a declaration that
/// states neither the structure nor that member.
fn access_config_member(properties: &Value, member: &str) -> Option<String> {
    properties
        .get("AccessConfig")
        .and_then(|access| access.get(member))
        .and_then(scalar_text)
}

/// Bring the tags of the cluster a resource record names to the ones this deployment gives
/// it, through Amazon EKS's own `TagResource` and `UntagResource`.
///
/// The set is the declaration's own `Tags` beside the ones CloudFormation propagates
/// ([`tags_of`]) — the same set [`create_eks_cluster`] sent on the create, whose `tags` map
/// applies to the cluster that call creates and to no cluster that already exists — so a key
/// outside it is one this deployment no longer gives the cluster and is removed, and one in
/// it with another value is re-valued. Where the two sets already agree nothing is called at
/// all, which is what makes this safe to ask on every deployment.
///
/// Those two calls address a cluster by its ARN, which is what Amazon EKS reports for the
/// cluster this record names; a cluster that service no longer holds has no tags to
/// reconcile.
pub(crate) async fn retag_eks_cluster(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    let Some(cluster) = read_eks_cluster(ctx, region, &resource.physical_resource_id).await?
    else {
        return Ok(());
    };
    let Some(arn) = cluster
        .get("arn")
        .and_then(Value::as_str)
        .filter(|arn| !arn.is_empty())
        .map(percent_encoded)
    else {
        return Ok(());
    };
    // `Cluster$tags` is "the metadata that you apply to the cluster", a MAP of tag key to
    // value, which is the shape the shared reading of a reported tag map takes.
    let held = reported_tag_map(&cluster, "tags");
    let (added, removed) = tag_delta(&held, &tags_of(declared, propagated));
    if !added.is_empty() {
        call_rest_json(
            ctx,
            EKS_SIGNING_NAME,
            region,
            "POST",
            &format!("{EKS_TAGS_URI}/{arn}"),
            Some(&serde_json::json!({ "tags": tags_as_map(&added) })),
        )
        .await?;
    }
    if !removed.is_empty() {
        // `UntagResource$tagKeys` is an `@httpQuery` list, so the keys travel in the query
        // string one parameter each, percent-encoded as every value this module writes into
        // a URI is.
        let keys = removed
            .iter()
            .map(|key| format!("tagKeys={}", percent_encoded(key)))
            .collect::<Vec<String>>()
            .join("&");
        call_rest_json(
            ctx,
            EKS_SIGNING_NAME,
            region,
            "DELETE",
            &format!("{EKS_TAGS_URI}/{arn}?{keys}"),
            None,
        )
        .await?;
    }
    Ok(())
}
