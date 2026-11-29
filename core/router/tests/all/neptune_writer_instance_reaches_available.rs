// SPDX-License-Identifier: CC0-1.0

//! The lifecycle a DB instance created into a graph DB cluster walks, on the ASSEMBLED
//! emulator, driven the way a client that places its cluster in its own VPC drives it.
//!
//! RULE: an accepted `CreateDBInstance` is answered in the TRANSIENT `creating` status and
//! then converges to `available` in bounded time on the service's own clock — no further call
//! of the caller's does the promotion, and a REPORT is what materialises it, so a client that
//! only ever reads (`DescribeDBInstances`, `DescribeDBClusters`) sees the status it is owed and
//! sees it stay there. The same holds whatever optional members the creates carried, for every
//! class the engine's catalog offers, whether the member joins a cluster that is still
//! provisioning or one that has already reached `available`, and for every member of the
//! cluster rather than only its first — and once the writer is available the cluster reports it
//! as its writer member beside the connection endpoint a client dials.
//!
//! This is the precondition every data-plane client of a graph cluster waits on: the documented
//! flow is `CreateDBInstance` followed by `DescribeDBInstances` until `DBInstanceStatus` is
//! `available`, after which the cluster's `Endpoint`/`Port` is used. The span is deliberately
//! NON-ZERO — a caller reading straight after the create still observes `creating`, exactly as
//! it would against the real service — so what this suite pins is CONVERGENCE in bounded time,
//! not an instant answer.
//!
//! The suite lives beside the router because the lifecycle spans two services: Amazon EC2 owns
//! the VPC, the private subnets and the security group the cluster is placed in, and Amazon RDS
//! — the front door an AWS SDK Amazon Neptune client reaches, since all three views of that
//! door sign `rds` — holds the cluster and its members. A crate-local suite can see no EC2
//! answer at all, so the DB subnet group it would place the cluster in covers no zone any
//! subnet lies in.
//!
//! Sources: `smithy_query(query="doc", shape="DBInstance", member="DBInstanceStatus")` on the
//! neptune model ("Specifies the current state of this database"),
//! `smithy_query(query="operation", operation="CreateDBInstance")` for the members a create
//! carries, and `smithy_query(query="doc", shape="CreateDBClusterMessage", member="Port")`
//! ("Default: 8182") for the port a graph cluster and its members publish.

use std::time::Instant;

use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{block_of, blocks_of, element, opt_element};
// The calls, the poll loops and their bounds this crate's RDS lifecycle suites share: the
// deadline and look-again interval every such poll uses, the two awaits for a cluster and a
// DB instance reaching `available`, and the terminal status itself all live there, so this
// suite keeps no second copy of them.
use crate::rds_cluster_lifecycle_calls::{
    await_available_cluster, await_available_instance, build_router, query, served, DEADLINE,
    LOOK, REGION, STATUS_AVAILABLE,
};

/// The engine of the control plane whose data plane is a graph API: `CreateDBCluster$Engine`
/// of the Neptune model accepts `neptune`.
const ENGINE: &str = "neptune";

/// The port that engine's clusters and their members accept connections on when no create
/// names one. Source: `com.amazonaws.neptune#CreateDBClusterMessage$Port` — "Default: 8182".
const ENGINE_PORT: &str = "8182";

/// The TRANSIENT status a create of either resource is answered in; the terminal one the
/// clock owes it is [`STATUS_AVAILABLE`], shared with this crate's other RDS suites.
const CREATING: &str = "creating";

/// One row of the convergence table: what the creates carry and in which order they arrive.
struct WriterCase {
    case: &'static str,
    /// The DB instance class each member is ordered in — one the graph engine's own class
    /// list publishes (the "DB instance classes" section of the Amazon Neptune User Guide,
    /// reported by `DescribeOrderableDBInstanceOptions` for this engine).
    class: &'static str,
    /// Whether the cluster's create asks for encrypted storage.
    encrypted: bool,
    /// Whether it asks for IAM database authentication.
    iam_auth: bool,
    /// What the member's create says about public access, or `None` when it says nothing.
    publicly_accessible: Option<bool>,
    /// Whether the cluster is polled to `available` BEFORE the first member's create arrives,
    /// rather than the member being created back to back with it.
    members_join_a_settled_cluster: bool,
    /// How many members join: the writer, plus one reader per further entry.
    members: usize,
}

