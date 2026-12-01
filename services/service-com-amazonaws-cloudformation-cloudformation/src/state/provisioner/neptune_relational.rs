// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of the Amazon Neptune control plane's RELATIONAL types: the
//! DB CLUSTER an `AWS::Neptune::DBCluster` declares, the DB cluster parameter group an
//! `AWS::Neptune::DBClusterParameterGroup` declares, the DB
//! parameter group an `AWS::Neptune::DBParameterGroup` declares, the subnet group an
//! `AWS::Neptune::DBSubnetGroup` declares and the global database an
//! `AWS::Neptune::GlobalCluster` declares. One file of [`super`]'s per-type arms, dispatched
//! to by its `Provisioner`.
//!
//! ## Why the arms are Amazon RDS's
//!
//! Amazon Neptune's control plane is served on the relational front door: its model carries
//! `sigv4Name: rds` and `endpointPrefix: rds`, and the actions a cluster, a group or a global
//! database is
//! created, written, read and deleted by are spelled identically on both control planes
//! (`CreateDBCluster`, `CreateDBClusterParameterGroup`, `ModifyDBClusterParameterGroup`,
//! `CreateDBSubnetGroup`, `CreateGlobalCluster`, …) against the same API version. So the call
//! a Neptune parameter group's provider makes IS the call the Amazon RDS one makes, and the
//! group it creates is the group a client's own `DescribeDBClusterParameterGroups` reads back
//! — which is what provisioning a declared resource means: it exists in the service that owns
//! it, with the configuration the template declared, under the name the stack publishes.
//!
//! That is why most of this file holds no call of its own: each such type is registered
//! against the arm the
//! Amazon RDS type of the same document already has
//! ([`super::create_parameter_group`], [`super::create_db_subnet_group`],
//! [`super::rds_global_clusters::create_global_cluster`]), stating only what is the TYPE's
//! rather than the wire's — the type name a property outside the create's catalogue is refused
//! by, and the SDK name a refusal this type's provider reports carries
//! ([`NEPTUNE_SDK_SERVICE`]).
//!
//! The engine's own validation comes with the call: the front door publishes this engine's
//! parameter catalogue, so a declared value outside a parameter's published range is refused
//! by it exactly as it refuses one of a relational family's, and the stack rolls the resource
//! back carrying that refusal.
//!
//! ## The DB cluster's own arm
//!
//! `AWS::Neptune::DBCluster` has an arm of its own ([`create_neptune_db_cluster`]) because its
//! properties are NOT spelled as its create's members: the cluster states its port as
//! `DBPort`, its IAM authentication as `IamAuthEnabled` and its serverless range as
//! `ServerlessScalingConfiguration`, where `CreateDBCluster` takes `Port`,
//! `EnableIAMDatabaseAuthentication` and `ServerlessV2ScalingConfiguration`
//! ([`NEPTUNE_DB_CLUSTER_RENAMED_PROPERTIES`]) — and the type names no `Engine` property at
//! all, this engine being the type's ([`NEPTUNE_ENGINE`]).
//!
//! ## Which Neptune types are NOT here
//!
//! `AWS::Neptune::DBInstance`, which stays declared-only: it carries a
//! `DBInstanceParameterGroupName` that is a member of no create at all, so it needs an arm of
//! its own rather than a registration against one of these.

use super::*;

/// `AWS::Neptune::DBCluster`: "Ref returns the DBClusterIdentifier", which is the identifier
/// `DescribeDBClusters`, `ModifyDBCluster` and `DeleteDBCluster` each address one by — so
/// this resource's physical id needs no replacing by what the create answered.
pub(crate) const NEPTUNE_DB_CLUSTER: &str = "AWS::Neptune::DBCluster";

/// `AWS::Neptune::DBClusterParameterGroup`: "Ref returns the resource name", which is the DB
/// cluster parameter group name every call on one takes — so this resource's physical id is
/// that name.
pub(crate) const NEPTUNE_DB_CLUSTER_PARAMETER_GROUP: &str =
    "AWS::Neptune::DBClusterParameterGroup";

