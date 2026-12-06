// SPDX-License-Identifier: CC0-1.0

//! The NETWORK a Performance Insights source DB instance is placed in, and the optional
//! members its create carries, do not gate the provisioning it is owed.
//!
//! RULE: the `creating` -> terminal transition an accepted `CreateDBInstance` owes is the
//! service's own clock work, and nothing the request names conditions it: the DB subnet group
//! the instance is placed in — whether built from the subnets the account's own network
//! already carries or from subnets the caller created — the VPC security groups it belongs to
//! — whether or not any of them permits a single inbound rule — and the optional members a
//! create may leave out (`DBName`, `DatabaseInsightsMode`, `StorageType`,
//! `PerformanceInsightsRetentionPeriod`) are SETTINGS of the instance, not inputs to the
//! transition. So every accepted create settles out of `creating` within a client-sized wait
//! performed with reporting calls alone, and the settled record then reports the placement it
//! named, the monitoring the create asked for, and the `DbiResourceId` Performance Insights
//! addresses the data source by.
//!
//! The suite lives beside the router because the flow spans three services: Amazon EC2 owns
//! the VPC, the subnets and the security groups (and the inbound rule one row authorises),
//! Amazon RDS owns the subnet group and the instance, and Performance Insights answers for
//! the id Amazon RDS minted. Its siblings span the other two axes of the same rule — the
//! CREATE SHAPE ([`crate::pi_source_db_instance_reaches_available`]) and the REPORT the
//! client polls with ([`crate::pi_source_instance_converges_through_any_report`]) — so what
//! this one varies is the PLACEMENT and the omitted members, and it borrows their
//! Performance Insights call rather than keeping a second copy of it.
//!
//! The span a provisioning instance is owed is deliberately NON-ZERO — a caller reading
//! straight after the create still observes `creating`, exactly as it would against the real
//! service — so what is pinned here is CONVERGENCE in bounded time, never an instant answer:
//! every wait is a poll loop over a reporting call under a generous deadline, and nothing
//! asserts on how long the host took.
//!
//! Sources: `smithy_query(query="doc", shape="DBInstance", member="DBInstanceStatus")` on the
//! rds model ("Specifies the current state of this database"),
//! `smithy_query(query="doc", shape="CreateDBInstanceMessage", member="DBSubnetGroupName")`
//! ("A DB subnet group to associate with this DB instance"),
//! `smithy_query(query="doc", shape="CreateDBInstanceMessage", member="DBName")` ("RDS for
//! MySQL … If this parameter isn't specified, no database is created in the DB instance") and
//! `smithy_query(query="doc", shape="CreateDBInstanceMessage", member="DatabaseInsightsMode")`
//! ("The mode of Database Insights to enable for the DB instance").

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::pi_source_db_instance_reaches_available::{ec2, pi, CREATING};
use crate::query_wire::{block_of, element, elements, opt_element};
use crate::rds_cluster_lifecycle_calls::{
    await_available_instance, build_router, served, REGION, STATUS_AVAILABLE,
};

/// The class and the allocation every instance below is ordered in — the shape a Performance
/// Insights client provisions its source instance with.
const CLASS: &str = "db.t3.medium";
const STORAGE_GIB: &str = "20";

/// The master user every instance below is created with, and its password: test credentials,
/// and the only place in this suite they appear.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-77";

/// The documented default `PerformanceInsightsRetentionPeriod` — "7 … the default" — which an
/// instance that collects Performance Insights and names no period is retained for.
const DEFAULT_RETENTION: &str = "7";

/// The Database Insights mode an instance whose create names none runs in
/// (`DatabaseInsightsMode`: `standard | advanced`).
const DEFAULT_INSIGHTS_MODE: &str = "standard";

/// Where the subnets of a row's DB subnet group come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subnets {
    /// Every default subnet the account's own network already carries — what a client that
    /// discovers its network places its database in.
    Discovered,
    /// Subnets the caller created in a VPC of its own.
    CallerCreated,
}

/// One row: where the instance is placed, what its security group permits, and which optional
/// members the create leaves out.
struct PlacementCase {
    case: &'static str,
    identifier: &'static str,
    engine: &'static str,
    subnets: Subnets,
    /// The TCP port the instance's security group permits inbound, or `None` for a group with
    /// no inbound rule at all.
    ingress_port: Option<&'static str>,
    /// `StorageType`, `PerformanceInsightsRetentionPeriod`, `DBName` and
    /// `DatabaseInsightsMode`, each `None` where the create leaves it out.
    storage_type: Option<&'static str>,
    retention: Option<&'static str>,
    db_name: Option<&'static str>,
    insights_mode: Option<&'static str>,
}

