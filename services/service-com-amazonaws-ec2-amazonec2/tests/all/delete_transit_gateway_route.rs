// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `DeleteTransitGatewayRoute`, driven over `ec2Query` (README.md /
//! OPERATIONS.md "Wire protocol").
//!
//! The rule under test: a static route of a transit gateway route table is named by the
//! CANONICAL address prefix it matches inside that ONE table, so a delete resolves the route
//! named by (table, destination) in that canonical form, takes it out of the table and answers
//! it as it was stored in the terminal `deleted` state — after which the table no longer
//! reports it and a second delete of the same destination has nothing to remove.
//!
//! Each table row is a distinct input along what that rule generalises over: the address family
//! and prefix length of the destination, whether the delete spells that destination the way the
//! create did, whether the route forwarded to an attachment or dropped the traffic, how many
//! other routes the table and a second table hold, and which member of the request is the one
//! at fault.

use ec2::ops::types::TransitGatewayVpcAttachment;
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC,
    TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE, TRANSIT_GATEWAY_ROUTE_STATE_DELETED,
    TRANSIT_GATEWAY_ROUTE_TYPE_STATIC, TransitGatewayAttachmentView,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message, filters};
use super::wire::param;

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers `DryRunOperation` with.
const DRY_RUN_STATUS: u16 = 412;

/// `DryRunOperation`, the code EC2 answers a `DryRun` request the caller holds the permissions
/// for.
const DRY_RUN_OPERATION: &str = "DryRunOperation";

/// `MissingParameter`, the code EC2 answers a request that left out a parameter the operation
/// needs.
const MISSING_PARAMETER: &str = "MissingParameter";

/// `InvalidParameterValue`, the code EC2 answers a parameter value it cannot accept.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// `InvalidRouteTableId.Malformed`, the code EC2 answers something that is not a transit
/// gateway route table id at all.
const INVALID_ROUTE_TABLE_ID_MALFORMED: &str = "InvalidRouteTableId.Malformed";

/// `InvalidRouteTableID.NotFound`, the code EC2 answers a route table id the account holds no
/// transit gateway route table for.
const INVALID_ROUTE_TABLE_ID_NOT_FOUND: &str = "InvalidRouteTableID.NotFound";

/// `InvalidRoute.NotFound`, the code EC2 answers a destination the named route table holds no
/// route for ("InvalidRoute.NotFound — The specified route does not exist", EC2 API error
/// codes).
const INVALID_ROUTE_NOT_FOUND: &str = "InvalidRoute.NotFound";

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

/// The id of the resource a seeded VPC attachment attaches, which is what a route forwarding to
/// it reports as its `ResourceId`.
const ATTACHED_VPC_ID: &str = "vpc-0123456789abcdef0";

/// Store an available VPC attachment and answer its `TransitGatewayAttachmentId`.
fn seed_attachment(engine: &engine::InMemoryEngine) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_transit_gateway_attachment(TransitGatewayAttachmentView::Vpc(
            TransitGatewayVpcAttachment {
                transit_gateway_id: Some("tgw-0123456789abcdef0".to_string()),
                vpc_id: Some(ATTACHED_VPC_ID.to_string()),
                vpc_owner_id: Some("210987654321".to_string()),
                state: Some(TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE.to_string()),
                subnet_ids: Some(vec!["subnet-0123456789abcdef0".to_string()]),
                ..Default::default()
            },
        ))
        .expect("the store holds the seeded attachment")
}

/// How many routes the store holds for `route_table_id`.
fn stored_routes(engine: &engine::InMemoryEngine, route_table_id: &str) -> usize {
    engine
        .state::<Ec2State>()
        .lock()
        .transit_gateway_route_count(route_table_id)
}

