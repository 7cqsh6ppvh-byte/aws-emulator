// SPDX-License-Identifier: CC0-1.0

//! WHERE a DB instance is on the account's own network, and what its published endpoint NAME
//! is answered with inside the VPC it was placed in.
//!
//! RULE under test: a DB instance placed in a DB subnet group holds an elastic network
//! interface in one of that group's subnets — created in the service that OWNS network
//! interfaces, so the address it carries is one Amazon EC2 assigned out of that subnet's own
//! range — and inside that group's VPC the instance's published `Endpoint$Address` is answered
//! with exactly that address. Every OTHER name under the zone that endpoint name sits in is a
//! name the zone establishes does NOT exist, and the same name asked inside another VPC is a
//! name this service answers nothing for: that is the difference between a live endpoint and
//! one nothing published, which is what a client inside the VPC reads by resolving the name.
//!
//! The rows differ along what the rule generalises over: whether the create NAMES the
//! Availability Zone the instance is placed in (so the interface goes into the group's subnet
//! of that zone) or leaves it to the service, and which engine the instance runs — each of them
//! an engine whose endpoint Amazon RDS publishes as a NAME, which is what a client resolves.
//!
//! Amazon EC2 is mounted beside Amazon RDS on ONE engine and driven through the AWS SDK over
//! the router's own in-process callback — the very seam the placement reaches EC2 through — so
//! every subnet id and every address in an assertion is one EC2 MINTED, read back from EC2
//! itself rather than computed the way the code under test computes it. The in-VPC answers are
//! read through the register the components that carry an in-VPC DNS query ask
//! (`service_common::vpc_resource_names`), which is the seam the DNS of a VPC answers out of.

use ::service_common::vpc_resource_names::{InVpcNameAnswer, VpcResourceNameRegister};
use service_com_amazonaws_rds_amazonrdsv19::state as st;

use crate::db_instances::{call_in, expect_ok, subtrees, text, texts, REGION};
use crate::db_subnet_group_ec2_zones::Account;
use crate::lifecycle_poll_loops::{poll_until, read_instance};

/// The CIDR block of the VPC this suite builds its subnets in, outside every other suite's
/// block so the networks can exist side by side.
const VPC_CIDR: &str = "10.61.0.0/16";

/// The CIDR blocks of the two subnets the DB subnet group holds, one per zone: a group must
/// cover at least two Availability Zones.
const SUBNET_CIDRS: [&str; 2] = ["10.61.1.0/24", "10.61.2.0/24"];

/// The class every instance below is created with: the smallest burstable one.
const CLASS: &str = "db.t3.micro";

/// One row: what the create names, and the engine it runs.
struct Row {
    /// What this row is a case of.
    case: &'static str,
    /// The instance's identifier.
    identifier: &'static str,
    /// `Engine`.
    engine: &'static str,
    /// Whether the create NAMES the Availability Zone, which is then the zone of the subnet
    /// the interface is placed in.
    names_the_zone: bool,
}

/// The rows: two engines whose endpoint Amazon RDS publishes as a name, each with the zone
/// named and left to the service.
const ROWS: &[Row] = &[
    Row {
        case: "an Oracle instance, in the zone the create names",
        identifier: "emu-vpcname-ora-zoned",
        engine: "oracle-se2",
        names_the_zone: true,
    },
    Row {
        case: "a SQL Server instance, with the zone left to the service",
        identifier: "emu-vpcname-mssql-any",
        engine: "sqlserver-ex",
        names_the_zone: false,
    },
    Row {
        case: "a Db2 instance, in the zone the create names",
        identifier: "emu-vpcname-db2-zoned",
        engine: "db2-se",
        names_the_zone: true,
    },
];

/// The address Amazon EC2 reports for the network interface `interface_id`, read back from the
/// owner of network interfaces: what every assertion about an address is made against.
async fn ec2_interface_address(account: &Account, interface_id: &str) -> (String, String) {
    let reported = account
        .ec2
        .describe_network_interfaces()
        .network_interface_ids(interface_id)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("EC2 must report the network interface {interface_id}: {error:?}")
        });
    let interface = reported
        .network_interfaces()
        .iter()
        .find(|interface| interface.network_interface_id() == Some(interface_id))
        .unwrap_or_else(|| panic!("EC2 must hold the network interface {interface_id}"));
    (
        interface
            .private_ip_address()
            .unwrap_or_else(|| panic!("EC2 reports an address for {interface_id}"))
            .to_string(),
        interface
            .subnet_id()
            .unwrap_or_else(|| panic!("EC2 reports a subnet for {interface_id}"))
            .to_string(),
    )
}

