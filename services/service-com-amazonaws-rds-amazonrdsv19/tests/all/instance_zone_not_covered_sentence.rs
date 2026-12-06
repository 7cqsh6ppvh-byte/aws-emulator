// SPDX-License-Identifier: CC0-1.0

//! What a `CreateDBInstance` that asks for an Availability Zone its DB subnet group covers no
//! subnet in is refused with.
//!
//! RULE under test: a DB instance is placed in a SUBNET of the group it is placed in, so a zone
//! that group holds no subnet in leaves the instance with no network to be placed in — the
//! modelled `InvalidVPCNetworkStateFault`. Amazon RDS words it as a statement about the
//! instance that cannot be created, closing with the remediation: the class the request asked
//! for, the zone it asked for, a new subnet in that zone, a retry with no zone named, and the
//! zones that group DOES cover — read off the group's own subnets, as the service that owns
//! subnets reported them, comma-separated in zone order.
//!
//! The rows span what the rule generalises over: the DBInstanceClass the request names, the zone
//! it asks for (one the Region has and one it does not), and the COVERAGE of the group the
//! instance is placed in — a group over one zone, over two, and over three — so the closing
//! clause is a different list in each row rather than one memorised string. The control rows at
//! the end create the same instance in a zone the group DOES cover, which must be served.
//!
//! Amazon EC2 is mounted beside Amazon RDS on ONE engine and driven through the AWS SDK over
//! the router's own in-process callback, so every subnet id is one EC2 MINTED and every expected
//! zone is one EC2 reported for that subnet — no value in an assertion is computed the way the
//! code under test computes it.

use std::collections::BTreeSet;

use crate::db_instances::{call_in, expect_error, expect_ok, text, REGION};
use crate::db_subnet_group_ec2_zones::Account;

/// The CIDR block of the VPC this suite builds its subnets in, outside every other suite's
/// block so the networks can exist side by side.
const VPC_CIDR: &str = "10.64.0.0/16";

/// The `awsQueryError` code of `InvalidVPCNetworkStateFault`, as the model publishes it.
const INVALID_VPC_NETWORK_STATE: &str = "InvalidVPCNetworkStateFault";

/// One row: the group's coverage, the zone the create asks for and the class it names.
struct Row {
    case: &'static str,
    /// The identifier the instance is created under.
    identifier: &'static str,
    /// The DB subnet group the instance is placed in.
    group: &'static str,
    /// WHICH of the Region's zones that group covers, as indexes into them. A DB subnet group
    /// must cover at least two, which is what `CreateDBSubnetGroup` itself holds a list to.
    covers: &'static [usize],
    /// `DBInstanceClass`.
    class: &'static str,
    /// The zone the create asks for, as an index into the Region's zones — or `None` for a zone
    /// the Region does not have at all.
    zone_index: Option<usize>,
}

/// The rows: three groups with three different coverages, each asked for a zone it does not
/// cover, with the class and the requested zone varying across them.
const REFUSED: &[Row] = &[
    Row {
        case: "a group over the Region's first two zones, asked for its third",
        identifier: "emu-zone-first-two",
        group: "emu-zone-group-first-two",
        covers: &[0, 1],
        class: "db.t3.micro",
        zone_index: Some(2),
    },
    Row {
        case: "a group over its second and third zones, asked for the first",
        identifier: "emu-zone-last-two",
        group: "emu-zone-group-last-two",
        covers: &[1, 2],
        class: "db.m5.large",
        zone_index: Some(0),
    },
    Row {
        case: "a group over three zones, asked for a zone the Region does not have",
        identifier: "emu-zone-three-covered",
        group: "emu-zone-group-three",
        covers: &[0, 1, 2],
        class: "db.r5.large",
        zone_index: None,
    },
];

/// The whole sentence the refusal carries, spelled out here rather than taken from the code
/// under test: the class and the zone the request asked for, and the zones the group covers.
fn expected_message(class: &str, zone: &str, covered: &BTreeSet<String>) -> String {
    format!(
        "You can't create a {class} database instance because there are no subnets with \
         available IP addresses in the specified Availability Zone {zone}. Create a new subnet \
         in {zone} and target that Availability Zone again, or retry the launch with no \
         availability zone, or choose from these Availability Zones: {}.",
        covered
            .iter()
            .map(String::as_str)
            .collect::<Vec<&str>>()
            .join(", ")
    )
}