/// `CreateTransitGatewayRoute` for `destination` in `route_table_id`, forwarding to
/// `attachment_id` or dropping the traffic when it is `None`.
fn create_request(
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

/// `DeleteTransitGatewayRoute` for `destination` in `route_table_id`.
fn delete_request(route_table_id: &str, destination: &str) -> Vec<(String, String)> {
    vec![
        param("TransitGatewayRouteTableId", route_table_id),
        param("DestinationCidrBlock", destination),
    ]
}

/// Create the route `destination` in `route_table_id`, asserting the create succeeded.
async fn create_route(
    router: &MultiServiceRouter,
    route_table_id: &str,
    destination: &str,
    attachment_id: Option<&str>,
) {
    let (status, body) = invoke(
        router,
        "CreateTransitGatewayRoute",
        &create_request(route_table_id, destination, attachment_id),
    )
    .await;
    assert_eq!(
        status, 200,
        "creating {destination:?} must succeed, got {status} with body {body}"
    );
}

/// Every destination `SearchTransitGatewayRoutes` reports for `route_table_id`, in the order
/// reported. Narrowed by the `type` filter, which holds for every route a create writes.
async fn searched_destinations(router: &MultiServiceRouter, route_table_id: &str) -> Vec<String> {
    let mut params = vec![param("TransitGatewayRouteTableId", route_table_id)];
    params.extend(filters(&[("type", &[TRANSIT_GATEWAY_ROUTE_TYPE_STATIC])]));
    let (status, body) = invoke(router, "SearchTransitGatewayRoutes", &params).await;
    assert_eq!(
        status, 200,
        "SearchTransitGatewayRoutes must succeed, got {status} with body {body}"
    );
    elements(&body, "destinationCidrBlock")
}

/// Where the traffic the deleted route matched went, which is what one row varies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// `Blackhole`: the traffic was dropped, and the route names no attachment.
    Blackhole,
    /// `TransitGatewayAttachmentId`: the traffic went to a seeded VPC attachment.
    Attachment,
}

/// One delete, as a row of the table: the destination the create named, the destination the
/// DELETE names, the canonical form of that one prefix, and where the route sent its traffic.
struct Case {
    /// The case name every assertion of the row quotes.
    name: &'static str,
    /// The `DestinationCidrBlock` the create carried.
    created: &'static str,
    /// The `DestinationCidrBlock` the delete carries — another spelling of the same prefix on
    /// the rows that vary it.
    deleted: &'static str,
    /// The canonical form of that prefix, which is what names the route in its table.
    canonical: &'static str,
    /// Where the matching traffic went.
    target: Target,
}

