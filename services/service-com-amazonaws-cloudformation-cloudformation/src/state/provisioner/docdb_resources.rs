// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of the Amazon DocumentDB types: the cluster an
//! `AWS::DocDB::DBCluster` declares, the instance an `AWS::DocDB::DBInstance` declares, the
//! subnet group an `AWS::DocDB::DBSubnetGroup` declares and the cluster parameter group an
//! `AWS::DocDB::DBClusterParameterGroup` declares. One file of [`super`]'s per-type arms,
//! dispatched to by its `Provisioner`.
//!
//! ## Why the arms ride the Amazon RDS front door
//!
//! Amazon DocumentDB's control plane is served on the relational front door: its model
//! carries `sigv4Name: rds` and `endpointPrefix: rds`
//! (`smithy_query(query="service_info")` on
//! `services/service-com-amazonaws-docdb-amazonrdsv19/smithy-model/\
//! com-amazonaws-docdb-amazonrdsv19.json`), against the same API version, and the actions a
//! cluster, an instance, a subnet group and a cluster parameter group are created, read and
//! deleted by are spelled identically on both control planes (`CreateDBCluster`,
//! `CreateDBInstance`, `CreateDBSubnetGroup`, `CreateDBClusterParameterGroup`, …). An AWS
//! SDK DocumentDB client signs `rds` as well, so the cluster these arms create is the one
//! such a client's own `DescribeDBClusters` reads back — which is what provisioning a
//! declared resource means: it exists in the service that owns it, with the configuration
//! the template declared, under the identifier the stack publishes.
//!
//! So the call a DocumentDB type's provider makes IS the call the Amazon RDS type of the
//! same document makes, and each arm here states only what is the TYPE's rather than the
//! wire's: the ENGINE, which these types name no property for because their engine is fixed;
//! the type name a property outside the create's catalogue is refused by; and the SDK name a
//! refusal this type's provider reports carries ([`DOCDB_SDK_SERVICE`]).
//!
//! ## What the cluster publishes
//!
//! `CreateDBCluster` answers the cluster `creating`, in which it serves no connection and
//! publishes no endpoint, so the resource's creation is held open until that service reports
//! it `available` ([`super::rds_db_clusters::db_cluster_readiness`]) and the endpoints the
//! type publishes are read off it then ([`db_cluster_ready_attributes`]) — the address the
//! service that owns the cluster really answers the document wire at, which is what a client
//! reading one out of a stack output connects to.

use super::*;

/// `AWS::DocDB::DBCluster`: "Ref returns the DBClusterIdentifier", which is the identifier
/// `DescribeDBClusters`, `ModifyDBCluster` and `DeleteDBCluster` each address one by.
pub(crate) const DOCDB_DB_CLUSTER: &str = "AWS::DocDB::DBCluster";

/// `AWS::DocDB::DBInstance`: a member instance of such a cluster, whose `Ref` returns the
/// `DBInstanceIdentifier` every call on one takes.
pub(crate) const DOCDB_DB_INSTANCE: &str = "AWS::DocDB::DBInstance";

/// `AWS::DocDB::DBSubnetGroup`: the subnet group a cluster is launched into, whose `Ref` is
/// the group name — the same document `AWS::RDS::DBSubnetGroup` declares
/// (`DBSubnetGroupName`, `DBSubnetGroupDescription`, `SubnetIds`, `Tags`), which is why one
/// arm serves both.
pub(crate) const DOCDB_DB_SUBNET_GROUP: &str = "AWS::DocDB::DBSubnetGroup";

/// `AWS::DocDB::DBClusterParameterGroup`: the cluster parameter group a cluster's
/// `DBClusterParameterGroupName` names, whose `Ref` is the group name.
pub(crate) const DOCDB_DB_CLUSTER_PARAMETER_GROUP: &str = "AWS::DocDB::DBClusterParameterGroup";

/// The name a provider of one of these types reports the called service under: `DocDB`, this
/// control plane's own `sdkId` (`smithy_query(query="service_info")` on that model), which is
/// the name of the SDK client a handler of an `AWS::DocDB::*` type holds.
///
/// It is NOT the signing name's service ([`RDS_SDK_SERVICE`]): three control planes share the
/// name, the API version, the one path an awsQuery request is bound to and the action names,
/// so nothing on the wire says which of them was called and the provider states it
/// ([`call_query_as`]).
pub(crate) const DOCDB_SDK_SERVICE: &str = "DocDB";

/// The engine every resource of these types runs: "Valid values: docdb"
/// (`com.amazonaws.docdb#CreateDBClusterMessage$Engine`, and `CreateDBInstanceMessage`'s own
/// "Valid value: docdb"). Neither type publishes an `Engine` property — the engine is the
/// type's — so each arm states it on the request.
pub(crate) const DOCDB_ENGINE: &str = ::service_common::docdb_engine_catalog::ENGINE;