/// The rows span what the rule generalises over: the ORIGIN of the group's subnets
/// (discovered, caller-created), what the security group PERMITS (nothing at all, one
/// inbound rule), and the optional members the create omits (`DBName` and
/// `DatabaseInsightsMode` left out, named, and named `advanced`; `StorageType` and the
/// retention period likewise). The first row is the recorded Performance Insights source
/// shape — the account's own subnets, an ingress-less group, no `DBName` and no
/// `DatabaseInsightsMode` — and it is ONE row among them.
const PLACEMENT_CASES: &[PlacementCase] = &[
    PlacementCase {
        case: "the account's own subnets, an ingress-less group, no DBName and no mode",
        identifier: "emu-pi-placement-discovered",
        engine: "mysql",
        subnets: Subnets::Discovered,
        ingress_port: None,
        storage_type: Some("gp2"),
        retention: Some(DEFAULT_RETENTION),
        db_name: None,
        insights_mode: None,
    },
    PlacementCase {
        case: "the account's own subnets, one inbound rule, an initial database and the \
               standard mode",
        identifier: "emu-pi-placement-ingress",
        engine: "mysql",
        subnets: Subnets::Discovered,
        ingress_port: Some("3306"),
        storage_type: Some("gp2"),
        retention: Some(DEFAULT_RETENTION),
        db_name: Some("piapp"),
        insights_mode: Some(DEFAULT_INSIGHTS_MODE),
    },
    PlacementCase {
        case: "caller-created subnets, an ingress-less group and the advanced mode",
        identifier: "emu-pi-placement-own-vpc",
        engine: "postgres",
        subnets: Subnets::CallerCreated,
        ingress_port: None,
        storage_type: Some("gp3"),
        retention: Some("465"),
        db_name: Some("piapp"),
        insights_mode: Some("advanced"),
    },
    PlacementCase {
        case: "caller-created subnets, one inbound rule, no storage type and no retention \
               period",
        identifier: "emu-pi-placement-own-vpc-ingress",
        engine: "mariadb",
        subnets: Subnets::CallerCreated,
        ingress_port: Some("3306"),
        storage_type: None,
        retention: None,
        db_name: None,
        insights_mode: None,
    },
];

/// The account's DEFAULT VPC as Amazon EC2 reports it: `(vpc id, CIDR block)`. Asked of the
/// owner of networks rather than assumed, because the inbound rule one row authorises is
/// sourced from that block.
async fn default_vpc(router: &MultiServiceRouter, case: &str) -> (String, String) {
    let body = ec2(
        router,
        case,
        "DescribeVpcs",
        &[("Filter.1.Name", "isDefault"), ("Filter.1.Value.1", "true")],
    )
    .await;
    let vpc = element(&body, "vpcId");
    let cidr = element(&body, "cidrBlock");
    assert!(
        !vpc.is_empty() && !cidr.is_empty(),
        "case {case:?}: EC2 must report the account's default VPC and its CIDR, got {body}"
    );
    (vpc, cidr)
}

/// Every DEFAULT subnet of `vpc`, as Amazon EC2 reports them: the whole subnet set a client
/// that discovers its own network hands to `CreateDBSubnetGroup`.
async fn discovered_subnets(router: &MultiServiceRouter, case: &str, vpc: &str) -> Vec<String> {
    let body = ec2(
        router,
        case,
        "DescribeSubnets",
        &[
            ("Filter.1.Name", "vpc-id"),
            ("Filter.1.Value.1", vpc),
            ("Filter.2.Name", "default-for-az"),
            ("Filter.2.Value.1", "true"),
        ],
    )
    .await;
    let subnets = elements(&body, "subnetId");
    assert!(
        subnets.len() >= 2,
        "case {case:?}: the account's network must carry a default subnet in at least two \
         Availability Zones, got {subnets:?}"
    );
    subnets
}

/// A VPC of the caller's own with one subnet per Availability Zone of [`REGION`] this suite
/// uses: `(vpc id, CIDR block, subnet ids)`.
async fn own_network(
    router: &MultiServiceRouter,
    case: &str,
    index: usize,
) -> (String, String, Vec<String>) {
    let cidr = format!("10.{}.0.0/16", 80 + index);
    let vpc = element(
        &ec2(router, case, "CreateVpc", &[("CidrBlock", cidr.as_str())]).await,
        "vpcId",
    );
    let mut subnets = Vec::new();
    for (position, zone) in [format!("{REGION}a"), format!("{REGION}b")]
        .iter()
        .enumerate()
    {
        let subnet_cidr = format!("10.{}.{position}.0/24", 80 + index);
        subnets.push(element(
            &ec2(
                router,
                case,
                "CreateSubnet",
                &[
                    ("VpcId", vpc.as_str()),
                    ("CidrBlock", subnet_cidr.as_str()),
                    ("AvailabilityZone", zone.as_str()),
                ],
            )
            .await,
            "subnetId",
        ));
    }
    (vpc, cidr, subnets)
}