/// `AWS::Neptune::DBParameterGroup`: the instance-scoped sibling, whose `Ref` is the DB
/// parameter group name a DB instance's `DBParameterGroupName` names.
pub(crate) const NEPTUNE_DB_PARAMETER_GROUP: &str = "AWS::Neptune::DBParameterGroup";

/// `AWS::Neptune::DBSubnetGroup`: the subnet group a Neptune DB cluster is launched into,
/// whose `Ref` is the group name — the same document `AWS::RDS::DBSubnetGroup` declares
/// (`DBSubnetGroupName`, `DBSubnetGroupDescription`, `SubnetIds`, `Tags`), which is why one
/// arm serves both.
pub(crate) const NEPTUNE_DB_SUBNET_GROUP: &str = "AWS::Neptune::DBSubnetGroup";

/// `AWS::Neptune::GlobalCluster`: a Neptune global database, whose `Ref` returns the
/// `GlobalClusterIdentifier` `DescribeGlobalClusters` and `DeleteGlobalCluster` each address
/// one by — so this resource's physical id needs no replacing by what the create answered.
pub(crate) const NEPTUNE_GLOBAL_CLUSTER: &str = "AWS::Neptune::GlobalCluster";

/// The name a provider of one of these types reports the called service under: `Neptune`, this
/// control plane's own `sdkId` (`smithy_query(query="service_info")` on
/// `services/service-com-amazonaws-neptune-amazonrdsv19/smithy-model/\
/// com-amazonaws-neptune-amazonrdsv19.json`), which is the name of the SDK client a handler of
/// an `AWS::Neptune::*` type holds.
///
/// It is NOT the signing name's service ([`super::RDS_SDK_SERVICE`]): the two control planes
/// share the name, the API version, the one path an awsQuery request is bound to and the action
/// names, so nothing on the wire says which of them was called and the provider states it
/// ([`call_query_as`]).
pub(crate) const NEPTUNE_SDK_SERVICE: &str = "Neptune";

/// The property either Amazon Neptune parameter-group type states the group's NAME in: plain
/// `Name`, which is the one property of those types that is not its create member's own name
/// — the type publishes `Description`, `Family`, `Name`, `Parameters` and `Tags`, and
/// "Ref returns the resource name".
const NEPTUNE_GROUP_NAME_PROPERTY: &str = "Name";

/// `AWS::Neptune::DBClusterParameterGroup`'s calls: the cluster-level parameter-group
/// operations of this front door, under this type's own name and SDK service.
///
/// The type states the group's name in a plain `Name` property — "Ref returns the resource
/// name" — where the Amazon RDS type of the same document spells it as the API member, so
/// that is the property the walk leaves to the arm ([`ParameterGroupCalls::name_property`]).
pub(crate) const NEPTUNE_DB_CLUSTER_PARAMETER_GROUP_CALLS: ParameterGroupCalls =
    ParameterGroupCalls {
        resource_type: NEPTUNE_DB_CLUSTER_PARAMETER_GROUP,
        sdk_service: NEPTUNE_SDK_SERVICE,
        name_member: "DBClusterParameterGroupName",
        name_property: NEPTUNE_GROUP_NAME_PROPERTY,
        // The group's own name is NOT one of them: this type publishes no property spelling
        // the API member, and the arm pushes that member itself from the resource's physical
        // id — so a declaration stating `DBClusterParameterGroupName` names a property the type
        // does not publish and is refused rather than passed through ([`query_members`]).
        create_members: &[
            ("DBParameterGroupFamily", QueryMember::Scalar),
            ("Description", QueryMember::Scalar),
            ("Tags", QueryMember::List("Tag")),
        ],
        create: "CreateDBClusterParameterGroup",
        modify: "ModifyDBClusterParameterGroup",
        delete: "DeleteDBClusterParameterGroup",
        describe: "DescribeDBClusterParameterGroups",
        record: "DBClusterParameterGroup",
    };

