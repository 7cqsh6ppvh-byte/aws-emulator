// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHERE a firewall's subnets may sit: the VPC they have to be resources
//! of, and the Availability Zone each one occupies.
//!
//! RULE under test: every subnet a firewall holds a firewall endpoint in must be a subnet of
//! that firewall's own VPC and must belong to an Availability Zone no other subnet of the same
//! firewall occupies — "the public subnets to use for your Network Firewall firewalls. Each
//! subnet must belong to a different Availability Zone in the VPC"
//! (`smithy_query(query="doc",shape="CreateFirewallRequest",member="SubnetMappings")`). A
//! request breaking either half is refused with HTTP 400 `InvalidRequestException` and creates
//! and changes nothing — no firewall, no attachment, and no firewall endpoint in Amazon EC2 —
//! while a placement satisfying both is served with each attachment keyed by the zone its own
//! subnet belongs to. The rule holds on `CreateFirewall`, which places a firewall's first
//! subnets, and on `AssociateSubnets`, which adds more to one that exists.
//!
//! Every test mounts Amazon EC2 beside Network Firewall on one engine, exactly as the
//! assembled emulator mounts them: a VPC and a subnet are ITS resources, so which VPC a subnet
//! belongs to and which zone it is in are EC2's answers, and every id below is the one EC2
//! minted. Network Firewall is driven the way a client drives it, over the wire through the
//! same router the emulator boots.
//!
//! The tests are tables: each row is one input in the class the rule covers, and every
//! assertion names its row and the actual value.

use serde_json::{json, Value};

use crate::harness::{
    availability_zones, error_code, error_message, string_at, Harness, NOT_FOUND_MESSAGE,
};

/// The modelled error a request naming a resource it may not reference is refused with
/// (`smithy_query(query="shape",shape="InvalidRequestException")`: client error, HTTP 400).
const INVALID_REQUEST: &str = "InvalidRequestException";

/// The error a read naming a firewall this service does not hold is refused with.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// What a subnet outside the firewall's own VPC is refused with, verbatim: fixed text for this
/// error class, carrying nothing from the request.
const NOT_IN_VPC: &str = "Given subnet(s) is/are not from the given VPC";

/// The stem of what a second subnet of one Availability Zone is refused with; the subnets that
/// share the zone follow it in this service's parameter brackets.
const DUPLICATE_ZONE_STEM: &str = "availability zone subnet(s) cannot be mapped more than one \
                                   per availability zone in a firewall";

/// The refusal message naming `subnet_ids`, built the way the service builds it.
fn duplicate_zone(subnet_ids: &[&str]) -> String {
    format!(
        "{DUPLICATE_ZONE_STEM}, parameter: [{named}]",
        named = subnet_ids.join(", ")
    )
}

/// One subnet of a fixture network: the id Amazon EC2 minted and the Availability Zone EC2
/// placed it in.
#[derive(Debug, Clone)]
struct Placed {
    subnet_id: String,
    zone: String,
}

/// One VPC of the account carrying one subnet per entry of `subnets`, each `(cidr, zone index)`
/// placed in that zone of the Region, created through Amazon EC2's own API.
async fn network(
    ec2: &::aws_sdk_ec2::Client,
    case: &str,
    vpc_cidr: &str,
    subnets: &[(&str, usize)],
) -> (String, Vec<Placed>) {
    let created = ec2
        .create_vpc()
        .cidr_block(vpc_cidr)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: EC2 must create {vpc_cidr}: {error:?}"));
    let vpc_id = created
        .vpc()
        .and_then(::aws_sdk_ec2::types::Vpc::vpc_id)
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc must report the VPC it minted"))
        .to_string();

    let zones = availability_zones(ec2, case).await;
    let mut placed = Vec::with_capacity(subnets.len());
    for (cidr, zone_index) in subnets {
        let zone = zones.get(*zone_index).unwrap_or_else(|| {
            panic!("case {case:?}: expected a zone at index {zone_index} among {zones:?}")
        });
        let created = ec2
            .create_subnet()
            .vpc_id(&vpc_id)
            .cidr_block(*cidr)
            .availability_zone(zone)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: EC2 must create the subnet {cidr} in {zone}: {error:?}")
            });
        let subnet = created
            .subnet()
            .unwrap_or_else(|| panic!("case {case:?}: CreateSubnet must report the subnet"));
        placed.push(Placed {
            subnet_id: subnet
                .subnet_id()
                .unwrap_or_else(|| panic!("case {case:?}: the subnet must carry its id"))
                .to_string(),
            zone: subnet
                .availability_zone()
                .unwrap_or_else(|| panic!("case {case:?}: the subnet must carry its zone"))
                .to_string(),
        });
    }
    (vpc_id, placed)
}

