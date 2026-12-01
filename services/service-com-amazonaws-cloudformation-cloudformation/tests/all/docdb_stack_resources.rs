// SPDX-License-Identifier: CC0-1.0

//! The Amazon DocumentDB resource types, end to end over the awsQuery wire.
//!
//! RULE under test: **a declared resource is created in the service that OWNS it, and every
//! output a template declares over it reports a RESOLVED value — the return value the
//! resource TYPE publishes, in the form the owning service produces.** So a stack declaring
//! an `AWS::DocDB::DBCluster`, an `AWS::DocDB::DBInstance` in it, the
//! `AWS::DocDB::DBSubnetGroup` it is launched into and the
//! `AWS::DocDB::DBClusterParameterGroup` it runs under reaches `CREATE_COMPLETE` only once
//! that service reports each resource up, publishes for each declared output the value that
//! service reports — the cluster's resource id, its two connection endpoints and its port,
//! and a member instance's endpoint and port — and leaves nothing behind in that service when
//! the stack is deleted.
//!
//! The service that owns these types is the relational front door: Amazon DocumentDB's
//! control plane carries `sigv4Name: rds` and `endpointPrefix: rds`, so a client's own
//! `DescribeDBClusters` (the call an AWS SDK DocumentDB client makes) is what reads the
//! cluster a completed stack created — which is what the rows below read it back through.
//!
//! What the rows span: whether the template NAMES each resource or leaves CloudFormation to
//! generate the name, whether the cluster declares a port of its own or takes the engine's
//! documented default, whether it declares an engine version, and whether it is placed in a
//! subnet group and a cluster parameter group of the same stack or in neither. The endpoint
//! and resource-id values are the OWNING service's to assign, so no row spells one: each is
//! asserted to be exactly what that service reports for the resource, and the endpoint
//! additionally to be an address this emulator really answers on.

use std::collections::BTreeMap;

use smithy_server_runtime::MultiServiceRouter;

use crate::stack_lifecycle::{
    call, create_stack, member, rds, resource_event_reason, router, settled_stack, xml_text,
};
use crate::stack_outputs::wire_outputs;
use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

// The master user the clusters below are created with, and its password, are written into
// each template literally (`concat!` takes literals only): test credentials, and the only
// place in this suite they appear.

/// The engine every resource of these types runs, as the owning service reports it
/// (`DBCluster$Engine` / `DBInstance$Engine`): the `AWS::DocDB::*` types declare no `Engine`
/// property at all, so this is the value the stack must have asked that service for.
const DOCDB_ENGINE: &str = "docdb";

/// The port the engine listens on where a declaration names none: "Default: 27017"
/// (`com.amazonaws.docdb#CreateDBClusterMessage$Port`).
const DEFAULT_PORT: &str = "27017";

/// One stack declaring the types under test.
struct Row {
    case: &'static str,
    stack: &'static str,
    template: &'static str,
    /// The cluster's logical id, for the failure reason a refused create leaves behind.
    cluster_logical_id: &'static str,
    /// The port the cluster must publish: the one it declared, or the engine's default.
    expected_port: &'static str,
    /// The DB subnet group and the cluster parameter group the stack declares, if any — read
    /// back through the owning service by the name the stack published.
    groups: Option<Groups>,
}

