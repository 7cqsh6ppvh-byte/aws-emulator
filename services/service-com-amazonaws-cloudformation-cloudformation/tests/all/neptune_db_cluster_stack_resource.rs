// SPDX-License-Identifier: CC0-1.0

//! The Amazon Neptune DB CLUSTER a stack declares — `AWS::Neptune::DBCluster` — end to end
//! over the awsQuery wire.
//!
//! RULE: a resource type Amazon Web Services publishes is one a template may declare, and a
//! declaration of it is DEPLOYED by calling the API that owns the type — so the handle the
//! stack publishes (`Ref`) resolves in that API, the configuration the template declared is
//! the configuration that API reports, the values the stack publishes for the resource are the
//! ones that API answered, deleting the stack takes the resource away again, and a declaration
//! that API REFUSES fails the resource with its own refusal and rolls the stack back. Amazon
//! Neptune's control plane is served on the one relational front door (its model carries
//! `sigv4Name: rds` and `endpointPrefix: rds`, and its cluster actions are spelled identically
//! to Amazon RDS's), so that door is where a client reads the cluster back — which is exactly
//! where the stack has to create it.
//!
//! The rows differ along what the rule generalises over: the engine version the template
//! declares (the version the owning API publishes as this engine's DEFAULT, another version it
//! publishes, and none at all), whether the template NAMES the cluster or leaves
//! CloudFormation to generate the identifier, the template spelling (YAML and JSON), whether
//! the declaration states the cluster's port, how many `Tags` it carries, and whether it asks
//! for a serverless capacity range.
//!
//! The refusal rows differ along the engine version a declaration names that this control
//! plane publishes no row for: one that names no release of any engine, and one that names a
//! release of a DIFFERENT engine the same front door serves.
//!
//! `crate::state::provisioner::neptune_relational` is the layer under test, reached through the
//! deployment that drives it; `crate::state::resource_types` is the other half, since a type
//! the registry does not know is refused before any of this runs.

use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    assert_sdk_diagnostic_with_attempts, failed_resource_reason, quoted_and_class,
    settled_stack_status, stack_event_reasons,
};
use crate::stack_lifecycle::{
    call, create_stack, describe_stack, member, output_value, rds, router, xml_text, xml_texts,
    REGION,
};

/// The engine whose clusters this type declares, and the name the exception a refused
/// `AWS::Neptune::*` call raises states the service under: this control plane's own `sdkId`,
/// which is the name of the SDK client its handlers hold — not the `Rds` the signing name
/// resolves to.
const NEPTUNE_ENGINE: &str = "neptune";
const NEPTUNE_SDK_SERVICE: &str = "Neptune";

/// The status the owning API answers a request it refuses with, and the `HandlerErrorCode`
/// class such a refusal of the REQUEST falls in.
const REFUSED_STATUS: u16 = 400;
const INVALID_REQUEST: &str = "InvalidRequest";

/// The status a provisioned, usable DB cluster serves in, which is the status the stack holds
/// its own completion open until the owning API reports.
const CLUSTER_AVAILABLE: &str = "available";

/// The key a stack of this suite carries its own tag under, which CloudFormation propagates to
/// every resource it creates, beside the two `aws:cloudformation:*` records every resource of a
/// stack carries.
const STACK_TAG_KEY: &str = "sim2real";
const STACK_NAME_TAG: &str = "aws:cloudformation:stack-name";
const LOGICAL_ID_TAG: &str = "aws:cloudformation:logical-id";

/// How long a case waits for the owning API to stop holding the cluster the stack's deletion
/// removed, and how often it looks again.
///
/// Generous on purpose: the removal is due at an INSTANT the stack's own clock records and what
/// is waited FOR is the API no longer holding the cluster, so the wait ends as soon as that
/// holds rather than after a span of wall clock.
const GONE_DEADLINE: ::std::time::Duration = ::std::time::Duration::from_secs(120);
const GONE_POLL_INTERVAL: ::std::time::Duration = ::std::time::Duration::from_millis(50);

/// Read the cluster through the owning API until it answers that it no longer holds it, and
/// answer that last read — the 200 it kept answering where the deadline passed first, which is
/// what the caller's assertion then names.
async fn until_gone(router: &MultiServiceRouter, identifier: &str) -> (u16, String) {
    let deadline = ::tokio::time::Instant::now() + GONE_DEADLINE;
    loop {
        let answered = describe_cluster(router, identifier).await;
        if answered.0 != 200 || ::tokio::time::Instant::now() >= deadline {
            return answered;
        }
        ::tokio::time::sleep(GONE_POLL_INTERVAL).await;
    }
}