/// Deleting a route takes it out of the table it is in and answers it as stored, in the terminal
/// `deleted` state: the canonical destination, the `static` type the create fixed, the
/// attachment it forwarded to when it had one — and the table then reports no route for that
/// destination at all.
#[tokio::test]
async fn deleting_a_route_removes_it_and_answers_it_deleted() {
    // Rows differ along the address family, the prefix length, whether the delete spells the
    // destination the way the create did, and where the matching traffic went.
    let cases = [
        Case {
            name: "an IPv4 /16 that forwarded to an attachment",
            created: "10.0.0.0/16",
            deleted: "10.0.0.0/16",
            canonical: "10.0.0.0/16",
            target: Target::Attachment,
        },
        Case {
            name: "an IPv4 /24 that dropped its traffic",
            created: "192.168.7.0/24",
            deleted: "192.168.7.0/24",
            canonical: "192.168.7.0/24",
            target: Target::Blackhole,
        },
        Case {
            name: "an IPv4 /32 that forwarded to an attachment",
            created: "203.0.113.9/32",
            deleted: "203.0.113.9/32",
            canonical: "203.0.113.9/32",
            target: Target::Attachment,
        },
        Case {
            name: "a prefix the delete spells with its host bits set",
            created: "10.1.2.0/24",
            deleted: "10.1.2.5/24",
            canonical: "10.1.2.0/24",
            target: Target::Blackhole,
        },
        Case {
            name: "a prefix the CREATE spelled with its host bits set",
            created: "172.16.9.9/16",
            deleted: "172.16.0.0/16",
            canonical: "172.16.0.0/16",
            target: Target::Attachment,
        },
        Case {
            name: "an IPv6 /64 that dropped its traffic",
            created: "2001:db8:1:2::/64",
            deleted: "2001:db8:1:2::/64",
            canonical: "2001:db8:1:2::/64",
            target: Target::Blackhole,
        },
        Case {
            name: "an IPv6 /56 the delete spells with its host bits set",
            created: "2001:db8:3::/56",
            deleted: "2001:db8:3:ff::/56",
            canonical: "2001:db8:3::/56",
            target: Target::Attachment,
        },
    ];

    for case in cases {
        let Case {
            name,
            created,
            deleted,
            canonical,
            target,
        } = case;
        let (router, engine) = super::ec2_query::emulator();
        let route_table_id = route_table(&router).await;
        let attachment_id = match target {
            Target::Blackhole => None,
            Target::Attachment => Some(seed_attachment(&engine)),
        };
        create_route(&router, &route_table_id, created, attachment_id.as_deref()).await;

        let (status, body) = invoke(
            &router,
            "DeleteTransitGatewayRoute",
            &delete_request(&route_table_id, deleted),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected HTTP 200 from the delete, got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "destinationCidrBlock").as_deref(),
            Some(canonical),
            "case {name:?}: expected the canonical form of the destination, got {body}"
        );
        assert_eq!(
            element(&body, "type").as_deref(),
            Some(TRANSIT_GATEWAY_ROUTE_TYPE_STATIC),
            "case {name:?}: expected the type the create fixed, got {body}"
        );
        assert_eq!(
            element(&body, "state").as_deref(),
            Some(TRANSIT_GATEWAY_ROUTE_STATE_DELETED),
            "case {name:?}: expected the terminal state a deleted route is reported in, got \
             {body}"
        );
        match attachment_id.as_deref() {
            None => assert!(
                element(&body, "transitGatewayAttachmentId").is_none(),
                "case {name:?}: a route that dropped its traffic reached no attachment, got \
                 {body}"
            ),
            Some(attachment_id) => {
                assert_eq!(
                    element(&body, "transitGatewayAttachmentId").as_deref(),
                    Some(attachment_id),
                    "case {name:?}: expected the attachment the route forwarded to, got {body}"
                );
                assert_eq!(
                    element(&body, "resourceId").as_deref(),
                    Some(ATTACHED_VPC_ID),
                    "case {name:?}: expected the stored attachment's own resource, got {body}"
                );
                assert_eq!(
                    element(&body, "resourceType").as_deref(),
                    Some(TRANSIT_GATEWAY_ATTACHMENT_RESOURCE_TYPE_VPC),
                    "case {name:?}: expected the stored attachment's resource type, got {body}"
                );
            }
        }

        // The route is OUT of the table: nothing is stored for it, the search of the table
        // reports no route at all, and a second delete of the same destination has nothing to
        // remove.
        assert_eq!(
            stored_routes(&engine, &route_table_id),
            0,
            "case {name:?}: expected the delete to have taken the route out of the store"
        );
        let reported = searched_destinations(&router, &route_table_id).await;
        assert!(
            reported.is_empty(),
            "case {name:?}: expected the table to report no route after the delete, got \
             {reported:?}"
        );
        let (status, body) = invoke(
            &router,
            "DeleteTransitGatewayRoute",
            &delete_request(&route_table_id, deleted),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {name:?}: expected HTTP 400 from a second delete, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_ROUTE_NOT_FOUND,
            "case {name:?}: expected the code for a route the table does not hold, got {body}"
        );
    }
}

