// SPDX-License-Identifier: CC0-1.0

//! The VPC a `CreateEnvironment` names has to be one whose subnets ALL exist in a single
//! Availability Zone.
//!
//! The rule under test, one level above the example: a member that names another service's
//! resource is accepted only when THAT service's own store says the resource meets the
//! preconditions the member documents — so a precondition about the caller's network is
//! read off Amazon EC2's records and never assumed. For `CreateEnvironmentRequest$vpcId`:
//! "Amazon EVS requires that all VPC subnets exist in a single Availability Zone in a
//! Region where the service is available" (`smithy_query(query="doc",
//! shape="CreateEnvironmentRequest", member="vpcId")`), so a request naming a VPC whose
//! subnets sit in two or more zones is refused with the operation's `ValidationException`,
//! whose `fieldList` names `vpcId`, and creates nothing.
//!
//! That requirement is also the PREMISE everything the service places for an environment
//! rests on: the VLAN subnets it provisions and the instance each host is are put in the
//! service access subnet's zone, and every `Vlan$availabilityZone` reports it as the zone
//! the environment's VPC is in. So each accepted row reads the VLANs back and asserts they
//! report the ONE zone the VPC's subnets are in — the fact the refusal above makes true.
//!
//! The rows differ along what the rule generalises over: how many subnets the VPC holds,
//! how many zones they occupy, WHICH zones of the Region those are (the first, a later
//! one, every published one), which of them the service access subnet is in, and whether
//! the multi-zone subnets belong to the VPC under test at all — the rule is VPC-scoped, so
//! a different VPC of the same account spread over two zones is no failure. The reported
//! case (a VPC with one subnet per zone in two zones, the service access subnet in the
//! first) is one row.
//!
//! Every network in the first table is built through Amazon EC2 ITSELF over the wire
//! (`CreateVpc`, `CreateSubnet`), so the zones under test are the ones that service holds.
//! A second table covers the identifier a subnet record states its zone BY — a zone's name
//! and its id are the same derived pair, so two subnets of one zone are one zone however
//! each of them records it — which `CreateSubnet` cannot express, because it records both.

use serde_json::{json, Value};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use crate::create_environment_validation::{assert_aggregated_refusal, environment_count};
use crate::environment_lifecycle::{
    call, error_type, poll_environment_created, vlans_with_prefix, REGION,
};
use crate::vlan_subnet_propagation::{call_ec2, element, emulator};

/// The clause Amazon EVS states for a `vpcId` whose subnets are not all in one
/// Availability Zone, and the text this suite pins: `<vpcId>` stands for the id the
/// request gave and `<zones>` for the zones the account's EC2 store holds that VPC's
/// subnets in, in order.
const MULTI_ZONE_VPC_CLAUSE: &str = "The VPC id <vpcId> has subnets in more than one \
     Availability Zone (<zones>). Amazon EVS requires that all VPC subnets exist in a \
     single Availability Zone in a Region where the service is available.";

/// The IPv4 CIDR block of the VPC every row deploys into — the block the ten VLAN blocks
/// of [`vlans_with_prefix`] come out of.
const VPC_CIDR: &str = "10.0.0.0/16";

/// The IPv4 CIDR block of the OTHER VPC a row registers, so a subnet of it can be in a
/// zone of its own without sharing this account's address space.
const OTHER_VPC_CIDR: &str = "192.168.0.0/16";

/// The prefix length of every VLAN block these rows use: the published minimum, which
/// leaves the most room inside the VPC for the subnets a row registers.
const VLAN_PREFIX_LEN: u8 = 28;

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

/// The block of the `index`th subnet a row registers, high in its VPC's range and so clear
/// of every VLAN block [`vlans_with_prefix`] hands the environment.
fn subnet_cidr(vpc_cidr: &str, index: usize) -> String {
    let base = vpc_cidr.split('.').take(2).collect::<Vec<_>>().join(".");
    format!("{base}.{}.0/24", 240 + index)
}

/// One row of the table.
struct Row {
    /// The case, named in every assertion.
    case: &'static str,
    /// The Availability Zone of each subnet the VPC under test holds, one entry per
    /// subnet. The FIRST is the subnet the request names as its service access subnet,
    /// unless `service_access_elsewhere` moves it.
    zones: &'static [&'static str],
    /// The zones of subnets of ANOTHER VPC of the same account, one entry per subnet.
    other_vpc_zones: &'static [&'static str],
    /// Whether the request's `serviceAccessSubnetId` names a subnet of that OTHER VPC —
    /// the member's own failure, reported beside the VPC's.
    service_access_elsewhere: bool,
    /// The `fieldList` members the refusal must name — empty for an accepted row.
    expected: &'static [&'static str],
}