/// `AWS::Neptune::DBParameterGroup`'s calls: the instance-level sibling of the record above.
pub(crate) const NEPTUNE_DB_PARAMETER_GROUP_CALLS: ParameterGroupCalls = ParameterGroupCalls {
    resource_type: NEPTUNE_DB_PARAMETER_GROUP,
    sdk_service: NEPTUNE_SDK_SERVICE,
    name_member: "DBParameterGroupName",
    name_property: NEPTUNE_GROUP_NAME_PROPERTY,
    // Without the name member, for the reason the cluster-level record above gives.
    create_members: &[
        ("DBParameterGroupFamily", QueryMember::Scalar),
        ("Description", QueryMember::Scalar),
        ("Tags", QueryMember::List("Tag")),
    ],
    create: "CreateDBParameterGroup",
    modify: "ModifyDBParameterGroup",
    delete: "DeleteDBParameterGroup",
    describe: "DescribeDBParameterGroups",
    record: "DBParameterGroup",
};

// ---------------------------------------------------------------------------
// AWS::Neptune::DBCluster
// ---------------------------------------------------------------------------

/// The engine every DB cluster of this type runs: `CreateDBClusterMessage$Engine` is "the name
/// of the database engine to be used for this DB cluster. Valid Values: `neptune`"
/// (`smithy_query(query="doc", shape="CreateDBClusterMessage", member="Engine")` on this
/// control plane's model). The type publishes no `Engine` property — the engine is the type's
/// — so the arm states it on the request.
pub(crate) const NEPTUNE_ENGINE: &str = "neptune";

/// The port such a cluster's engine listens on where the declaration names none:
/// `CreateDBClusterMessage$Port` is "the port number on which the instances in the DB cluster
/// accept connections. Default: `8182`". Read by the naming rules, which publish the type's
/// `Port` return value before the owning service has answered for the cluster
/// ([`crate::state::template`]).
pub(crate) const NEPTUNE_DEFAULT_PORT: &str = "8182";

/// The property `AWS::Neptune::DBCluster` states that port in, which is NOT the API member's
/// own name ([`NEPTUNE_DB_CLUSTER_RENAMED_PROPERTIES`]).
pub(crate) const NEPTUNE_DB_PORT_PROPERTY: &str = "DBPort";

/// The `Fn::GetAtt` attributes `AWS::Neptune::DBCluster` publishes, in the sorted order a
/// resource's attribute map holds them in: the resource id that service minted for the
/// cluster, its two connection endpoints and the port its engine listens on.
///
/// Stated here, beside the arms that fill them, so the naming rules' stand-ins
/// ([`crate::state::template::return_values`]) and the values read off the owning service
/// ([`super::rds_published_endpoints::flat_db_cluster_endpoint_attributes`]) cannot name the
/// same attribute differently.
pub(crate) const NEPTUNE_DB_CLUSTER_ATTRIBUTES: &[&str] =
    &["ClusterResourceId", "Endpoint", "Port", "ReadEndpoint"];

/// The attribute carrying the id the owning service minted for the cluster: the type
/// publishes it as `ClusterResourceId`, where that service reports it as
/// `DBCluster$DbClusterResourceId` (`smithy_query(query="shape", shape="DBCluster")`).
const CLUSTER_RESOURCE_ID_ATTRIBUTE: &str = "ClusterResourceId";