/// The rows span what the rule generalises over: the class the member is ordered in (the
/// burstable class a graph client asks for and a memory-optimised one), the optional
/// cluster-level settings (storage encryption, IAM database authentication) and member-level
/// one (public access) the creates carry, the ORDER the two creates arrive in (back to back,
/// or the member once its cluster has settled), and the COUNT of members that join.
const WRITER_CASES: &[WriterCase] = &[
    WriterCase {
        case: "a writer created back to back with an encrypted, IAM-authenticated cluster",
        class: "db.t4g.medium",
        encrypted: true,
        iam_auth: true,
        publicly_accessible: Some(false),
        members_join_a_settled_cluster: false,
        members: 1,
    },
    WriterCase {
        case: "a writer of another ordered class, joining a cluster that is already available",
        class: "db.r5.large",
        encrypted: false,
        iam_auth: false,
        publicly_accessible: None,
        members_join_a_settled_cluster: true,
        members: 1,
    },
    WriterCase {
        case: "a writer and a reader joining the same cluster back to back",
        class: "db.t3.medium",
        encrypted: true,
        iam_auth: false,
        publicly_accessible: Some(false),
        members_join_a_settled_cluster: false,
        members: 2,
    },
    WriterCase {
        case: "a writer of a cluster created with neither setting, on a Graviton class",
        class: "db.r6g.large",
        encrypted: false,
        iam_auth: true,
        publicly_accessible: Some(false),
        members_join_a_settled_cluster: true,
        members: 2,
    },
];

/// One Amazon EC2 call that must be served, answered with its XML body.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    members: &[(&str, &str)],
) -> String {
    let (status, body) = query(router, "ec2", "2016-11-15", action, members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: EC2 {action} must be served, got {status} with {body}"
    );
    body
}

/// Where a graph cluster is placed: the DB subnet group over the private subnets Amazon EC2
/// allocated, and the security group admitting the engine's port from the VPC's own range.
struct Placement {
    subnet_group: String,
    security_group: String,
}

/// Allocate that placement for one row: a VPC, one private subnet per Availability Zone, a
/// security group admitting the engine port, and a DB subnet group over the subnets.
async fn allocate_placement(router: &MultiServiceRouter, case: &str, index: usize) -> Placement {
    let cidr = format!("10.{}.0.0/16", 80 + index);
    let vpc_id = element(
        &ec2(router, case, "CreateVpc", &[("CidrBlock", cidr.as_str())]).await,
        "vpcId",
    );
    let mut subnets: Vec<String> = Vec::new();
    for (position, zone) in [format!("{REGION}a"), format!("{REGION}b")].iter().enumerate() {
        let subnet_cidr = format!("10.{}.{position}.0/24", 80 + index);
        subnets.push(element(
            &ec2(
                router,
                case,
                "CreateSubnet",
                &[
                    ("VpcId", vpc_id.as_str()),
                    ("CidrBlock", subnet_cidr.as_str()),
                    ("AvailabilityZone", zone.as_str()),
                ],
            )
            .await,
            "subnetId",
        ));
    }
    let security_group = element(
        &ec2(
            router,
            case,
            "CreateSecurityGroup",
            &[
                ("GroupName", &format!("emu-graph-writer-{index}")),
                ("GroupDescription", "the group the graph cluster belongs to"),
                ("VpcId", vpc_id.as_str()),
            ],
        )
        .await,
        "groupId",
    );
    ec2(
        router,
        case,
        "AuthorizeSecurityGroupIngress",
        &[
            ("GroupId", security_group.as_str()),
            ("IpPermissions.1.IpProtocol", "tcp"),
            ("IpPermissions.1.FromPort", ENGINE_PORT),
            ("IpPermissions.1.ToPort", ENGINE_PORT),
            ("IpPermissions.1.IpRanges.1.CidrIp", cidr.as_str()),
        ],
    )
    .await;
    let subnet_group = format!("emu-graph-writer-{index}-subnets");
    served(
        router,
        case,
        "CreateDBSubnetGroup",
        &[
            ("DBSubnetGroupName", subnet_group.as_str()),
            ("DBSubnetGroupDescription", "the cluster's private subnets"),
            ("SubnetIds.SubnetIdentifier.1", subnets[0].as_str()),
            ("SubnetIds.SubnetIdentifier.2", subnets[1].as_str()),
        ],
    )
    .await;
    Placement {
        subnet_group,
        security_group,
    }
}