#[tokio::test]
async fn a_vpc_whose_subnets_span_two_availability_zones_is_refused() {
    // The zone letters below are zones of `REGION`, which publishes four
    // (`service_common::aws_availability_zones::zone_letters`, mirrored by EC2's own
    // `DescribeAvailabilityZones`): us-west-2a, us-west-2b, us-west-2c and us-west-2d.
    let rows: &[Row] = &[
        Row {
            case: "one subnet, in the Region's first zone",
            zones: &["us-west-2a"],
            other_vpc_zones: &[],
            service_access_elsewhere: false,
            expected: &[],
        },
        Row {
            case: "four subnets, all in one zone that is not the Region's first",
            zones: &["us-west-2c", "us-west-2c", "us-west-2c", "us-west-2c"],
            other_vpc_zones: &[],
            service_access_elsewhere: false,
            expected: &[],
        },
        Row {
            // The reported case: a service access subnet in one zone and a second subnet
            // of the same VPC in the next.
            case: "two subnets, in two adjacent zones",
            zones: &["us-west-2a", "us-west-2b"],
            other_vpc_zones: &[],
            service_access_elsewhere: false,
            expected: &["vpcId"],
        },
        Row {
            // The same pair of zones the other way round: which of them the service
            // access subnet is in does not decide whether the VPC is single-zone.
            case: "two subnets, the service access one in the later zone",
            zones: &["us-west-2b", "us-west-2a"],
            other_vpc_zones: &[],
            service_access_elsewhere: false,
            expected: &["vpcId"],
        },
        Row {
            case: "two subnets, in two non-adjacent zones",
            zones: &["us-west-2a", "us-west-2c"],
            other_vpc_zones: &[],
            service_access_elsewhere: false,
            expected: &["vpcId"],
        },
        Row {
            case: "three subnets, two of them sharing a zone",
            zones: &["us-west-2a", "us-west-2a", "us-west-2d"],
            other_vpc_zones: &[],
            service_access_elsewhere: false,
            expected: &["vpcId"],
        },
        Row {
            case: "one subnet in every zone the Region publishes",
            zones: &["us-west-2a", "us-west-2b", "us-west-2c", "us-west-2d"],
            other_vpc_zones: &[],
            service_access_elsewhere: false,
            expected: &["vpcId"],
        },
        Row {
            // The rule is scoped to the VPC the environment is deployed into, so another
            // VPC of the same account spread over two zones is no failure at all.
            case: "a single-zone VPC beside another VPC spread over two zones",
            zones: &["us-west-2a"],
            other_vpc_zones: &["us-west-2b", "us-west-2c"],
            service_access_elsewhere: false,
            expected: &[],
        },
        Row {
            // Two preconditions of the same request broken at once, reported together.
            case: "a two-zone VPC whose service access subnet belongs to another VPC",
            zones: &["us-west-2a", "us-west-2b"],
            other_vpc_zones: &["us-west-2d"],
            service_access_elsewhere: true,
            expected: &["serviceAccessSubnetId", "vpcId"],
        },
    ];

    for row in rows {
        // A fresh emulator per row, so "nothing was created" is exact and the network
        // under test is exactly the one this row built.
        let router = emulator();
        let case = row.case;
        let vpc_id = create_vpc(&router, case, VPC_CIDR).await;
        let mut subnet_ids = Vec::new();
        for (index, zone) in row.zones.iter().enumerate() {
            subnet_ids.push(
                create_subnet(&router, case, &vpc_id, &subnet_cidr(VPC_CIDR, index), zone).await,
            );
        }
        let mut other_subnet_ids = Vec::new();
        if !row.other_vpc_zones.is_empty() {
            let other_vpc_id = create_vpc(&router, case, OTHER_VPC_CIDR).await;
            for (index, zone) in row.other_vpc_zones.iter().enumerate() {
                other_subnet_ids.push(
                    create_subnet(
                        &router,
                        case,
                        &other_vpc_id,
                        &subnet_cidr(OTHER_VPC_CIDR, index),
                        zone,
                    )
                    .await,
                );
            }
        }
        let service_access_subnet_id = if row.service_access_elsewhere {
            other_subnet_ids
                .first()
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: the row registers no other subnet"))
        } else {
            subnet_ids
                .first()
                .cloned()
                .unwrap_or_else(|| panic!("case {case:?}: the row registers no subnet"))
        };

        let request = json!({
            "vpcId": vpc_id,
            "serviceAccessSubnetId": service_access_subnet_id,
            "vcfVersion": "VCF-5.2.1",
            "termsAccepted": true,
            "initialVlans": vlans_with_prefix(VLAN_PREFIX_LEN),
        });
        let (status, body) = call(&router, "CreateEnvironment", &request).await;

        if row.expected.is_empty() {
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} ({}) {body}",
                error_type(&body)
            );
            // The premise the acceptance rests on, read back through the service: every
            // VLAN of the environment reports the ONE zone the VPC's subnets are in.
            let environment_id = body["environment"]["environmentId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no environmentId in {body}"))
                .to_string();
            poll_environment_created(&router, case, &environment_id).await;
            let (status, listed) = call(
                &router,
                "ListEnvironmentVlans",
                &json!({ "environmentId": environment_id }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: ListEnvironmentVlans expected 200, got {status} {listed}"
            );
            let vlans = listed["environmentVlans"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case:?}: no environmentVlans in {listed}"))
                .clone();
            assert_eq!(
                vlans.len(),
                10,
                "case {case:?}: expected the ten VLANs of the environment, got {vlans:?}"
            );
            let zone = row.zones[0];
            for vlan in &vlans {
                assert_eq!(
                    vlan["availabilityZone"],
                    json!(zone),
                    "case {case:?}: expected every VLAN in the VPC's single zone \
                     {zone:?}, got {}",
                    vlan["availabilityZone"]
                );
            }
            continue;
        }

        assert_aggregated_refusal(case, status, &body, row.expected);
        if row.expected.contains(&"vpcId") {
            // The clause names the VPC the request gave and the zones the account's EC2
            // store holds its subnets in, in order and without repetition.
            let mut zones: Vec<&str> = row.zones.to_vec();
            zones.sort_unstable();
            zones.dedup();
            let expected_clause = MULTI_ZONE_VPC_CLAUSE
                .replace("<vpcId>", &vpc_id)
                .replace("<zones>", &zones.join(", "));
            let stated = clause_for(&body, "vpcId");
            assert_eq!(
                stated, expected_clause,
                "case {case:?}: expected the vpcId clause {expected_clause:?}, got \
                 {stated:?}"
            );
        }
        assert_eq!(
            environment_count(&router).await,
            0,
            "case {case:?}: a refused create must not persist an environment"
        );
    }
}