/// The members of this control plane's `CreateDBCluster`
/// (`smithy_query(query="operation", operation="CreateDBCluster")` on its model) that an
/// `AWS::Neptune::DBCluster` declaration can carry, with each list's element name from its
/// list shape's member `@xmlName` (`smithy_query(query="shape",
/// shape="AvailabilityZones,VpcSecurityGroupIdList,LogTypeList,TagList")`:
/// `AvailabilityZone`, `VpcSecurityGroupId`, the Smithy default `member` for the log types,
/// and `Tag`).
///
/// This is the catalogue the declaration is walked against: the type's own properties ARE
/// these members, under its spellings of them
/// ([`NEPTUNE_DB_CLUSTER_RENAMED_PROPERTIES`]) — so a property whose name is one of them is
/// passed through under it, and one the catalogue does not carry is refused rather than
/// dropped ([`query_members`]), a cluster created without something its declaration asked for
/// being configured differently from what the template declared.
///
/// The create's remaining members are deliberately absent, because this type publishes no
/// property for any of them: the ENGINE is the type's ([`NEPTUNE_ENGINE`]), and the master
/// user, the initial database, the character set, the option group, the replication source,
/// the network and storage types and the global database identifier are members
/// `AWS::Neptune::DBCluster` states nowhere — so a declaration naming one names a property of
/// no Amazon Neptune cluster at all.
const NEPTUNE_CREATE_DB_CLUSTER_MEMBERS: &[(&str, QueryMember)] = &[
    ("AvailabilityZones", QueryMember::List("AvailabilityZone")),
    ("BackupRetentionPeriod", QueryMember::Scalar),
    ("CopyTagsToSnapshot", QueryMember::Scalar),
    ("DBClusterIdentifier", QueryMember::Scalar),
    ("DBClusterParameterGroupName", QueryMember::Scalar),
    ("DBSubnetGroupName", QueryMember::Scalar),
    ("DeletionProtection", QueryMember::Scalar),
    ("EnableCloudwatchLogsExports", QueryMember::List("member")),
    ("EnableIAMDatabaseAuthentication", QueryMember::Scalar),
    ("EngineVersion", QueryMember::Scalar),
    ("KmsKeyId", QueryMember::Scalar),
    ("Port", QueryMember::Scalar),
    ("PreferredBackupWindow", QueryMember::Scalar),
    ("PreferredMaintenanceWindow", QueryMember::Scalar),
    ("ServerlessV2ScalingConfiguration", QueryMember::Structure),
    ("StorageEncrypted", QueryMember::Scalar),
    ("Tags", QueryMember::List("Tag")),
    ("VpcSecurityGroupIds", QueryMember::List("VpcSecurityGroupId")),
];

/// The properties of `AWS::Neptune::DBCluster` whose API member is spelled differently: this
/// type names the cluster's port with the resource's own noun, its IAM database
/// authentication as the flag it publishes rather than as the switch that enables it, and its
/// serverless capacity range without the API's generation label — where the cluster's own
/// create takes `Port`, `EnableIAMDatabaseAuthentication` and
/// `ServerlessV2ScalingConfiguration` (whose `MinCapacity`/`MaxCapacity` members the property
/// states too).
pub(crate) const NEPTUNE_DB_CLUSTER_RENAMED_PROPERTIES: &[(&str, &str)] = &[
    (NEPTUNE_DB_PORT_PROPERTY, "Port"),
    ("IamAuthEnabled", "EnableIAMDatabaseAuthentication"),
    (
        "ServerlessScalingConfiguration",
        "ServerlessV2ScalingConfiguration",
    ),
];