/// RULE: see the module docs.
#[tokio::test]
async fn a_zone_the_group_covers_no_subnet_in_is_refused_naming_the_zones_it_does_cover() {
    let account = Account::new();
    let zones = account.zones().await;
    assert!(
        zones.len() >= 3,
        "these cases need three Availability Zones in {REGION}, got {zones:?}"
    );
    let vpc = account.create_vpc(VPC_CIDR).await;
    // One subnet per zone, each in its own block of the VPC's range, so a group can be built
    // over any prefix of the Region's zones.
    let mut subnets: Vec<String> = Vec::new();
    for (index, zone) in zones.iter().enumerate() {
        subnets.push(
            account
                .create_subnet(&vpc, &format!("10.64.{}.0/24", index + 1), zone)
                .await,
        );
    }

    for row in REFUSED {
        // The group covers the zones this row names.
        let held: Vec<String> = row.covers.iter().map(|at| subnets[*at].clone()).collect();
        expect_ok(row.case, account.create_group(row.group, &held).await);
        // What the group COVERS, read back from the owner of subnets rather than assumed.
        let mut covered: BTreeSet<String> = BTreeSet::new();
        for subnet in &held {
            covered.insert(account.zone_of(subnet).await);
        }
        let asked = match row.zone_index {
            Some(index) => zones[index].clone(),
            // A zone of no Region: the group covers no subnet in it either, so the same
            // refusal holds and its closing clause still names the group's own zones.
            None => format!("{REGION}-nowhere"),
        };
        let answered = call_in(
            &account.router,
            REGION,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier".to_string(), row.identifier.to_string()),
                ("Engine".to_string(), "postgres".to_string()),
                ("DBInstanceClass".to_string(), row.class.to_string()),
                ("DBSubnetGroupName".to_string(), row.group.to_string()),
                ("AvailabilityZone".to_string(), asked.clone()),
            ],
        )
        .await;
        let body = expect_error(row.case, answered, 400, INVALID_VPC_NETWORK_STATE);
        let expected = expected_message(row.class, &asked, &covered);
        let answered_message = text(&body, "Message");
        assert_eq!(
            answered_message, expected,
            "case {:?}: expected the message {expected:?}, got {answered_message:?} in {body}",
            row.case
        );
        // A refused create leaves nothing behind: the Region holds no instance under the
        // identifier.
        let (status, reported) = call_in(
            &account.router,
            REGION,
            "DescribeDBInstances",
            &[(
                "DBInstanceIdentifier".to_string(),
                row.identifier.to_string(),
            )],
        )
        .await;
        assert_eq!(
            status, 404,
            "case {:?}: a refused create stores no instance, got {status} with {reported}",
            row.case
        );
    }

    // The control: the same create, in a zone the group DOES cover, is served — so no row
    // above is passing because the create was refused for something else.
    for (index, zone) in zones.iter().take(2).enumerate() {
        let identifier = format!("emu-zone-covered-{index}");
        let case = format!("a zone the group covers ({zone})");
        let created = expect_ok(
            &case,
            call_in(
                &account.router,
                REGION,
                "CreateDBInstance",
                &[
                    ("DBInstanceIdentifier".to_string(), identifier.clone()),
                    ("Engine".to_string(), "postgres".to_string()),
                    ("DBInstanceClass".to_string(), "db.t3.micro".to_string()),
                    (
                        "DBSubnetGroupName".to_string(),
                        "emu-zone-group-first-two".to_string(),
                    ),
                    ("AvailabilityZone".to_string(), zone.clone()),
                ],
            )
            .await,
        );
        assert_eq!(
            text(&created, "AvailabilityZone"),
            *zone,
            "case {case:?}: the created instance must report the zone the request asked for, \
             got {created}"
        );
    }
}
