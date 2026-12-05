// SPDX-License-Identifier: CC0-1.0

//! What makes a route table DELETABLE, driven end to end over the wire the service speaks
//! (`ec2Query`: an `application/x-www-form-urlencoded` POST whose body carries `Action=…`,
//! answered with XML — README.md / OPERATIONS.md "Wire protocol").
//!
//! THE RULE: `DeleteRouteTable` names exactly two preconditions — "you must disassociate the
//! route table from any subnets before you can delete it. You can't delete the main route
//! table" — and models no error at all, so a NON-MAIN table that no live association names any
//! more is deleted and answered HTTP 200 with the `return` `true` envelope EC2 serves for a
//! `Unit` output, HOWEVER that association came to an end: a `DisassociateRouteTable` the
//! caller made, or the removal of the resource on the other side of the pair (the subnet it
//! bound, the gateway it bound), which cannot leave an association behind that outlives it.
//! The precondition is a question about what the store holds NOW, never about what was once
//! associated.
//!
//! The rows span what that rule generalises over: how many subnets the table covered (none,
//! one, two, three), and how each of those associations ended — explicitly, with the subnet
//! that held it, or a mixture of both within one table. A second test covers the edge
//! association's end, the gateway's counterpart of the same rule, and pins the other side of
//! it: for as long as the association really binds something the delete IS refused with
//! `DependencyViolation`.
//!
//! The recorded case this suite was written for — a custom table whose only association was a
//! subnet deleted in the step before the table's own delete — is one row among them, and the
//! teardown each row finishes with (the remaining subnets, the gateway's detach and delete,
//! then the VPC) is what a client doing ordered teardown runs once the table is gone.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, envelope_children, error_code, error_message, filters};
use super::wire::{child_text, document, param, set_items, Param};

/// The Region every call here is signed for. Nothing asserted here is a fact of the Region; it
/// only picks which account's network the store holds.
const REGION: &str = "us-east-1";

/// EC2's code for a delete something still depends on (EC2 API "Error codes":
/// `DependencyViolation`).
const DEPENDENCY_VIOLATION: &str = "DependencyViolation";

/// EC2's code for a request that named a route table id this account holds no table for
/// (EC2 API "Error codes": `InvalidRouteTableID.NotFound`).
const INVALID_ROUTE_TABLE_ID_NOT_FOUND: &str = "InvalidRouteTableID.NotFound";