/// The properties of `AWS::Neptune::DBCluster` the walk over the declaration does NOT turn
/// into a `CreateDBCluster` member, each for a reason of its own — the same split the Amazon
/// RDS cluster's catalogue is in
/// ([`super::rds_db_clusters::DB_CLUSTER_PROPERTIES_NOT_SENT`]).
const NEPTUNE_DB_CLUSTER_PROPERTIES_NOT_SENT: &[&str] = &[
    // The identifier CloudFormation decides, which is this resource's physical id ("Ref
    // returns the DBClusterIdentifier"): the arm sets the member from that id, so the walk
    // must not also push the declared spelling of it.
    "DBClusterIdentifier",
    // The tag list carries the declared tags AND the ones CloudFormation propagates to the
    // resource, so the arm builds it out of both.
    "Tags",
    // The role associations, which this control plane's `CreateDBCluster` takes no member for:
    // each is made by `AddRoleToDBCluster`, the one call that associates one, where the
    // readiness arm makes it ([`super::rds_role_associations`]).
    "AssociatedRoles",
    // Members of a DIFFERENT call, which say nothing about the cluster a create makes:
    // `ModifyDBCluster` takes `DBInstanceParameterGroupName` (it governs how a LATER
    // modification reaches the cluster's instances), and the restore calls take where a
    // cluster is rebuilt FROM — `RestoreDBClusterFromSnapshot`'s `SnapshotIdentifier` and
    // `RestoreDBClusterToPointInTime`'s `SourceDBClusterIdentifier`, `RestoreType`,
    // `RestoreToTime` and `UseLatestRestorableTime`.
    "DBInstanceParameterGroupName",
    "RestoreToTime",
    "RestoreType",
    "SnapshotIdentifier",
    "SourceDBClusterIdentifier",
    "UseLatestRestorableTime",
];

/// Create the DB cluster an `AWS::Neptune::DBCluster` declares.
///
/// The evaluated declaration IS the request ([`NEPTUNE_CREATE_DB_CLUSTER_MEMBERS`]), with the
/// two values CloudFormation decides set on the way out: the `DBClusterIdentifier`, which is
/// this resource's physical id, and the ENGINE this type fixes ([`NEPTUNE_ENGINE`]). The tag
/// list is built from the declared tags plus the ones CloudFormation propagates.
///
/// The cluster is created in the service that OWNS it, which is the whole point: a client's
/// own `DescribeDBClusters` on the identifier this resource's `Ref` resolves to answers with
/// the cluster the template declared — at the engine version it declared, in the subnet group
/// it named — and that service's own create-time validation runs, so a declaration naming an
/// engine version this control plane does not publish fails the RESOURCE with that service's
/// refusal and rolls the stack back.
///
/// What the create ANSWERS replaces the identifiers CloudFormation's naming rules had
/// computed: the cluster's resource id is that service's to assign, and the identifier is the
/// one it answered it stored the cluster under ([`stored_identity`]). The ENDPOINTS are not
/// read here — a cluster that is still `creating` publishes none it serves on — so they are
/// read once that service reports it up
/// ([`super::rds_published_endpoints::flat_db_cluster_endpoint_attributes`]).
pub(crate) async fn create_neptune_db_cluster(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let mut parameters = query_members(
        &resource.properties,
        NEPTUNE_CREATE_DB_CLUSTER_MEMBERS,
        NEPTUNE_DB_CLUSTER_RENAMED_PROPERTIES,
        NEPTUNE_DB_CLUSTER_PROPERTIES_NOT_SENT,
        NEPTUNE_DB_CLUSTER,
    )?;
    parameters.push((
        "DBClusterIdentifier".to_string(),
        resource.physical_resource_id.clone(),
    ));
    parameters.push(("Engine".to_string(), NEPTUNE_ENGINE.to_string()));
    push_tag_list(
        &mut parameters,
        "Tags",
        "Tag",
        &tags_of(&resource.properties, propagated),
    );
    let answered = call_query_as(
        ctx,
        RDS_SIGNING_NAME,
        NEPTUNE_SDK_SERVICE,
        region,
        RDS_API_VERSION,
        "CreateDBCluster",
        &parameters,
    )
    .await?;
    let mut attributes = BTreeMap::new();
    if let Some(resource_id) =
        xml_element(&answered, "DbClusterResourceId").filter(|id| !id.is_empty())
    {
        attributes.insert(CLUSTER_RESOURCE_ID_ATTRIBUTE.to_string(), resource_id);
    }
    Ok(Created {
        physical_resource_id: stored_identity(&answered, "DBClusterIdentifier"),
        attributes,
    })
}