/// The two group resources a row may declare, by the output key the stack publishes each
/// one's name under.
#[derive(Debug, Clone, Copy)]
struct Groups {
    subnet_group_output: &'static str,
    parameter_group_output: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a named cluster and its named member instance, taking the engine's default port",
        stack: "cfn-docdb-named",
        template: concat!(
            "Resources:\n",
            "  Cluster:\n",
            "    Type: AWS::DocDB::DBCluster\n",
            "    DeletionPolicy: Delete\n",
            "    Properties:\n",
            "      DBClusterIdentifier: cfn-docdb-named-cluster\n",
            "      MasterUsername: docdbadmin\n",
            "      MasterUserPassword: docdb-Secret-99\n",
            "  Instance:\n",
            "    Type: AWS::DocDB::DBInstance\n",
            "    DeletionPolicy: Delete\n",
            "    Properties:\n",
            "      DBInstanceIdentifier: cfn-docdb-named-instance\n",
            "      DBClusterIdentifier: !Ref Cluster\n",
            "      DBInstanceClass: db.r5.large\n",
            "Outputs:\n",
            "  ClusterRef:\n",
            "    Value: !Ref Cluster\n",
            "  ClusterResourceId:\n",
            "    Value: !GetAtt Cluster.ClusterResourceId\n",
            "  ClusterEndpoint:\n",
            "    Value: !GetAtt Cluster.Endpoint\n",
            "  ClusterReadEndpoint:\n",
            "    Value: !GetAtt Cluster.ReadEndpoint\n",
            "  ClusterPort:\n",
            "    Value: !GetAtt Cluster.Port\n",
            "  InstanceRef:\n",
            "    Value: !Ref Instance\n",
            "  InstanceEndpoint:\n",
            "    Value: !GetAtt Instance.Endpoint\n",
            "  InstancePort:\n",
            "    Value: !GetAtt Instance.Port\n",
        ),
        cluster_logical_id: "Cluster",
        expected_port: DEFAULT_PORT,
        groups: None,
    },
    Row {
        case: "an unnamed cluster with a port and an engine version of its own, in the subnet \
               group and cluster parameter group of the same stack",
        stack: "cfn-docdb-network",
        template: concat!(
            "Resources:\n",
            "  Vpc:\n",
            "    Type: AWS::EC2::VPC\n",
            "    Properties:\n",
            "      CidrBlock: 10.7.0.0/16\n",
            "  SubnetA:\n",
            "    Type: AWS::EC2::Subnet\n",
            "    Properties:\n",
            "      VpcId: !Ref Vpc\n",
            "      CidrBlock: 10.7.1.0/24\n",
            "      AvailabilityZone: us-east-1a\n",
            "  SubnetB:\n",
            "    Type: AWS::EC2::Subnet\n",
            "    Properties:\n",
            "      VpcId: !Ref Vpc\n",
            "      CidrBlock: 10.7.2.0/24\n",
            "      AvailabilityZone: us-east-1b\n",
            "  Subnets:\n",
            "    Type: AWS::DocDB::DBSubnetGroup\n",
            "    Properties:\n",
            "      DBSubnetGroupDescription: the stack's own subnets\n",
            "      SubnetIds:\n",
            "        - !Ref SubnetA\n",
            "        - !Ref SubnetB\n",
            "  Parameters:\n",
            "    Type: AWS::DocDB::DBClusterParameterGroup\n",
            "    Properties:\n",
            "      Description: the stack's own cluster parameters\n",
            "      Family: docdb5.0\n",
            "  Cluster:\n",
            "    Type: AWS::DocDB::DBCluster\n",
            "    DeletionPolicy: Delete\n",
            "    Properties:\n",
            "      MasterUsername: docdbadmin\n",
            "      MasterUserPassword: docdb-Secret-99\n",
            "      EngineVersion: 5.0.0\n",
            "      Port: 27018\n",
            "      DBSubnetGroupName: !Ref Subnets\n",
            "      DBClusterParameterGroupName: !Ref Parameters\n",
            "  Instance:\n",
            "    Type: AWS::DocDB::DBInstance\n",
            "    DeletionPolicy: Delete\n",
            "    Properties:\n",
            "      DBClusterIdentifier: !Ref Cluster\n",
            "      DBInstanceClass: db.r5.large\n",
            "Outputs:\n",
            "  ClusterRef:\n",
            "    Value: !Ref Cluster\n",
            "  ClusterResourceId:\n",
            "    Value: !GetAtt Cluster.ClusterResourceId\n",
            "  ClusterEndpoint:\n",
            "    Value: !GetAtt Cluster.Endpoint\n",
            "  ClusterReadEndpoint:\n",
            "    Value: !GetAtt Cluster.ReadEndpoint\n",
            "  ClusterPort:\n",
            "    Value: !GetAtt Cluster.Port\n",
            "  InstanceRef:\n",
            "    Value: !Ref Instance\n",
            "  InstanceEndpoint:\n",
            "    Value: !GetAtt Instance.Endpoint\n",
            "  InstancePort:\n",
            "    Value: !GetAtt Instance.Port\n",
            "  SubnetGroupRef:\n",
            "    Value: !Ref Subnets\n",
            "  ParameterGroupRef:\n",
            "    Value: !Ref Parameters\n",
        ),
        cluster_logical_id: "Cluster",
        expected_port: "27018",
        groups: Some(Groups {
            subnet_group_output: "SubnetGroupRef",
            parameter_group_output: "ParameterGroupRef",
        }),
    },
];

