// SPDX-License-Identifier: CC0-1.0

//! WHICH preconditions of a `CreateEnvironment` request are judged against the VPC it
//! names, and which the service may withhold.
//!
//! The rule under test, one level above the example: a precondition that judges a member
//! against the VPC the environment would be deployed into is evaluated whenever the
//! request names such a VPC — one the account's own Amazon EC2 store holds and no other
//! deployed environment occupies — and every precondition that CAN be judged is reported
//! together in the one aggregated `ValidationException`, because "a caller can correct
//! them in one round trip". A clause is therefore never withheld because some OTHER clause
//! of the same refusal happens to name the same input member: a `vpcId` refused for a
//! property of a VPC the store holds (its subnets spanning more than one Availability
//! Zone) leaves that VPC's address space, its subnets, its security groups and its network
//! ACLs right where they are, so the three members judged against them —
//! `initialVlans.*`, `serviceAccessSecurityGroups.securityGroups[i]` and
//! `initialVlans.hcxNetworkAclId` — are reported beside it.
//!
//! The two cases that leave NO such VPC are withheld, and this suite pins both: a `vpcId`
//! the account holds no VPC for (nothing to read at all) and a VPC that already carries a
//! deployed environment (no VPC this one can be placed in, and the blocks would be judged
//! against the other environment's own VLAN subnets) are refused naming the VPC alone.
//!
//! The rows differ along what the rule generalises over: how many zones the VPC's subnets
//! occupy (one, two, three), WHICH of the three gated members the request breaks and how
//! many of them at once, which way a member breaks (a block outside the VPC's address
//! space, a block overlapping a subnet the VPC holds, a group of another VPC, a group or
//! list the account holds nowhere), and whether the VPC is one an environment can be
//! deployed into at all. The reported case — a two-zone VPC with all three members broken
//! — is one row.
//!
//! Every network under test is built through Amazon EC2 ITSELF over the wire (`CreateVpc`,
//! `CreateSubnet`, `CreateSecurityGroup`, `CreateNetworkAcl`), so the records the service
//! judges against are the ones that service holds.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::create_environment_validation::{assert_aggregated_refusal, environment_count};
use crate::environment_lifecycle::{call, error_type, vlans_with_prefix, REGION};
use crate::vlan_subnet_propagation::{call_ec2, element, emulator};

/// The IPv4 CIDR block of the VPC every row deploys into: the range the ten VLAN blocks of
/// [`vlans_with_prefix`] come out of.
const VPC_CIDR: &str = "10.0.0.0/16";

/// The IPv4 CIDR block of the OTHER VPC a row registers, so a resource of it is outside
/// this account's deployment range.
const OTHER_VPC_CIDR: &str = "192.168.0.0/16";

/// The prefix length of every VLAN block these rows ask for: the published minimum, which
/// leaves the most room inside the VPC.
const VLAN_PREFIX_LEN: u8 = 28;

/// A block of no range the VPC under test covers, for the row that puts a VLAN subnet
/// outside its VPC's address space.
const BLOCK_OUTSIDE_THE_VPC: &str = "203.0.113.0/28";

/// A well-formed `vpcId` the account holds no VPC for: the long form of the member's own
/// pattern (`^vpc-[a-f0-9]{8}([a-f0-9]{9})?$`).
const UNHELD_VPC: &str = "vpc-0fedcba987654321f";

/// A well-formed `serviceAccessSubnetId` the account holds no subnet for, for the row whose
/// VPC is not held either.
const UNHELD_SUBNET: &str = "subnet-0fedcba987654321f";

/// A well-formed `SecurityGroupId` (length 3..25 over `^sg-[0-9a-zA-Z]*$`) the account
/// holds no security group for.
const UNHELD_GROUP: &str = "sg-00000000";

/// A well-formed `NetworkAclId` (length 4..21 over `^acl-[a-zA-Z0-9_-]+$`) the account
/// holds no network access control list for.
const UNHELD_NETWORK_ACL: &str = "acl-00000000";

/// The `fieldList` member each gated clause is reported under.
const VLAN_MEMBER_PREFIX: &str = "initialVlans.";
const GROUP_MEMBER: &str = "serviceAccessSecurityGroups.securityGroups[0]";
const NETWORK_ACL_MEMBER: &str = "initialVlans.hcxNetworkAclId";