/// The members `ModifyDBCluster` takes that an `AWS::Neptune::DBCluster` declaration can carry
/// (`smithy_query(query="operation", operation="ModifyDBCluster")` on this control plane's
/// model): the create's catalogue without the members that can only be set when the cluster is
/// created — where it is placed, how its storage is encrypted and what it was created from —
/// plus the one member only a modification has, the parameter group its instances are
/// modified with.
const NEPTUNE_MODIFY_DB_CLUSTER_MEMBERS: &[(&str, QueryMember)] = &[
    ("BackupRetentionPeriod", QueryMember::Scalar),
    ("CopyTagsToSnapshot", QueryMember::Scalar),
    ("DBClusterParameterGroupName", QueryMember::Scalar),
    ("DBInstanceParameterGroupName", QueryMember::Scalar),
    ("DeletionProtection", QueryMember::Scalar),
    ("EnableIAMDatabaseAuthentication", QueryMember::Scalar),
    ("EngineVersion", QueryMember::Scalar),
    ("Port", QueryMember::Scalar),
    ("PreferredBackupWindow", QueryMember::Scalar),
    ("PreferredMaintenanceWindow", QueryMember::Scalar),
    ("ServerlessV2ScalingConfiguration", QueryMember::Structure),
    ("VpcSecurityGroupIds", QueryMember::List("VpcSecurityGroupId")),
];

/// The properties the UPDATE does not send: the create's own list, plus every property that is
/// not a member of `ModifyDBCluster` at all.
///
/// A property outside the modification's catalogue is not something that call can change, and
/// it is not an unknown property either — the create accepted it — so it is left out of the
/// modification rather than refused: what a modification cannot change is what the replacement
/// CloudFormation decides elsewhere is for.
const NEPTUNE_DB_CLUSTER_UPDATE_PROPERTIES_NOT_SENT: &[&str] = &[
    "AssociatedRoles",
    "AvailabilityZones",
    "DBClusterIdentifier",
    "DBSubnetGroupName",
    "EnableCloudwatchLogsExports",
    "KmsKeyId",
    "RestoreToTime",
    "RestoreType",
    "SnapshotIdentifier",
    "SourceDBClusterIdentifier",
    "StorageEncrypted",
    "Tags",
    "UseLatestRestorableTime",
];
/// Apply a CHANGED declaration to the DB cluster a stack already created, through
/// `ModifyDBCluster` — the call this control plane changes a cluster's own configuration with.
///
/// Only the members the modification TAKES are sent: a create-only member is not something a
/// modification can change, so a declaration that changed one is applied as far as the
/// modification reaches and the rest is left to the replacement CloudFormation decides
/// elsewhere. `ApplyImmediately` is set here rather than read off the declaration — the type
/// publishes no such property — and asks for the change at once, because a stack reports a
/// resource updated when the update is done rather than when the cluster's next maintenance
/// window comes round: the reading the Amazon RDS cluster's own update is made with
/// ([`super::rds_db_clusters::update_db_cluster`]).
pub(crate) async fn update_neptune_db_cluster(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let mut parameters = query_members(
        declared,
        NEPTUNE_MODIFY_DB_CLUSTER_MEMBERS,
        NEPTUNE_DB_CLUSTER_RENAMED_PROPERTIES,
        NEPTUNE_DB_CLUSTER_UPDATE_PROPERTIES_NOT_SENT,
        NEPTUNE_DB_CLUSTER,
    )?;
    parameters.push((
        "DBClusterIdentifier".to_string(),
        resource.physical_resource_id.clone(),
    ));
    parameters.push(("ApplyImmediately".to_string(), "true".to_string()));
    call_query_as(
        ctx,
        RDS_SIGNING_NAME,
        NEPTUNE_SDK_SERVICE,
        region,
        RDS_API_VERSION,
        "ModifyDBCluster",
        &parameters,
    )
    .await?;
    // The cluster keeps the identity it was created with — the resource id and the endpoints
    // all follow the identifier — so a modification re-points no return value of this type.
    Ok(Some(Created::default()))
}