/// The owning API's own read of one DB cluster, by the identifier it was created under.
async fn describe_cluster(router: &MultiServiceRouter, identifier: &str) -> (u16, String) {
    rds(
        router,
        "DescribeDBClusters",
        &[("DBClusterIdentifier", identifier)],
    )
    .await
}

/// The `PhysicalResourceId` the stack reports for one of its resources.
async fn physical_id(router: &MultiServiceRouter, stack: &str, logical_id: &str) -> String {
    let (status_code, body) = call(
        router,
        "DescribeStackResources",
        &[
            member("StackName", stack),
            member("LogicalResourceId", logical_id),
        ],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "DescribeStackResources({stack}, {logical_id}) must answer 200, got {status_code} \
         {body}"
    );
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// Submit `template` as `stack_name` carrying the stack's own tag, and hold the submission to
/// the registry half of the rule: a type Amazon Web Services publishes is ADMITTED, so this
/// never sees the template-format refusal.
async fn submitted(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status_code, body) = create_stack(
        router,
        stack_name,
        template,
        &[
            member("Tags.member.1.Key", STACK_TAG_KEY),
            member("Tags.member.1.Value", stack_name),
        ],
    )
    .await;
    assert!(
        !body.contains("Unrecognized resource types"),
        "case {case:?}: a type Amazon Web Services publishes must be recognised, got {body}"
    );
    assert_eq!(
        status_code, 200,
        "case {case:?}: CreateStack must answer 200, got {status_code} {body}"
    );
    body
}

/// Deploy `template` as `stack_name` and answer the `DescribeStacks` body of the completed
/// stack, quoting the stack's own failure reasons when the create did not complete.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    submitted(router, case, stack_name, template).await;
    let reached = settled_stack_status(case, router, REGION, stack_name).await;
    assert_eq!(
        reached,
        status::CREATE_COMPLETE,
        "case {case:?}: the stack must reach CREATE_COMPLETE, got {reached} with failure \
         reasons {:?}",
        stack_event_reasons(router, REGION, stack_name).await
    );
    let (status_code, described) = describe_stack(router, stack_name).await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: DescribeStacks must answer 200, got {status_code} {described}"
    );
    described
}

/// The engine versions this control plane PUBLISHES for Amazon Neptune: the one it reports as
/// the engine's own default, and the earliest other available version it publishes.
///
/// Read from the owning API rather than written here, exactly as a client gating a deployment
/// on the engine default reads it — `DescribeDBEngineVersions(Engine=neptune, DefaultOnly)` for
/// the default, and the whole published list for the other one — so a row declares a version
/// that service really offers rather than one recorded in this file.
async fn published_versions(router: &MultiServiceRouter) -> (String, String) {
    let (status_code, body) = rds(
        router,
        "DescribeDBEngineVersions",
        &[("Engine", NEPTUNE_ENGINE), ("DefaultOnly", "true")],
    )
    .await;
    assert_eq!(
        status_code, 200,
        "DescribeDBEngineVersions({NEPTUNE_ENGINE}, DefaultOnly) must answer 200, got \
         {status_code} {body}"
    );
    let default = xml_text(&body, "EngineVersion").unwrap_or_else(|| {
        panic!("the owning API must publish a default version for {NEPTUNE_ENGINE}, got {body}")
    });
    let (status_code, body) =
        rds(router, "DescribeDBEngineVersions", &[("Engine", NEPTUNE_ENGINE)]).await;
    assert_eq!(
        status_code, 200,
        "DescribeDBEngineVersions({NEPTUNE_ENGINE}) must answer 200, got {status_code} {body}"
    );
    let other = xml_texts(&body, "EngineVersion")
        .into_iter()
        .find(|version| *version != default)
        .unwrap_or_else(|| {
            panic!("the owning API must publish more than one {NEPTUNE_ENGINE} version, got {body}")
        });
    (default, other)
}

/// One row of the cluster table: the stack a template declares, and the cluster the owning API
/// must hold once it is deployed.
struct ClusterCase {
    case: &'static str,
    stack_name: &'static str,
    /// The identifier the template DECLARES, or `None` where CloudFormation generates it.
    declared_identifier: Option<&'static str>,
    /// The `EngineVersion` the template declares, or `None` where it declares none — in which
    /// case the cluster runs the version the owning API publishes as the engine's default.
    declared_version: Option<String>,
    /// The engine version the owning API must report the cluster at.
    expected_version: String,
    /// The resource's own tags the declaration carries, which the cluster must end up holding
    /// beside the stack's propagated one.
    resource_tags: &'static [(&'static str, &'static str)],
    template: String,
}