/// Ask `CreateFirewall` for a firewall named `name` on `subnet_ids` of `vpc_id`, through a
/// policy created for it, and answer the raw response (status and body).
async fn create_firewall(
    harness: &Harness,
    name: &str,
    vpc_id: &str,
    subnet_ids: &[String],
) -> (u16, Value) {
    let policy_arn = harness.shared_policy(&format!("{name}-policy")).await;
    let mappings: Vec<Value> = subnet_ids
        .iter()
        .map(|subnet_id| json!({ "SubnetId": subnet_id }))
        .collect();
    harness
        .call(
            "CreateFirewall",
            &json!({
                "FirewallName": name,
                "FirewallPolicyArn": policy_arn,
                "VpcId": vpc_id,
                "SubnetMappings": mappings,
            }),
        )
        .await
}

/// The subnet each attachment of a response sits in, keyed by the Availability Zone the
/// response keys that attachment by.
fn attachments_by_zone(body: &Value) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = body["FirewallStatus"]["SyncStates"]
        .as_object()
        .unwrap_or_else(|| panic!("expected SyncStates in {body:?}"))
        .iter()
        .map(|(zone, sync_state)| {
            (
                zone.clone(),
                string_at(sync_state, &["Attachment", "SubnetId"]).to_string(),
            )
        })
        .collect();
    rows.sort();
    rows
}

/// The VPC endpoint ids Amazon EC2 holds in `vpc_id`.
async fn endpoints_in_vpc(ec2: &::aws_sdk_ec2::Client, case: &str, vpc_id: &str) -> Vec<String> {
    let by_vpc = ::aws_sdk_ec2::types::Filter::builder()
        .name("vpc-id")
        .values(vpc_id.to_string())
        .build();
    let described = ec2
        .describe_vpc_endpoints()
        .filters(by_vpc)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: EC2 must describe the endpoints of {vpc_id}: {error:?}")
        });
    described
        .vpc_endpoints()
        .iter()
        .map(|endpoint| endpoint.vpc_endpoint_id().unwrap_or_default().to_string())
        .collect()
}

/// Which subnets of the two fixture networks a row puts in its `SubnetMappings`, as indexes
/// into the firewall's own VPC (`Own`) and into the other VPC (`Other`).
#[derive(Debug, Clone, Copy)]
enum Pick {
    Own(usize),
    Other(usize),
}

