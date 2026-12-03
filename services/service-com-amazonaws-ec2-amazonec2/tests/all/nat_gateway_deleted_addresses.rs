// SPDX-License-Identifier: CC0-1.0

//! What a NAT gateway on its way out REPORTS about the addresses it held, driven end to end
//! over the wire the service speaks (`ec2Query`, an `application/x-www-form-urlencoded` POST
//! answered with XML; README.md / OPERATIONS.md "Wire protocol").
//!
//! THE RULE: "Information about the IP addresses and network interface associated with the NAT
//! gateway" (`NatGateway$NatGatewayAddresses`,
//! `smithy_query(query="shape",shape="NatGateway")`) is the gateway's RECORD of the addresses
//! it was given, and a gateway a delete has moved into `deleting` and then `deleted` is still a
//! gateway the API reports in full — so every member of every address it held reads back
//! unchanged, `allocationId`, `associationId` and `publicIp` included. "Deleting a public NAT
//! gateway disassociates its Elastic IP address, but does not release the address from your
//! account" (`DeleteNatGateway`) is about the ELASTIC IP ADDRESS's own record, which is where
//! "is this address in use" is answered from: the allocation stops being associated — and so
//! can be associated again or released — while the gateway goes on reporting which allocation
//! backed it, under which association and on which public address. A client that reads a
//! gateway it has just deleted is reading it to learn exactly that.
//!
//! The rows differ along what the rule generalises over: the gateway's `ConnectivityType`, how
//! many Elastic IP addresses it holds, whether they arrived with the create or through
//! `AssociateNatGatewayAddress`, and whether a private address was added by
//! `AssignPrivateNatGatewayAddress` — and every row is read at both stations of the delete, the
//! `deleting` it answers and the `deleted` the clock owes it, so neither the call nor the clock
//! may rewrite the report.
//!
//! The second test is the other half of the rule: while the gateway serves, the Elastic IP
//! address is discovered as HELD BY it, and once the gateway is deleted it is discovered as held
//! by nothing — the live link follows the address record, not the gateway's historical one. The
//! third takes that half through the other path that ends an association, a drain that falls due
//! after its gateway was deleted.
//!
//! What the siblings cover: `nat_gateway_lifecycle.rs` owns the states a create and a delete
//! move a gateway through, and `nat_gateway_address_elastic_ip_zone.rs` the zone members an
//! address reports. This suite is about the members of an address surviving the delete.

use std::time::{Duration, Instant};

use ec2::state::{
    CONNECTIVITY_TYPE_PRIVATE, CONNECTIVITY_TYPE_PUBLIC, MIN_NAT_GATEWAY_DRAIN_SECONDS,
    NAT_GATEWAY_STATE_AVAILABLE, NAT_GATEWAY_STATE_DELETED, NAT_GATEWAY_STATE_DELETING,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element};