/// The interface one stored instance holds, as this service recorded it off EC2's answer.
fn stored_interface(account: &Account, identifier: &str) -> st::VpcNetworkInterface {
    let state = st::service_state(&*account.engine).expect("this service's store");
    let held = state
        .lock()
        .db_instances
        .get(&(REGION.to_string(), identifier.to_string()))
        .and_then(|instance| instance.vpc_interface.clone());
    held.unwrap_or_else(|| {
        panic!("the DB instance {identifier} must hold the interface EC2 created for it")
    })
}

/// RULE: an instance the create places in the account's `default` DB subnet group — the group
/// Amazon RDS provides with the default VPC, which a create naming no group is placed in —
/// holds an address of THAT VPC's own subnets, and its published endpoint name is answered with
/// it inside that VPC: the placement follows the group the instance is in, whichever group that
/// is.
#[tokio::test]
async fn an_instance_in_the_account_default_group_holds_an_address_of_the_default_vpc() {
    let account = Account::new();
    let identifier = "emu-vpcname-default-group";
    let case = "an instance placed in the account's default DB subnet group";
    expect_ok(
        case,
        call_in(
            &account.router,
            REGION,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier".to_string(), identifier.to_string()),
                ("Engine".to_string(), "oracle-se2".to_string()),
                ("DBInstanceClass".to_string(), CLASS.to_string()),
                ("PubliclyAccessible".to_string(), "false".to_string()),
            ],
        )
        .await,
    );
    let (settled, _) = poll_until(
        case,
        "the DB instance reaching available",
        || read_instance(&account.router, identifier),
        |status, body| status == 200 && body.contains("<DBInstanceStatus>available"),
    )
    .await;
    let reported = subtrees(&settled, "DBInstance")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: the report carries the instance"));
    let published = text(&reported, "Address");
    let held = stored_interface(&account, identifier);
    let (address, subnet_id) = ec2_interface_address(&account, &held.interface_id).await;
    assert_eq!(
        held.private_address, address,
        "case {case:?}: the instance must hold the address EC2 assigned its interface, got {:?}",
        held.private_address
    );
    // The subnet is one of the DEFAULT subnets the group reports, which is what a client reads
    // off `DescribeDBSubnetGroups` for the `default` group.
    let group = expect_ok(
        case,
        call_in(
            &account.router,
            REGION,
            "DescribeDBSubnetGroups",
            &[("DBSubnetGroupName".to_string(), "default".to_string())],
        )
        .await,
    );
    let covered = texts(&group, "SubnetIdentifier");
    assert!(
        covered.contains(&subnet_id),
        "case {case:?}: the interface must sit in a subnet the default group covers {covered:?}, \
         got {subnet_id:?}"
    );
    let register = VpcResourceNameRegister::of(&*account.engine)
        .expect("the engine vends the register of in-VPC resource names");
    let answered = register.answer(&held.vpc_id, &published);
    assert_eq!(
        answered,
        Some(InVpcNameAnswer::Addresses(vec![address
            .parse()
            .expect("EC2 assigns an IPv4 address")])),
        "case {case:?}: the published endpoint name {published:?} must be answered with the \
         instance's own address {address:?} inside {:?}, got {answered:?}",
        held.vpc_id
    );
}