/// The security group the row's instance belongs to: created in `vpc`, and authorised one
/// inbound rule from `cidr` only where the row asks for one.
///
/// What the group permits is then READ BACK from Amazon EC2, so a row that means to place its
/// instance behind a group with no inbound rule at all is asserted to have done so rather
/// than assumed to have.
async fn security_group(
    router: &MultiServiceRouter,
    row: &PlacementCase,
    index: usize,
    vpc: &str,
    cidr: &str,
) -> String {
    let name = format!("emu-pi-placement-{index}");
    let group = element(
        &ec2(
            router,
            row.case,
            "CreateSecurityGroup",
            &[
                ("GroupName", name.as_str()),
                ("GroupDescription", "the group the source instance belongs to"),
                ("VpcId", vpc),
            ],
        )
        .await,
        "groupId",
    );
    if let Some(port) = row.ingress_port {
        ec2(
            router,
            row.case,
            "AuthorizeSecurityGroupIngress",
            &[
                ("GroupId", group.as_str()),
                ("IpProtocol", "tcp"),
                ("FromPort", port),
                ("ToPort", port),
                ("CidrIp", cidr),
            ],
        )
        .await;
    }
    let described = ec2(
        router,
        row.case,
        "DescribeSecurityGroups",
        &[
            ("Filter.1.Name", "group-id"),
            ("Filter.1.Value.1", group.as_str()),
        ],
    )
    .await;
    let permissions = block_of(&described, "ipPermissions").unwrap_or_default();
    match row.ingress_port {
        None => assert!(
            !permissions.contains("fromPort"),
            "case {:?}: the group must permit no inbound rule at all, got {described}",
            row.case
        ),
        Some(port) => assert!(
            permissions.contains(port),
            "case {:?}: the group must permit the inbound rule on {port}, got {described}",
            row.case
        ),
    }
    group
}

/// The DB subnet group the row's instance is placed in, over `subnets`.
async fn db_subnet_group(
    router: &MultiServiceRouter,
    row: &PlacementCase,
    index: usize,
    subnets: &[String],
) -> String {
    let name = format!("emu-pi-placement-{index}-subnets");
    let mut members: Vec<(String, String)> = vec![
        ("DBSubnetGroupName".to_string(), name.clone()),
        (
            "DBSubnetGroupDescription".to_string(),
            "the source instance's subnets".to_string(),
        ),
    ];
    for (position, subnet) in subnets.iter().enumerate() {
        members.push((
            format!("SubnetIds.SubnetIdentifier.{}", position + 1),
            subnet.clone(),
        ));
    }
    let borrowed: Vec<(&str, &str)> = members
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let created = served(router, row.case, "CreateDBSubnetGroup", &borrowed).await;
    let reported = elements(&created, "SubnetIdentifier");
    assert_eq!(
        reported.len(),
        subnets.len(),
        "case {:?}: the group must hold every subnet the request named, got {created}",
        row.case
    );
    name
}

/// `CreateDBInstance` for one row, answered with its XML body.
async fn create_source_instance(
    router: &MultiServiceRouter,
    row: &PlacementCase,
    subnet_group: &str,
    security_group: &str,
) -> String {
    let mut members: Vec<(&str, &str)> = vec![
        ("DBInstanceIdentifier", row.identifier),
        ("Engine", row.engine),
        ("DBInstanceClass", CLASS),
        ("AllocatedStorage", STORAGE_GIB),
        ("MasterUsername", MASTER_USER),
        ("MasterUserPassword", MASTER_PASSWORD),
        ("BackupRetentionPeriod", "0"),
        ("MultiAZ", "false"),
        ("PubliclyAccessible", "false"),
        ("EnablePerformanceInsights", "true"),
        ("DBSubnetGroupName", subnet_group),
        ("VpcSecurityGroupIds.VpcSecurityGroupId.1", security_group),
    ];
    if let Some(storage_type) = row.storage_type {
        members.push(("StorageType", storage_type));
    }
    if let Some(retention) = row.retention {
        members.push(("PerformanceInsightsRetentionPeriod", retention));
    }
    if let Some(db_name) = row.db_name {
        members.push(("DBName", db_name));
    }
    if let Some(mode) = row.insights_mode {
        members.push(("DatabaseInsightsMode", mode));
    }
    served(router, row.case, "CreateDBInstance", &members).await
}