/// The rows: the engine default, another published version and no declared version at all;
/// a declared and a generated identifier; YAML and JSON; a declared port and the engine's
/// default; two resource tags, one and none; and one row asking for a serverless range.
fn cluster_cases(default_version: &str, other_version: &str) -> Vec<ClusterCase> {
    vec![
        ClusterCase {
            case: "the engine DEFAULT version, a declared identifier, two tags, a declared \
                   port, in YAML",
            stack_name: "neptune-cluster-default-version",
            declared_identifier: Some("cfn-probe-neptune-default"),
            declared_version: Some(default_version.to_string()),
            expected_version: default_version.to_string(),
            resource_tags: &[("tier", "graph"), ("owner", "sim2real")],
            template: format!(
                concat!(
                    "Resources:\n",
                    "  Vpc:\n",
                    "    Type: AWS::EC2::VPC\n",
                    "    Properties:\n",
                    "      CidrBlock: 10.62.0.0/16\n",
                    "  SubnetA:\n",
                    "    Type: AWS::EC2::Subnet\n",
                    "    Properties:\n",
                    "      VpcId: !Ref Vpc\n",
                    "      CidrBlock: 10.62.1.0/24\n",
                    "      AvailabilityZone: us-east-1a\n",
                    "  SubnetB:\n",
                    "    Type: AWS::EC2::Subnet\n",
                    "    Properties:\n",
                    "      VpcId: !Ref Vpc\n",
                    "      CidrBlock: 10.62.2.0/24\n",
                    "      AvailabilityZone: us-east-1b\n",
                    "  SubnetGroup:\n",
                    "    Type: AWS::Neptune::DBSubnetGroup\n",
                    "    Properties:\n",
                    "      DBSubnetGroupName: cfn-probe-neptune-default-subnets\n",
                    "      DBSubnetGroupDescription: the probe stack's graph subnets\n",
                    "      SubnetIds:\n",
                    "        - !Ref SubnetA\n",
                    "        - !Ref SubnetB\n",
                    "  Cluster:\n",
                    "    Type: AWS::Neptune::DBCluster\n",
                    "    Properties:\n",
                    "      DBClusterIdentifier: cfn-probe-neptune-default\n",
                    "      DBSubnetGroupName: !Ref SubnetGroup\n",
                    "      DeletionProtection: false\n",
                    "      DBPort: 8183\n",
                    "      EngineVersion: '{version}'\n",
                    "      Tags:\n",
                    "        - Key: tier\n",
                    "          Value: graph\n",
                    "        - Key: owner\n",
                    "          Value: sim2real\n",
                    "Outputs:\n",
                    "  ClusterRef:\n",
                    "    Value: !Ref Cluster\n",
                    "  ClusterEndpoint:\n",
                    "    Value: !GetAtt Cluster.Endpoint\n",
                    "  ClusterReadEndpoint:\n",
                    "    Value: !GetAtt Cluster.ReadEndpoint\n",
                    "  ClusterPort:\n",
                    "    Value: !GetAtt Cluster.Port\n",
                    "  ClusterResourceId:\n",
                    "    Value: !GetAtt Cluster.ClusterResourceId\n",
                ),
                version = default_version,
            ),
        },
        ClusterCase {
            case: "ANOTHER published version, a GENERATED identifier, one tag, a serverless \
                   range, in JSON",
            stack_name: "neptune-cluster-other-version",
            declared_identifier: None,
            declared_version: Some(other_version.to_string()),
            expected_version: other_version.to_string(),
            resource_tags: &[("tier", "graph")],
            template: format!(
                r#"{{"Resources":{{
                     "Vpc":{{"Type":"AWS::EC2::VPC","Properties":{{"CidrBlock":"10.63.0.0/16"}}}},
                     "SubnetA":{{"Type":"AWS::EC2::Subnet","Properties":{{
                       "VpcId":{{"Ref":"Vpc"}},"CidrBlock":"10.63.1.0/24",
                       "AvailabilityZone":"us-east-1a"}}}},
                     "SubnetB":{{"Type":"AWS::EC2::Subnet","Properties":{{
                       "VpcId":{{"Ref":"Vpc"}},"CidrBlock":"10.63.2.0/24",
                       "AvailabilityZone":"us-east-1b"}}}},
                     "SubnetGroup":{{"Type":"AWS::Neptune::DBSubnetGroup","Properties":{{
                       "DBSubnetGroupName":"cfn-probe-neptune-other-subnets",
                       "DBSubnetGroupDescription":"the probe stack's graph subnets",
                       "SubnetIds":[{{"Ref":"SubnetA"}},{{"Ref":"SubnetB"}}]}}}},
                     "Cluster":{{"Type":"AWS::Neptune::DBCluster","Properties":{{
                       "DBSubnetGroupName":{{"Ref":"SubnetGroup"}},
                       "DeletionProtection":false,
                       "EngineVersion":"{version}",
                       "ServerlessScalingConfiguration":{{"MinCapacity":2.5,"MaxCapacity":8}},
                       "Tags":[{{"Key":"tier","Value":"graph"}}]}}}}}},
                   "Outputs":{{
                     "ClusterRef":{{"Value":{{"Ref":"Cluster"}}}},
                     "ClusterEndpoint":{{"Value":{{"Fn::GetAtt":["Cluster","Endpoint"]}}}},
                     "ClusterReadEndpoint":{{
                       "Value":{{"Fn::GetAtt":["Cluster","ReadEndpoint"]}}}},
                     "ClusterPort":{{"Value":{{"Fn::GetAtt":["Cluster","Port"]}}}},
                     "ClusterResourceId":{{
                       "Value":{{"Fn::GetAtt":["Cluster","ClusterResourceId"]}}}}}}}}"#,
                version = other_version,
            ),
        },
        ClusterCase {
            case: "NO declared engine version, a declared identifier, no tags, the engine's \
                   default port, in YAML",
            stack_name: "neptune-cluster-no-version",
            declared_identifier: Some("cfn-probe-neptune-plain"),
            declared_version: None,
            expected_version: default_version.to_string(),
            resource_tags: &[],
            template: concat!(
                "Resources:\n",
                "  Vpc:\n",
                "    Type: AWS::EC2::VPC\n",
                "    Properties:\n",
                "      CidrBlock: 10.64.0.0/16\n",
                "  SubnetA:\n",
                "    Type: AWS::EC2::Subnet\n",
                "    Properties:\n",
                "      VpcId: !Ref Vpc\n",
                "      CidrBlock: 10.64.1.0/24\n",
                "      AvailabilityZone: us-east-1a\n",
                "  SubnetB:\n",
                "    Type: AWS::EC2::Subnet\n",
                "    Properties:\n",
                "      VpcId: !Ref Vpc\n",
                "      CidrBlock: 10.64.2.0/24\n",
                "      AvailabilityZone: us-east-1c\n",
                "  SubnetGroup:\n",
                "    Type: AWS::Neptune::DBSubnetGroup\n",
                "    Properties:\n",
                "      DBSubnetGroupName: cfn-probe-neptune-plain-subnets\n",
                "      DBSubnetGroupDescription: the probe stack's graph subnets\n",
                "      SubnetIds:\n",
                "        - !Ref SubnetA\n",
                "        - !Ref SubnetB\n",
                "  Cluster:\n",
                "    Type: AWS::Neptune::DBCluster\n",
                "    Properties:\n",
                "      DBClusterIdentifier: cfn-probe-neptune-plain\n",
                "      DBSubnetGroupName: !Ref SubnetGroup\n",
                "      DeletionProtection: false\n",
                "Outputs:\n",
                "  ClusterRef:\n",
                "    Value: !Ref Cluster\n",
                "  ClusterEndpoint:\n",
                "    Value: !GetAtt Cluster.Endpoint\n",
                "  ClusterReadEndpoint:\n",
                "    Value: !GetAtt Cluster.ReadEndpoint\n",
                "  ClusterPort:\n",
                "    Value: !GetAtt Cluster.Port\n",
                "  ClusterResourceId:\n",
                "    Value: !GetAtt Cluster.ClusterResourceId\n",
            )
            .to_string(),
        },
    ]
}