/// RULE: see the module docs.
#[tokio::test]
async fn an_instances_published_endpoint_name_is_answered_with_its_own_address_in_its_vpc() {
    let account = Account::new();
    let zones = account.zones().await;
    let vpc = account.create_vpc(VPC_CIDR).await;
    let mut subnets = Vec::new();
    for (index, cidr) in SUBNET_CIDRS.iter().enumerate() {
        subnets.push(account.create_subnet(&vpc, cidr, &zones[index]).await);
    }
    let group = "emu-vpcname-subnets";
    expect_ok("the DB subnet group", account.create_group(group, &subnets).await);
    let register = VpcResourceNameRegister::of(&*account.engine)
        .expect("the engine vends the register of in-VPC resource names");

    for row in ROWS {
        // The zone the interface must land in: the SECOND zone where the create names one, so
        // the choice is not satisfied by taking the group's first subnet.
        let named_zone = row.names_the_zone.then(|| zones[1].clone());
        let mut params: Vec<(String, String)> = vec![
            ("DBInstanceIdentifier".to_string(), row.identifier.to_string()),
            ("Engine".to_string(), row.engine.to_string()),
            ("DBInstanceClass".to_string(), CLASS.to_string()),
            ("DBSubnetGroupName".to_string(), group.to_string()),
            // A private instance: the endpoint of such an instance is reachable from inside
            // its VPC alone, which is where this name is resolved.
            ("PubliclyAccessible".to_string(), "false".to_string()),
        ];
        if let Some(zone) = &named_zone {
            params.push(("AvailabilityZone".to_string(), zone.clone()));
        }
        expect_ok(
            row.case,
            call_in(&account.router, REGION, "CreateDBInstance", &params).await,
        );
        // The instance comes up on the clock; the endpoint it publishes is read once it has.
        let (settled, _) = poll_until(
            row.case,
            "the DB instance reaching available",
            || read_instance(&account.router, row.identifier),
            |status, body| status == 200 && body.contains("<DBInstanceStatus>available"),
        )
        .await;
        let reported = subtrees(&settled, "DBInstance")
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {:?}: the report carries the instance", row.case));
        let published = text(&reported, "Address");
        assert!(
            !published.is_empty(),
            "case {:?}: the instance publishes an Endpoint.Address, got {reported}",
            row.case
        );

        // 1. The instance is ON the network: it holds an interface EC2 created, in a subnet of
        //    its own DB subnet group, carrying the address EC2 assigned out of that subnet's
        //    range — read back from the owner of network interfaces.
        let held = stored_interface(&account, row.identifier);
        let (address, subnet_id) = ec2_interface_address(&account, &held.interface_id).await;
        assert_eq!(
            held.private_address, address,
            "case {:?}: the instance must hold the address EC2 assigned its interface, got {:?}",
            row.case, held.private_address
        );
        assert_eq!(
            held.vpc_id, vpc,
            "case {:?}: the interface must be in the VPC the group's subnets are in, got {:?}",
            row.case, held.vpc_id
        );
        assert!(
            subnets.contains(&subnet_id),
            "case {:?}: the interface must sit in a subnet of the DB subnet group {:?}, got \
             {subnet_id:?}",
            row.case,
            subnets
        );
        if let Some(zone) = &named_zone {
            let placed_in = account.zone_of(&subnet_id).await;
            assert_eq!(
                &placed_in, zone,
                "case {:?}: the interface must sit in the zone the create named, got \
                 {placed_in:?}",
                row.case
            );
        }

        // 2. Inside that VPC, the PUBLISHED name is answered with exactly that address.
        let answered = register.answer(&vpc, &published);
        assert_eq!(
            answered,
            Some(InVpcNameAnswer::Addresses(vec![address
                .parse()
                .expect("EC2 assigns an IPv4 address")])),
            "case {:?}: the published endpoint name {published:?} must be answered with the \
             instance's own address {address:?}, got {answered:?}",
            row.case
        );
        // The same name fully qualified and in upper case is the same name.
        let qualified = format!("{}.", published.to_ascii_uppercase());
        let answered = register.answer(&vpc, &qualified);
        assert!(
            matches!(answered, Some(InVpcNameAnswer::Addresses(ref held)) if held.len() == 1),
            "case {:?}: {qualified:?} names the same instance, got {answered:?}",
            row.case
        );

        // 3. Every other name under the zone that name sits in does NOT exist.
        let zone = published
            .splitn(3, '.')
            .nth(2)
            .unwrap_or_else(|| panic!("case {:?}: {published:?} carries a zone", row.case))
            .to_string();
        for (case, unpublished) in [
            (
                "an instance identifier nothing published",
                format!("emu-vpcname-absent.abcdefghijkl.{zone}"),
            ),
            (
                "this instance's identifier under another minted label",
                format!("{}.abcdefghijkl.{zone}", row.identifier),
            ),
            (
                "a deeper name under the same zone",
                format!("writer.{}.abcdefghijkl.{zone}", row.identifier),
            ),
        ] {
            let answered = register.answer(&vpc, &unpublished);
            assert_eq!(
                answered,
                Some(InVpcNameAnswer::Nonexistent),
                "case {:?} ({case}): {unpublished:?} must be established not to exist, got \
                 {answered:?}",
                row.case
            );
        }

        // 4. And the published name asked inside ANOTHER VPC is a name this service answers
        //    nothing for: the instance is not on that network.
        let answered = register.answer("vpc-0123456789abcdef0", &published);
        assert_eq!(
            answered, None,
            "case {:?}: {published:?} must be answered by nothing in another VPC, got \
             {answered:?}",
            row.case
        );
    }
}