/// The port such a cluster's engine listens on where the declaration names none: "Default:
/// 27017" (`com.amazonaws.docdb#CreateDBClusterMessage$Port`). Read by the naming rules,
/// which publish the type's `Port` return value before the owning service has answered for
/// the cluster ([`crate::state::template`]).
pub(crate) const DOCDB_DEFAULT_PORT: &str = "27017";

/// The `Fn::GetAtt` attributes `AWS::DocDB::DBCluster` publishes, in the sorted order a
/// resource's attribute map holds them in: the resource id that service minted for the
/// cluster, its two connection endpoints and the port its engine listens on.
///
/// Stated here, beside the arms that fill them, so the naming rules' stand-ins
/// ([`crate::state::template::return_values`]) and the values read off the owning service
/// ([`db_cluster_ready_attributes`]) cannot name the same attribute differently.
pub(crate) const DOCDB_DB_CLUSTER_ATTRIBUTES: &[&str] =
    &["ClusterResourceId", "Endpoint", "Port", "ReadEndpoint"];

/// The `Fn::GetAtt` attributes `AWS::DocDB::DBInstance` publishes: the instance's own
/// connection endpoint and the port it listens on.
pub(crate) const DOCDB_DB_INSTANCE_ATTRIBUTES: &[&str] = &["Endpoint", "Port"];