#[tokio::test]
async fn a_neptune_db_cluster_a_stack_declares_exists_in_the_api_that_owns_it() {
    // The published versions come from the owning API, so the rows declare versions it really
    // offers; read once, over a router of its own, since every row deploys into a fresh one.
    let (default_version, other_version) = published_versions(&router()).await;

    for case in cluster_cases(&default_version, &other_version) {
        let router = router();
        let described = deployed(&router, case.case, case.stack_name, &case.template).await;
        // Addressed by stack id from the delete on, since a completed deletion leaves the live
        // set this service answers a name from.
        let stack_id = xml_text(&described, "StackId").unwrap_or_default();

        // "Ref returns the DBClusterIdentifier", so the output and the physical id are the
        // identifier the cluster is addressed by in the API that owns it.
        let cluster = physical_id(&router, case.stack_name, "Cluster").await;
        assert!(
            !cluster.is_empty(),
            "case {:?}: the stack must publish a physical id for the cluster",
            case.case
        );
        assert_eq!(
            output_value(&described, "ClusterRef").as_deref(),
            Some(cluster.as_str()),
            "case {:?}: the Ref output must be the cluster's identifier, got {described}",
            case.case
        );
        if let Some(declared) = case.declared_identifier {
            assert_eq!(
                cluster, declared,
                "case {:?}: the template named the cluster, so its physical id is the \
                 identifier the owning API stored it under",
                case.case
            );
        }

        // The whole of the rule: the API that owns the type holds exactly one cluster under
        // the identifier the stack published, serving, at the engine version the template
        // declared, in the subnet group it named.
        let (status_code, reported) = describe_cluster(&router, &cluster).await;
        assert_eq!(
            status_code, 200,
            "case {:?}: DescribeDBClusters({cluster}) must answer 200, got {status_code} \
             {reported}",
            case.case
        );
        assert_eq!(
            xml_texts(&reported, "DBClusterIdentifier"),
            vec![cluster.clone()],
            "case {:?}: exactly one cluster must be reported, under the identifier asked \
             about, got {reported}",
            case.case
        );
        assert_eq!(
            xml_text(&reported, "Status").as_deref(),
            Some(CLUSTER_AVAILABLE),
            "case {:?}: a completed stack's cluster must be serving, got {reported}",
            case.case
        );
        assert_eq!(
            xml_text(&reported, "Engine").as_deref(),
            Some(NEPTUNE_ENGINE),
            "case {:?}: the cluster must run this type's own engine, got {reported}",
            case.case
        );
        assert_eq!(
            xml_text(&reported, "EngineVersion").as_deref(),
            Some(case.expected_version.as_str()),
            "case {:?}: the cluster must run the version {:?} (declared {:?}), got {reported}",
            case.case,
            case.expected_version,
            case.declared_version
        );
        let subnet_group = physical_id(&router, case.stack_name, "SubnetGroup").await;
        assert_eq!(
            xml_text(&reported, "DBSubnetGroup").as_deref(),
            Some(subnet_group.as_str()),
            "case {:?}: the cluster must sit in the subnet group the template named, got \
             {reported}",
            case.case
        );

        // What the stack PUBLISHES for the resource is what that API answered for it: the two
        // endpoints a client connects to, the port it dials beside them, and the resource id
        // the service minted.
        for (output, member) in [
            ("ClusterEndpoint", "Endpoint"),
            ("ClusterReadEndpoint", "ReaderEndpoint"),
            ("ClusterPort", "Port"),
            ("ClusterResourceId", "DbClusterResourceId"),
        ] {
            let answered = xml_text(&reported, member).unwrap_or_default();
            assert!(
                !answered.is_empty(),
                "case {:?}: the owning API must report {member} for a serving cluster, got \
                 {reported}",
                case.case
            );
            assert_eq!(
                output_value(&described, output).as_deref(),
                Some(answered.as_str()),
                "case {:?}: the {output} output must be the {member} the owning API answered, \
                 got {described}",
                case.case
            );
        }

        // The cluster's ARN carries the tags the declaration asked for AND the ones
        // CloudFormation gives every resource it creates.
        let arn = xml_text(&reported, "DBClusterArn").unwrap_or_default();
        assert!(
            !arn.is_empty(),
            "case {:?}: the owning API must report an ARN for the cluster, got {reported}",
            case.case
        );
        let (status_code, tags) =
            rds(&router, "ListTagsForResource", &[("ResourceName", arn.as_str())]).await;
        assert_eq!(
            status_code, 200,
            "case {:?}: ListTagsForResource({arn}) must answer 200, got {status_code} {tags}",
            case.case
        );
        let held: Vec<(String, String)> = xml_texts(&tags, "Key")
            .into_iter()
            .zip(xml_texts(&tags, "Value"))
            .collect();
        let mut wanted: Vec<(&str, &str)> = vec![
            (STACK_TAG_KEY, case.stack_name),
            (STACK_NAME_TAG, case.stack_name),
            (LOGICAL_ID_TAG, "Cluster"),
        ];
        wanted.extend(case.resource_tags.iter().copied());
        for (key, value) in wanted {
            assert!(
                held.iter()
                    .any(|(held_key, held_value)| held_key == key && held_value == value),
                "case {:?}: the cluster must carry the tag ({key}, {value}), got {held:?}",
                case.case
            );
        }

        // ...and deleting the stack takes the cluster away again, under the owning API's own
        // not-found code and the sentence it words for a cluster it was ASKED about.
        let (status_code, deleted) = call(
            &router,
            "DeleteStack",
            &[member("StackName", case.stack_name)],
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {:?}: DeleteStack must answer 200, got {status_code} {deleted}",
            case.case
        );
        let reached = settled_stack_status(case.case, &router, REGION, &stack_id).await;
        assert_eq!(
            reached,
            status::DELETE_COMPLETE,
            "case {:?}: the deletion must complete, got {reached:?} with reasons {:?}",
            case.case,
            stack_event_reasons(&router, REGION, &stack_id).await
        );
        let (status_code, reported) = until_gone(&router, &cluster).await;
        assert_eq!(
            status_code, 404,
            "case {:?}: deleting the stack must delete the cluster it created, got \
             {status_code} {reported}",
            case.case
        );
        assert_eq!(
            xml_text(&reported, "Code").as_deref(),
            Some("DBClusterNotFoundFault"),
            "case {:?}: it must be gone under the API's own not-found code, got {reported}",
            case.case
        );
        assert_eq!(
            xml_text(&reported, "Message").as_deref(),
            Some(format!("DBCluster {cluster} not found.").as_str()),
            "case {:?}: the refusal must name the identifier the request asked about, got \
             {reported}",
            case.case
        );
    }
}

