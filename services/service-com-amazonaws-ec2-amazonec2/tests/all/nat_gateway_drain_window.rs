// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the WINDOW a `DisassociateNatGatewayAddress` opens on a public NAT
//! gateway, driven over the wire the service actually speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=<Operation>`,
//! answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test, one sentence of `DisassociateNatGatewayAddress`: "While
//! disassociating is in progress, you cannot associate/disassociate additional EIPs while
//! the connections are being drained. You are, however, allowed to delete the NAT gateway."
//! So while any address of a gateway is draining:
//!
//! 1. every further call that would change which Elastic IP addresses the gateway holds —
//!    a second disassociation, an association of another address, and a `DryRun` of either,
//!    which reports the outcome the real call would get — is refused `IncorrectState` and
//!    changes nothing, the draining address staying on the gateway in `disassociating`;
//! 2. `DeleteNatGateway` is admitted, and takes the gateway away while the drain is still
//!    running;
//! 3. the window is the DRAIN, not the gateway: once the drain the request asked for has
//!    ended and the clock has released the address, the same gateway takes an association
//!    again.
//!
//! The rows differ along which call is attempted, whether it is a dry run, and whether the
//! drain is still running — what the rule generalises over — rather than along the names in
//! any one recorded call. Everything the rows need is built through the API: the VPC and
//! subnet through `CreateVpc`/`CreateSubnet`, the Elastic IP addresses through
//! `AllocateAddress`, the gateway through `CreateNatGateway` and its secondary address
//! through `AssociateNatGatewayAddress`.

use std::time::{Duration, Instant};

use ec2::state::{
    MIN_NAT_GATEWAY_DRAIN_SECONDS, NAT_GATEWAY_ADDRESS_STATUS_DISASSOCIATING,
    NAT_GATEWAY_ADDRESS_STATUS_SUCCEEDED, NAT_GATEWAY_STATE_AVAILABLE, NAT_GATEWAY_STATE_DELETED,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, indexed};
use super::wire::{Param, child_text, document, param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The Availability Zone the gateways below sit in.
const ZONE: &str = "us-east-1a";

/// EC2's error code for a resource whose current state does not admit the request.
const INCORRECT_STATE: &str = "IncorrectState";

/// How long a poll is given before it reports that the condition never held: generously past
/// every span this suite waits on (a gateway coming up, an association settling, and the
/// shortest drain the model admits), so a loaded machine fails nothing while a condition
/// that never holds still ends the test instead of hanging.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long a poll waits between reads, as a client's own waiter does.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One call of `action`, as its HTTP status and XML body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = ec2(router, action, params).await;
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

/// One `natGatewayAddressSet` item, as the members this rule asserts.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportedAddress {
    allocation_id: String,
    association_id: String,
    private_ip: String,
    status: String,
    is_primary: String,
}

/// Every `natGatewayAddressSet` item of `body`, in document order.
///
/// Read with the XML parser rather than by substring, so a member of any other element of
/// the response can never be read as one of a gateway's addresses.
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
            allocation_id: child_text(item, "allocationId").unwrap_or_default(),
            association_id: child_text(item, "associationId").unwrap_or_default(),
            private_ip: child_text(item, "privateIp").unwrap_or_default(),
            status: child_text(item, "status").unwrap_or_default(),
            is_primary: child_text(item, "isPrimary").unwrap_or_default(),
        })
        .collect()
}

/// The addresses `DescribeNatGateways` reports for `nat_gateway_id` — what a later caller is
/// told, as against what one call answered.
async fn described_addresses(
    case: &str,
    router: &MultiServiceRouter,
    nat_gateway_id: &str,
) -> Vec<ReportedAddress> {
    let body = ok(
        case,
        router,
        "DescribeNatGateways",
        &[param("NatGatewayId.1", nat_gateway_id)],
    )
    .await;
    reported_addresses(case, &body)
}

/// A VPC of `cidr_block` with one subnet of `subnet_cidr` in it, as that subnet's id.
async fn subnet(
    case: &str,
    router: &MultiServiceRouter,
    cidr_block: &str,
    subnet_cidr: &str,
) -> String {
    let body = ok(case, router, "CreateVpc", &[param("CidrBlock", cidr_block)]).await;
    let vpc_id = member(case, &body, "vpcId");
    let body = ok(
        case,
        router,
        "CreateSubnet",
        &[
            param("VpcId", &vpc_id),
            param("CidrBlock", subnet_cidr),
            param("AvailabilityZone", ZONE),
        ],
    )
    .await;
    member(case, &body, "subnetId")
}

/// One Elastic IP address out of Amazon's pool, as its allocation id.
async fn allocation(case: &str, router: &MultiServiceRouter) -> String {
    let body = ok(case, router, "AllocateAddress", &[]).await;
    member(case, &body, "allocationId")
}

