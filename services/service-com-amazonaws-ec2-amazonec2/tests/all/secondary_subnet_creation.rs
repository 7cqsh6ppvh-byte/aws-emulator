// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `CreateSecondarySubnet`, driven over the wire the service actually
//! speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=CreateSecondarySubnet`, answered with XML (README.md / OPERATIONS.md "Wire
//! protocol"). ec2Query is selected by the `ec2` signing name in the request's SigV4
//! credential scope, so every call here carries one.
//!
//! The rule under test: the create MINTS one secondary subnet in the secondary network the
//! request names, out of the CIDR block of each family and the ONE Availability Zone it
//! names, and answers it as the store then holds it — `create-in-progress` with its blocks
//! `associating`, reaching `create-complete` with them `associated` one clock-owed span later
//! without anybody asking. A block of a size outside the one its family publishes, a block
//! that overlaps one already in the network, a parameter the network's type does not take and
//! a zone the Region does not have are each refused rather than stored.
//!
//! Every table row is a distinct input along what that generalises over — which family the
//! block belongs to, which size inside the published range, which side of the zone the
//! request names it by, how many tags, whether a `ClientToken` or a `DryRun` is carried, and
//! which type the owning network is — so no single recorded request is the specification.
//! Each subnet is read back through `DescribeSecondarySubnets`, the implemented reader of
//! this resource, so what the create answered and what the store holds cannot drift apart.

use std::time::{Duration, Instant};

use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, SECONDARY_NETWORK_TYPE_RDMA, SecondaryNetworkSpec,
    availability_zones_in_region,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{error_code, error_message, indexed, tag_specification};

/// The Region every call here is signed for, and the Region the created subnets' ARNs name.
const REGION: &str = "us-east-1";

/// The state a subnet this create answers with, and the state of its CIDR block associations
/// while it is in it: the `SecondarySubnetState` and
/// `SecondarySubnetCidrBlockAssociationState` members
/// (`smithy_query(query="shape",shape="SecondarySubnetState")`) written out here rather than
/// imported, so a change to the service's own constants fails this suite instead of following
/// it.
const CREATE_IN_PROGRESS: &str = "create-in-progress";
const ASSOCIATING: &str = "associating";

/// The same pair once the creation the clock owed has finished.
const CREATE_COMPLETE: &str = "create-complete";
const ASSOCIATED: &str = "associated";

/// The code a CIDR block of a size the resource does not permit is refused with.
const CODE_RANGE: &str = "InvalidSecondarySubnet.Range";

/// The code a CIDR block that overlaps one already in the network is refused with.
const CODE_CONFLICT: &str = "InvalidSecondarySubnet.Conflict";

/// The codes the generic parameter refusals of this operation carry.
const CODE_INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";
const CODE_INVALID_PARAMETER_COMBINATION: &str = "InvalidParameterCombination";
const CODE_MISSING_PARAMETER: &str = "MissingParameter";

/// The code a request naming a secondary network id the account holds none for is refused
/// with, and the one a value that is not such an id at all gets before any lookup.
const CODE_NETWORK_NOT_FOUND: &str = "InvalidSecondaryNetworkId.NotFound";
const CODE_NETWORK_MALFORMED: &str = "InvalidSecondaryNetworkId.Malformed";

/// The code a delete of a network that still holds a secondary subnet is refused with.
const CODE_DEPENDENCY_VIOLATION: &str = "DependencyViolation";

/// The published sizes of a secondary subnet's CIDR block, by family: "For an IPv4 CIDR
/// block, the allowed size is between /28 netmask and /12 netmask. For an IPv6 CIDR block,
/// the allowed size is between /44 netmask and /64 netmask" (`CreateSecondarySubnet`).
/// Written out here for the same reason the states above are.
const IPV4_SIZES: (u8, u8) = (12, 28);
const IPV6_SIZES: (u8, u8) = (44, 64);

/// How long a clock-owed move is given to fall due before this suite calls it stuck.
///
/// GENEROUS on purpose: the span itself is the service's own, and nothing here asserts on
/// how long it took — the poll below waits for the CONDITION, so a loaded host only makes it
/// go round more often.
const TRANSITION_DEADLINE: Duration = Duration::from_secs(30);

/// One form parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// One `CreateSecondarySubnet` call carrying `params`, as its HTTP status and XML body.
async fn create(router: &MultiServiceRouter, params: &[(String, String)]) -> (u16, String) {
    super::ec2_query::call(router, REGION, "CreateSecondarySubnet", params).await
}

/// One `DescribeSecondarySubnets` call carrying `params`, as its HTTP status and XML body.
async fn describe(router: &MultiServiceRouter, params: &[(String, String)]) -> (u16, String) {
    super::ec2_query::call(router, REGION, "DescribeSecondarySubnets", params).await
}