/// Every output of a settled stack, keyed by `OutputKey` — and the one assertion the rule
/// under test makes of all of them: a declared output reports a VALUE, so a client that reads
/// the pair the way an SDK does finds one.
///
/// Read member by member ([`wire_outputs`]), so an output carrying no `OutputValue` is seen as
/// such rather than silently borrowing the next one's.
fn resolved_outputs(case: &str, described: &str) -> BTreeMap<String, String> {
    let mut resolved = BTreeMap::new();
    for output in wire_outputs(described) {
        let key = output.key.clone().unwrap_or_else(|| {
            panic!("case {case:?}: every Output carries an OutputKey, got {output:?}")
        });
        let value = output.value.clone().unwrap_or_else(|| {
            panic!(
                "case {case:?}: the output {key:?} must report a resolved OutputValue, got \
                 {output:?}"
            )
        });
        assert!(
            !value.is_empty(),
            "case {case:?}: the output {key:?} must report a resolved value, got an empty one"
        );
        resolved.insert(key, value);
    }
    resolved
}

/// The one record the owning service reports for `member_name` = `identifier` under `action`,
/// or `None` where it holds none.
async fn reported(
    router: &MultiServiceRouter,
    action: &str,
    member_name: &str,
    identifier: &str,
) -> Option<String> {
    let (code, body) = rds(router, action, &[(member_name, identifier)]).await;
    (code == 200).then_some(body)
}

/// What one output of the stack reports.
fn output<'a>(case: &str, outputs: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    outputs
        .get(key)
        .unwrap_or_else(|| panic!("case {case:?}: expected the output {key:?}, got {outputs:?}"))
}

/// RULE: an endpoint a stack publishes is an address a client can DIAL — one the service that
/// owns the resource answers its data plane at, or a name that resolves to it, which for this
/// emulator is a name under the zone RFC 6761 reserves for the loopback interface the core binds
/// its listeners on — and never a name in a zone AWS itself serves, which resolves nowhere near
/// this process.
fn assert_dialable_host(case: &str, which: &str, host: &str) {
    for aws_zone in service_common::data_plane_addressing::AWS_ENDPOINT_DNS_SUFFIXES {
        assert!(
            !host.ends_with(aws_zone),
            "case {case:?}: the {which} the stack published must be an address this emulator \
             answers on, not a name in {aws_zone}, got {host:?}"
        );
    }
    let bare = host.trim_matches(['[', ']']);
    assert!(
        service_common::data_plane_addressing::names_the_loopback_interface(bare),
        "case {case:?}: the {which} the stack published must name the interface the core bound \
         this resource's listener on, got {host:?}"
    );
}