/// One row of the UPDATE table: what the revised template changes about the cluster the stack
/// already created.
struct UpdateCase {
    case: &'static str,
    /// The `BackupRetentionPeriod` and `PreferredBackupWindow` the two templates declare.
    retention_before: &'static str,
    retention_after: &'static str,
    window_before: &'static str,
    window_after: &'static str,
    /// The resource's own tags each template declares.
    tags_before: &'static [(&'static str, &'static str)],
    tags_after: &'static [(&'static str, &'static str)],
}

/// The rows: one changing the cluster's CONFIGURATION with its tag set left alone, and one
/// changing its TAG SET — a key re-valued, a key dropped and a key added — with its
/// configuration left alone.
const UPDATE_CASES: &[UpdateCase] = &[
    UpdateCase {
        case: "a changed backup retention and backup window",
        retention_before: "1",
        retention_after: "7",
        window_before: "03:00-04:00",
        window_after: "05:30-06:00",
        tags_before: &[("tier", "graph")],
        tags_after: &[("tier", "graph")],
    },
    UpdateCase {
        case: "a re-valued tag, a dropped tag and an added tag",
        retention_before: "2",
        retention_after: "2",
        window_before: "03:00-04:00",
        window_after: "03:00-04:00",
        tags_before: &[("tier", "graph"), ("retired", "no")],
        tags_after: &[("tier", "analytics"), ("added", "yes")],
    },
];

