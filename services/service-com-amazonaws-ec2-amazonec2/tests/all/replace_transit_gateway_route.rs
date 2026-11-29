// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `ReplaceTransitGatewayRoute`, driven over `ec2Query`
//! (README.md / OPERATIONS.md "Wire protocol") and read back through the
//! `SearchTransitGatewayRoutes` of the table the route is in.
//!
//! The rule under test: a static route of a transit gateway is named by the CANONICAL address
//! prefix it matches inside ONE route table, so a replacement addresses the route that pair
//! names and stores the whole route the request describes — type `static`, state `blackhole`
//! with no attachment when the request asks for the matching traffic to be dropped and
//! `active` with the STORED attachment's own resource and resource type when it forwards — so
//! a re-pointed route keeps no member of the target it used to have, the table holds one record
//! per destination however the request spelled it, and a destination the table routes no
//! traffic for yet is stored by the same call.
//!
//! Each table row is a distinct input along what that rule generalises over: the address family
//! and prefix length of the destination, whether the request spells that destination
//! canonically, what the route forwarded to before the call and what it forwards to after it
//! (including a move between attachment KINDS, so the reported `ResourceType` and `ResourceId`
//! change with it), whether the table already held a route for the destination, and which
//! member of the request is the one at fault.

use ec2::ops::types::{PeeringTgwInfo, TransitGatewayPeeringAttachment, TransitGatewayVpcAttachment};
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_PEERING,
    TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC, TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE,
    TRANSIT_GATEWAY_ROUTE_STATE_ACTIVE, TRANSIT_GATEWAY_ROUTE_STATE_BLACKHOLE,
    TRANSIT_GATEWAY_ROUTE_TYPE_STATIC, TransitGatewayAttachmentView,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, filters};
use super::wire::param;

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers `DryRunOperation` with.
const DRY_RUN_STATUS: u16 = 412;

/// `MissingParameter`, the code EC2 answers a request that left out a parameter the operation
/// needs.
const MISSING_PARAMETER: &str = "MissingParameter";

/// `InvalidParameterValue`, the code EC2 answers a parameter value it cannot accept.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// `InvalidParameterCombination`, the code EC2 answers members that cannot hold together.
const INVALID_PARAMETER_COMBINATION: &str = "InvalidParameterCombination";

/// `InvalidRouteTableId.Malformed`, the code EC2 answers something that is not a transit
/// gateway route table id at all.
const INVALID_ROUTE_TABLE_ID_MALFORMED: &str = "InvalidRouteTableId.Malformed";

/// `InvalidRouteTableID.NotFound`, the code EC2 answers a route table id the account holds no
/// transit gateway route table for.
const INVALID_ROUTE_TABLE_ID_NOT_FOUND: &str = "InvalidRouteTableID.NotFound";

/// `InvalidTransitGatewayAttachmentID.NotFound`, the code EC2 answers an attachment id the
/// account holds no attachment for.
const INVALID_ATTACHMENT_ID_NOT_FOUND: &str = "InvalidTransitGatewayAttachmentID.NotFound";

/// The id of the VPC the seeded VPC attachment attaches, which is the `ResourceId` a route
/// forwarding to it reports.
const ATTACHED_VPC_ID: &str = "vpc-0123456789abcdef0";

/// The id of the accepter gateway of the seeded peering attachment, which is the `ResourceId` a
/// route forwarding to it reports.
const PEER_TRANSIT_GATEWAY_ID: &str = "tgw-00000000000000aaa";