/// The `fieldList` sentence stated for `member` in a refusal body.
fn clause_for(body: &Value, member: &str) -> String {
    body["fieldList"]
        .as_array()
        .unwrap_or_else(|| panic!("no fieldList in {body}"))
        .iter()
        .find(|entry| entry["name"] == json!(member))
        .and_then(|entry| entry["message"].as_str())
        .unwrap_or_else(|| panic!("no {member} entry in {body}"))
        .to_string()
}

/// An emulator whose engine the test keeps — Amazon EVS and Amazon EC2 over one shared
/// store, the way [`emulator`] mounts them.
///
/// The rows below need subnet records that state their zone ONE way only, which
/// `CreateSubnet` cannot make (it records a subnet's zone name and that zone's id
/// together), so they are written straight into the account's own EC2 store.
fn emulator_holding_its_engine() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These tests exercise behaviour, not signing: every request below is unsigned.
    router.set_request_authentication(false);
    crate::premium_support_entitlement::grant_premium_support(&engine);
    router.register_service(
        service_com_amazonaws_evs_amazonelasticvmwareservice::EmulatedService::new(engine.clone()),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        engine.clone(),
    ));
    (router, engine)
}

/// How one subnet record of a row states the zone it is in: by zone name, by zone id, or
/// not at all.
#[derive(Debug, Clone, Copy)]
enum StatedZone {
    /// The record carries `availabilityZone` only — the zone's name.
    Name(&'static str),
    /// It carries `availabilityZoneId` only — the id EC2 publishes for that zone name.
    IdOf(&'static str),
    /// It carries neither, so it states no zone at all.
    Neither,
}

impl StatedZone {
    /// The zone this record names in a refusal clause, as the record spells it — `None`
    /// for a record that states no zone, which names none.
    fn stated(self) -> Option<String> {
        match self {
            StatedZone::Name(zone_name) => Some(zone_name.to_string()),
            StatedZone::IdOf(zone_name) => ec2::state::zone_id_for_zone_name(zone_name),
            StatedZone::Neither => None,
        }
    }
}

/// Write one subnet of `vpc_id` into the account's own EC2 store, stating its zone the way
/// `zone` says and taking a block high in the VPC's range, clear of every VLAN block.
fn insert_subnet_stating(
    engine: &engine::InMemoryEngine,
    vpc_id: &str,
    index: usize,
    zone: StatedZone,
) -> String {
    let ec2_state = ec2::state::service_state(engine)
        .expect("the in-memory engine carries the account's EC2 store");
    let mut store = ec2_state.lock();
    let subnet_id = store.next_id("subnet");
    let (availability_zone, availability_zone_id) = match zone {
        StatedZone::Name(zone_name) => (Some(zone_name.to_string()), None),
        StatedZone::IdOf(zone_name) => (None, ec2::state::zone_id_for_zone_name(zone_name)),
        StatedZone::Neither => (None, None),
    };
    store.subnets.insert(
        subnet_id.clone(),
        ec2::ops::types::Subnet {
            subnet_id: Some(subnet_id.clone()),
            vpc_id: Some(vpc_id.to_string()),
            state: Some(ec2::state::SUBNET_STATE_AVAILABLE.to_string()),
            cidr_block: Some(subnet_cidr(VPC_CIDR, index)),
            availability_zone,
            availability_zone_id,
            ..Default::default()
        },
    );
    subnet_id
}

/// One row of the stated-zone table.
struct StatedZoneRow {
    /// The case, named in every assertion.
    case: &'static str,
    /// How each subnet of the VPC states its zone. The FIRST is the service access
    /// subnet.
    stated: &'static [StatedZone],
    /// The `fieldList` members the refusal must name — empty for an accepted row.
    expected: &'static [&'static str],
}

#[tokio::test]
async fn two_subnets_are_two_zones_only_when_they_state_two_zones() {
    // A zone's name and its id are the same derived pair (EC2's own
    // `zone_id_for_zone_name`), so whether a VPC is single-zone cannot depend on which of
    // the two each of its subnet records happens to carry.
    let rows: &[StatedZoneRow] = &[
        StatedZoneRow {
            case: "one subnet stating a zone name and one stating that zone's id",
            stated: &[StatedZone::Name("us-west-2a"), StatedZone::IdOf("us-west-2a")],
            expected: &[],
        },
        StatedZoneRow {
            case: "one subnet stating a zone name and one stating ANOTHER zone's id",
            stated: &[StatedZone::Name("us-west-2a"), StatedZone::IdOf("us-west-2c")],
            expected: &["vpcId"],
        },
        StatedZoneRow {
            case: "two subnets stating two zones by id alone",
            stated: &[StatedZone::Name("us-west-2a"), StatedZone::IdOf("us-west-2b"), StatedZone::IdOf("us-west-2d")],
            expected: &["vpcId"],
        },
        StatedZoneRow {
            case: "a subnet that states no zone beside one that states a name",
            stated: &[StatedZone::Name("us-west-2a"), StatedZone::Neither],
            expected: &[],
        },
    ];

    for row in rows {
        let (router, engine) = emulator_holding_its_engine();
        let case = row.case;
        let vpc_id = create_vpc(&router, case, VPC_CIDR).await;
        let subnet_ids: Vec<String> = row
            .stated
            .iter()
            .enumerate()
            .map(|(index, zone)| insert_subnet_stating(&engine, &vpc_id, index, *zone))
            .collect();
        let service_access_subnet_id = subnet_ids
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the row states no subnet"));

        let request = json!({
            "vpcId": vpc_id,
            "serviceAccessSubnetId": service_access_subnet_id,
            "vcfVersion": "VCF-5.2.1",
            "termsAccepted": true,
            "initialVlans": vlans_with_prefix(VLAN_PREFIX_LEN),
        });
        let (status, body) = call(&router, "CreateEnvironment", &request).await;

        if row.expected.is_empty() {
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} ({}) {body}",
                error_type(&body)
            );
            assert_eq!(
                environment_count(&router).await,
                1,
                "case {case:?}: an accepted create must persist the environment it minted"
            );
            continue;
        }

        assert_aggregated_refusal(case, status, &body, row.expected);
        // The clause names the zones the VPC's subnets state, each as its own record
        // spells it, sorted and without repetition.
        let mut zones: Vec<String> = row.stated.iter().filter_map(|zone| zone.stated()).collect();
        zones.sort();
        zones.dedup();
        let expected_clause = MULTI_ZONE_VPC_CLAUSE
            .replace("<vpcId>", &vpc_id)
            .replace("<zones>", &zones.join(", "));
        let stated = clause_for(&body, "vpcId");
        assert_eq!(
            stated, expected_clause,
            "case {case:?}: expected the vpcId clause {expected_clause:?}, got {stated:?}"
        );
        assert_eq!(
            environment_count(&router).await,
            0,
            "case {case:?}: a refused create must not persist an environment"
        );
    }
}