/// The emulator the tests drive, as [`super::ec2_query::emulator`] builds it. The store is
/// reached only through the wire here, so the engine handle is not needed.
fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn call(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// One `action` call that must answer the `requestId` + `return=true` success envelope EC2
/// serves for a call whose modelled output is `Unit`, as its body.
async fn unit_success(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
) -> String {
    let (status, body) = call(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    assert_eq!(
        envelope_children(case, &body, action, "return"),
        vec!["true".to_string()],
        "case {case:?}: expected {action}Response to carry return=true, got {body}"
    );
    assert!(
        envelope_children(case, &body, action, "requestId")
            .first()
            .is_some_and(|request_id| !request_id.is_empty()),
        "case {case:?}: expected {action}Response to carry a requestId, got {body}"
    );
    body
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, action, params).await;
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

/// A VPC with `cidr_block`, as its id.
async fn create_vpc(case: &str, router: &MultiServiceRouter, cidr_block: &str) -> String {
    let body = ok(case, router, "CreateVpc", &[param("CidrBlock", cidr_block)]).await;
    member(case, &body, "vpcId")
}

/// An internet gateway attached to `vpc_id`, as its id — the target the route each row's table
/// carries points at, so the table under test is one a client really routed through.
async fn attached_internet_gateway(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
) -> String {
    let body = ok(case, router, "CreateInternetGateway", &[]).await;
    let internet_gateway_id = member(case, &body, "internetGatewayId");
    unit_success(
        case,
        router,
        "AttachInternetGateway",
        &[
            param("InternetGatewayId", &internet_gateway_id),
            param("VpcId", vpc_id),
        ],
    )
    .await;
    internet_gateway_id
}

/// A route table of `vpc_id` routing `0.0.0.0/0` through `gateway_id`, as its id.
async fn routed_table(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    gateway_id: &str,
) -> String {
    let body = ok(case, router, "CreateRouteTable", &[param("VpcId", vpc_id)]).await;
    let route_table_id = member(case, &body, "routeTableId");
    ok(
        case,
        router,
        "CreateRoute",
        &[
            param("RouteTableId", &route_table_id),
            param("DestinationCidrBlock", "0.0.0.0/0"),
            param("GatewayId", gateway_id),
        ],
    )
    .await;
    route_table_id
}

/// A subnet of `vpc_id` with `cidr_block`, as its id.
async fn create_subnet(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    cidr_block: &str,
) -> String {
    let body = ok(
        case,
        router,
        "CreateSubnet",
        &[param("VpcId", vpc_id), param("CidrBlock", cidr_block)],
    )
    .await;
    member(case, &body, "subnetId")
}

/// Every association the reader reports on `route_table_id` that is not the VPC's implicit
/// (main) one, as the pair of what it binds — the subnet id or the gateway id — and the state
/// it is reported in (`RouteTableAssociation$AssociationState`).
async fn explicit_associations(
    case: &str,
    router: &MultiServiceRouter,
    route_table_id: &str,
) -> Vec<(String, Option<String>)> {
    let body = ok(
        case,
        router,
        "DescribeRouteTables",
        &[param("RouteTableId.1", route_table_id)],
    )
    .await;
    let parsed = document(case, &body);
    set_items(parsed.root_element(), "routeTableSet")
        .into_iter()
        .flat_map(|table| set_items(table, "associationSet"))
        .filter(|association| child_text(*association, "main").as_deref() != Some("true"))
        .map(|association| {
            let bound = child_text(association, "subnetId")
                .or_else(|| child_text(association, "gatewayId"))
                .unwrap_or_default();
            let state = set_items(association, "associationState")
                .into_iter()
                .next()
                .and_then(|state| child_text(state, "state"))
                .or_else(|| child_text(association, "state"));
            (bound, state)
        })
        .collect()
}

/// Every route table of `vpc_id`, as the `vpc-id`-narrowed `DescribeRouteTables` reports them:
/// the id of each ITEM of the reported set, so a `routeTableId` an association carries is not
/// counted as a table of its own.
async fn tables_of_vpc(case: &str, router: &MultiServiceRouter, vpc_id: &str) -> Vec<String> {
    let body = ok(
        case,
        router,
        "DescribeRouteTables",
        &filters(&[("vpc-id", &[vpc_id])]),
    )
    .await;
    let parsed = document(case, &body);
    let mut reported: Vec<String> = set_items(parsed.root_element(), "routeTableSet")
        .into_iter()
        .filter_map(|table| child_text(table, "routeTableId"))
        .collect();
    reported.sort();
    reported
}

/// The id of the one table the reader reports for `route_table_id`, asserting it is still
/// there — the read a refused delete has to leave intact.
async fn reported_table(case: &str, router: &MultiServiceRouter, route_table_id: &str) -> String {
    let body = ok(
        case,
        router,
        "DescribeRouteTables",
        &[param("RouteTableId.1", route_table_id)],
    )
    .await;
    let reported = elements(&body, "routeTableId");
    assert!(
        reported.contains(&route_table_id.to_string()),
        "case {case:?}: expected {route_table_id} still reported, got {body}"
    );
    route_table_id.to_string()
}

/// Assert `route_table_id` names no table of the account any more: its own reader answers that
/// resource's not-found code for it, which is also what a second delete of it gets.
async fn assert_gone(case: &str, router: &MultiServiceRouter, route_table_id: &str) {
    for action in ["DescribeRouteTables", "DeleteRouteTable"] {
        let params = if action == "DescribeRouteTables" {
            vec![param("RouteTableId.1", route_table_id)]
        } else {
            vec![param("RouteTableId", route_table_id)]
        };
        let (status, body) = call(router, action, &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected {action} to report {route_table_id} for nobody, got \
             {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_ROUTE_TABLE_ID_NOT_FOUND,
            "case {case:?}: expected {INVALID_ROUTE_TABLE_ID_NOT_FOUND} from {action}, got {body}"
        );
    }
}

/// How one subnet's association with the table under test comes to an end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// The caller takes the association away: "after you perform this action, the subnet no
    /// longer uses the routes in the route table" (`DisassociateRouteTable`).
    Disassociated,
    /// The SUBNET goes, and the association — which is the pair — cannot outlive it.
    SubnetDeleted,
}

/// One row of the table: the VPC's block and how each of its subnets' associations ends.
struct Row {
    case: &'static str,
    vpc_cidr: &'static str,
    /// The third octet of each subnet's `/24` is its position here, so a row's blocks are
    /// inside its own VPC whatever the row asks for.
    endings: &'static [Ending],
}

/// The rows: a table nothing was ever associated with, the recorded shape (one subnet, deleted),
/// the explicit disassociate of one, two subnets whose associations end the same way, two that
/// end differently, and three mixed.
const ROWS: &[Row] = &[
    Row {
        case: "a table no subnet was ever associated with",
        vpc_cidr: "10.120.0.0/16",
        endings: &[],
    },
    Row {
        case: "one subnet, deleted while it was still associated",
        vpc_cidr: "10.121.0.0/16",
        endings: &[Ending::SubnetDeleted],
    },
    Row {
        case: "one subnet, explicitly disassociated",
        vpc_cidr: "10.122.0.0/16",
        endings: &[Ending::Disassociated],
    },
    Row {
        case: "two subnets, both deleted while associated",
        vpc_cidr: "10.123.0.0/16",
        endings: &[Ending::SubnetDeleted, Ending::SubnetDeleted],
    },
    Row {
        case: "two subnets, one disassociated and one deleted",
        vpc_cidr: "10.124.0.0/16",
        endings: &[Ending::Disassociated, Ending::SubnetDeleted],
    },
    Row {
        case: "three subnets, ending every way",
        vpc_cidr: "10.125.0.0/16",
        endings: &[
            Ending::SubnetDeleted,
            Ending::Disassociated,
            Ending::SubnetDeleted,
        ],
    },
];

/// THE RULE for a subnet's association: the non-main table is deletable the moment no live
/// association names it, whether the caller took the association away or the subnet that held
/// it went — and the rest of the ordered teardown then converges.
#[tokio::test]
async fn a_non_main_table_is_deletable_once_no_live_association_names_it() {
    for row in ROWS {
        let case = row.case;
        let router = emulator();
        let vpc_id = create_vpc(case, &router, row.vpc_cidr).await;
        let internet_gateway_id = attached_internet_gateway(case, &router, &vpc_id).await;
        let route_table_id = routed_table(case, &router, &vpc_id, &internet_gateway_id).await;

        // One subnet per ending, each explicitly associated with the table under test.
        let mut subnets: Vec<(String, Ending, String)> = Vec::new();
        for (index, ending) in row.endings.iter().enumerate() {
            let cidr_block = format!(
                "{prefix}.{octet}.0/24",
                prefix = row
                    .vpc_cidr
                    .split('.')
                    .take(2)
                    .collect::<Vec<&str>>()
                    .join("."),
                octet = index + 1
            );
            let subnet_id = create_subnet(case, &router, &vpc_id, &cidr_block).await;
            let body = ok(
                case,
                &router,
                "AssociateRouteTable",
                &[
                    param("RouteTableId", &route_table_id),
                    param("SubnetId", &subnet_id),
                ],
            )
            .await;
            let association_id = member(case, &body, "associationId");
            subnets.push((subnet_id, *ending, association_id));
        }

        // While a subnet really uses the table, the delete is refused — the other side of the
        // same precondition, so a row that associates nothing does not test it.
        if !subnets.is_empty() {
            let (status, body) = call(
                &router,
                "DeleteRouteTable",
                &[param("RouteTableId", &route_table_id)],
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the delete of a table its subnets still use refused, \
                 got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                DEPENDENCY_VIOLATION,
                "case {case:?}: expected {DEPENDENCY_VIOLATION}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                format!(
                    "The routeTable '{route_table_id}' has dependencies and cannot be deleted."
                ),
                "case {case:?}: expected the refusal to name {route_table_id}, got {body}"
            );
            reported_table(case, &router, &route_table_id).await;
        }

        // Each association ends the way the row says.
        for (subnet_id, ending, association_id) in &subnets {
            match ending {
                Ending::Disassociated => {
                    ok(
                        case,
                        &router,
                        "DisassociateRouteTable",
                        &[param("AssociationId", association_id)],
                    )
                    .await;
                }
                Ending::SubnetDeleted => {
                    unit_success(
                        case,
                        &router,
                        "DeleteSubnet",
                        &[param("SubnetId", subnet_id)],
                    )
                    .await;
                }
            }
        }

        // Nothing names the table any more: no association survives the subnet it bound, so
        // the reader reports none — a deleted subnet's row is not left behind for it.
        let left = explicit_associations(case, &router, &route_table_id).await;
        assert!(
            left.is_empty(),
            "case {case:?}: expected no explicit association left on {route_table_id}, got \
             {left:?}"
        );

        // So the delete is carried out, and answers the Unit success envelope.
        unit_success(
            case,
            &router,
            "DeleteRouteTable",
            &[param("RouteTableId", &route_table_id)],
        )
        .await;
        assert_gone(case, &router, &route_table_id).await;

        // The VPC's own table is untouched by the delete of a table beside it, and is still
        // refused for being the main one.
        let main_table_id = {
            let reported = tables_of_vpc(case, &router, &vpc_id).await;
            assert_eq!(
                reported.len(),
                1,
                "case {case:?}: expected only the VPC's main table left, got {reported:?}"
            );
            reported.into_iter().next().unwrap_or_default()
        };
        let (status, body) = call(
            &router,
            "DeleteRouteTable",
            &[param("RouteTableId", &main_table_id)],
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, DEPENDENCY_VIOLATION),
            "case {case:?}: expected the main table's delete refused, got {status} with body \
             {body}"
        );

        // And the ordered teardown converges from here: whatever subnets are left, then the
        // gateway's detach and delete, then the VPC itself.
        for (subnet_id, ending, _) in &subnets {
            if *ending == Ending::SubnetDeleted {
                continue;
            }
            unit_success(
                case,
                &router,
                "DeleteSubnet",
                &[param("SubnetId", subnet_id)],
            )
            .await;
        }
        unit_success(
            case,
            &router,
            "DetachInternetGateway",
            &[
                param("InternetGatewayId", &internet_gateway_id),
                param("VpcId", &vpc_id),
            ],
        )
        .await;
        unit_success(
            case,
            &router,
            "DeleteInternetGateway",
            &[param("InternetGatewayId", &internet_gateway_id)],
        )
        .await;
        unit_success(case, &router, "DeleteVpc", &[param("VpcId", &vpc_id)]).await;
    }
}