/// A route is named by the destination it matches inside ONE table: a delete takes away exactly
/// that route, leaving the table's other routes and the other table's route for the same
/// destination exactly as they were.
#[tokio::test]
async fn a_delete_takes_away_only_the_route_it_names() {
    // Rows differ along which of the table's routes is deleted and how many are left behind.
    let held = ["10.0.0.0/16", "10.1.0.0/16", "2001:db8::/32"];
    let cases = [
        ("the first destination in order", "10.0.0.0/16"),
        ("a middle destination", "10.1.0.0/16"),
        ("the last destination in order", "2001:db8::/32"),
    ];

    for (name, deleted) in cases {
        let (router, engine) = super::ec2_query::emulator();
        let route_table_id = route_table(&router).await;
        // A SECOND transit gateway, so its own route table holds the same destinations: a route
        // belongs to one table, so a delete in one must not touch the other.
        let other_route_table_id = route_table(&router).await;
        for destination in held {
            create_route(&router, &route_table_id, destination, None).await;
            create_route(&router, &other_route_table_id, destination, None).await;
        }

        let (status, body) = invoke(
            &router,
            "DeleteTransitGatewayRoute",
            &delete_request(&route_table_id, deleted),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected HTTP 200 from the delete, got {status} with body {body}"
        );

        let expected: Vec<String> = held
            .iter()
            .filter(|destination| **destination != deleted)
            .map(|destination| destination.to_string())
            .collect();
        let reported = searched_destinations(&router, &route_table_id).await;
        assert_eq!(
            reported, expected,
            "case {name:?}: expected the table's other routes to be left alone, got {reported:?}"
        );
        assert_eq!(
            stored_routes(&engine, &route_table_id),
            expected.len(),
            "case {name:?}: expected only the named route to have left the store"
        );
        let untouched = searched_destinations(&router, &other_route_table_id).await;
        assert_eq!(
            untouched,
            held.iter()
                .map(|destination| destination.to_string())
                .collect::<Vec<_>>(),
            "case {name:?}: expected the other table's routes to be left alone, got {untouched:?}"
        );
    }
}

/// How a refused delete names the route table it addressed, so the row can build its request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Table {
    /// The route table that holds the seeded route.
    Held,
    /// A well-formed transit gateway route table id the account holds no table for.
    Unknown,
    /// Something that is not a transit gateway route table id at all.
    Malformed,
    /// No `TransitGatewayRouteTableId` member at all.
    Absent,
}

/// One refused delete, as a row of the table.
struct Refusal {
    /// The case name every assertion of the row quotes.
    name: &'static str,
    /// Which route table the request names.
    table: Table,
    /// The `DestinationCidrBlock` the request carries, or `None` for a request that carries no
    /// such member at all.
    destination: Option<&'static str>,
    /// Whether the request asks for a dry run.
    dry_run: bool,
    /// The HTTP status the refusal carries.
    status: u16,
    /// The EC2 error code the refusal carries.
    code: &'static str,
}