/// Create one secondary network over the wire and answer its id, so every subnet here
/// belongs to a network the store really holds. `params` carries the members the type under
/// test takes.
///
/// The network is waited out to `create-complete` before it is handed back: a subnet is
/// created in a network that has finished being created, so every network here is one.
async fn create_network(
    router: &MultiServiceRouter,
    case: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) =
        super::ec2_query::call(router, REGION, "CreateSecondaryNetwork", params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 creating the secondary network, \
         got {status} with body {body}"
    );
    let network_id = super::ec2_query::element(&body, "secondaryNetworkId")
        .unwrap_or_else(|| panic!("case {case:?}: no <secondaryNetworkId> in {body}"));
    poll_network_until_complete(router, case, &network_id).await;
    network_id
}

/// Wait until the secondary network `network_id` has finished being created.
///
/// The WAIT is for the condition, never for a span: the network is looked at again until it
/// is `create-complete` or [`TRANSITION_DEADLINE`] passes, so nothing here depends on how
/// fast the host runs.
async fn poll_network_until_complete(router: &MultiServiceRouter, case: &str, network_id: &str) {
    let deadline = Instant::now() + TRANSITION_DEADLINE;
    loop {
        let (status, body) = super::ec2_query::call(
            router,
            REGION,
            "DescribeSecondaryNetworks",
            &indexed("SecondaryNetworkId", &[network_id]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 describing {network_id}, \
             got {status} with body {body}"
        );
        let document = super::wire::document(case, &body);
        let node = document
            .descendants()
            .find(|node| {
                node.is_element() && super::wire::child(*node, "secondaryNetworkId").is_some()
            })
            .unwrap_or_else(|| {
                panic!("case {case:?}: no secondary network (<secondaryNetworkId>) in {body}")
            });
        let state = super::wire::child_text(node, "state").unwrap_or_default();
        if state == CREATE_COMPLETE {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {network_id} to reach {CREATE_COMPLETE:?}, \
             it is still {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// An `rdma` secondary network holding `ipv4_cidr_block` — the type whose subnets carry IPv4
/// blocks ("required for `rdma` secondary networks",
/// `CreateSecondaryNetworkRequest$Ipv4CidrBlock`).
async fn rdma_network(router: &MultiServiceRouter, case: &str, ipv4_cidr_block: &str) -> String {
    create_network(
        router,
        case,
        &[
            p("NetworkType", "rdma"),
            p("Ipv4CidrBlock", ipv4_cidr_block),
        ],
    )
    .await
}

/// A `virtual-edge` secondary network in `zone_name` — the only type whose subnets may carry
/// an IPv6 block ("supported only for `virtual-edge` secondary networks",
/// `CreateSecondarySubnetRequest$Ipv6CidrBlock`).
async fn virtual_edge_network(
    router: &MultiServiceRouter,
    case: &str,
    zone_name: &str,
) -> String {
    create_network(
        router,
        case,
        &[
            p("NetworkType", "virtual-edge"),
            p("VlanMode", "access"),
            p("AvailabilityZone", zone_name),
        ],
    )
    .await
}

/// One CIDR block association a response reports: its id, its block and its state.
#[derive(Debug, PartialEq, Eq)]
struct Association {
    association_id: String,
    cidr_block: String,
    state: String,
}

/// The one secondary subnet a response carries, read from the TREE so the subnet's own
/// `<state>` is never confused with an association's.
#[derive(Debug)]
struct Reported {
    id: String,
    arn: String,
    network_id: String,
    network_type: String,
    owner_id: String,
    zone_name: String,
    zone_id: String,
    state: String,
    ipv4: Vec<Association>,
    ipv6: Vec<Association>,
    tags: Vec<(String, String)>,
}

/// The subnet `body` reports, or a panic naming the case.
fn reported(case: &str, body: &str) -> Reported {
    let document = super::wire::document(case, body);
    let node = document
        .descendants()
        .find(|node| {
            node.is_element() && super::wire::child(*node, "secondarySubnetId").is_some()
        })
        .unwrap_or_else(|| {
            panic!("case {case:?}: no secondary subnet (<secondarySubnetId>) in {body}")
        });
    let text = |name: &str| super::wire::child_text(node, name).unwrap_or_default();
    let associations = |set: &str, block: &str| {
        super::wire::set_items(node, set)
            .into_iter()
            .map(|item| Association {
                association_id: super::wire::child_text(item, "associationId")
                    .unwrap_or_default(),
                cidr_block: super::wire::child_text(item, block).unwrap_or_default(),
                state: super::wire::child_text(item, "state").unwrap_or_default(),
            })
            .collect::<Vec<_>>()
    };
    let tags = super::wire::set_items(node, "tagSet")
        .into_iter()
        .map(|item| {
            (
                super::wire::child_text(item, "key").unwrap_or_default(),
                super::wire::child_text(item, "value").unwrap_or_default(),
            )
        })
        .collect();
    Reported {
        id: text("secondarySubnetId"),
        arn: text("secondarySubnetArn"),
        network_id: text("secondaryNetworkId"),
        network_type: text("secondaryNetworkType"),
        owner_id: text("ownerId"),
        zone_name: text("availabilityZone"),
        zone_id: text("availabilityZoneId"),
        state: text("state"),
        ipv4: associations("ipv4CidrBlockAssociationSet", "cidrBlock"),
        ipv6: associations("ipv6CidrBlockAssociationSet", "ipv6CidrBlock"),
        tags,
    }
}

/// The subnet `secondary_subnet_id` as `DescribeSecondarySubnets` reports it.
async fn described(router: &MultiServiceRouter, case: &str, secondary_subnet_id: &str) -> Reported {
    let (status, body) = describe(
        router,
        &indexed("SecondarySubnetId", &[secondary_subnet_id]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 describing {secondary_subnet_id}, \
         got {status} with body {body}"
    );
    reported(case, &body)
}

/// Wait until `secondary_subnet_id` has reached `state`, and answer it as the describe then
/// reports it.
///
/// The WAIT is for the condition, never for a span: the subnet is looked at again until it
/// holds or [`TRANSITION_DEADLINE`] passes, so nothing here depends on how fast the host
/// runs.
async fn poll_until_state(
    router: &MultiServiceRouter,
    case: &str,
    secondary_subnet_id: &str,
    state: &str,
) -> Reported {
    let deadline = Instant::now() + TRANSITION_DEADLINE;
    loop {
        let subnet = described(router, case, secondary_subnet_id).await;
        if subnet.state == state {
            return subnet;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {secondary_subnet_id} to reach {state:?}, \
             it is still {actual:?}",
            actual = subnet.state
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// An IPv4 block of prefix length `prefix`, based at `10.<ordinal>.0.0`, so two rows of one
/// table never ask for ranges that overlap. Only prefixes of /16 and longer are canonical
/// under this form, which is every block built with it.
fn ipv4_block(ordinal: u8, prefix: u8) -> String {
    format!("10.{ordinal}.0.0/{prefix}")
}

/// What one accepted create of this table asks for, beyond the network it creates into.
struct Accepted {
    case: &'static str,
    /// Whether the request names its zone by NAME (`AvailabilityZone`) or by id
    /// (`AvailabilityZoneId`) — the two sides of the one member pair.
    by_zone_id: bool,
    /// The zone of [`availability_zones_in_region`] the subnet is created in.
    zone_index: usize,
    /// The IPv4 block of the network the subnet is created in: a subnet's block is a range OF
    /// its network's, so every row's block sits inside this one.
    network_block: &'static str,
    /// The prefix length of the IPv4 block asked for: one inside the published range.
    prefix: u8,
    /// The IPv4 block asked for, of [`Accepted::prefix`] and in canonical form, so the block
    /// stored and the block asked for are the same string. No two rows overlap.
    block: &'static str,
    /// The tags the request assigns — none, one, several.
    tags: Vec<(&'static str, &'static str)>,
    /// The `ClientToken` the request carries, if any.
    client_token: Option<&'static str>,
}

/// Every accepted shape of the request, in one `rdma` network each: both sides of the zone
/// pair, each end and the middle of the published block size, and none, one and several tags
/// with and without a client token.
fn accepted_rows() -> Vec<Accepted> {
    vec![
        Accepted {
            case: "zone by name, smallest published block, no tags",
            by_zone_id: false,
            zone_index: 0,
            network_block: "10.16.0.0/12",
            prefix: IPV4_SIZES.1,
            block: "10.16.0.16/28",
            tags: Vec::new(),
            client_token: None,
        },
        Accepted {
            case: "zone by id, largest published block, one tag",
            by_zone_id: true,
            zone_index: 1,
            network_block: "10.32.0.0/12",
            prefix: IPV4_SIZES.0,
            block: "10.32.0.0/12",
            tags: vec![("Name", "fabric")],
            client_token: None,
        },
        Accepted {
            case: "zone by name, mid-range block, several tags and a token",
            by_zone_id: false,
            zone_index: 2,
            network_block: "10.48.0.0/12",
            prefix: 20,
            block: "10.52.16.0/20",
            tags: vec![("Name", "batch"), ("Owner", "TeamA")],
            client_token: Some("create-secondary-subnet-row-3"),
        },
    ]
}

/// Each accepted shape of the request mints one subnet in the named network, in the named
/// zone, out of the named block — reported as the store holds it, and read back identically
/// through `DescribeSecondarySubnets`.
#[tokio::test]
async fn each_accepted_request_shape_mints_the_subnet_it_describes() {
    let (router, _engine) = super::ec2_query::emulator();
    let zones = availability_zones_in_region(REGION);

    for row in accepted_rows() {
        let case = row.case;
        let zone = &zones[row.zone_index];
        let network_id = rdma_network(&router, case, row.network_block).await;
        let block = row.block.to_string();
        assert!(
            block.ends_with(&format!("/{}", row.prefix)),
            "case {case:?}: the row's block must be of the size the row names, got {block:?}"
        );

        let mut params = vec![
            p("SecondaryNetworkId", network_id.clone()),
            p("Ipv4CidrBlock", block.clone()),
        ];
        if row.by_zone_id {
            params.push(p("AvailabilityZoneId", zone.zone_id.clone()));
        } else {
            params.push(p("AvailabilityZone", zone.zone_name.clone()));
        }
        if !row.tags.is_empty() {
            params.extend(tag_specification("secondary-subnet", &row.tags));
        }
        if let Some(token) = row.client_token {
            params.push(p("ClientToken", token));
        }

        let (status, body) = create(&router, &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        let created = reported(case, &body);

        assert!(
            super::wire::is_long_id("secsub", &created.id),
            "case {case:?}: expected an issued secondary subnet id, got {id:?}",
            id = created.id
        );
        assert_eq!(
            created.arn,
            format!(
                "arn:aws:ec2:{REGION}:{account}:secondary-subnet/{id}",
                account = created.owner_id,
                id = created.id
            ),
            "case {case:?}: the ARN must name this subnet in this Region, got {arn:?}",
            arn = created.arn
        );
        assert_eq!(
            created.network_id, network_id,
            "case {case:?}: expected the subnet in {network_id}, got {actual:?}",
            actual = created.network_id
        );
        assert_eq!(
            created.network_type, "rdma",
            "case {case:?}: expected the network's own type, got {actual:?}",
            actual = created.network_type
        );
        // BOTH sides of the one zone are reported, whichever side the request named it by.
        assert_eq!(
            (created.zone_name.as_str(), created.zone_id.as_str()),
            (zone.zone_name.as_str(), zone.zone_id.as_str()),
            "case {case:?}: expected the zone named, got {actual:?}",
            actual = (&created.zone_name, &created.zone_id)
        );
        assert_eq!(
            created.state, CREATE_IN_PROGRESS,
            "case {case:?}: expected a subnet the clock still owes its creation, \
             got {actual:?}",
            actual = created.state
        );
        assert_eq!(
            created.ipv4.len(),
            1,
            "case {case:?}: expected one IPv4 association, got {actual:?}",
            actual = created.ipv4
        );
        let association = &created.ipv4[0];
        assert_eq!(
            association.cidr_block, block,
            "case {case:?}: expected the block asked for, got {actual:?}",
            actual = association.cidr_block
        );
        assert_eq!(
            association.state, ASSOCIATING,
            "case {case:?}: expected the block of a subnet being created to be associating, \
             got {actual:?}",
            actual = association.state
        );
        assert!(
            super::wire::is_long_id("secsub-cidr-assoc", &association.association_id),
            "case {case:?}: expected an issued association id, got {actual:?}",
            actual = association.association_id
        );
        assert!(
            created.ipv6.is_empty(),
            "case {case:?}: an rdma subnet carries no IPv6 association, got {actual:?}",
            actual = created.ipv6
        );
        let expected_tags: Vec<(String, String)> = row
            .tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        assert_eq!(
            created.tags, expected_tags,
            "case {case:?}: expected the tags assigned, got {actual:?}",
            actual = created.tags
        );
        // "Only returned if a client token was provided in the request"
        // (`CreateSecondarySubnetResult$ClientToken`).
        assert_eq!(
            super::ec2_query::element(&body, "clientToken").as_deref(),
            row.client_token,
            "case {case:?}: the response's clientToken must mirror the request's, in {body}"
        );

        // The clock owes the creation, and pays it without anybody asking.
        let settled = poll_until_state(&router, case, &created.id, CREATE_COMPLETE).await;
        assert_eq!(
            settled.ipv4,
            vec![Association {
                association_id: association.association_id.clone(),
                cidr_block: block.clone(),
                state: ASSOCIATED.to_string(),
            }],
            "case {case:?}: expected the block associated once the subnet is created, \
             got {actual:?}",
            actual = settled.ipv4
        );
        // Everything the create answered, as the reader of this resource reports it.
        assert_eq!(
            (
                settled.id.as_str(),
                settled.arn.as_str(),
                settled.network_id.as_str(),
                settled.network_type.as_str(),
                settled.zone_name.as_str(),
                settled.zone_id.as_str()
            ),
            (
                created.id.as_str(),
                created.arn.as_str(),
                created.network_id.as_str(),
                created.network_type.as_str(),
                created.zone_name.as_str(),
                created.zone_id.as_str()
            ),
            "case {case:?}: the describe must report the subnet the create answered"
        );
        assert_eq!(
            settled.tags, expected_tags,
            "case {case:?}: expected the tags to round-trip, got {actual:?}",
            actual = settled.tags
        );
    }
}

/// A `virtual-edge` network's subnet takes an IPv6 block, reported in its own association
/// set, across the published IPv6 sizes — and the same block is refused in an `rdma` network,
/// which the model says does not support one.
#[tokio::test]
async fn an_ipv6_block_is_taken_only_by_a_virtual_edge_subnet() {
    let (router, _engine) = super::ec2_query::emulator();
    let zones = availability_zones_in_region(REGION);
    let zone = &zones[0];

    // Each row names a block of a different published size, already in canonical form so the
    // block stored and the block asked for are the same string.
    for (prefix, block) in [
        (IPV6_SIZES.0, "2001:db8:1000::/44"),
        (56u8, "2001:db8:2:3400::/56"),
        (IPV6_SIZES.1, "2001:db8:4:5::/64"),
    ] {
        let case = format!("virtual-edge subnet with a /{prefix} IPv6 block");
        let network_id = virtual_edge_network(&router, &case, &zone.zone_name).await;
        let block = block.to_string();
        let (status, body) = create(
            &router,
            &[
                p("SecondaryNetworkId", network_id.clone()),
                p("AvailabilityZone", zone.zone_name.clone()),
                p("Ipv6CidrBlock", block.clone()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        let created = reported(&case, &body);
        assert_eq!(
            created.network_type, "virtual-edge",
            "case {case:?}: expected the network's own type, got {actual:?}",
            actual = created.network_type
        );
        assert_eq!(
            created.ipv6.len(),
            1,
            "case {case:?}: expected one IPv6 association, got {actual:?}",
            actual = created.ipv6
        );
        assert_eq!(
            created.ipv6[0].cidr_block, block,
            "case {case:?}: expected the IPv6 block asked for, got {actual:?}",
            actual = created.ipv6[0].cidr_block
        );
        assert_eq!(
            created.ipv6[0].state, ASSOCIATING,
            "case {case:?}: expected the block of a subnet being created to be associating, \
             got {actual:?}",
            actual = created.ipv6[0].state
        );
        assert!(
            created.ipv4.is_empty(),
            "case {case:?}: no IPv4 block was asked for, got {actual:?}",
            actual = created.ipv4
        );
        let settled = poll_until_state(&router, &case, &created.id, CREATE_COMPLETE).await;
        assert_eq!(
            settled.ipv6[0].state, ASSOCIATED,
            "case {case:?}: expected the IPv6 block associated once the subnet is created, \
             got {actual:?}",
            actual = settled.ipv6[0].state
        );
    }

    // The same block, in a network of the type the member is not supported for.
    let case = "an IPv6 block in an rdma network";
    let network_id = rdma_network(&router, case, &ipv4_block(200, 16)).await;
    let (status, body) = create(
        &router,
        &[
            p("SecondaryNetworkId", network_id),
            p("AvailabilityZone", zone.zone_name.clone()),
            p("Ipv6CidrBlock", "2001:db8:9::/56"),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        CODE_INVALID_PARAMETER_COMBINATION,
        "case {case:?}: expected {CODE_INVALID_PARAMETER_COMBINATION}, in {body}"
    );
    assert!(
        error_message(&body).contains("rdma"),
        "case {case:?}: the refusal must name the type that does not take the member, \
         got {message:?}",
        message = error_message(&body)
    );
}

/// A block of a size the family does not publish is refused with the resource's RANGE code
/// and the sizes that family publishes — tested on each published bound and one past each —
/// while a value that is no block at all keeps the parameter-value code.
#[tokio::test]
async fn a_block_outside_its_published_size_is_refused() {
    let (router, _engine) = super::ec2_query::emulator();
    let zones = availability_zones_in_region(REGION);
    let zone = &zones[0];
    let rdma_id = rdma_network(&router, "sizes", &ipv4_block(201, 16)).await;
    let virtual_edge_id = virtual_edge_network(&router, "sizes", &zone.zone_name).await;

    // One past each published bound, on both families.
    for (member, network_id, requested, sizes) in [
        (
            "Ipv4CidrBlock",
            rdma_id.clone(),
            ipv4_block(1, IPV4_SIZES.0 - 1),
            IPV4_SIZES,
        ),
        (
            "Ipv4CidrBlock",
            rdma_id.clone(),
            ipv4_block(2, IPV4_SIZES.1 + 1),
            IPV4_SIZES,
        ),
        (
            "Ipv6CidrBlock",
            virtual_edge_id.clone(),
            "2001:db8::/43".to_string(),
            IPV6_SIZES,
        ),
        (
            "Ipv6CidrBlock",
            virtual_edge_id.clone(),
            "2001:db8::/65".to_string(),
            IPV6_SIZES,
        ),
    ] {
        let case = format!("{member}={requested}");
        let (status, body) = create(
            &router,
            &[
                p("SecondaryNetworkId", network_id),
                p("AvailabilityZone", zone.zone_name.clone()),
                p(member, requested.clone()),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            CODE_RANGE,
            "case {case:?}: expected {CODE_RANGE}, in {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "The CIDR block '{requested}' is invalid. Secondary subnet CIDR blocks \
                 must be between /{min} and /{max}.",
                min = sizes.0,
                max = sizes.1
            ),
            "case {case:?}: the refusal must state the rule the request has to satisfy, \
             in {body}"
        );
    }

    // Values that are no address block at all, of either member.
    for (member, requested) in [
        ("Ipv4CidrBlock", "10.0.0.0"),
        ("Ipv4CidrBlock", "not-a-block/24"),
        ("Ipv6CidrBlock", "2001:db8::"),
        ("Ipv6CidrBlock", "10.0.0.0/56"),
    ] {
        let case = format!("{member}={requested}");
        let network_id = if member == "Ipv6CidrBlock" {
            virtual_edge_id.clone()
        } else {
            rdma_id.clone()
        };
        let (status, body) = create(
            &router,
            &[
                p("SecondaryNetworkId", network_id),
                p("AvailabilityZone", zone.zone_name.clone()),
                p(member, requested),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            CODE_INVALID_PARAMETER_VALUE,
            "case {case:?}: expected {CODE_INVALID_PARAMETER_VALUE}, in {body}"
        );
    }

    // A block of a size the resource DOES permit, outside the block of the network it would
    // sit in: the same RANGE code, stating the rule it failed instead. Each row departs from
    // the network's `10.201.0.0/16` differently — a block beside it, a block containing it,
    // and a block in another private range.
    for requested in ["10.202.0.0/24", "10.200.0.0/14", "192.168.0.0/24"] {
        let case = format!("{requested} outside the network's own block");
        let (status, body) = create(
            &router,
            &[
                p("SecondaryNetworkId", rdma_id.clone()),
                p("AvailabilityZone", zone.zone_name.clone()),
                p("Ipv4CidrBlock", requested),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            CODE_RANGE,
            "case {case:?}: expected {CODE_RANGE}, in {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "The CIDR block '{requested}' is invalid. Secondary subnet CIDR blocks \
                 must be within the CIDR block of the secondary network."
            ),
            "case {case:?}: the refusal must state the rule the request has to satisfy, \
             in {body}"
        );
    }

    // A network that holds no block of the family bounds nothing, so a block of any size the
    // resource permits is inside it: the virtual-edge network above holds no IPv4 block.
    let case = "an IPv4 block in a network that holds none";
    let (status, body) = create(
        &router,
        &[
            p("SecondaryNetworkId", virtual_edge_id.clone()),
            p("AvailabilityZone", zone.zone_name.clone()),
            p("Ipv4CidrBlock", "192.168.0.0/24"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with body {body}"
    );
}

/// A block that overlaps one an existing subnet of the SAME network holds is refused; the
/// same block in another network is not a conflict, and neither is one whose association has
/// been taken apart.
#[tokio::test]
async fn an_overlapping_block_is_refused_per_secondary_network() {
    let (router, _engine) = super::ec2_query::emulator();
    let zones = availability_zones_in_region(REGION);
    let zone = &zones[0];
    // The network's block is what every row's own block has to sit inside.
    let first = rdma_network(&router, "overlap", "10.0.0.0/12").await;

    let held = "10.5.0.0/16";
    let (status, body) = create(
        &router,
        &[
            p("SecondaryNetworkId", first.clone()),
            p("AvailabilityZone", zone.zone_name.clone()),
            p("Ipv4CidrBlock", held),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the first subnet\": expected HTTP 200, got {status} with body {body}"
    );
    let held_id = reported("the first subnet", &body).id;

    // Each row is a different way of overlapping the block already held: the same block, a
    // block inside it, and a block that contains it.
    for requested in ["10.5.0.0/16", "10.5.3.0/24", "10.4.0.0/14"] {
        let case = format!("{requested} against {held}");
        let (status, body) = create(
            &router,
            &[
                p("SecondaryNetworkId", first.clone()),
                p("AvailabilityZone", zone.zone_name.clone()),
                p("Ipv4CidrBlock", requested),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            CODE_CONFLICT,
            "case {case:?}: expected {CODE_CONFLICT}, in {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("The CIDR '{requested}' conflicts with another secondary subnet"),
            "case {case:?}: the refusal must name the block the request asked for, in {body}"
        );

        // The conflict is per NETWORK: the very same block is free in another one, each row
        // in a network of its own so no row's block can be the one another row conflicts
        // with.
        let elsewhere = format!("{requested} in another network");
        let second = rdma_network(&router, &elsewhere, "10.0.0.0/12").await;
        let (status, body) = create(
            &router,
            &[
                p("SecondaryNetworkId", second),
                p("AvailabilityZone", zone.zone_name.clone()),
                p("Ipv4CidrBlock", requested),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {elsewhere:?}: expected HTTP 200, got {status} with body {body}"
        );
    }

    // A subnet whose deletion has finished holds no range any more, so its block is free.
    let (status, body) = super::ec2_query::call(
        &router,
        REGION,
        "DeleteSecondarySubnet",
        &[p("SecondarySubnetId", held_id.clone())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"releasing the held block\": expected HTTP 200, got {status} with body {body}"
    );
    poll_until_state(&router, "releasing the held block", &held_id, "delete-complete").await;
    let (status, body) = create(
        &router,
        &[
            p("SecondaryNetworkId", first.clone()),
            p("AvailabilityZone", zone.zone_name.clone()),
            p("Ipv4CidrBlock", held),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"reusing a released block\": expected HTTP 200, got {status} with body {body}"
    );
}

/// Every refusal of the request's own members: the network it names, the zone pair, a block
/// of neither family, a zone the network does not run in, and a dry run of a request that
/// would have worked.
#[tokio::test]
async fn the_request_members_are_each_refused_on_their_own_rule() {
    let (router, _engine) = super::ec2_query::emulator();
    let zones = availability_zones_in_region(REGION);
    let zone = &zones[0];
    let other_zone = &zones[1];
    let network_id = rdma_network(&router, "refusals", "10.16.0.0/12").await;
    let block = "10.30.0.0/24".to_string();

    // A secondary network id this service could not have issued, before any lookup; then one
    // it could have but holds nothing under.
    for (case, named, expected_code) in [
        (
            "a value that is not a secondary network id",
            "secnet-00000000000000000".to_string(),
            CODE_NETWORK_MALFORMED,
        ),
        (
            "a well-formed id the account holds no network for",
            "secnet-0abcdef0123456789".to_string(),
            CODE_NETWORK_NOT_FOUND,
        ),
    ] {
        let (status, body) = create(
            &router,
            &[
                p("SecondaryNetworkId", named),
                p("AvailabilityZone", zone.zone_name.clone()),
                p("Ipv4CidrBlock", block.clone()),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected_code,
            "case {case:?}: expected {expected_code}, in {body}"
        );
    }

    // The zone pair: neither side, both sides, and a zone the Region does not have.
    for (case, params, expected_code) in [
        (
            "neither side of the zone pair",
            vec![p("Ipv4CidrBlock", block.clone())],
            CODE_MISSING_PARAMETER,
        ),
        (
            "both sides of the zone pair",
            vec![
                p("Ipv4CidrBlock", block.clone()),
                p("AvailabilityZone", zone.zone_name.clone()),
                p("AvailabilityZoneId", zone.zone_id.clone()),
            ],
            CODE_INVALID_PARAMETER_COMBINATION,
        ),
        (
            "a zone name the Region does not have",
            vec![
                p("Ipv4CidrBlock", block.clone()),
                p("AvailabilityZone", "us-east-1z"),
            ],
            CODE_INVALID_PARAMETER_VALUE,
        ),
        (
            "a zone id the Region does not have",
            vec![
                p("Ipv4CidrBlock", block.clone()),
                p("AvailabilityZoneId", "use1-az99"),
            ],
            CODE_INVALID_PARAMETER_VALUE,
        ),
        (
            "no CIDR block of either family",
            vec![p("AvailabilityZone", zone.zone_name.clone())],
            CODE_MISSING_PARAMETER,
        ),
    ] {
        let mut full = vec![p("SecondaryNetworkId", network_id.clone())];
        full.extend(params);
        let (status, body) = create(&router, &full).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected_code,
            "case {case:?}: expected {expected_code}, in {body}"
        );
    }

    // "For a secondary subnet in a virtual-edge secondary network, specify the Availability
    // Zone that you specified when you created the secondary network."
    let case = "a zone the virtual-edge network does not run in";
    let virtual_edge_id = virtual_edge_network(&router, case, &zone.zone_name).await;
    let (status, body) = create(
        &router,
        &[
            p("SecondaryNetworkId", virtual_edge_id.clone()),
            p("AvailabilityZone", other_zone.zone_name.clone()),
            p("Ipv4CidrBlock", block.clone()),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        CODE_INVALID_PARAMETER_COMBINATION,
        "case {case:?}: expected {CODE_INVALID_PARAMETER_COMBINATION}, in {body}"
    );
    assert!(
        error_message(&body).contains(&zone.zone_name),
        "case {case:?}: the refusal must name the zone the network runs in, got {message:?}",
        message = error_message(&body)
    );

    // A dry run of a request that would have worked writes nothing at all.
    let case = "DryRun on a request that would have worked";
    let (status, body) = create(
        &router,
        &[
            p("SecondaryNetworkId", network_id.clone()),
            p("AvailabilityZone", zone.zone_name.clone()),
            p("Ipv4CidrBlock", block.clone()),
            p("DryRun", "true"),
        ],
    )
    .await;
    assert_eq!(
        status, 412,
        "case {case:?}: expected HTTP 412, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        "DryRunOperation",
        "case {case:?}: expected DryRunOperation, in {body}"
    );
    let (status, body) = describe(&router, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 describing, got {status} with body {body}"
    );
    assert!(
        super::ec2_query::elements(&body, "secondarySubnetId").is_empty(),
        "case {case:?}: a dry run must store nothing, got {body}"
    );
}

/// One client token names the one subnet it created: a replay of the same request reports
/// that subnet and creates no second one, whatever else the replay carries.
#[tokio::test]
async fn a_client_token_replays_the_subnet_it_created() {
    let (router, _engine) = super::ec2_query::emulator();
    let zones = availability_zones_in_region(REGION);
    let zone = &zones[0];
    let network_id = rdma_network(&router, "idempotency", "10.16.0.0/12").await;

    let token = "create-secondary-subnet-idempotency";
    let params = vec![
        p("SecondaryNetworkId", network_id.clone()),
        p("AvailabilityZone", zone.zone_name.clone()),
        p("Ipv4CidrBlock", "10.31.0.0/24"),
        p("ClientToken", token),
    ];
    let (status, body) = create(&router, &params).await;
    assert_eq!(
        status, 200,
        "case \"the first call\": expected HTTP 200, got {status} with body {body}"
    );
    let first = reported("the first call", &body).id;

    // The same request again, and the same request with tags the first did not carry: the
    // token names the subnet, so neither creates a second one.
    let mut tagged = params.clone();
    tagged.extend(tag_specification("secondary-subnet", &[("Name", "replay")]));
    for (case, replay) in [("the same request", params), ("a replay with tags", tagged)] {
        let (status, body) = create(&router, &replay).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        assert_eq!(
            reported(case, &body).id,
            first,
            "case {case:?}: expected the subnet the token already created, in {body}"
        );
    }

    let (status, body) = describe(&router, &[]).await;
    assert_eq!(
        status, 200,
        "case \"after the replays\": expected HTTP 200, got {status} with body {body}"
    );
    assert_eq!(
        super::ec2_query::elements(&body, "secondarySubnetId"),
        vec![first.clone()],
        "case \"after the replays\": expected the one subnet the token created, in {body}"
    );
}

/// A secondary network the caller has not emptied cannot be deleted: "you must delete all
/// secondary subnets in the secondary network before you can delete the secondary network"
/// (`DeleteSecondaryNetwork`). A subnet whose own delete has been accepted holds no place in
/// it any more.
#[tokio::test]
async fn a_network_that_still_holds_a_subnet_cannot_be_deleted() {
    let (router, _engine) = super::ec2_query::emulator();
    let zones = availability_zones_in_region(REGION);
    let zone = &zones[0];
    let network_id = rdma_network(&router, "dependencies", "10.32.0.0/12").await;

    let (status, body) = create(
        &router,
        &[
            p("SecondaryNetworkId", network_id.clone()),
            p("AvailabilityZone", zone.zone_name.clone()),
            p("Ipv4CidrBlock", "10.32.0.0/24"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the subnet\": expected HTTP 200, got {status} with body {body}"
    );
    let subnet_id = reported("the subnet", &body).id;

    let delete_network = |network_id: String| {
        let router = &router;
        async move {
            super::ec2_query::call(
                router,
                REGION,
                "DeleteSecondaryNetwork",
                &[p("SecondaryNetworkId", network_id)],
            )
            .await
        }
    };

    let case = "a network that still holds a subnet";
    let (status, body) = delete_network(network_id.clone()).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        CODE_DEPENDENCY_VIOLATION,
        "case {case:?}: expected {CODE_DEPENDENCY_VIOLATION}, in {body}"
    );
    assert_eq!(
        error_message(&body),
        format!("The secondary network '{network_id}' has dependencies and cannot be deleted."),
        "case {case:?}: the refusal must name the network the request named, in {body}"
    );

    // The subnet taken away, and the network deletable.
    let (status, body) = super::ec2_query::call(
        &router,
        REGION,
        "DeleteSecondarySubnet",
        &[p("SecondarySubnetId", subnet_id.clone())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"deleting the subnet\": expected HTTP 200, got {status} with body {body}"
    );
    let case = "a network whose subnets have been deleted";
    let (status, body) = delete_network(network_id.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with body {body}"
    );

    // …and no subnet can be created in a network that is on its way out.
    let case = "a subnet in a network being deleted";
    let (status, body) = create(
        &router,
        &[
            p("SecondaryNetworkId", network_id.clone()),
            p("AvailabilityZone", zone.zone_name.clone()),
            p("Ipv4CidrBlock", "10.33.0.0/24"),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        "InvalidState",
        "case {case:?}: expected InvalidState, in {body}"
    );
}

/// A subnet is created in a network that has FINISHED being created: a network the clock
/// still owes its creation holds no subnets yet, so the create is refused with the state
/// class this resource answers through one wording site — and nothing is stored for it.
#[tokio::test]
async fn a_network_that_is_still_being_created_refuses_the_create() {
    let (router, engine) = super::ec2_query::emulator();
    let zones = availability_zones_in_region(REGION);
    let zone = &zones[0];

    // Written with its own `create-in-progress` -> `create-complete` move far in the future,
    // so the network is still being created however fast the host runs: nothing here waits
    // for a span or reads the clock.
    let network_id = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        guard.insert_secondary_network(SecondaryNetworkSpec {
            ipv4_cidr_block: Some("10.64.0.0/12".to_string()),
            network_type: SECONDARY_NETWORK_TYPE_RDMA.to_string(),
            // The members only a `virtual-edge` network carries, which an `rdma` one does not.
            vlan_mode: None,
            availability_zone: None,
            availability_zone_id: None,
            default_native_vlan: None,
            region: REGION.to_string(),
            tags: Vec::new(),
            create_complete_at: Instant::now() + Duration::from_secs(3_600),
        })
    };

    let case = "a subnet in a network still being created";
    let (status, body) = create(
        &router,
        &[
            p("SecondaryNetworkId", network_id.clone()),
            p("AvailabilityZone", zone.zone_name.clone()),
            p("Ipv4CidrBlock", "10.64.0.0/24"),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        "InvalidState",
        "case {case:?}: expected InvalidState, in {body}"
    );
    assert_eq!(
        error_message(&body),
        format!("The secondary network '{network_id}' is not in a modifiable state."),
        "case {case:?}: the refusal must name the network the request named, in {body}"
    );
    let (status, body) = describe(&router, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 describing, got {status} with body {body}"
    );
    assert!(
        super::ec2_query::elements(&body, "secondarySubnetId").is_empty(),
        "case {case:?}: a refused create must store nothing, got {body}"
    );
}