use super::wire::{Param, child_text, document, param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The Availability Zone every subnet of this suite sits in.
const ZONE: &str = "us-east-1a";

/// How long a poll is given before it reports that the condition never held: generously past
/// the one transition span a gateway takes, so a loaded machine fails nothing while a condition
/// that never holds still ends the test instead of hanging.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between reads, as a client's own waiter does.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The `IpamPublicAddressAwsService` a NAT gateway's address is discovered under, from the
/// modelled catalog (`smithy_query(query="shape",shape="IpamPublicAddressAwsService")`).
const SERVICE_NAT_GATEWAY: &str = "nat-gateway";

/// The two `IpamPublicAddressAssociationStatus` members, from the modelled catalog
/// (`smithy_query(query="shape",shape="IpamPublicAddressAssociationStatus")`).
const ASSOCIATED: &str = "associated";
const DISASSOCIATED: &str = "disassociated";

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One element of a response body, or a panic naming the case.
fn member(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// A VPC with one subnet in it, as that subnet's id.
async fn subnet(case: &str, router: &MultiServiceRouter, octet: u8) -> String {
    let body = ok(
        case,
        router,
        "CreateVpc",
        &[param("CidrBlock", &format!("10.{octet}.0.0/16"))],
    )
    .await;
    let vpc_id = member(case, &body, "vpcId");
    let body = ok(
        case,
        router,
        "CreateSubnet",
        &[
            param("VpcId", &vpc_id),
            // A /20 so every gateway of the table takes its private addresses out of one
            // subnet, which is one network rather than one per row.
            param("CidrBlock", &format!("10.{octet}.16.0/20")),
            param("AvailabilityZone", ZONE),
        ],
    )
    .await;
    member(case, &body, "subnetId")
}

/// One Elastic IP address out of Amazon's pool, as `(allocation id, public ip)`.
async fn allocation(case: &str, router: &MultiServiceRouter) -> (String, String) {
    let body = ok(case, router, "AllocateAddress", &[]).await;
    (
        member(case, &body, "allocationId"),
        member(case, &body, "publicIp"),
    )
}

/// The members of one `natGatewayAddressSet` item this rule is about.
///
/// `status` is deliberately NOT read: a `NatGatewayAddressStatus` is a transient the clock
/// settles, so comparing two reads of it would be comparing the clock rather than the record.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportedAddress {
    allocation_id: Option<String>,
    association_id: Option<String>,
    public_ip: Option<String>,
    private_ip: Option<String>,
    network_interface_id: Option<String>,
    is_primary: Option<String>,
}

/// Every `natGatewayAddressSet` item of the one gateway `body` reports, in document order.
///
/// Read through the XML parser rather than by substring, so a member of another element can
/// never be read as one of a gateway's addresses.
fn reported_addresses(case: &str, body: &str) -> Vec<ReportedAddress> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "natGatewayAddressSet")
        .flat_map(|set| {
            set.children()
                .filter(roxmltree::Node::is_element)
                .collect::<Vec<_>>()
        })
        .map(|item| ReportedAddress {
            allocation_id: child_text(item, "allocationId"),
            association_id: child_text(item, "associationId"),
            public_ip: child_text(item, "publicIp"),
            private_ip: child_text(item, "privateIp"),
            network_interface_id: child_text(item, "networkInterfaceId"),
            is_primary: child_text(item, "isPrimary"),
        })
        .collect()
}

/// `(the state reported, the addresses reported)` for one gateway, as a LATER caller is told.
async fn described(
    case: &str,
    router: &MultiServiceRouter,
    nat_gateway_id: &str,
) -> (String, Vec<ReportedAddress>) {
    let body = ok(
        case,
        router,
        "DescribeNatGateways",
        &[param("NatGatewayId.1", nat_gateway_id)],
    )
    .await;
    (
        member(case, &body, "state"),
        reported_addresses(case, &body),
    )
}

/// Poll `DescribeNatGateways` until the gateway reports `state`, exactly as a client waiting
/// for it does: nothing but the clock moves it.
async fn poll_until(case: &str, router: &MultiServiceRouter, nat_gateway_id: &str, state: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (reported, _) = described(case, router, nat_gateway_id).await;
        if reported == state {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the NAT gateway {nat_gateway_id} is still in {reported:?} rather \
             than {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row of the table: how the gateway is made, and what is done to its addresses after the
/// create.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// A public gateway holding the one Elastic IP address a create needs.
    PublicOneElasticIp,
    /// A public gateway created holding a secondary Elastic IP address as well.
    PublicTwoElasticIpsAtCreate,
    /// A public gateway given its second Elastic IP address by
    /// `AssociateNatGatewayAddress` instead.
    PublicSecondElasticIpByAssociation,
    /// A private gateway, which holds no Elastic IP address at all.
    Private,
    /// A private gateway given a second private address by
    /// `AssignPrivateNatGatewayAddress`.
    PrivateWithAssignedAddress,
}

/// Every row of the table.
const ROWS: [Row; 5] = [
    Row::PublicOneElasticIp,
    Row::PublicTwoElasticIpsAtCreate,
    Row::PublicSecondElasticIpByAssociation,
    Row::Private,
    Row::PrivateWithAssignedAddress,
];

impl Row {
    fn case(self) -> &'static str {
        match self {
            Self::PublicOneElasticIp => "a public gateway with one Elastic IP address",
            Self::PublicTwoElasticIpsAtCreate => {
                "a public gateway created with a secondary Elastic IP address"
            }
            Self::PublicSecondElasticIpByAssociation => {
                "a public gateway given a second Elastic IP address by an association"
            }
            Self::Private => "a private gateway",
            Self::PrivateWithAssignedAddress => "a private gateway with an assigned address",
        }
    }

    /// `NatGateway$ConnectivityType` this row's gateway is created with.
    fn connectivity_type(self) -> &'static str {
        match self {
            Self::Private | Self::PrivateWithAssignedAddress => CONNECTIVITY_TYPE_PRIVATE,
            Self::PublicOneElasticIp
            | Self::PublicTwoElasticIpsAtCreate
            | Self::PublicSecondElasticIpByAssociation => CONNECTIVITY_TYPE_PUBLIC,
        }
    }

    /// How many addresses of this row's gateway hold an Elastic IP address once it is set up.
    fn elastic_ips(self) -> usize {
        match self {
            Self::Private | Self::PrivateWithAssignedAddress => 0,
            Self::PublicOneElasticIp => 1,
            Self::PublicTwoElasticIpsAtCreate | Self::PublicSecondElasticIpByAssociation => 2,
        }
    }
}