/// The template one `UpdateCase` deploys, with the retention, the window and the tag set the
/// side being deployed states.
fn update_template(
    retention: &str,
    window: &str,
    tags: &[(&str, &str)],
) -> String {
    let tags: Vec<String> = tags
        .iter()
        .map(|(key, value)| format!(r#"{{"Key":"{key}","Value":"{value}"}}"#))
        .collect();
    format!(
        r#"{{"Resources":{{
             "Vpc":{{"Type":"AWS::EC2::VPC","Properties":{{"CidrBlock":"10.66.0.0/16"}}}},
             "SubnetA":{{"Type":"AWS::EC2::Subnet","Properties":{{
               "VpcId":{{"Ref":"Vpc"}},"CidrBlock":"10.66.1.0/24",
               "AvailabilityZone":"us-east-1a"}}}},
             "SubnetB":{{"Type":"AWS::EC2::Subnet","Properties":{{
               "VpcId":{{"Ref":"Vpc"}},"CidrBlock":"10.66.2.0/24",
               "AvailabilityZone":"us-east-1b"}}}},
             "SubnetGroup":{{"Type":"AWS::Neptune::DBSubnetGroup","Properties":{{
               "DBSubnetGroupName":"cfn-probe-neptune-updated-subnets",
               "DBSubnetGroupDescription":"the probe stack's graph subnets",
               "SubnetIds":[{{"Ref":"SubnetA"}},{{"Ref":"SubnetB"}}]}}}},
             "Cluster":{{"Type":"AWS::Neptune::DBCluster","Properties":{{
               "DBClusterIdentifier":"{CLUSTER_UNDER_UPDATE}",
               "DBSubnetGroupName":{{"Ref":"SubnetGroup"}},
               "DeletionProtection":false,
               "BackupRetentionPeriod":{retention},
               "PreferredBackupWindow":"{window}",
               "Tags":[{tags}]}}}}}},
           "Outputs":{{"ClusterRef":{{"Value":{{"Ref":"Cluster"}}}}}}}}"#,
        tags = tags.join(","),
    )
}