/// One call of `action` signed for the Region above.
async fn invoke(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// A transit gateway created through the wire, as the id of the default ASSOCIATION route table
/// the create owes it ("we create a default transit gateway route table and use it as the
/// default association route table" — `CreateTransitGateway`).
async fn route_table(router: &MultiServiceRouter) -> String {
    let (status, body) = invoke(router, "CreateTransitGateway", &[]).await;
    assert_eq!(
        status, 200,
        "CreateTransitGateway must succeed, got {status} with body {body}"
    );
    element(&body, "associationDefaultRouteTableId")
        .expect("a gateway created with the documented defaults has an association route table")
}

/// A VPC attachment in service, as it is stored.
fn available_vpc_attachment() -> TransitGatewayAttachmentView {
    TransitGatewayAttachmentView::Vpc(TransitGatewayVpcAttachment {
        transit_gateway_id: Some("tgw-0123456789abcdef0".to_string()),
        vpc_id: Some(ATTACHED_VPC_ID.to_string()),
        vpc_owner_id: Some("210987654321".to_string()),
        state: Some(TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE.to_string()),
        subnet_ids: Some(vec!["subnet-0123456789abcdef0".to_string()]),
        ..Default::default()
    })
}

/// A transit gateway peering attachment in service, as it is stored. Its `ResourceId` is the
/// accepter gateway, which is what a report of the attachment names.
fn available_peering_attachment() -> TransitGatewayAttachmentView {
    TransitGatewayAttachmentView::Peering(TransitGatewayPeeringAttachment {
        requester_tgw_info: Some(PeeringTgwInfo {
            transit_gateway_id: Some("tgw-0123456789abcdef0".to_string()),
            owner_id: Some("210987654321".to_string()),
            region: Some(REGION.to_string()),
            ..Default::default()
        }),
        accepter_tgw_info: Some(PeeringTgwInfo {
            transit_gateway_id: Some(PEER_TRANSIT_GATEWAY_ID.to_string()),
            owner_id: Some("210987654321".to_string()),
            region: Some("us-west-2".to_string()),
            ..Default::default()
        }),
        state: Some(TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE.to_string()),
        ..Default::default()
    })
}

/// Where the traffic a route matches goes, which is what the rows below vary on both sides of
/// the replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// `Blackhole`: the traffic is dropped, and the route names no attachment.
    Blackhole,
    /// `TransitGatewayAttachmentId` naming the seeded VPC attachment.
    Vpc,
    /// `TransitGatewayAttachmentId` naming the seeded peering attachment.
    Peering,
}

/// The two attachments every fixture of this suite holds, by the kind a row names.
struct Attachments {
    /// The `TransitGatewayAttachmentId` of the stored VPC attachment.
    vpc: String,
    /// The `TransitGatewayAttachmentId` of the stored peering attachment.
    peering: String,
}

impl Attachments {
    /// Store one attachment of each kind in `engine`'s EC2 state.
    fn seed(engine: &engine::InMemoryEngine) -> Self {
        let handle = engine.state::<Ec2State>();
        let mut state = handle.lock();
        Self {
            vpc: state
                .insert_transit_gateway_attachment(available_vpc_attachment())
                .expect("the store holds the seeded VPC attachment"),
            peering: state
                .insert_transit_gateway_attachment(available_peering_attachment())
                .expect("the store holds the seeded peering attachment"),
        }
    }

    /// The `TransitGatewayAttachmentId` a request naming `target` carries, if it names one.
    fn id_of(&self, target: Target) -> Option<&str> {
        match target {
            Target::Blackhole => None,
            Target::Vpc => Some(self.vpc.as_str()),
            Target::Peering => Some(self.peering.as_str()),
        }
    }

    /// The `ResourceId` and `ResourceType` a route forwarding to `target` reports, if it
    /// forwards at all.
    fn resource_of(target: Target) -> Option<(&'static str, &'static str)> {
        match target {
            Target::Blackhole => None,
            Target::Vpc => Some((
                ATTACHED_VPC_ID,
                TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC,
            )),
            Target::Peering => Some((
                PEER_TRANSIT_GATEWAY_ID,
                TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_PEERING,
            )),
        }
    }
}

/// The state a route whose traffic goes to `target` is in: terminal either way, so nothing is
/// owed it later.
fn state_of(target: Target) -> &'static str {
    match target {
        Target::Blackhole => TRANSIT_GATEWAY_ROUTE_STATE_BLACKHOLE,
        Target::Vpc | Target::Peering => TRANSIT_GATEWAY_ROUTE_STATE_ACTIVE,
    }
}

/// A request for `action` routing `destination` in `route_table_id` to `attachment_id`, or
/// dropping the traffic that matches it when that is `None` — the member set
/// `CreateTransitGatewayRoute` and `ReplaceTransitGatewayRoute` share.
fn route_request(
    route_table_id: &str,
    destination: &str,
    attachment_id: Option<&str>,
) -> Vec<(String, String)> {
    let mut request = vec![
        param("TransitGatewayRouteTableId", route_table_id),
        param("DestinationCidrBlock", destination),
    ];
    match attachment_id {
        None => request.push(param("Blackhole", "true")),
        Some(attachment_id) => request.push(param("TransitGatewayAttachmentId", attachment_id)),
    }
    request
}