/// One row's gateway, as the assertions reach it.
struct Prepared {
    row: Row,
    nat_gateway_id: String,
    /// Every Elastic IP address the gateway holds, as `(allocation id, public ip)`.
    allocations: Vec<(String, String)>,
}

/// THE RULE: a delete leaves every member of every address the gateway held exactly as it was —
/// in the `deleting` the delete answers and in the `deleted` the clock owes it — while taking
/// the association off the Elastic IP address's own record, so the allocation is free again.
#[tokio::test]
async fn a_deleted_nat_gateway_still_reports_the_addresses_it_held() {
    let router = super::ec2_query::emulator().0;
    let subnet_id = subnet("the network", &router, 90).await;

    // Every gateway is created first and polled afterwards: they come up together, which is one
    // transition span for the whole table rather than one per row.
    let mut prepared: Vec<Prepared> = Vec::with_capacity(ROWS.len());
    for row in ROWS {
        let case = row.case();
        let mut params = vec![
            param("SubnetId", &subnet_id),
            param("ConnectivityType", row.connectivity_type()),
        ];
        let mut allocations: Vec<(String, String)> = Vec::new();
        if row.connectivity_type() == CONNECTIVITY_TYPE_PUBLIC {
            let primary = allocation(case, &router).await;
            params.push(param("AllocationId", &primary.0));
            allocations.push(primary);
        }
        if row == Row::PublicTwoElasticIpsAtCreate {
            let secondary = allocation(case, &router).await;
            params.push(param("SecondaryAllocationId.1", &secondary.0));
            allocations.push(secondary);
        }
        let created = ok(case, &router, "CreateNatGateway", &params).await;
        prepared.push(Prepared {
            row,
            nat_gateway_id: member(case, &created, "natGatewayId"),
            allocations,
        });
    }
    for gateway in &prepared {
        poll_until(
            gateway.row.case(),
            &router,
            &gateway.nat_gateway_id,
            NAT_GATEWAY_STATE_AVAILABLE,
        )
        .await;
    }

    // The calls that add an address to a serving gateway, for the rows that are about one.
    for gateway in &mut prepared {
        let case = gateway.row.case();
        match gateway.row {
            Row::PublicSecondElasticIpByAssociation => {
                let second = allocation(case, &router).await;
                ok(
                    case,
                    &router,
                    "AssociateNatGatewayAddress",
                    &[
                        param("NatGatewayId", &gateway.nat_gateway_id),
                        param("AllocationId.1", &second.0),
                    ],
                )
                .await;
                gateway.allocations.push(second);
            }
            Row::PrivateWithAssignedAddress => {
                ok(
                    case,
                    &router,
                    "AssignPrivateNatGatewayAddress",
                    &[
                        param("NatGatewayId", &gateway.nat_gateway_id),
                        param("PrivateIpAddressCount", "1"),
                    ],
                )
                .await;
            }
            Row::PublicOneElasticIp | Row::PublicTwoElasticIpsAtCreate | Row::Private => {}
        }
    }

    // What each gateway reports while it SERVES: the report the delete may not rewrite. Every
    // row's own shape is asserted here, so no row's expectation below is met by an empty one.
    let mut serving: Vec<Vec<ReportedAddress>> = Vec::with_capacity(prepared.len());
    for gateway in &prepared {
        let case = gateway.row.case();
        let (state, addresses) = described(case, &router, &gateway.nat_gateway_id).await;
        assert_eq!(
            state, NAT_GATEWAY_STATE_AVAILABLE,
            "case {case:?}: expected a serving gateway before the delete, got {state:?}"
        );
        let holding = addresses
            .iter()
            .filter(|address| address.allocation_id.is_some())
            .count();
        assert_eq!(
            holding,
            gateway.row.elastic_ips(),
            "case {case:?}: expected {} address(es) holding an Elastic IP address, got \
             {addresses:?}",
            gateway.row.elastic_ips()
        );
        for address in &addresses {
            // An Elastic IP address is reported by all three of its members together, and an
            // address holding none reports none of them.
            let elastic_ip = (
                address.allocation_id.is_some(),
                address.association_id.is_some(),
                address.public_ip.is_some(),
            );
            let expected = address.allocation_id.is_some();
            assert_eq!(
                elastic_ip,
                (expected, expected, expected),
                "case {case:?}: an address reports its allocation, its association and its \
                 public address together, got {address:?}"
            );
            assert!(
                address
                    .private_ip
                    .as_deref()
                    .is_some_and(|private_ip| !private_ip.is_empty()),
                "case {case:?}: every address of a gateway reports the private address it \
                 handles traffic through, got {address:?}"
            );
        }
        // Every public address the gateway reports is one the account really allocated.
        for (_, public_ip) in &gateway.allocations {
            assert!(
                addresses
                    .iter()
                    .any(|address| address.public_ip.as_deref() == Some(public_ip.as_str())),
                "case {case:?}: expected the allocated address {public_ip} on the gateway, got \
                 {addresses:?}"
            );
        }
        serving.push(addresses);
    }

    // The deletes, again in one batch so the table takes one span rather than one per row.
    for gateway in &prepared {
        let case = gateway.row.case();
        let body = ok(
            case,
            &router,
            "DeleteNatGateway",
            &[param("NatGatewayId", &gateway.nat_gateway_id)],
        )
        .await;
        assert_eq!(
            member(case, &body, "natGatewayId"),
            gateway.nat_gateway_id,
            "case {case:?}: the delete must answer the gateway it was asked for, got {body}"
        );
    }

    // Station one: the `deleting` the delete left behind.
    for (gateway, before) in prepared.iter().zip(&serving) {
        let case = gateway.row.case();
        let (state, after) = described(case, &router, &gateway.nat_gateway_id).await;
        assert_eq!(
            state, NAT_GATEWAY_STATE_DELETING,
            "case {case:?}: expected the delete to leave the gateway deleting, got {state:?}"
        );
        assert_eq!(
            &after, before,
            "case {case:?}: expected a deleting gateway to report the addresses it held \
             unchanged, got {after:?}"
        );
    }

    // Station two: the `deleted` the clock owes it — the record is the same again.
    for (gateway, before) in prepared.iter().zip(&serving) {
        let case = gateway.row.case();
        poll_until(
            case,
            &router,
            &gateway.nat_gateway_id,
            NAT_GATEWAY_STATE_DELETED,
        )
        .await;
        let (_, after) = described(case, &router, &gateway.nat_gateway_id).await;
        assert_eq!(
            &after, before,
            "case {case:?}: expected a deleted gateway to report the addresses it held \
             unchanged, got {after:?}"
        );
    }

    // The other side of the sentence: every allocation is still the account's, is no longer
    // associated with anything, and so can be released.
    for gateway in &prepared {
        let case = gateway.row.case();
        for (allocation_id, public_ip) in &gateway.allocations {
            let body = ok(
                case,
                &router,
                "DescribeAddresses",
                &[param("AllocationId.1", allocation_id)],
            )
            .await;
            assert_eq!(
                element(&body, "publicIp").as_deref(),
                Some(public_ip.as_str()),
                "case {case:?}: the allocation {allocation_id} must still be the account's, \
                 got {body}"
            );
            assert_eq!(
                element(&body, "associationId"),
                None,
                "case {case:?}: expected the delete to disassociate the address, got {body}"
            );
            ok(
                case,
                &router,
                "ReleaseAddress",
                &[param("AllocationId", allocation_id)],
            )
            .await;
        }
    }
}