/// The same rule for the GATEWAY side of the pair: an edge association binds the table for as
/// long as it is there, so the delete is refused; and it cannot outlive the gateway it named,
/// so the table is deletable once that gateway is gone.
#[tokio::test]
async fn a_table_whose_edge_association_went_with_its_gateway_is_deletable() {
    let case = "an internet gateway's edge association, ended by deleting the gateway";
    let router = emulator();
    let vpc_id = create_vpc(case, &router, "10.126.0.0/16").await;
    let internet_gateway_id = attached_internet_gateway(case, &router, &vpc_id).await;
    let body = ok(
        case,
        &router,
        "CreateRouteTable",
        &[param("VpcId", &vpc_id)],
    )
    .await;
    let route_table_id = member(case, &body, "routeTableId");
    ok(
        case,
        &router,
        "AssociateRouteTable",
        &[
            param("RouteTableId", &route_table_id),
            param("GatewayId", &internet_gateway_id),
        ],
    )
    .await;

    // The gateway's traffic follows this table's routes, so the table has a dependency.
    let bound = explicit_associations(case, &router, &route_table_id).await;
    assert_eq!(
        bound.len(),
        1,
        "case {case:?}: expected the edge association reported on {route_table_id}, got {bound:?}"
    );
    assert_eq!(
        bound[0].0, internet_gateway_id,
        "case {case:?}: expected the association to name {internet_gateway_id}, got {bound:?}"
    );
    let (status, body) = call(
        &router,
        "DeleteRouteTable",
        &[param("RouteTableId", &route_table_id)],
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, DEPENDENCY_VIOLATION),
        "case {case:?}: expected the delete of a table a gateway still uses refused, got \
         {status} with body {body}"
    );

    // The gateway goes, and the association that named it goes with it.
    unit_success(
        case,
        &router,
        "DetachInternetGateway",
        &[
            param("InternetGatewayId", &internet_gateway_id),
            param("VpcId", &vpc_id),
        ],
    )
    .await;
    unit_success(
        case,
        &router,
        "DeleteInternetGateway",
        &[param("InternetGatewayId", &internet_gateway_id)],
    )
    .await;
    let left = explicit_associations(case, &router, &route_table_id).await;
    assert!(
        left.is_empty(),
        "case {case:?}: expected no association to outlive {internet_gateway_id}, got {left:?}"
    );

    unit_success(
        case,
        &router,
        "DeleteRouteTable",
        &[param("RouteTableId", &route_table_id)],
    )
    .await;
    assert_gone(case, &router, &route_table_id).await;
    unit_success(case, &router, "DeleteVpc", &[param("VpcId", &vpc_id)]).await;
}