/// How many routes the store holds for `route_table_id`.
fn stored_routes(engine: &engine::InMemoryEngine, route_table_id: &str) -> usize {
    engine
        .state::<Ec2State>()
        .lock()
        .transit_gateway_route_count(route_table_id)
}

/// The body of a `SearchTransitGatewayRoutes` of `route_table_id` narrowed by `narrow_by`, as
/// the body of a call that must succeed.
async fn searched(
    router: &MultiServiceRouter,
    route_table_id: &str,
    narrow_by: &[(&str, &[&str])],
) -> String {
    let mut params = vec![param("TransitGatewayRouteTableId", route_table_id)];
    params.extend(filters(narrow_by));
    let (status, body) = invoke(router, "SearchTransitGatewayRoutes", &params).await;
    assert_eq!(
        status, 200,
        "SearchTransitGatewayRoutes must succeed, got {status} with body {body}"
    );
    body
}

/// Assert that `body` reports exactly the route `destination` named, pointed at `target`.
fn assert_reported_route(
    case: &str,
    body: &str,
    where_from: &str,
    destination: &str,
    target: Target,
) {
    assert_eq!(
        element(body, "destinationCidrBlock").as_deref(),
        Some(destination),
        "case {case:?}: expected {where_from} to name the canonical destination, got {body}"
    );
    assert_eq!(
        element(body, "type").as_deref(),
        Some(TRANSIT_GATEWAY_ROUTE_TYPE_STATIC),
        "case {case:?}: expected {where_from} to report a static route, got {body}"
    );
    assert_eq!(
        element(body, "state").as_deref(),
        Some(state_of(target)),
        "case {case:?}: expected {where_from} to report the state the target decides, got {body}"
    );
    match Attachments::resource_of(target) {
        None => assert!(
            element(body, "transitGatewayAttachmentId").is_none(),
            "case {case:?}: a dropped route reaches no attachment, got {body} from {where_from}"
        ),
        Some((resource_id, resource_type)) => {
            assert_eq!(
                element(body, "resourceId").as_deref(),
                Some(resource_id),
                "case {case:?}: expected {where_from} to report the stored attachment's own \
                 resource, got {body}"
            );
            assert_eq!(
                element(body, "resourceType").as_deref(),
                Some(resource_type),
                "case {case:?}: expected {where_from} to report the stored attachment's resource \
                 type, got {body}"
            );
        }
    }
}

/// One replacement of a route the table already holds: the destination the create named, the
/// one the replacement names, the canonical prefix both are, and where the traffic went before
/// and after the call.
struct Case {
    /// The case name every assertion of the row quotes.
    name: &'static str,
    /// The `DestinationCidrBlock` the create carries.
    created_as: &'static str,
    /// The `DestinationCidrBlock` the replacement carries.
    replaced_as: &'static str,
    /// The canonical form of that prefix, which is what names the route in its table.
    canonical: &'static str,
    /// Where the traffic matching the route went when it was created.
    was: Target,
    /// Where the replacement sends it.
    now: Target,
}