/// What a row expects to be refused with.
#[derive(Debug, Clone, Copy)]
enum Refusal {
    /// At least one named subnet is a resource of another VPC: fixed text naming nothing.
    NotInVpc,
    /// Two subnets fall in one Availability Zone: the message names them, the one already
    /// holding the zone first.
    DuplicateZone(&'static [Pick]),
}

/// RULE: `CreateFirewall` refuses a subnet of another VPC and a second subnet of one
/// Availability Zone, and creates nothing for either; the same call for subnets of its own VPC
/// in zones of their own is served and keys each attachment by its subnet's zone.
///
/// The table spans both halves of the rule and varies where in the list the offending subnet
/// sits, how many subnets the request carries, and which zone is doubled: a lone foreign
/// subnet, a foreign subnet after an own one, two subnets of one zone, three subnets whose
/// last repeats the first's zone, three subnets whose last repeats the second's zone — and,
/// as controls, one subnet and three subnets each in a zone of their own.
#[tokio::test]
async fn create_holds_every_subnet_to_the_firewall_vpc_and_to_its_own_zone() {
    struct Case {
        name: &'static str,
        /// The CIDR of the firewall's own VPC, which every `own` subnet sits inside.
        own_cidr: &'static str,
        /// The subnets of the firewall's own VPC: `(cidr, zone index)`.
        own: &'static [(&'static str, usize)],
        /// The CIDR of the OTHER VPC, which every `other` subnet sits inside.
        other_cidr: &'static str,
        /// The subnets of the OTHER VPC, built the same way.
        other: &'static [(&'static str, usize)],
        /// What the request's `SubnetMappings` name, in order.
        mappings: &'static [Pick],
        /// What the refusal must read — `None` where the request must be served.
        refused: Option<Refusal>,
    }
    let cases = [
        Case {
            name: "foreign-subnet-alone",
            own_cidr: "10.11.0.0/16",
            own: &[("10.11.1.0/24", 0)],
            other_cidr: "10.12.0.0/16",
            other: &[("10.12.1.0/24", 0)],
            mappings: &[Pick::Other(0)],
            refused: Some(Refusal::NotInVpc),
        },
        Case {
            name: "foreign-subnet-after-own",
            own_cidr: "10.13.0.0/16",
            own: &[("10.13.1.0/24", 0)],
            other_cidr: "10.14.0.0/16",
            other: &[("10.14.1.0/24", 1)],
            mappings: &[Pick::Own(0), Pick::Other(0)],
            refused: Some(Refusal::NotInVpc),
        },
        Case {
            name: "two-subnets-one-zone",
            own_cidr: "10.15.0.0/16",
            own: &[("10.15.1.0/24", 0), ("10.15.2.0/24", 0)],
            other_cidr: "10.16.0.0/16",
            other: &[],
            mappings: &[Pick::Own(0), Pick::Own(1)],
            refused: Some(Refusal::DuplicateZone(&[Pick::Own(0), Pick::Own(1)])),
        },
        Case {
            name: "third-subnet-repeats-the-first-zone",
            own_cidr: "10.17.0.0/16",
            own: &[
                ("10.17.1.0/24", 0),
                ("10.17.2.0/24", 1),
                ("10.17.3.0/24", 0),
            ],
            other_cidr: "10.18.0.0/16",
            other: &[],
            mappings: &[Pick::Own(0), Pick::Own(1), Pick::Own(2)],
            refused: Some(Refusal::DuplicateZone(&[Pick::Own(0), Pick::Own(2)])),
        },
        Case {
            name: "third-subnet-repeats-the-second-zone",
            own_cidr: "10.19.0.0/16",
            own: &[
                ("10.19.1.0/24", 0),
                ("10.19.2.0/24", 1),
                ("10.19.3.0/24", 1),
            ],
            other_cidr: "10.20.0.0/16",
            other: &[],
            mappings: &[Pick::Own(0), Pick::Own(1), Pick::Own(2)],
            refused: Some(Refusal::DuplicateZone(&[Pick::Own(1), Pick::Own(2)])),
        },
        Case {
            name: "one-subnet-of-its-own-vpc",
            own_cidr: "10.21.0.0/16",
            own: &[("10.21.1.0/24", 1)],
            other_cidr: "10.22.0.0/16",
            other: &[("10.22.1.0/24", 0)],
            mappings: &[Pick::Own(0)],
            refused: None,
        },
        Case {
            name: "three-subnets-three-zones",
            own_cidr: "10.23.0.0/16",
            own: &[
                ("10.23.1.0/24", 0),
                ("10.23.2.0/24", 1),
                ("10.23.3.0/24", 2),
            ],
            other_cidr: "10.24.0.0/16",
            other: &[],
            mappings: &[Pick::Own(0), Pick::Own(1), Pick::Own(2)],
            refused: None,
        },
    ];

    for case in cases {
        let harness = Harness::with_ec2();
        let ec2 = harness.ec2();
        let (own_vpc, own) = network(&ec2, case.name, case.own_cidr, case.own).await;
        let (other_vpc, other) = network(&ec2, case.name, case.other_cidr, case.other).await;
        let picked = |pick: Pick| -> Placed {
            match pick {
                Pick::Own(index) => own[index].clone(),
                Pick::Other(index) => other[index].clone(),
            }
        };
        let mapped: Vec<Placed> = case.mappings.iter().copied().map(picked).collect();
        let subnet_ids: Vec<String> = mapped
            .iter()
            .map(|placed| placed.subnet_id.clone())
            .collect();

        let (status, body) = create_firewall(&harness, case.name, &own_vpc, &subnet_ids).await;

        let Some(refused) = case.refused else {
            assert_eq!(
                status, 200,
                "case {name:?}: expected the placement to be served, got HTTP {status} with \
                 {body:?}",
                name = case.name
            );
            let expected: Vec<(String, String)> = {
                let mut rows: Vec<(String, String)> = mapped
                    .iter()
                    .map(|placed| (placed.zone.clone(), placed.subnet_id.clone()))
                    .collect();
                rows.sort();
                rows
            };
            let reported = attachments_by_zone(&body);
            assert_eq!(
                reported, expected,
                "case {name:?}: expected each attachment keyed by its own subnet's zone, got \
                 {reported:?}",
                name = case.name
            );
            continue;
        };

        let expected_message = match refused {
            Refusal::NotInVpc => NOT_IN_VPC.to_string(),
            Refusal::DuplicateZone(sharing) => {
                let named: Vec<Placed> = sharing.iter().copied().map(picked).collect();
                let ids: Vec<&str> = named
                    .iter()
                    .map(|placed| placed.subnet_id.as_str())
                    .collect();
                duplicate_zone(&ids)
            }
        };
        assert_eq!(
            (
                status,
                error_code(&body).as_str(),
                error_message(&body).as_str()
            ),
            (400, INVALID_REQUEST, expected_message.as_str()),
            "case {name:?}: expected the placement to be refused, got HTTP {status} with \
             {body:?}",
            name = case.name
        );

        // Nothing was created: the name resolves nowhere and no firewall endpoint was left
        // behind in either VPC.
        let (read_status, read) = harness
            .call("DescribeFirewall", &json!({ "FirewallName": case.name }))
            .await;
        assert_eq!(
            (
                read_status,
                error_code(&read).as_str(),
                error_message(&read).as_str()
            ),
            (400, NOT_FOUND, NOT_FOUND_MESSAGE),
            "case {name:?}: expected no firewall to have been created, the read answered HTTP \
             {read_status} with {read:?}",
            name = case.name
        );
        for vpc_id in [&own_vpc, &other_vpc] {
            let held = endpoints_in_vpc(&ec2, case.name, vpc_id).await;
            assert_eq!(
                held,
                Vec::<String>::new(),
                "case {name:?}: expected the refusal to instantiate no endpoint in {vpc_id}, \
                 EC2 holds {held:?}",
                name = case.name
            );
        }
    }
}