/// The address a gateway holds, as `GetIpamDiscoveredPublicAddresses` reports it: the service
/// holding it, the resource of that service, and the association status.
async fn discovered(
    case: &str,
    router: &MultiServiceRouter,
    discovery_id: &str,
    public_ip: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let body = ok(
        case,
        router,
        "GetIpamDiscoveredPublicAddresses",
        &[
            param("IpamResourceDiscoveryId", discovery_id),
            param("AddressRegion", REGION),
        ],
    )
    .await;
    let parsed = document(case, &body);
    let item = parsed
        .descendants()
        .find(|node| {
            node.is_element() && child_text(*node, "address").as_deref() == Some(public_ip)
        })
        .unwrap_or_else(|| panic!("case {case:?}: {public_ip} is not in the sample {body}"));
    (
        child_text(item, "service"),
        child_text(item, "serviceResource"),
        child_text(item, "associationStatus"),
    )
}

/// THE OTHER HALF OF THE RULE: the gateway's own report outliving the association does not make
/// the gateway hold the address — a discovery of the account's public addresses names the
/// gateway as the service holding it while it serves, and names no service at all once the
/// gateway has been deleted.
#[tokio::test]
async fn a_deleted_gateway_no_longer_holds_the_elastic_ip_it_reports() {
    let router = super::ec2_query::emulator().0;
    let case = "a deleted public gateway's Elastic IP address";
    let subnet_id = subnet(case, &router, 91).await;
    // "The default resource discovery is the resource discovery automatically created when you
    // create an IPAM" (`IpamResourceDiscovery$IsDefault`), which is what the sample goes
    // through.
    let body = ok(case, &router, "CreateIpam", &[]).await;
    let discovery_id = member(case, &body, "defaultResourceDiscoveryId");

    let (allocation_id, public_ip) = allocation(case, &router).await;
    let created = ok(
        case,
        &router,
        "CreateNatGateway",
        &[
            param("SubnetId", &subnet_id),
            param("ConnectivityType", CONNECTIVITY_TYPE_PUBLIC),
            param("AllocationId", &allocation_id),
        ],
    )
    .await;
    let nat_gateway_id = member(case, &created, "natGatewayId");

    assert_eq!(
        discovered(case, &router, &discovery_id, &public_ip).await,
        (
            Some(SERVICE_NAT_GATEWAY.to_string()),
            Some(nat_gateway_id.clone()),
            Some(ASSOCIATED.to_string())
        ),
        "case {case:?}: expected the gateway to be discovered as the service holding its \
         Elastic IP address"
    );

    ok(
        case,
        &router,
        "DeleteNatGateway",
        &[param("NatGatewayId", &nat_gateway_id)],
    )
    .await;

    assert_eq!(
        discovered(case, &router, &discovery_id, &public_ip).await,
        (None, None, Some(DISASSOCIATED.to_string())),
        "case {case:?}: expected the deleted gateway to hold the address no longer"
    );
    // And the gateway still reports the allocation it was given, which is what makes the two
    // halves of this rule a pair rather than a contradiction.
    let (_, addresses) = described(case, &router, &nat_gateway_id).await;
    assert!(
        addresses
            .iter()
            .any(|address| address.allocation_id.as_deref() == Some(allocation_id.as_str())),
        "case {case:?}: expected the deleted gateway to go on reporting {allocation_id}, got \
         {addresses:?}"
    );
}