/// What a row's `serviceAccessSecurityGroups.securityGroups` names.
#[derive(Debug, Clone, Copy)]
enum NamedGroup {
    /// A group the account holds in the VPC the environment is deployed into.
    OfThisVpc,
    /// A group the account holds in ANOTHER VPC of the same account.
    OfAnotherVpc,
    /// A group id the account holds no security group for.
    Unheld,
}

/// What a row's `initialVlans.hcxNetworkAclId` names.
#[derive(Debug, Clone, Copy)]
enum NamedNetworkAcl {
    /// A list the account holds in the VPC the environment is deployed into.
    OfThisVpc,
    /// An id the account holds no list for.
    Unheld,
}

/// One row of the table.
struct Row {
    /// The case, named in every assertion.
    case: &'static str,
    /// The Availability Zone of each subnet the VPC under test holds, one entry per
    /// subnet; the FIRST is the request's `serviceAccessSubnetId`.
    zones: &'static [&'static str],
    /// Whether the account holds the VPC the request names at all. A row that does not
    /// names [`UNHELD_VPC`] and registers no network.
    vpc_is_held: bool,
    /// The `initialVlans` member whose block this row replaces, and the block it gives it.
    vlan_override: Option<(&'static str, &'static str)>,
    /// The single `securityGroups` entry the request carries, if any.
    group: Option<NamedGroup>,
    /// The `hcxNetworkAclId` the request carries, if any.
    network_acl: Option<NamedNetworkAcl>,
    /// The `fieldList` members the refusal must name — empty for a row that is SERVED.
    expected: &'static [&'static str],
}