/// RULE (the same rule on the operation that grows a firewall's placement): `AssociateSubnets`
/// refuses a subnet of another VPC and a subnet in a zone the firewall already holds an
/// endpoint in, leaves the mapping set exactly as it was, and serves the identical call for a
/// subnet of the firewall's VPC in a free zone — keyed by that subnet's own zone.
///
/// The table spans both halves of the rule and the shape of the request: a foreign subnet
/// alone, a foreign subnet beside an acceptable one, a subnet in the zone the firewall's first
/// subnet holds, and the control that is served.
#[tokio::test]
async fn association_holds_every_added_subnet_to_the_same_rule() {
    struct Case {
        name: &'static str,
        /// What the association names, in order.
        mappings: &'static [Pick],
        /// What the refusal must read — `None` where the association must be served.
        refused: Option<Refusal>,
    }
    let cases = [
        Case {
            name: "foreign-subnet-alone",
            mappings: &[Pick::Other(0)],
            refused: Some(Refusal::NotInVpc),
        },
        Case {
            name: "foreign-subnet-after-free-zone",
            mappings: &[Pick::Own(1), Pick::Other(0)],
            refused: Some(Refusal::NotInVpc),
        },
        Case {
            name: "subnet-in-the-zone-already-held",
            mappings: &[Pick::Own(2)],
            refused: Some(Refusal::DuplicateZone(&[Pick::Own(0), Pick::Own(2)])),
        },
        Case {
            name: "subnet-in-a-free-zone",
            mappings: &[Pick::Own(1)],
            refused: None,
        },
    ];

    for case in cases {
        let harness = Harness::with_ec2();
        let ec2 = harness.ec2();
        // Subnet 0 is the firewall's first mapping; subnet 1 sits in a zone of its own and
        // subnet 2 shares subnet 0's zone.
        let (own_vpc, own) = network(
            &ec2,
            case.name,
            "10.30.0.0/16",
            &[
                ("10.30.1.0/24", 0),
                ("10.30.2.0/24", 1),
                ("10.30.3.0/24", 0),
            ],
        )
        .await;
        let (_, other) = network(&ec2, case.name, "10.31.0.0/16", &[("10.31.1.0/24", 1)]).await;
        let picked = |pick: Pick| -> Placed {
            match pick {
                Pick::Own(index) => own[index].clone(),
                Pick::Other(index) => other[index].clone(),
            }
        };

        let (status, created) =
            create_firewall(&harness, case.name, &own_vpc, &[own[0].subnet_id.clone()]).await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected the firewall to be created, got HTTP {status} with \
             {created:?}",
            name = case.name
        );

        let mapped: Vec<Placed> = case.mappings.iter().copied().map(picked).collect();
        let mappings: Vec<Value> = mapped
            .iter()
            .map(|placed| json!({ "SubnetId": placed.subnet_id }))
            .collect();
        let (status, body) = harness
            .call(
                "AssociateSubnets",
                &json!({ "FirewallName": case.name, "SubnetMappings": mappings }),
            )
            .await;

        let expected_mappings: Vec<String> = match case.refused {
            Some(refused) => {
                let expected_message = match refused {
                    Refusal::NotInVpc => NOT_IN_VPC.to_string(),
                    Refusal::DuplicateZone(sharing) => {
                        let named: Vec<Placed> = sharing.iter().copied().map(picked).collect();
                        let ids: Vec<&str> = named
                            .iter()
                            .map(|placed| placed.subnet_id.as_str())
                            .collect();
                        duplicate_zone(&ids)
                    }
                };
                assert_eq!(
                    (
                        status,
                        error_code(&body).as_str(),
                        error_message(&body).as_str()
                    ),
                    (400, INVALID_REQUEST, expected_message.as_str()),
                    "case {name:?}: expected the association to be refused, got HTTP {status} \
                     with {body:?}",
                    name = case.name
                );
                vec![own[0].subnet_id.clone()]
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {name:?}: expected the association to be served, got HTTP {status} \
                     with {body:?}",
                    name = case.name
                );
                let mut ids = vec![own[0].subnet_id.clone()];
                ids.extend(mapped.iter().map(|placed| placed.subnet_id.clone()));
                ids
            }
        };

        let described = harness
            .ok("DescribeFirewall", &json!({ "FirewallName": case.name }))
            .await;
        let held: Vec<String> = described["Firewall"]["SubnetMappings"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {name:?}: expected SubnetMappings in {described:?}",
                    name = case.name
                )
            })
            .iter()
            .map(|mapping| string_at(mapping, &["SubnetId"]).to_string())
            .collect();
        assert_eq!(
            held, expected_mappings,
            "case {name:?}: expected the firewall to carry exactly the subnets the rule \
             admits, it carries {held:?}",
            name = case.name
        );

        // Whatever the association answered, every attachment the firewall holds is keyed by
        // the zone of the subnet it is in.
        let zone_of: ::std::collections::HashMap<&str, &str> = own
            .iter()
            .chain(other.iter())
            .map(|placed| (placed.subnet_id.as_str(), placed.zone.as_str()))
            .collect();
        let mut expected: Vec<(String, String)> = expected_mappings
            .iter()
            .map(|subnet_id| {
                (
                    zone_of
                        .get(subnet_id.as_str())
                        .unwrap_or_else(|| {
                            panic!(
                                "case {name:?}: expected a zone for {subnet_id}",
                                name = case.name
                            )
                        })
                        .to_string(),
                    subnet_id.clone(),
                )
            })
            .collect();
        expected.sort();
        let reported = attachments_by_zone(&described);
        assert_eq!(
            reported, expected,
            "case {name:?}: expected each attachment keyed by its own subnet's zone, got \
             {reported:?}",
            name = case.name
        );
    }
}