#[tokio::test]
async fn a_source_instance_settles_whatever_network_it_is_placed_in() {
    let router = build_router();

    for (index, row) in PLACEMENT_CASES.iter().enumerate() {
        // The network the row places its instance in: the account's own, or one of the
        // caller's. Every identifier below is one Amazon EC2 answered with.
        let (vpc, cidr, subnets) = match row.subnets {
            Subnets::Discovered => {
                let (vpc, cidr) = default_vpc(&router, row.case).await;
                let subnets = discovered_subnets(&router, row.case, &vpc).await;
                (vpc, cidr, subnets)
            }
            Subnets::CallerCreated => own_network(&router, row.case, index).await,
        };
        let security_group = security_group(&router, row, index, &vpc, &cidr).await;
        let subnet_group = db_subnet_group(&router, row, index, &subnets).await;

        let created =
            create_source_instance(&router, row, &subnet_group, &security_group).await;
        let answered = element(&created, "DBInstanceStatus");
        assert_eq!(
            answered, CREATING,
            "case {:?}: expected the create to be answered in {CREATING:?} — the span a \
             provisioning instance is owed is not zero — got {answered:?} in {created}",
            row.case
        );
        // The handle Performance Insights addresses the data source by, minted by the create.
        let minted_resource_id = element(&created, "DbiResourceId");

        // The wait a client performs before it uses the instance: a reporting call, looked at
        // again until the status the clock owes it is there.
        let settled = await_available_instance(&router, row.case, row.identifier).await;
        let status = element(&settled, "DBInstanceStatus");
        assert_eq!(
            status, STATUS_AVAILABLE,
            "case {:?}: expected {STATUS_AVAILABLE:?}, got {status:?} in {settled}",
            row.case
        );

        // The settled record reports the PLACEMENT the create named — the group it was put
        // in, that group's own VPC, and the security-group membership — so the network the
        // row varied is the network the instance really came up in.
        for (member, expected) in [
            ("DBSubnetGroupName", subnet_group.as_str()),
            ("VpcId", vpc.as_str()),
            ("DbiResourceId", minted_resource_id.as_str()),
        ] {
            let reported = element(&settled, member);
            assert_eq!(
                reported, expected,
                "case {:?}: expected {member} {expected:?} on the settled instance, got \
                 {reported:?} in {settled}",
                row.case
            );
        }
        let membership = block_of(&settled, "VpcSecurityGroups").unwrap_or_default();
        assert_eq!(
            (
                element(membership, "VpcSecurityGroupId"),
                element(membership, "Status")
            ),
            (security_group.clone(), "active".to_string()),
            "case {:?}: expected the instance to report the membership of {security_group:?} in \
             place, got {settled}",
            row.case
        );

        // And the monitoring the create asked for, with the documented default where it
        // named none — none of which the omitted members changed.
        for (member, expected) in [
            ("PerformanceInsightsEnabled", "true"),
            (
                "PerformanceInsightsRetentionPeriod",
                row.retention.unwrap_or(DEFAULT_RETENTION),
            ),
            (
                "DatabaseInsightsMode",
                row.insights_mode.unwrap_or(DEFAULT_INSIGHTS_MODE),
            ),
        ] {
            let reported = element(&settled, member);
            assert_eq!(
                reported, expected,
                "case {:?}: expected {member} {expected:?} on the settled instance, got \
                 {reported:?} in {settled}",
                row.case
            );
        }
        // `DBName`: the database the create asked for, and — "if this parameter isn't
        // specified, no database is created in the DB instance" — no name at all for a
        // create that named none.
        assert_eq!(
            opt_element(&settled, "DBName").as_deref(),
            row.db_name,
            "case {:?}: expected the DBName the create carried, got {settled}",
            row.case
        );

        // The settled instance is a Performance Insights data source: the surface scoped by
        // the id Amazon RDS minted answers for it.
        let (status, published) = pi(
            &router,
            "ListAvailableResourceMetrics",
            json!({
                "ServiceType": "RDS",
                "Identifier": minted_resource_id,
                "MetricTypes": ["db"],
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: ListAvailableResourceMetrics must be served for the settled source, \
             got {status} with {published}",
            row.case
        );
        let metrics = published
            .get("Metrics")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert!(
            !metrics.is_empty(),
            "case {:?}: expected the published db metrics of the settled source, got \
             {published}",
            row.case
        );
    }
}