/// A delete this service cannot carry out is refused with the code for the member at fault, in
/// the order the operation resolves them, and takes nothing out of the store.
#[tokio::test]
async fn a_delete_it_cannot_carry_out_is_refused_and_removes_nothing() {
    /// The destination of the one route every row seeds, which no refusal may remove.
    const SEEDED: &str = "10.9.0.0/16";

    // Rows differ along which member is at fault: a member the request left out, a value that
    // is not of the member's form, a well-formed id that resolves to nothing, a destination the
    // table holds no route for, and the flag that asks about the caller rather than about the
    // route.
    let cases = [
        Refusal {
            name: "no destination at all",
            table: Table::Held,
            destination: None,
            dry_run: false,
            status: 400,
            code: MISSING_PARAMETER,
        },
        Refusal {
            name: "no route table id at all",
            table: Table::Absent,
            destination: Some(SEEDED),
            dry_run: false,
            status: 400,
            code: MISSING_PARAMETER,
        },
        Refusal {
            name: "a destination that is not an address prefix",
            table: Table::Held,
            destination: Some("not-a-cidr"),
            dry_run: false,
            status: 400,
            code: INVALID_PARAMETER_VALUE,
        },
        Refusal {
            name: "a destination with a prefix length past the family's width",
            table: Table::Held,
            destination: Some("10.9.0.0/33"),
            dry_run: false,
            status: 400,
            code: INVALID_PARAMETER_VALUE,
        },
        Refusal {
            name: "a bad destination beside a malformed route table id",
            table: Table::Malformed,
            destination: Some("not-a-cidr"),
            dry_run: false,
            status: 400,
            code: INVALID_PARAMETER_VALUE,
        },
        Refusal {
            name: "something that is not a route table id at all",
            table: Table::Malformed,
            destination: Some(SEEDED),
            dry_run: false,
            status: 400,
            code: INVALID_ROUTE_TABLE_ID_MALFORMED,
        },
        Refusal {
            name: "a route table id the account holds no table for",
            table: Table::Unknown,
            destination: Some(SEEDED),
            dry_run: false,
            status: 400,
            code: INVALID_ROUTE_TABLE_ID_NOT_FOUND,
        },
        Refusal {
            name: "a destination the table holds no route for",
            table: Table::Held,
            destination: Some("10.250.0.0/16"),
            dry_run: false,
            status: 400,
            code: INVALID_ROUTE_NOT_FOUND,
        },
        Refusal {
            name: "a dry run of a delete that would succeed",
            table: Table::Held,
            destination: Some(SEEDED),
            dry_run: true,
            status: DRY_RUN_STATUS,
            code: DRY_RUN_OPERATION,
        },
        Refusal {
            name: "a dry run naming a route table the account holds no table for",
            table: Table::Unknown,
            destination: Some(SEEDED),
            dry_run: true,
            status: DRY_RUN_STATUS,
            code: DRY_RUN_OPERATION,
        },
    ];

    for case in cases {
        let Refusal {
            name,
            table,
            destination,
            dry_run,
            status: expected_status,
            code,
        } = case;
        let (router, engine) = super::ec2_query::emulator();
        let route_table_id = route_table(&router).await;
        create_route(&router, &route_table_id, SEEDED, None).await;

        let mut request = Vec::new();
        match table {
            Table::Held => request.push(param("TransitGatewayRouteTableId", &route_table_id)),
            // A well-formed id of this kind the account holds no table for.
            Table::Unknown => request.push(param(
                "TransitGatewayRouteTableId",
                "tgw-rtb-00000000000000aaa",
            )),
            Table::Malformed => {
                request.push(param("TransitGatewayRouteTableId", "route-table-one"));
            }
            Table::Absent => {}
        }
        if let Some(destination) = destination {
            request.push(param("DestinationCidrBlock", destination));
        }
        if dry_run {
            request.push(param("DryRun", "true"));
        }

        let (status, body) = invoke(&router, "DeleteTransitGatewayRoute", &request).await;
        assert_eq!(
            status, expected_status,
            "case {name:?}: expected HTTP {expected_status}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            code,
            "case {name:?}: expected the code for the member at fault, got {body}"
        );
        assert_eq!(
            stored_routes(&engine, &route_table_id),
            1,
            "case {name:?}: expected the refused delete to have removed nothing"
        );
        assert_eq!(
            searched_destinations(&router, &route_table_id).await,
            vec![SEEDED.to_string()],
            "case {name:?}: expected the seeded route to still be in the table"
        );
    }
}

/// A route of a transit gateway is named by the PAIR (table, destination), so the refusal for a
/// destination the table holds no route for names both sides of it, in the sentence EC2 words
/// that code with — and the destination it names is the one the REQUEST spelled.
#[tokio::test]
async fn the_route_not_found_refusal_names_the_destination_and_the_table() {
    // Rows differ along the address family of the destination that resolves to nothing and
    // along whether the request spelled it canonically.
    let cases = [
        "10.250.0.0/16",
        "203.0.113.0/24",
        "192.168.9.9/24",
        "2001:db8:dead::/48",
    ];

    for destination in cases {
        let (router, _engine) = super::ec2_query::emulator();
        let route_table_id = route_table(&router).await;

        let (status, body) = invoke(
            &router,
            "DeleteTransitGatewayRoute",
            &delete_request(&route_table_id, destination),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {destination:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_ROUTE_NOT_FOUND,
            "case {destination:?}: expected the code for a route the table does not hold, got \
             {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "Route {destination} does not exists in Transit Gateway Route Table \
                 {route_table_id}."
            ),
            "case {destination:?}: expected the sentence EC2 words this code with, got {body}"
        );
    }
}