/// Poll `DescribeNatGateways` until the gateway is in `state`, exactly as a client waiting
/// for its NAT gateway does: nothing but the clock moves it.
async fn poll_until_state(
    case: &str,
    router: &MultiServiceRouter,
    nat_gateway_id: &str,
    state: &str,
) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let body = ok(
            case,
            router,
            "DescribeNatGateways",
            &[param("NatGatewayId.1", nat_gateway_id)],
        )
        .await;
        let reported = element(&body, "state").unwrap_or_default();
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

/// Poll until every address of the gateway has reached the terminal `succeeded` status.
async fn poll_until_addresses_settled(
    case: &str,
    router: &MultiServiceRouter,
    nat_gateway_id: &str,
) -> Vec<ReportedAddress> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let reported = described_addresses(case, router, nat_gateway_id).await;
        if !reported.is_empty()
            && reported
                .iter()
                .all(|address| address.status == NAT_GATEWAY_ADDRESS_STATUS_SUCCEEDED)
        {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the addresses of {nat_gateway_id} never settled, got {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Poll until the gateway holds exactly `remaining` addresses — the release the clock owes a
/// drain that has ended, waited for as a CONDITION rather than for a span.
async fn poll_until_addresses_number(
    case: &str,
    router: &MultiServiceRouter,
    nat_gateway_id: &str,
    remaining: usize,
) -> Vec<ReportedAddress> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let reported = described_addresses(case, router, nat_gateway_id).await;
        if reported.len() == remaining {
            return reported;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {remaining} address(es) to be left on {nat_gateway_id}, \
             got {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A serving public NAT gateway in a network of its own, holding its primary Elastic IP
/// address and one secondary associated afterwards. Answers the gateway id and its addresses
/// once every one of them has settled.
async fn serving_gateway(
    case: &str,
    router: &MultiServiceRouter,
    network: (&str, &str),
) -> (String, Vec<ReportedAddress>) {
    let subnet_id = subnet(case, router, network.0, network.1).await;
    let primary = allocation(case, router).await;
    let secondary = allocation(case, router).await;
    let body = ok(
        case,
        router,
        "CreateNatGateway",
        &[param("SubnetId", &subnet_id), param("AllocationId", &primary)],
    )
    .await;
    let nat_gateway_id = member(case, &body, "natGatewayId");
    // An association is only accepted while the gateway is serving, so the create's
    // `pending` has to have come due first — the clock does that, not a second call.
    poll_until_state(case, router, &nat_gateway_id, NAT_GATEWAY_STATE_AVAILABLE).await;

    let mut params = vec![param("NatGatewayId", &nat_gateway_id)];
    params.extend(indexed("AllocationId", &[secondary.as_str()]));
    ok(case, router, "AssociateNatGatewayAddress", &params).await;
    let settled = poll_until_addresses_settled(case, router, &nat_gateway_id).await;
    (nat_gateway_id, settled)
}

/// The one secondary address of a gateway: the address that is not its primary.
fn secondary(case: &str, addresses: &[ReportedAddress]) -> ReportedAddress {
    addresses
        .iter()
        .find(|address| address.is_primary != "true")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the gateway has no secondary: {addresses:?}"))
}

/// Start the drain of one secondary address, asking for `drain` seconds when `drain` is
/// given and leaving the wait to the service's documented default otherwise. Answers once
/// the address is reported in the transient `disassociating` status.
async fn begin_drain(
    case: &str,
    router: &MultiServiceRouter,
    nat_gateway_id: &str,
    association_id: &str,
    drain: Option<u64>,
) {
    let mut params = vec![param("NatGatewayId", nat_gateway_id)];
    params.extend(indexed("AssociationId", &[association_id]));
    if let Some(seconds) = drain {
        params.push(param("MaxDrainDurationSeconds", &seconds.to_string()));
    }
    let body = ok(case, router, "DisassociateNatGatewayAddress", &params).await;
    let reported = reported_addresses(case, &body);
    let draining = reported
        .iter()
        .find(|address| address.association_id == association_id)
        .unwrap_or_else(|| panic!("case {case:?}: the drained address is gone: {reported:?}"));
    assert_eq!(
        draining.status, NAT_GATEWAY_ADDRESS_STATUS_DISASSOCIATING,
        "case {case:?}: expected the transient status of a disassociation, got {draining:?}"
    );
}

/// RULES 1 and 2: while an address is draining the gateway admits no further association or
/// disassociation of its Elastic IP addresses — each is refused `IncorrectState` and changes
/// nothing — and it DOES admit a delete.
///
/// The drain of this estate is the documented default (350 seconds), which no row waits out:
/// every row below is asked while the connections are still being drained.
#[tokio::test]
async fn no_address_call_is_admitted_while_the_connections_drain() {
    let case = "the estate";
    let router = emulator();
    let (nat_gateway_id, addresses) =
        serving_gateway(case, &router, ("10.80.0.0/16", "10.80.1.0/24")).await;
    let draining = secondary(case, &addresses);
    // A spare Elastic IP address for the rows that try to ASSOCIATE one, and one that is
    // never named at all, so a row cannot pass by associating something already on the
    // gateway.
    let spare = allocation(case, &router).await;
    begin_drain(
        case,
        &router,
        &nat_gateway_id,
        &draining.association_id,
        None,
    )
    .await;
    let while_draining = described_addresses(case, &router, &nat_gateway_id).await;

    // (case, the action, its fields)
    let rows: Vec<(&str, &str, Vec<Param>)> = vec![
        (
            "a second disassociation of the address already draining",
            "DisassociateNatGatewayAddress",
            {
                let mut params = vec![param("NatGatewayId", &nat_gateway_id)];
                params.extend(indexed("AssociationId", &[draining.association_id.as_str()]));
                params
            },
        ),
        (
            "an association of another Elastic IP address",
            "AssociateNatGatewayAddress",
            {
                let mut params = vec![param("NatGatewayId", &nat_gateway_id)];
                params.extend(indexed("AllocationId", &[spare.as_str()]));
                params
            },
        ),
        (
            "a dry run of a disassociation",
            "DisassociateNatGatewayAddress",
            {
                let mut params = vec![
                    param("NatGatewayId", &nat_gateway_id),
                    param("DryRun", "true"),
                ];
                params.extend(indexed("AssociationId", &[draining.association_id.as_str()]));
                params
            },
        ),
        (
            "a dry run of an association",
            "AssociateNatGatewayAddress",
            {
                let mut params = vec![
                    param("NatGatewayId", &nat_gateway_id),
                    param("DryRun", "true"),
                ];
                params.extend(indexed("AllocationId", &[spare.as_str()]));
                params
            },
        ),
    ];

    for (row, action, params) in rows {
        let (status, body) = ec2(&router, action, &params).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, INCORRECT_STATE),
            "case {row:?}: expected {INCORRECT_STATE} from {action} while the connections \
             drain, got {status} with body {body}"
        );
        // Nothing moved: the draining address is still on the gateway in its transient
        // status, and so is everything else the gateway held.
        let after = described_addresses(case, &router, &nat_gateway_id).await;
        assert_eq!(
            after, while_draining,
            "case {row:?}: a refused call must leave every address as it was, got {after:?}"
        );
    }

    // "You are, however, allowed to delete the NAT gateway"
    // (`DisassociateNatGatewayAddress`): the drain blocks the address calls, not the delete.
    let row = "a delete while the connections drain";
    let body = ok(
        row,
        &router,
        "DeleteNatGateway",
        &[param("NatGatewayId", &nat_gateway_id)],
    )
    .await;
    assert_eq!(
        member(row, &body, "natGatewayId"),
        nat_gateway_id,
        "case {row:?}: the delete must answer the gateway it was asked for, got {body}"
    );
    poll_until_state(row, &router, &nat_gateway_id, NAT_GATEWAY_STATE_DELETED).await;
}

/// RULE 3: the window is the DRAIN and not the gateway — once the drain the request asked
/// for has ended and the clock has released the address, the same gateway takes an
/// association again, and the Elastic IP address the drain released is one it can take.
#[tokio::test]
async fn the_gateway_takes_an_association_again_once_the_drain_has_ended() {
    let case = "a gateway whose drain has ended";
    let router = emulator();
    let (nat_gateway_id, addresses) =
        serving_gateway(case, &router, ("10.81.0.0/16", "10.81.1.0/24")).await;
    let draining = secondary(case, &addresses);
    // The shortest drain `MaxDrainDurationSeconds` admits, so the release the clock owes it
    // is waited for as a condition rather than slept out.
    begin_drain(
        case,
        &router,
        &nat_gateway_id,
        &draining.association_id,
        Some(MIN_NAT_GATEWAY_DRAIN_SECONDS),
    )
    .await;
    let left = poll_until_addresses_number(case, &router, &nat_gateway_id, addresses.len() - 1)
        .await;
    assert!(
        left.iter()
            .all(|address| address.association_id != draining.association_id),
        "case {case:?}: the released address must be off the gateway, got {left:?}"
    );

    // The allocation the drain released is still in the account, so the gateway can be given
    // it again — the same call that was refused while the connections were draining.
    let mut params = vec![param("NatGatewayId", &nat_gateway_id)];
    params.extend(indexed("AllocationId", &[draining.allocation_id.as_str()]));
    let (status, body) = ec2(&router, "AssociateNatGatewayAddress", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: an association after the drain has ended must be accepted, got \
         {status} with body {body}"
    );
    let settled = poll_until_addresses_settled(case, &router, &nat_gateway_id).await;
    assert!(
        settled
            .iter()
            .any(|address| address.allocation_id == draining.allocation_id
                && address.status == NAT_GATEWAY_ADDRESS_STATUS_SUCCEEDED),
        "case {case:?}: the re-associated {:?} must settle on the gateway, got {settled:?}",
        draining.allocation_id
    );
}