/// Create a VPC through Amazon EC2 itself and answer the `VpcId` it minted.
async fn create_vpc(router: &MultiServiceRouter, case: &str, cidr: &str) -> String {
    let (status, xml) = call_ec2(router, REGION, "CreateVpc", &[("CidrBlock", cidr)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateVpc expected 200, got {status} {xml}"
    );
    element(&xml, "vpcId").unwrap_or_else(|| panic!("case {case:?}: no vpcId in {xml}"))
}

/// Create one subnet of `vpc_id` in `zone` through Amazon EC2 itself and answer the
/// `SubnetId` it minted.
async fn create_subnet(
    router: &MultiServiceRouter,
    case: &str,
    vpc_id: &str,
    cidr: &str,
    zone: &str,
) -> String {
    let (status, xml) = call_ec2(
        router,
        REGION,
        "CreateSubnet",
        &[
            ("VpcId", vpc_id),
            ("CidrBlock", cidr),
            ("AvailabilityZone", zone),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSubnet in {zone} expected 200, got {status} {xml}"
    );
    element(&xml, "subnetId").unwrap_or_else(|| panic!("case {case:?}: no subnetId in {xml}"))
}

/// Create one security group of `vpc_id` through Amazon EC2 itself and answer the `GroupId`
/// it minted.
async fn create_security_group(
    router: &MultiServiceRouter,
    case: &str,
    vpc_id: &str,
    group_name: &str,
) -> String {
    let (status, xml) = call_ec2(
        router,
        REGION,
        "CreateSecurityGroup",
        &[
            ("VpcId", vpc_id),
            ("GroupName", group_name),
            ("GroupDescription", "service access"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateSecurityGroup expected 200, got {status} {xml}"
    );
    element(&xml, "groupId").unwrap_or_else(|| panic!("case {case:?}: no groupId in {xml}"))
}

/// Create one network access control list of `vpc_id` through Amazon EC2 itself and answer
/// the `NetworkAclId` it minted.
async fn create_network_acl(router: &MultiServiceRouter, case: &str, vpc_id: &str) -> String {
    let (status, xml) = call_ec2(router, REGION, "CreateNetworkAcl", &[("VpcId", vpc_id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateNetworkAcl expected 200, got {status} {xml}"
    );
    element(&xml, "networkAclId")
        .unwrap_or_else(|| panic!("case {case:?}: no networkAclId in {xml}"))
}

/// The block of the `index`th subnet a row registers: high in its VPC's range, and so clear
/// of every VLAN block [`vlans_with_prefix`] hands the environment.
fn subnet_cidr(vpc_cidr: &str, index: usize) -> String {
    let base = vpc_cidr.split('.').take(2).collect::<Vec<_>>().join(".");
    format!("{base}.{}.0/24", 240 + index)
}

/// The `fieldList` sentence stated for `member` in a refusal body.
fn clause_for(case: &str, body: &Value, member: &str) -> String {
    body["fieldList"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no fieldList in {body}"))
        .iter()
        .find(|entry| entry["name"] == json!(member))
        .and_then(|entry| entry["message"].as_str())
        .unwrap_or_else(|| panic!("case {case:?}: no {member} entry in {body}"))
        .to_string()
}

#[tokio::test]
async fn a_vpc_the_account_holds_is_judged_against_however_many_zones_its_subnets_are_in() {
    // The zone letters below are zones of `REGION`, which publishes four (EC2's own
    // `DescribeAvailabilityZones`): us-west-2a, us-west-2b, us-west-2c and us-west-2d.
    let rows: &[Row] = &[
        Row {
            // The baseline the rule has to hold at: a VPC that passes every check of its
            // own, with all three gated members broken at once.
            case: "a single-zone VPC, with all three gated members broken",
            zones: &["us-west-2a"],
            vpc_is_held: true,
            vlan_override: Some(("vmkManagement", BLOCK_OUTSIDE_THE_VPC)),
            group: Some(NamedGroup::Unheld),
            network_acl: Some(NamedNetworkAcl::Unheld),
            expected: &[
                "initialVlans.vmkManagement",
                GROUP_MEMBER,
                NETWORK_ACL_MEMBER,
            ],
        },
        Row {
            // The reported case: the same request against a VPC whose subnets span two
            // zones, which is a refusal OF the VPC and no reason to withhold the rest.
            case: "a two-zone VPC, with all three gated members broken",
            zones: &["us-west-2a", "us-west-2b"],
            vpc_is_held: true,
            vlan_override: Some(("vmkManagement", BLOCK_OUTSIDE_THE_VPC)),
            group: Some(NamedGroup::Unheld),
            network_acl: Some(NamedNetworkAcl::Unheld),
            expected: &[
                "vpcId",
                "initialVlans.vmkManagement",
                GROUP_MEMBER,
                NETWORK_ACL_MEMBER,
            ],
        },
        Row {
            case: "a two-zone VPC and one VLAN block outside its address space",
            zones: &["us-west-2b", "us-west-2d"],
            vpc_is_held: true,
            vlan_override: Some(("expansionVlan2", BLOCK_OUTSIDE_THE_VPC)),
            group: None,
            network_acl: None,
            expected: &["vpcId", "initialVlans.expansionVlan2"],
        },
        Row {
            // The other half of the placement rule: a block inside the VPC that overlaps
            // the subnet the request itself names as its service access subnet.
            case: "a two-zone VPC and a VLAN block overlapping a subnet it holds",
            zones: &["us-west-2a", "us-west-2c"],
            vpc_is_held: true,
            vlan_override: Some(("vMotion", "10.0.240.16/28")),
            group: None,
            network_acl: None,
            expected: &["vpcId", "initialVlans.vMotion"],
        },
        Row {
            case: "a two-zone VPC and a security group of another VPC",
            zones: &["us-west-2a", "us-west-2b"],
            vpc_is_held: true,
            vlan_override: None,
            group: Some(NamedGroup::OfAnotherVpc),
            network_acl: None,
            expected: &["vpcId", GROUP_MEMBER],
        },
        Row {
            case: "a three-zone VPC and a network ACL the account holds nowhere",
            zones: &["us-west-2a", "us-west-2b", "us-west-2c"],
            vpc_is_held: true,
            vlan_override: None,
            group: None,
            network_acl: Some(NamedNetworkAcl::Unheld),
            expected: &["vpcId", NETWORK_ACL_MEMBER],
        },
        Row {
            // Judging those members is not the same as refusing them: a two-zone VPC whose
            // blocks, group and list all resolve draws the VPC's clause alone.
            case: "a two-zone VPC whose other named resources all resolve",
            zones: &["us-west-2a", "us-west-2d"],
            vpc_is_held: true,
            vlan_override: None,
            group: Some(NamedGroup::OfThisVpc),
            network_acl: Some(NamedNetworkAcl::OfThisVpc),
            expected: &["vpcId"],
        },
        Row {
            // The case the gate IS for: no VPC of that id, so there is nothing for the
            // three members to be judged against and the refusal names the VPC alone.
            case: "a vpcId the account holds no VPC for, with the same members broken",
            zones: &[],
            vpc_is_held: false,
            vlan_override: Some(("vmkManagement", BLOCK_OUTSIDE_THE_VPC)),
            group: Some(NamedGroup::Unheld),
            network_acl: Some(NamedNetworkAcl::Unheld),
            expected: &["vpcId"],
        },
        Row {
            // Nothing is broken at all: the gated checks accept what resolves, and the
            // environment is created with the resources the request named.
            case: "a single-zone VPC whose group and list are its own",
            zones: &["us-west-2a"],
            vpc_is_held: true,
            vlan_override: None,
            group: Some(NamedGroup::OfThisVpc),
            network_acl: Some(NamedNetworkAcl::OfThisVpc),
            expected: &[],
        },
    ];

    for row in rows {
        // A fresh emulator per row, so what the account holds is exactly what this row
        // built and "nothing was created" is exact.
        let router = emulator();
        let case = row.case;

        let (vpc_id, service_access_subnet_id) = if row.vpc_is_held {
            let vpc_id = create_vpc(&router, case, VPC_CIDR).await;
            let mut subnet_ids = Vec::new();
            for (index, zone) in row.zones.iter().enumerate() {
                subnet_ids.push(
                    create_subnet(&router, case, &vpc_id, &subnet_cidr(VPC_CIDR, index), zone)
                        .await,
                );
            }
            let service_access_subnet_id = subnet_ids
                .first()
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: the row registers no subnet"));
            (vpc_id, service_access_subnet_id)
        } else {
            (UNHELD_VPC.to_string(), UNHELD_SUBNET.to_string())
        };

        let mut vlans = vlans_with_prefix(VLAN_PREFIX_LEN);
        if let Some((member, cidr)) = row.vlan_override {
            vlans[member] = json!({ "cidr": cidr });
        }
        let network_acl_id = match row.network_acl {
            Some(NamedNetworkAcl::OfThisVpc) => {
                Some(create_network_acl(&router, case, &vpc_id).await)
            }
            Some(NamedNetworkAcl::Unheld) => Some(UNHELD_NETWORK_ACL.to_string()),
            None => None,
        };
        if let Some(network_acl_id) = network_acl_id.as_deref() {
            vlans["hcxNetworkAclId"] = json!(network_acl_id);
        }

        let group_id = match row.group {
            Some(NamedGroup::OfThisVpc) => {
                Some(create_security_group(&router, case, &vpc_id, "evs-access").await)
            }
            Some(NamedGroup::OfAnotherVpc) => {
                let other_vpc_id = create_vpc(&router, case, OTHER_VPC_CIDR).await;
                Some(create_security_group(&router, case, &other_vpc_id, "elsewhere").await)
            }
            Some(NamedGroup::Unheld) => Some(UNHELD_GROUP.to_string()),
            None => None,
        };

        let mut request = json!({
            "vpcId": vpc_id,
            "serviceAccessSubnetId": service_access_subnet_id,
            "vcfVersion": "SELF_DEPLOYED",
            "termsAccepted": true,
            "initialVlans": vlans,
        });
        if let Some(group_id) = group_id.as_deref() {
            request["serviceAccessSecurityGroups"] = json!({ "securityGroups": [group_id] });
        }
        let (status, body) = call(&router, "CreateEnvironment", &request).await;

        if row.expected.is_empty() {
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} ({}) {body}",
                error_type(&body)
            );
            // What the gated checks accepted is what the stored environment reports, read
            // back through the service's own reader.
            let environment_id = body["environment"]["environmentId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no environmentId in {body}"))
                .to_string();
            let (status, got) = call(
                &router,
                "GetEnvironment",
                &json!({ "environmentId": environment_id }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: GetEnvironment expected 200, got {status} {got}"
            );
            assert_eq!(
                got["environment"]["serviceAccessSecurityGroups"],
                request["serviceAccessSecurityGroups"],
                "case {case:?}: expected the stored groups to be the ones the request named \
                 ({}), got {}",
                request["serviceAccessSecurityGroups"],
                got["environment"]["serviceAccessSecurityGroups"]
            );
            assert_eq!(
                environment_count(&router).await,
                1,
                "case {case:?}: an accepted create must persist the environment it minted"
            );
            continue;
        }

        assert_aggregated_refusal(case, status, &body, row.expected);
        // Each clause is built from the request and the store, so it names the value the
        // member carried: the member's own id or block, and never another member's.
        if let Some((member, _)) = row.vlan_override {
            let path = format!("{VLAN_MEMBER_PREFIX}{member}");
            if row.expected.contains(&path.as_str()) {
                let stated = clause_for(case, &body, &path);
                assert!(
                    stated.contains(&vpc_id),
                    "case {case:?}: expected the {path} clause to name VPC {vpc_id}, got \
                     {stated:?}"
                );
            }
        }
        if row.expected.contains(&GROUP_MEMBER) {
            let named = group_id
                .clone()
                .unwrap_or_else(|| panic!("case {case:?}: the row names no security group"));
            let stated = clause_for(case, &body, GROUP_MEMBER);
            assert!(
                stated.contains(&named) && stated.contains(&vpc_id),
                "case {case:?}: expected the group clause to name {named} and VPC {vpc_id}, \
                 got {stated:?}"
            );
        }
        if row.expected.contains(&NETWORK_ACL_MEMBER) {
            let named = network_acl_id
                .clone()
                .unwrap_or_else(|| panic!("case {case:?}: the row names no network ACL"));
            let stated = clause_for(case, &body, NETWORK_ACL_MEMBER);
            assert!(
                stated.contains(&named) && stated.contains(&vpc_id),
                "case {case:?}: expected the network ACL clause to name {named} and VPC \
                 {vpc_id}, got {stated:?}"
            );
        }
        assert_eq!(
            environment_count(&router).await,
            0,
            "case {case:?}: a refused create must not persist an environment"
        );
    }
}

#[tokio::test]
async fn a_vpc_that_already_carries_an_environment_leaves_nothing_to_judge_against() {
    // The other arm of the gate, and the reason it exists: "The VPC cannot be used with any
    // other deployed Amazon EVS environment" (`vpcId` doc), so a request naming an occupied
    // VPC names no VPC this environment could be deployed into — the blocks, group and list
    // would be judged against the resources of the environment that already holds it — and
    // the refusal names the VPC alone.
    let case = "a VPC already carrying an environment, with every gated member broken";
    let router = emulator();
    let vpc_id = create_vpc(&router, case, VPC_CIDR).await;
    let service_access_subnet_id = create_subnet(
        &router,
        case,
        &vpc_id,
        &subnet_cidr(VPC_CIDR, 0),
        "us-west-2a",
    )
    .await;

    let holder = json!({
        "environmentName": "vpc-holder",
        "vpcId": vpc_id,
        "serviceAccessSubnetId": service_access_subnet_id,
        "vcfVersion": "SELF_DEPLOYED",
        "termsAccepted": true,
        "initialVlans": vlans_with_prefix(VLAN_PREFIX_LEN),
    });
    let (status, body) = call(&router, "CreateEnvironment", &holder).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the first create expected HTTP 200, got {status} ({}) {body}",
        error_type(&body)
    );

    // The same VPC, with a VLAN block outside its address space, a group the account holds
    // nowhere and a list the account holds nowhere.
    let mut vlans = vlans_with_prefix(VLAN_PREFIX_LEN);
    vlans["vmkManagement"] = json!({ "cidr": BLOCK_OUTSIDE_THE_VPC });
    vlans["hcxNetworkAclId"] = json!(UNHELD_NETWORK_ACL);
    let squatter = json!({
        "environmentName": "vpc-squatter",
        "vpcId": vpc_id,
        "serviceAccessSubnetId": service_access_subnet_id,
        "vcfVersion": "SELF_DEPLOYED",
        "termsAccepted": true,
        "initialVlans": vlans,
        "serviceAccessSecurityGroups": { "securityGroups": [UNHELD_GROUP] },
    });
    let (status, body) = call(&router, "CreateEnvironment", &squatter).await;
    assert_aggregated_refusal(case, status, &body, &["vpcId"]);
    assert_eq!(
        environment_count(&router).await,
        1,
        "case {case:?}: the refused create must leave the store as it was"
    );
}