/// `CreateDBCluster` for one row, answered with its XML body.
async fn create_cluster(
    router: &MultiServiceRouter,
    row: &WriterCase,
    identifier: &str,
    placement: &Placement,
) -> String {
    let mut members: Vec<(&str, &str)> = vec![
        ("DBClusterIdentifier", identifier),
        ("Engine", ENGINE),
        ("DeletionProtection", "false"),
        ("DBSubnetGroupName", placement.subnet_group.as_str()),
        (
            "VpcSecurityGroupIds.VpcSecurityGroupId.1",
            placement.security_group.as_str(),
        ),
    ];
    if row.encrypted {
        members.push(("StorageEncrypted", "true"));
    }
    if row.iam_auth {
        members.push(("EnableIAMDatabaseAuthentication", "true"));
    }
    served(router, row.case, "CreateDBCluster", &members).await
}

/// `CreateDBInstance` joining `cluster`, answered with its XML body.
async fn create_member(
    router: &MultiServiceRouter,
    row: &WriterCase,
    identifier: &str,
    cluster: &str,
) -> String {
    let mut members: Vec<(&str, &str)> = vec![
        ("DBInstanceIdentifier", identifier),
        ("DBClusterIdentifier", cluster),
        ("DBInstanceClass", row.class),
        ("Engine", ENGINE),
    ];
    let flag;
    if let Some(publicly_accessible) = row.publicly_accessible {
        flag = publicly_accessible.to_string();
        members.push(("PubliclyAccessible", flag.as_str()));
    }
    served(router, row.case, "CreateDBInstance", &members).await
}

/// The one `<DBInstance>` an identifier-scoped `DescribeDBInstances` answer carries.
fn the_instance(case: &str, body: &str) -> String {
    let found = blocks_of(body, "DBInstance");
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one <DBInstance> in the report, got {} in {body}",
        found.len()
    );
    found[0].to_string()
}

/// The `DBInstanceStatus` an identifier-scoped `DescribeDBInstances` reports right now.
async fn reported_status(router: &MultiServiceRouter, case: &str, identifier: &str) -> String {
    let body = served(
        router,
        case,
        "DescribeDBInstances",
        &[("DBInstanceIdentifier", identifier)],
    )
    .await;
    element(&the_instance(case, &body), "DBInstanceStatus")
}