/// `AWS::DocDB::DBClusterParameterGroup`'s calls: the cluster-level parameter-group
/// operations of this front door, under this type's own name and SDK service.
///
/// The type states the group's name in a plain `Name` property — "Ref returns the resource
/// name" — where the Amazon RDS type of the same document spells it as the API member, so
/// that is the property the walk leaves to the arm ([`ParameterGroupCalls::name_property`]).
pub(crate) const DOCDB_DB_CLUSTER_PARAMETER_GROUP_CALLS: ParameterGroupCalls =
    ParameterGroupCalls {
        resource_type: DOCDB_DB_CLUSTER_PARAMETER_GROUP,
        sdk_service: DOCDB_SDK_SERVICE,
        name_member: "DBClusterParameterGroupName",
        name_property: "Name",
        // The group's own name is NOT one of them: this type publishes no property spelling
        // the API member, and the arm pushes that member itself from the resource's physical
        // id — so a declaration stating `DBClusterParameterGroupName` names a property the
        // type does not publish and is refused rather than passed through
        // ([`query_members`]).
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

/// Create the cluster an `AWS::DocDB::DBCluster` declares.
///
/// The type's properties are `CreateDBCluster`'s own members — the same catalogue the Amazon
/// RDS cluster's declaration is walked against
/// ([`super::rds_db_clusters::CREATE_DB_CLUSTER_MEMBERS`]), one front door serving both
/// control planes — with the two values CloudFormation decides set on the way out: the
/// `DBClusterIdentifier`, which is this resource's physical id, and the ENGINE this type
/// fixes ([`DOCDB_ENGINE`]). The tag list is built from the declared tags plus the ones
/// CloudFormation propagates.
///
/// What the create ANSWERS replaces the identifiers CloudFormation's naming rules had
/// computed for the resource: the cluster's resource id is that service's to assign, and the
/// identifier is the one it answered it stored the cluster under ([`stored_identity`]). The
/// ENDPOINTS are not read here — a cluster that is still `creating` publishes none it serves
/// on — so they are read once that service reports it up
/// ([`db_cluster_ready_attributes`]).
pub(crate) async fn create_docdb_cluster(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let mut parameters = query_members(
        &resource.properties,
        super::rds_db_clusters::CREATE_DB_CLUSTER_MEMBERS,
        super::rds_db_clusters::DB_CLUSTER_RENAMED_PROPERTIES,
        super::rds_db_clusters::DB_CLUSTER_PROPERTIES_NOT_SENT,
        DOCDB_DB_CLUSTER,
    )?;
    parameters.push((
        "DBClusterIdentifier".to_string(),
        resource.physical_resource_id.clone(),
    ));
    parameters.push(("Engine".to_string(), DOCDB_ENGINE.to_string()));
    push_tag_list(
        &mut parameters,
        "Tags",
        "Tag",
        &tags_of(&resource.properties, propagated),
    );
    let answered = call_query_as(
        ctx,
        RDS_SIGNING_NAME,
        DOCDB_SDK_SERVICE,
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

/// The attribute carrying the id the owning service minted for the cluster: the type
/// publishes it as `ClusterResourceId`, where that service reports it as
/// `DBCluster$DbClusterResourceId`.
const CLUSTER_RESOURCE_ID_ATTRIBUTE: &str = "ClusterResourceId";

/// Create the instance an `AWS::DocDB::DBInstance` declares.
///
/// The type's properties are `CreateDBInstance`'s own members, read against the same
/// catalogue the Amazon RDS instance's declaration is walked against
/// ([`CREATE_DB_INSTANCE_MEMBERS`]) for the reason the cluster's arm above gives, with the
/// `DBInstanceIdentifier` CloudFormation decides and this type's ENGINE set on the way out.
///
/// The instance is created in the CLUSTER its `DBClusterIdentifier` names, which the owning
/// service resolves against the clusters it holds — so a stack declaring both can only reach
/// `CREATE_COMPLETE` if the cluster really exists there.
pub(crate) async fn create_docdb_instance(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let mut parameters = query_members(
        &resource.properties,
        CREATE_DB_INSTANCE_MEMBERS,
        DB_INSTANCE_RENAMED_PROPERTIES,
        DB_INSTANCE_PROPERTIES_NOT_SENT,
        DOCDB_DB_INSTANCE,
    )?;
    parameters.push((
        "DBInstanceIdentifier".to_string(),
        resource.physical_resource_id.clone(),
    ));
    parameters.push(("Engine".to_string(), DOCDB_ENGINE.to_string()));
    push_tag_list(
        &mut parameters,
        "Tags",
        "Tag",
        &tags_of(&resource.properties, propagated),
    );
    let answered = call_query_as(
        ctx,
        RDS_SIGNING_NAME,
        DOCDB_SDK_SERVICE,
        region,
        RDS_API_VERSION,
        "CreateDBInstance",
        &parameters,
    )
    .await?;
    Ok(Created {
        physical_resource_id: stored_identity(&answered, "DBInstanceIdentifier"),
        attributes: BTreeMap::new(),
    })
}

/// The endpoint attributes `AWS::DocDB::DBCluster` publishes, read off the cluster once the
/// owning service reports it `available`.
///
/// A cluster reports its two endpoints and its port as SCALAR members of its own structure —
/// `Endpoint` ("the connection endpoint for the primary instance of the cluster"),
/// `ReaderEndpoint` ("the reader endpoint for the cluster") and `Port` ("specifies the port
/// that the database engine is listening on") (`smithy_query(query="shape",
/// shape="DBCluster")`) — and the type publishes them under the three names its own return
/// values carry.
pub(crate) async fn db_cluster_ready_attributes(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<BTreeMap<String, String>, Refusal> {
    let mut attributes = BTreeMap::new();
    let Some(reported) =
        super::rds_db_clusters::read_db_cluster(ctx, region, physical_resource_id).await?
    else {
        return Ok(attributes);
    };
    for (attribute, member) in [
        ("Endpoint", "Endpoint"),
        ("Port", "Port"),
        ("ReadEndpoint", "ReaderEndpoint"),
    ] {
        let Some(value) = reported
            .get(member)
            .and_then(scalar_text)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        attributes.insert(attribute.to_string(), value);
    }
    Ok(attributes)
}

/// The endpoint attributes `AWS::DocDB::DBInstance` publishes, read off the instance once the
/// owning service reports it `available`.
///
/// An instance reports its endpoint as the STRUCTURE `Endpoint`, whose `Address` is "specifies
/// the DNS address for the instance" and whose `Port` is "specifies the port that the database
/// engine is listening on" (`smithy_query(query="shape", shape="Endpoint")`), so the type's
/// two flat return values are read out of that member by name.
pub(crate) async fn db_instance_ready_attributes(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<BTreeMap<String, String>, Refusal> {
    let mut attributes = BTreeMap::new();
    let parameters = vec![(
        "DBInstanceIdentifier".to_string(),
        physical_resource_id.to_string(),
    )];
    let answered = match call_query_as(
        ctx,
        RDS_SIGNING_NAME,
        DOCDB_SDK_SERVICE,
        region,
        RDS_API_VERSION,
        "DescribeDBInstances",
        &parameters,
    )
    .await
    {
        Ok(answered) => answered,
        // An instance that service no longer holds publishes no endpoint: the readiness arm
        // beside this one is what reports the resource's own failure for it.
        Err(refusal) if refusal.code == super::DB_INSTANCE_NOT_FOUND => return Ok(attributes),
        Err(refusal) => return Err(refusal),
    };
    let endpoint = xml_scalar_children(&answered, "Endpoint");
    for (attribute, member) in [("Endpoint", "Address"), ("Port", "Port")] {
        let Some(value) = endpoint
            .get(member)
            .and_then(scalar_text)
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        attributes.insert(attribute.to_string(), value);
    }
    Ok(attributes)
}