/// The cluster the update rows declare, by the identifier their `Ref` therefore resolves to.
const CLUSTER_UNDER_UPDATE: &str = "cfn-probe-neptune-updated";

/// The stack the update rows deploy into.
const UPDATE_STACK: &str = "neptune-cluster-updated";

#[tokio::test]
async fn a_changed_declaration_reaches_the_neptune_db_cluster_the_stack_created() {
    for case in UPDATE_CASES {
        let router = router();
        let before = update_template(case.retention_before, case.window_before, case.tags_before);
        deployed(&router, case.case, UPDATE_STACK, &before).await;

        let members = vec![
            member("StackName", UPDATE_STACK),
            member(
                "TemplateBody",
                &update_template(case.retention_after, case.window_after, case.tags_after),
            ),
            member("Tags.member.1.Key", STACK_TAG_KEY),
            member("Tags.member.1.Value", UPDATE_STACK),
        ];
        let (status_code, body) = call(&router, "UpdateStack", &members).await;
        assert_eq!(
            status_code, 200,
            "case {:?}: UpdateStack must be accepted, got {status_code} {body}",
            case.case
        );
        let reached = settled_stack_status(case.case, &router, REGION, UPDATE_STACK).await;
        assert_eq!(
            reached,
            status::UPDATE_COMPLETE,
            "case {:?}: the update must complete, got {reached} with reasons {:?}",
            case.case,
            stack_event_reasons(&router, REGION, UPDATE_STACK).await
        );

        // The update was IN PLACE: the cluster the stack publishes is the one it created.
        let cluster = physical_id(&router, UPDATE_STACK, "Cluster").await;
        assert_eq!(
            cluster, CLUSTER_UNDER_UPDATE,
            "case {:?}: an in-place update keeps the cluster's identifier",
            case.case
        );

        // THE RULE: what the owning API reports for the cluster is what the REVISED template
        // declares — the configuration through the call that changes a cluster that exists,
        // and the tag set through that service's own tagging calls.
        let (status_code, reported) = describe_cluster(&router, &cluster).await;
        assert_eq!(
            status_code, 200,
            "case {:?}: DescribeDBClusters({cluster}) must answer 200, got {status_code} \
             {reported}",
            case.case
        );
        assert_eq!(
            xml_text(&reported, "BackupRetentionPeriod").as_deref(),
            Some(case.retention_after),
            "case {:?}: the revised retention must be the cluster's own, got {reported}",
            case.case
        );
        assert_eq!(
            xml_text(&reported, "PreferredBackupWindow").as_deref(),
            Some(case.window_after),
            "case {:?}: the revised backup window must be the cluster's own, got {reported}",
            case.case
        );
        let arn = xml_text(&reported, "DBClusterArn").unwrap_or_default();
        let (status_code, tags) =
            rds(&router, "ListTagsForResource", &[("ResourceName", arn.as_str())]).await;
        assert_eq!(
            status_code, 200,
            "case {:?}: ListTagsForResource({arn}) must answer 200, got {status_code} {tags}",
            case.case
        );
        let held: Vec<(String, String)> = xml_texts(&tags, "Key")
            .into_iter()
            .zip(xml_texts(&tags, "Value"))
            .collect();
        for (key, value) in case.tags_after {
            assert!(
                held.iter()
                    .any(|(held_key, held_value)| held_key == key && held_value == value),
                "case {:?}: after the update the cluster must carry the tag ({key}, {value}), \
                 got {held:?}",
                case.case
            );
        }
        for (key, _) in case.tags_before {
            if case.tags_after.iter().any(|(after, _)| after == key) {
                continue;
            }
            assert!(
                !held.iter().any(|(held_key, _)| held_key == key),
                "case {:?}: a tag the revised template no longer states must be gone, got \
                 {held:?}",
                case.case
            );
        }
    }
}