/// THE SAME HALF, through the other path that gives an Elastic IP address up: a DRAIN that
/// falls due after the gateway was deleted ends nothing, because the gateway is no longer the
/// holder of the address — the drained entry is the deleted gateway's record of what it held,
/// and the association it names is already somebody else's.
///
/// "You are, however, allowed to delete the NAT gateway" (`DisassociateNatGatewayAddress`), so
/// a drain outliving its gateway is a sequence a client can really produce.
#[tokio::test]
async fn a_drain_that_outlives_its_gateway_ends_no_other_association() {
    let router = super::ec2_query::emulator().0;
    let case = "a drain falling due after the gateway was deleted";
    let subnet_id = subnet(case, &router, 92).await;
    let primary = allocation(case, &router).await;
    let secondary = allocation(case, &router).await;
    let created = ok(
        case,
        &router,
        "CreateNatGateway",
        &[
            param("SubnetId", &subnet_id),
            param("ConnectivityType", CONNECTIVITY_TYPE_PUBLIC),
            param("AllocationId", &primary.0),
            param("SecondaryAllocationId.1", &secondary.0),
        ],
    )
    .await;
    let draining_gateway = member(case, &created, "natGatewayId");
    poll_until(
        case,
        &router,
        &draining_gateway,
        NAT_GATEWAY_STATE_AVAILABLE,
    )
    .await;

    // The secondary address is the one a disassociation may take away: its association is read
    // off the gateway's own report rather than composed here.
    let (_, held) = described(case, &router, &draining_gateway).await;
    let drained = held
        .iter()
        .find(|address| address.allocation_id.as_deref() == Some(secondary.0.as_str()))
        .unwrap_or_else(|| panic!("case {case:?}: no secondary address on the gateway: {held:?}"));
    let association_id = drained
        .association_id
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: the secondary address holds no association"));
    let drained_private_ip = drained
        .private_ip
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: the secondary address holds no private address"));

    // The shortest drain the request may ask for, so what the clock owes it is waited for as a
    // condition rather than slept out.
    ok(
        case,
        &router,
        "DisassociateNatGatewayAddress",
        &[
            param("NatGatewayId", &draining_gateway),
            param("AssociationId.1", &association_id),
            param(
                "MaxDrainDurationSeconds",
                &MIN_NAT_GATEWAY_DRAIN_SECONDS.to_string(),
            ),
        ],
    )
    .await;
    ok(
        case,
        &router,
        "DeleteNatGateway",
        &[param("NatGatewayId", &draining_gateway)],
    )
    .await;

    // The freed allocation goes straight onto a second gateway, which is now its holder.
    let created = ok(
        case,
        &router,
        "CreateNatGateway",
        &[
            param("SubnetId", &subnet_id),
            param("ConnectivityType", CONNECTIVITY_TYPE_PUBLIC),
            param("AllocationId", &secondary.0),
        ],
    )
    .await;
    let holding_gateway = member(case, &created, "natGatewayId");
    let new_association = element(&created, "associationId")
        .unwrap_or_else(|| panic!("case {case:?}: the new gateway reports no association"));

    // Wait for the drain to be materialised — the drained entry leaving the deleted gateway's
    // report is what says it has been — rather than for a span of time.
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (_, reported) = described(case, &router, &draining_gateway).await;
        if !reported
            .iter()
            .any(|address| address.private_ip.as_deref() == Some(drained_private_ip.as_str()))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the drained address is still on {draining_gateway}: {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // The drain ended the association it was started for, and not the one the second gateway
    // took on afterwards.
    let body = ok(
        case,
        &router,
        "DescribeAddresses",
        &[param("AllocationId.1", &secondary.0)],
    )
    .await;
    assert_eq!(
        element(&body, "associationId").as_deref(),
        Some(new_association.as_str()),
        "case {case:?}: expected the address to still be held by {holding_gateway}, got {body}"
    );
    let (_, still_held) = described(case, &router, &holding_gateway).await;
    assert!(
        still_held
            .iter()
            .any(|address| address.allocation_id.as_deref() == Some(secondary.0.as_str())),
        "case {case:?}: expected {holding_gateway} to still hold the address, got {still_held:?}"
    );
}