/// The one `<DBInstance>` the shared `available` poll's answer carries, once that poll — a
/// REPORT, the only call it makes — has seen the status the clock owed the instance.
///
/// The wait itself is [`await_available_instance`], shared with this crate's other RDS
/// lifecycle suites: it looks again until the CONDITION holds or the generous [`DEADLINE`]
/// passes, and asserts nothing about how long it took.
async fn the_available_instance(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> String {
    let body = await_available_instance(router, case, identifier).await;
    the_instance(case, &body)
}

#[tokio::test]
async fn a_cluster_member_converges_to_available_with_nothing_but_reports() {
    let router = build_router();

    for (index, row) in WRITER_CASES.iter().enumerate() {
        let cluster = format!("emu-graph-writer-{index}");
        let placement = allocate_placement(&router, row.case, index).await;
        let created_cluster = create_cluster(&router, row, &cluster, &placement).await;
        let cluster_status = element(&created_cluster, "Status");
        assert_eq!(
            cluster_status, CREATING,
            "case {:?}: expected the cluster's create to be answered in {CREATING:?}, got \
             {cluster_status:?} in {created_cluster}",
            row.case
        );
        if row.members_join_a_settled_cluster {
            await_available_cluster(&router, row.case, &cluster).await;
        }

        // Every member of the cluster, the writer first: each create is answered in the
        // transient status, and each one converges with nothing but reports called after it.
        let mut identifiers: Vec<String> = Vec::new();
        for position in 0..row.members {
            let identifier = format!("{cluster}-{position}");
            let created = create_member(&router, row, &identifier, &cluster).await;
            let answered = element(&created, "DBInstanceStatus");
            assert_eq!(
                answered, CREATING,
                "case {:?}: expected the create of {identifier:?} to be answered in \
                 {CREATING:?} — the span a provisioning instance is owed is not zero — got \
                 {answered:?} in {created}",
                row.case
            );
            identifiers.push(identifier);
        }

        for identifier in &identifiers {
            let instance = the_available_instance(&router, row.case, identifier).await;
            // The address a client dials once the instance is up: the port its CLUSTER
            // manages, which for this engine is the published default.
            let endpoint = block_of(&instance, "Endpoint").unwrap_or_else(|| {
                panic!(
                    "case {:?}: an available DB instance must publish an <Endpoint>, got \
                     {instance}",
                    row.case
                )
            });
            let port = element(endpoint, "Port");
            assert_eq!(
                port, ENGINE_PORT,
                "case {:?}: expected {identifier:?} to publish the engine's port \
                 {ENGINE_PORT:?}, got {port:?} in {endpoint}",
                row.case
            );
            // A report does not move a settled status: the next read answers the same thing.
            let again = reported_status(&router, row.case, identifier).await;
            assert_eq!(
                again, STATUS_AVAILABLE,
                "case {:?}: {identifier:?} must stay {STATUS_AVAILABLE:?} once it is there, the \
                 next report answered {again:?}",
                row.case
            );
        }

        // The cluster has reached its own terminal status too, and reports the first member as
        // its WRITER beside the endpoint a client dials.
        let described = await_available_cluster(&router, row.case, &cluster).await;
        let cluster_port = element(&described, "Port");
        assert_eq!(
            cluster_port, ENGINE_PORT,
            "case {:?}: expected the cluster to publish the engine's port {ENGINE_PORT:?}, got \
             {cluster_port:?} in {described}",
            row.case
        );
        assert!(
            !element(&described, "Endpoint").is_empty(),
            "case {:?}: an available cluster must publish a connection <Endpoint>, got \
             {described}",
            row.case
        );
        let reported_members = blocks_of(&described, "DBClusterMember");
        assert_eq!(
            reported_members.len(),
            row.members,
            "case {:?}: expected one <DBClusterMember> per member that joined, got {} in \
             {described}",
            row.case,
            reported_members.len()
        );
        for (position, member) in reported_members.iter().enumerate() {
            let is_writer = element(member, "IsClusterWriter");
            let expected = if position == 0 { "true" } else { "false" };
            assert_eq!(
                is_writer, expected,
                "case {:?}: expected member {position} to report IsClusterWriter {expected:?} — \
                 the first member of a cluster is its writer — got {is_writer:?} in {member}",
                row.case
            );
        }
    }
}

#[tokio::test]
async fn the_convergence_does_not_depend_on_reading_the_instance_by_name() {
    // The promotion is owed by the clock, not by the shape of the call that happens to read
    // it: a client that only ever lists the Region's DB instances — never naming this one —
    // sees the same convergence as one that polls the instance by identifier.
    let case = "an unscoped report is what reads the writer";
    let router = build_router();
    let cluster = "emu-graph-writer-unscoped";
    let identifier = "emu-graph-writer-unscoped-0";
    let placement = allocate_placement(&router, case, WRITER_CASES.len()).await;
    let row = &WRITER_CASES[0];
    create_cluster(&router, row, cluster, &placement).await;
    create_member(&router, row, identifier, cluster).await;

    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = served(&router, case, "DescribeDBInstances", &[]).await;
        let found = blocks_of(&body, "DBInstance")
            .into_iter()
            .find(|block| opt_element(block, "DBInstanceIdentifier").as_deref() == Some(identifier))
            .map(str::to_string);
        let instance = found.unwrap_or_else(|| {
            panic!("case {case:?}: the Region's report must carry {identifier:?}, got {body}")
        });
        let status = element(&instance, "DBInstanceStatus");
        if status == STATUS_AVAILABLE {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {identifier:?} must converge to {STATUS_AVAILABLE:?} under an \
             unscoped report as well, last reported {status:?}"
        );
        tokio::time::sleep(LOOK).await;
    }
}