/// One refusal row: the engine version a declaration names that the owning API publishes no
/// row for.
struct RefusedVersionCase {
    case: &'static str,
    stack_name: &'static str,
    cluster_id: &'static str,
    version: &'static str,
}

/// The rows: a version string that names no release of any engine, and one that names a
/// release of a DIFFERENT engine this same front door serves — neither is a version Amazon
/// Neptune can provision, which is the class the owning API refuses.
const REFUSED_VERSION_CASES: &[RefusedVersionCase] = &[
    RefusedVersionCase {
        case: "a version no engine publishes",
        stack_name: "neptune-cluster-bad-version",
        cluster_id: "cfn-probe-neptune-bad",
        version: "99.99.99",
    },
    RefusedVersionCase {
        case: "a version another engine of the same front door publishes",
        stack_name: "neptune-cluster-foreign-version",
        cluster_id: "cfn-probe-neptune-foreign",
        version: "5.0.0",
    },
];

#[tokio::test]
async fn an_engine_version_the_owning_api_does_not_publish_rolls_the_stack_back() {
    for case in REFUSED_VERSION_CASES {
        let router = router();
        let template = format!(
            r#"{{"Resources":{{
                 "Vpc":{{"Type":"AWS::EC2::VPC","Properties":{{"CidrBlock":"10.65.0.0/16"}}}},
                 "SubnetA":{{"Type":"AWS::EC2::Subnet","Properties":{{
                   "VpcId":{{"Ref":"Vpc"}},"CidrBlock":"10.65.1.0/24",
                   "AvailabilityZone":"us-east-1a"}}}},
                 "SubnetB":{{"Type":"AWS::EC2::Subnet","Properties":{{
                   "VpcId":{{"Ref":"Vpc"}},"CidrBlock":"10.65.2.0/24",
                   "AvailabilityZone":"us-east-1b"}}}},
                 "SubnetGroup":{{"Type":"AWS::Neptune::DBSubnetGroup","Properties":{{
                   "DBSubnetGroupName":"{stack}-subnets",
                   "DBSubnetGroupDescription":"the probe stack's graph subnets",
                   "SubnetIds":[{{"Ref":"SubnetA"}},{{"Ref":"SubnetB"}}]}}}},
                 "Cluster":{{"Type":"AWS::Neptune::DBCluster","Properties":{{
                   "DBClusterIdentifier":"{cluster}",
                   "DBSubnetGroupName":{{"Ref":"SubnetGroup"}},
                   "DeletionProtection":false,
                   "EngineVersion":"{version}"}}}}}}}}"#,
            stack = case.stack_name,
            cluster = case.cluster_id,
            version = case.version,
        );

        // CloudFormation does NOT refuse the template: the version is the owning API's to
        // judge, so the stack is accepted and then rolled back.
        submitted(&router, case.case, case.stack_name, &template).await;
        let reached = settled_stack_status(case.case, &router, REGION, case.stack_name).await;
        assert_eq!(
            reached,
            status::ROLLBACK_COMPLETE,
            "case {:?}: a version the owning API refuses must roll the stack back, got \
             {reached} with reasons {:?}",
            case.case,
            stack_event_reasons(&router, REGION, case.stack_name).await
        );

        // WHY it failed is the resource's own diagnosis: the exception the provider's SDK
        // raised, quoted in the registry handler's envelope.
        let reason = failed_resource_reason(
            case.case,
            &router,
            REGION,
            case.stack_name,
            "Cluster",
            resource_status::CREATE_FAILED,
        )
        .await;
        let (quoted, class) = quoted_and_class(case.case, &reason);
        let sentence = format!("Cannot find version {} for {NEPTUNE_ENGINE}", case.version);
        assert!(
            quoted.starts_with(&sentence),
            "case {:?}: the quoted message must open with the owning API's own sentence \
             {sentence:?}, got {quoted:?}",
            case.case
        );
        assert_eq!(
            class, INVALID_REQUEST,
            "case {:?}: a refusal of the request falls in the {INVALID_REQUEST} class, got \
             {class:?} in {reason:?}",
            case.case
        );
        assert_sdk_diagnostic_with_attempts(
            case.case,
            &quoted,
            NEPTUNE_SDK_SERVICE,
            REFUSED_STATUS,
        );

        // ...and no cluster survives the rollback.
        let (status_code, reported) = describe_cluster(&router, case.cluster_id).await;
        assert_eq!(
            status_code, 404,
            "case {:?}: the rolled-back stack must leave no cluster behind, got \
             {status_code} {reported}",
            case.case
        );
    }
}