/// A replacement re-points the one route its (table, destination) pair names and answers it as
/// stored, so the route carries no member of the target it used to have and the table still
/// holds exactly one route for that destination.
#[tokio::test]
async fn replacing_a_route_re_points_the_one_route_it_names() {
    // Rows differ along the address family and prefix length of the destination, whether the
    // replacement spells it canonically, and what the route forwarded to before and after.
    let cases = [
        Case {
            name: "a default route pointed at a blackhole",
            created_as: "0.0.0.0/0",
            replaced_as: "0.0.0.0/0",
            canonical: "0.0.0.0/0",
            was: Target::Vpc,
            now: Target::Blackhole,
        },
        Case {
            name: "a dropped route pointed back at an attachment",
            created_as: "10.5.0.0/16",
            replaced_as: "10.5.0.0/16",
            canonical: "10.5.0.0/16",
            was: Target::Blackhole,
            now: Target::Vpc,
        },
        Case {
            name: "a route moved from a VPC attachment to a peering attachment",
            created_as: "192.0.2.0/24",
            replaced_as: "192.0.2.0/24",
            canonical: "192.0.2.0/24",
            was: Target::Vpc,
            now: Target::Peering,
        },
        Case {
            name: "a /32 route moved between attachment kinds",
            created_as: "203.0.113.9/32",
            replaced_as: "203.0.113.9/32",
            canonical: "203.0.113.9/32",
            was: Target::Peering,
            now: Target::Vpc,
        },
        Case {
            name: "a destination the replacement spells with its host bits set",
            created_as: "10.6.0.0/16",
            replaced_as: "10.6.9.9/16",
            canonical: "10.6.0.0/16",
            was: Target::Vpc,
            now: Target::Blackhole,
        },
        Case {
            name: "an IPv6 /48 pointed at a blackhole",
            created_as: "2001:db8:7::/48",
            replaced_as: "2001:db8:7::/48",
            canonical: "2001:db8:7::/48",
            was: Target::Vpc,
            now: Target::Blackhole,
        },
        Case {
            name: "an IPv6 /64 pointed back at an attachment",
            created_as: "2001:db8:1:2::/64",
            replaced_as: "2001:db8:1:2::/64",
            canonical: "2001:db8:1:2::/64",
            was: Target::Blackhole,
            now: Target::Peering,
        },
    ];

    for case in cases {
        let Case {
            name,
            created_as,
            replaced_as,
            canonical,
            was,
            now,
        } = case;
        let (router, engine) = super::ec2_query::emulator();
        let route_table_id = route_table(&router).await;
        let attachments = Attachments::seed(&engine);

        let (status, body) = invoke(
            &router,
            "CreateTransitGatewayRoute",
            &route_request(&route_table_id, created_as, attachments.id_of(was)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: the create must succeed, got {status} with body {body}"
        );

        let (status, body) = invoke(
            &router,
            "ReplaceTransitGatewayRoute",
            &route_request(&route_table_id, replaced_as, attachments.id_of(now)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected HTTP 200 from the replacement, got {status} with body {body}"
        );
        assert_reported_route(name, &body, "the replacement", canonical, now);
        // The route the request addressed was already there, so the table holds the one record
        // that destination names rather than a second one beside it.
        assert_eq!(
            stored_routes(&engine, &route_table_id),
            1,
            "case {name:?}: expected the replacement to leave one route stored"
        );

        // Read back through the search of the table: the route reports the new target, and
        // nothing of the old one survives.
        let body = searched(
            &router,
            &route_table_id,
            &[("type", &[TRANSIT_GATEWAY_ROUTE_TYPE_STATIC])],
        )
        .await;
        assert_eq!(
            elements(&body, "destinationCidrBlock"),
            vec![canonical.to_string()],
            "case {name:?}: expected the search to report the one stored route, got {body}"
        );
        assert_reported_route(name, &body, "the search", canonical, now);
        if let Some(stale) = attachments.id_of(was).filter(|_| was != now) {
            assert!(
                !body.contains(stale),
                "case {name:?}: expected the re-pointed route to keep no member of the target it \
                 used to have ({stale}), got {body}"
            );
        }
    }
}

/// A row of the upsert table: the destination the replacement names in a table that routes no
/// traffic for it yet, and what the replacement points it at.
struct UpsertCase {
    /// The case name every assertion of the row quotes.
    name: &'static str,
    /// The `DestinationCidrBlock` the replacement carries.
    destination: &'static str,
    /// The canonical form of that prefix, which is what names the route in its table.
    canonical: &'static str,
    /// Where the replacement sends the traffic that matches it.
    target: Target,
}

/// A replacement names the route its table is to hold for a destination, so one for a
/// destination the table routes no traffic for yet STORES that route — beside the routes the
/// table already held, which it leaves alone.
#[tokio::test]
async fn replacing_a_destination_the_table_does_not_route_stores_it() {
    // Rows differ along the address family and prefix length of the new destination, whether
    // the request spells it canonically, and what it points at.
    let cases = [
        UpsertCase {
            name: "a default route added as a blackhole",
            destination: "0.0.0.0/0",
            canonical: "0.0.0.0/0",
            target: Target::Blackhole,
        },
        UpsertCase {
            name: "an IPv4 /24 added forwarding to a VPC attachment",
            destination: "198.51.100.0/24",
            canonical: "198.51.100.0/24",
            target: Target::Vpc,
        },
        UpsertCase {
            name: "an IPv4 prefix added with its host bits set",
            destination: "172.16.5.5/20",
            canonical: "172.16.0.0/20",
            target: Target::Peering,
        },
        UpsertCase {
            name: "an IPv6 /56 added forwarding to a peering attachment",
            destination: "2001:db8:3::/56",
            canonical: "2001:db8:3::/56",
            target: Target::Peering,
        },
        UpsertCase {
            name: "an IPv6 /128 added as a blackhole",
            destination: "2001:db8::1/128",
            canonical: "2001:db8::1/128",
            target: Target::Blackhole,
        },
    ];

    /// The route every fixture below already holds, which no row names.
    const HELD_DESTINATION: &str = "10.9.0.0/16";

    for case in cases {
        let UpsertCase {
            name,
            destination,
            canonical,
            target,
        } = case;
        let (router, engine) = super::ec2_query::emulator();
        let route_table_id = route_table(&router).await;
        let attachments = Attachments::seed(&engine);

        let (status, body) = invoke(
            &router,
            "CreateTransitGatewayRoute",
            &route_request(
                &route_table_id,
                HELD_DESTINATION,
                attachments.id_of(Target::Vpc),
            ),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: the create of the route the table already holds must succeed, got \
             {status} with body {body}"
        );

        let (status, body) = invoke(
            &router,
            "ReplaceTransitGatewayRoute",
            &route_request(&route_table_id, destination, attachments.id_of(target)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected HTTP 200 from the replacement, got {status} with body {body}"
        );
        assert_reported_route(name, &body, "the replacement", canonical, target);
        assert_eq!(
            stored_routes(&engine, &route_table_id),
            2,
            "case {name:?}: expected the new route beside the one the table already held"
        );

        // Read back through the search of the table: both destinations are reported, in the
        // destination order a search pages over, and the route the call did not address still
        // forwards where it did.
        let body = searched(
            &router,
            &route_table_id,
            &[("route-search.exact-match", &[canonical])],
        )
        .await;
        assert_eq!(
            elements(&body, "destinationCidrBlock"),
            vec![canonical.to_string()],
            "case {name:?}: expected an exact-match search to reach the stored route, got {body}"
        );
        assert_reported_route(name, &body, "the search", canonical, target);
        let body = searched(
            &router,
            &route_table_id,
            &[("route-search.exact-match", &[HELD_DESTINATION])],
        )
        .await;
        assert_reported_route(
            name,
            &body,
            "the search for the route the call did not address",
            HELD_DESTINATION,
            Target::Vpc,
        );
    }
}

/// A row of the refusal table: the request at fault and the code and status EC2 answers it with.
struct RefusalCase {
    /// The case name every assertion of the row quotes.
    name: &'static str,
    /// The request, built from the route table id and the stored VPC attachment id.
    request: fn(&str, &str) -> Vec<(String, String)>,
    /// The HTTP status EC2 answers it with.
    status: u16,
    /// The `<Code>` of that answer.
    code: &'static str,
}

/// A replacement at fault is refused with the code for the member at fault and writes nothing:
/// the route the table held goes on forwarding where it did.
#[tokio::test]
async fn a_replacement_at_fault_is_refused_and_writes_nothing() {
    /// The route every fixture below holds before the refused call.
    const HELD_DESTINATION: &str = "10.7.0.0/16";

    // Rows differ along which member of the request is at fault.
    let cases = [
        RefusalCase {
            name: "a replacement whose destination is empty",
            request: |route_table_id, attachment_id| {
                route_request(route_table_id, "", Some(attachment_id))
            },
            status: 400,
            code: MISSING_PARAMETER,
        },
        RefusalCase {
            name: "a replacement whose route table id is empty",
            request: |_, attachment_id| route_request("", HELD_DESTINATION, Some(attachment_id)),
            status: 400,
            code: MISSING_PARAMETER,
        },
        RefusalCase {
            name: "a replacement whose destination is no CIDR block",
            request: |route_table_id, attachment_id| {
                route_request(route_table_id, "10.7.0.0", Some(attachment_id))
            },
            status: 400,
            code: INVALID_PARAMETER_VALUE,
        },
        RefusalCase {
            name: "a replacement that both drops and forwards",
            request: |route_table_id, attachment_id| {
                vec![
                    param("TransitGatewayRouteTableId", route_table_id),
                    param("DestinationCidrBlock", HELD_DESTINATION),
                    param("TransitGatewayAttachmentId", attachment_id),
                    param("Blackhole", "true"),
                ]
            },
            status: 400,
            code: INVALID_PARAMETER_COMBINATION,
        },
        RefusalCase {
            name: "a replacement that neither drops nor names an attachment",
            request: |route_table_id, _| {
                vec![
                    param("TransitGatewayRouteTableId", route_table_id),
                    param("DestinationCidrBlock", HELD_DESTINATION),
                ]
            },
            status: 400,
            code: MISSING_PARAMETER,
        },
        RefusalCase {
            name: "a replacement whose route table id is no id of that kind",
            request: |_, attachment_id| {
                route_request("not-a-route-table", HELD_DESTINATION, Some(attachment_id))
            },
            status: 400,
            code: INVALID_ROUTE_TABLE_ID_MALFORMED,
        },
        RefusalCase {
            name: "a replacement whose route table id resolves to nothing",
            request: |_, attachment_id| {
                route_request(
                    "tgw-rtb-00000000000000fff",
                    HELD_DESTINATION,
                    Some(attachment_id),
                )
            },
            status: 400,
            code: INVALID_ROUTE_TABLE_ID_NOT_FOUND,
        },
        RefusalCase {
            name: "a replacement whose attachment id is no id of that kind",
            request: |route_table_id, _| {
                route_request(route_table_id, HELD_DESTINATION, Some("not-an-attachment"))
            },
            status: 400,
            code: INVALID_PARAMETER_VALUE,
        },
        RefusalCase {
            name: "a replacement whose attachment resolves to nothing",
            request: |route_table_id, _| {
                route_request(
                    route_table_id,
                    HELD_DESTINATION,
                    Some("tgw-attach-00000000000000fff"),
                )
            },
            status: 400,
            code: INVALID_ATTACHMENT_ID_NOT_FOUND,
        },
        RefusalCase {
            name: "a replacement asked as a dry run",
            request: |route_table_id, attachment_id| {
                let mut request =
                    route_request(route_table_id, HELD_DESTINATION, Some(attachment_id));
                request.push(param("DryRun", "true"));
                request
            },
            status: DRY_RUN_STATUS,
            code: "DryRunOperation",
        },
    ];

    for case in cases {
        let RefusalCase {
            name,
            request,
            status: expected_status,
            code,
        } = case;
        let (router, engine) = super::ec2_query::emulator();
        let route_table_id = route_table(&router).await;
        let attachments = Attachments::seed(&engine);

        // The route the refused call must leave exactly as it is: one that DROPS the traffic it
        // matches, so a request that wrote anything would show up as a forwarding route.
        let (status, body) = invoke(
            &router,
            "CreateTransitGatewayRoute",
            &route_request(&route_table_id, HELD_DESTINATION, None),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: the create must succeed, got {status} with body {body}"
        );

        let (status, body) = invoke(
            &router,
            "ReplaceTransitGatewayRoute",
            &request(&route_table_id, &attachments.vpc),
        )
        .await;
        assert_eq!(
            status, expected_status,
            "case {name:?}: expected HTTP {expected_status}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            code,
            "case {name:?}: expected the code {code}, got {body}"
        );
        assert_eq!(
            stored_routes(&engine, &route_table_id),
            1,
            "case {name:?}: expected the refused replacement to have written nothing"
        );
        let body = searched(
            &router,
            &route_table_id,
            &[("route-search.exact-match", &[HELD_DESTINATION])],
        )
        .await;
        assert_reported_route(
            name,
            &body,
            "the search after the refusal",
            HELD_DESTINATION,
            Target::Blackhole,
        );
    }
}