#[tokio::test]
async fn a_declared_documentdb_estate_is_created_in_its_owning_service_and_published_whole() {
    for row in ROWS {
        let router = router();
        let (code, created) = create_stack(&router, row.stack, row.template, &[]).await;
        assert_eq!(
            code, 200,
            "case {:?}: CreateStack must answer 200, got {code} {created}",
            row.case
        );
        let described = settled_stack(&router, row.case, row.stack).await;
        if xml_text(&described, "StackStatus").as_deref() != Some(status::CREATE_COMPLETE) {
            let reason = resource_event_reason(
                &router,
                row.stack,
                row.cluster_logical_id,
                resource_status::CREATE_FAILED,
            )
            .await;
            panic!(
                "case {:?}: expected the stack to reach {}, got {described} with the cluster's \
                 own reason {reason:?}",
                row.case,
                status::CREATE_COMPLETE
            );
        }
        let outputs = resolved_outputs(row.case, &described);

        // The cluster really exists in the service that owns it, under the identifier the
        // stack published, running the engine the TYPE fixes.
        let cluster_id = output(row.case, &outputs, "ClusterRef");
        let cluster = reported(&router, "DescribeDBClusters", "DBClusterIdentifier", cluster_id)
            .await
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: expected the owning service to report the cluster \
                     {cluster_id:?}",
                    row.case
                )
            });
        assert_eq!(
            xml_text(&cluster, "Engine").as_deref(),
            Some(DOCDB_ENGINE),
            "case {:?}: expected the cluster the stack created to run {DOCDB_ENGINE}, got \
             {cluster}",
            row.case
        );
        assert_eq!(
            xml_text(&cluster, "Status").as_deref(),
            Some("available"),
            "case {:?}: a stack that completed has its cluster up, got {cluster}",
            row.case
        );

        // ...and what the stack publishes for it is what that service reports: the resource
        // id it minted, the two endpoints it answers on and the port its engine listens on.
        for (key, reported_member) in [
            ("ClusterResourceId", "DbClusterResourceId"),
            ("ClusterEndpoint", "Endpoint"),
            ("ClusterReadEndpoint", "ReaderEndpoint"),
            ("ClusterPort", "Port"),
        ] {
            assert_eq!(
                Some(output(row.case, &outputs, key)),
                xml_text(&cluster, reported_member).as_deref(),
                "case {:?}: expected the output {key:?} to carry the {reported_member} the \
                 owning service reports, got {outputs:?} against {cluster}",
                row.case
            );
        }
        assert_eq!(
            output(row.case, &outputs, "ClusterPort"),
            row.expected_port,
            "case {:?}: expected the cluster to publish port {}, got {outputs:?}",
            row.case,
            row.expected_port
        );
        for key in ["ClusterEndpoint", "ClusterReadEndpoint"] {
            assert_dialable_host(row.case, key, output(row.case, &outputs, key));
        }

        // The member instance is in that cluster, and publishes the endpoint and the port
        // that service reports for it.
        let instance_id = output(row.case, &outputs, "InstanceRef");
        let instance = reported(
            &router,
            "DescribeDBInstances",
            "DBInstanceIdentifier",
            instance_id,
        )
        .await
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: expected the owning service to report the instance {instance_id:?}",
                row.case
            )
        });
        assert_eq!(
            (
                xml_text(&instance, "DBClusterIdentifier").as_deref(),
                xml_text(&instance, "DBInstanceStatus").as_deref(),
            ),
            (Some(cluster_id), Some("available")),
            "case {:?}: expected the instance to be an available member of {cluster_id:?}, got \
             {instance}",
            row.case
        );
        for (key, reported_member) in [("InstanceEndpoint", "Address"), ("InstancePort", "Port")] {
            assert_eq!(
                Some(output(row.case, &outputs, key)),
                xml_text(&instance, reported_member).as_deref(),
                "case {:?}: expected the output {key:?} to carry the instance endpoint's \
                 {reported_member} the owning service reports, got {outputs:?} against \
                 {instance}",
                row.case
            );
        }
        assert_dialable_host(
            row.case,
            "InstanceEndpoint",
            output(row.case, &outputs, "InstanceEndpoint"),
        );

        // The groups the row declares exist there too, under the names the stack published:
        // the cluster could not have been created in them otherwise.
        if let Some(groups) = row.groups {
            let subnet_group = output(row.case, &outputs, groups.subnet_group_output);
            assert!(
                reported(
                    &router,
                    "DescribeDBSubnetGroups",
                    "DBSubnetGroupName",
                    subnet_group
                )
                .await
                .is_some(),
                "case {:?}: expected the owning service to hold the subnet group \
                 {subnet_group:?}",
                row.case
            );
            let parameter_group = output(row.case, &outputs, groups.parameter_group_output);
            assert!(
                reported(
                    &router,
                    "DescribeDBClusterParameterGroups",
                    "DBClusterParameterGroupName",
                    parameter_group
                )
                .await
                .is_some(),
                "case {:?}: expected the owning service to hold the cluster parameter group \
                 {parameter_group:?}",
                row.case
            );
            assert_eq!(
                xml_text(&cluster, "DBSubnetGroup").as_deref(),
                Some(subnet_group),
                "case {:?}: expected the cluster to sit in the group the stack created, got \
                 {cluster}",
                row.case
            );
        }

        // And the deletion really removes them: nothing of the stack is left in that service.
        // The stack is described by its ID from here on, which is how a completed deletion is
        // still readable.
        let stack_id = xml_text(&created, "StackId")
            .unwrap_or_else(|| panic!("case {:?}: expected a StackId, got {created}", row.case));
        let (code, deleted) =
            call(&router, "DeleteStack", &[member("StackName", row.stack)]).await;
        assert_eq!(
            code, 200,
            "case {:?}: DeleteStack must answer 200, got {code} {deleted}",
            row.case
        );
        let described = settled_stack(&router, row.case, &stack_id).await;
        assert_eq!(
            xml_text(&described, "StackStatus").as_deref(),
            Some(status::DELETE_COMPLETE),
            "case {:?}: expected the deletion to complete, got {described}",
            row.case
        );
        for (action, member_name, identifier) in [
            ("DescribeDBClusters", "DBClusterIdentifier", cluster_id),
            ("DescribeDBInstances", "DBInstanceIdentifier", instance_id),
        ] {
            assert!(
                reported(&router, action, member_name, identifier)
                    .await
                    .is_none(),
                "case {:?}: expected the owning service to hold no {identifier} once the stack \
                 was deleted",
                row.case
            );
        }
    }
}
