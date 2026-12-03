// SPDX-License-Identifier: CC0-1.0

//! What a ROUTE-TABLE READ reports, driven over the wire the service speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=DescribeRouteTables`,
//! answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: **a route-table read projects the table AS THE STORE HOLDS IT AT THE
//! INSTANT IT ANSWERS** — every route the preceding calls put in it, each with the state its
//! target's CURRENT availability gives it ("the `blackhole` state indicates that the route's
//! target isn't available (for example, the specified gateway isn't attached to the VPC…)",
//! `Route$State`), every association those calls made or moved, and the tags they assigned —
//! whichever way the request SELECTS the table, while an id the store holds no table for is
//! refused rather than projected.
//!
//! The rows differ along what that rule generalises over:
//!
//! * the SELECTION FORM — the id list, each filter family the operation documents
//!   (`route-table-id`, `vpc-id`, `association.subnet-id`, `route.gateway-id` —
//!   `DescribeRouteTablesRequest$Filters`), and no selection at all, which is the documented
//!   default ("the default is to describe all your route tables");
//! * the MUTATION a later read has to reflect — a route created, its target detached and
//!   attached again, the prefix-list route a gateway VPC endpoint adds, an association made and
//!   then moved to another table of the VPC, and a table deleted.
//!
//! No row is the specification: the same projection is asserted under every selection form after
//! every mutation, so neither a selection path nor a mutation path can keep a stale answer of
//! its own.
//!
//! What it adds to its siblings: [`super::route_state_follows_target_availability`] pins which
//! KIND of target makes a route black and which call takes it out of service,
//! [`super::replace_route_table_association`] what a swap answers,
//! [`super::create_vpc_endpoint_route_table_associations`] which tables a gateway endpoint routes
//! through, [`super::vpc_internet_path`] the attachment plane, and
//! [`super::delete_route_table`] what a delete refuses; none of them walks ONE table through a
//! whole trajectory asserting its WHOLE projection — routes, associations and tags together —
//! under every selection form after each mutation in turn, which is what this suite does.

use std::collections::BTreeMap;

use ec2::ops::types::{
    ROUTE_ORIGIN_VALUES, ROUTE_STATE_VALUES, ROUTE_TABLE_ASSOCIATION_STATE_CODE_VALUES,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{
    element, elements, error_code, error_message, filters, indexed, tag_specification,
};
use super::wire::{child, child_text, document, param, set_items, Param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-2";

/// The block of the VPC every case builds in, and the subnet-sized block inside it. The VPC's
/// own block is the destination of the local route every table comes with, which is the control
/// row of the route assertions: no mutation below takes the VPC itself away.
const VPC_CIDR: &str = "10.60.0.0/16";
const SUBNET_CIDR: &str = "10.60.1.0/24";

/// The destination of the route whose target the cases take away and give back.
const DEFAULT_ROUTE: &str = "0.0.0.0/0";

/// The value of the `Name` tag the table is created with, so the read's `tagSet` is asserted
/// along with its routes and associations.
const TABLE_NAME: &str = "egress";

/// The wire spellings this suite asserts a reported route and association by, written out as the
/// model fixes them rather than read off the implementation's own constants: the `RouteState`
/// members `active` and `blackhole`, the `RouteOrigin` members `CreateRouteTable` (the local
/// route a table comes with) and `CreateRoute` (a route a later call put in it), and the
/// `RouteTableAssociationStateCode` member `associated`. Each is checked against the catalog the
/// model generates ([`assert_spellings_are_modelled`]).
const ACTIVE: &str = "active";
const BLACKHOLE: &str = "blackhole";
const ORIGIN_CREATE_ROUTE_TABLE: &str = "CreateRouteTable";
const ORIGIN_CREATE_ROUTE: &str = "CreateRoute";
const ASSOCIATED: &str = "associated";

/// The target of the local route every route table comes with: "your VPC automatically comes
/// with a main route table" whose local route covers the VPC's own address space, and its target
/// is reported as `local` (Amazon VPC User Guide, "Route tables").
const LOCAL: &str = "local";

/// Every spelling above is a member of the catalog the model publishes for its member, so a row
/// below cannot assert a word the service does not model.
fn assert_spellings_are_modelled() {
    for state in [ACTIVE, BLACKHOLE] {
        assert!(
            ROUTE_STATE_VALUES.contains(&state),
            "case {state:?}: expected it among the modelled route states {ROUTE_STATE_VALUES:?}"
        );
    }
    for origin in [ORIGIN_CREATE_ROUTE_TABLE, ORIGIN_CREATE_ROUTE] {
        assert!(
            ROUTE_ORIGIN_VALUES.contains(&origin),
            "case {origin:?}: expected it among the modelled route origins \
             {ROUTE_ORIGIN_VALUES:?}"
        );
    }
    assert!(
        ROUTE_TABLE_ASSOCIATION_STATE_CODE_VALUES.contains(&ASSOCIATED),
        "case {ASSOCIATED:?}: expected it among the modelled association states \
         {ROUTE_TABLE_ASSOCIATION_STATE_CODE_VALUES:?}"
    );
}

/// The state an internet gateway's attachment is reported in while it holds: "for an internet
/// gateway, the state is `available` when attached to a VPC; otherwise, this value is not
/// returned" (`InternetGatewayAttachment$State`).
const ATTACHMENT_AVAILABLE: &str = "available";

/// EC2's error code and message for a route table id the account holds no table for (EC2 API
/// "Error codes": `InvalidRouteTableID.NotFound`). The text outside the quotes is fixed; the
/// quoted id is the one the REQUEST named.
const NOT_FOUND_CODE: &str = "InvalidRouteTableID.NotFound";
fn not_found_message(route_table_id: &str) -> String {
    format!("The routeTable ID '{route_table_id}' does not exist")
}

/// The emulator the tests drive, as [`super::ec2_query::emulator`] builds it.
fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn call(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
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
fn only(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// One route of a reported table: its target, its origin and the state the read gives it.
type ReportedRoute = (String, String, String);

/// One association of a reported table: its id, the subnet it binds, whether it is the VPC's
/// implicit main association, and the state it is reported in.
type ReportedAssociation = (String, String, Option<bool>, String);

/// A route table as a read projects it: its routes keyed by the destination each matches on, the
/// associations it carries in report order, and its tags.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReportedTable {
    routes: BTreeMap<String, ReportedRoute>,
    associations: Vec<ReportedAssociation>,
    tags: BTreeMap<String, String>,
}

/// The table `route_table_id` as the body projects it, or `None` when the body carries no such
/// table at all.
///
/// Read through the XML tree: the table's element is the one carrying BOTH that id and a `vpcId`
/// — an association item carries a `routeTableId` of its own — so a route, an association and a
/// tag are each read out of the table's own set rather than out of whatever element came first.
fn reported(case: &str, body: &str, route_table_id: &str) -> Option<ReportedTable> {
    let parsed = document(case, body);
    let table = parsed.descendants().find(|node| {
        node.is_element()
            && child_text(*node, "routeTableId").as_deref() == Some(route_table_id)
            && child(*node, "vpcId").is_some()
    })?;
    let routes = set_items(table, "routeSet")
        .into_iter()
        .map(|route| {
            // "Each route in a table specifies a destination and a target": the destination is
            // whichever of the three destination members the route carries.
            let destination = child_text(route, "destinationCidrBlock")
                .or_else(|| child_text(route, "destinationIpv6CidrBlock"))
                .or_else(|| child_text(route, "destinationPrefixListId"))
                .unwrap_or_default();
            (
                destination,
                (
                    child_text(route, "gatewayId").unwrap_or_default(),
                    child_text(route, "origin").unwrap_or_default(),
                    child_text(route, "state").unwrap_or_default(),
                ),
            )
        })
        .collect();
    let associations = set_items(table, "associationSet")
        .into_iter()
        .map(|association| {
            (
                child_text(association, "routeTableAssociationId").unwrap_or_default(),
                child_text(association, "subnetId").unwrap_or_default(),
                child_text(association, "main").map(|main| main == "true"),
                child(association, "associationState")
                    .and_then(|state| child_text(state, "state"))
                    .unwrap_or_default(),
            )
        })
        .collect();
    let tags = set_items(table, "tagSet")
        .into_iter()
        .map(|tag| {
            (
                child_text(tag, "key").unwrap_or_default(),
                child_text(tag, "value").unwrap_or_default(),
            )
        })
        .collect();
    Some(ReportedTable {
        routes,
        associations,
        tags,
    })
}

/// Every route table a `DescribeRouteTables` body selected, by id — the tables themselves, not
/// the ids their associations name.
fn selected_tables(case: &str, body: &str) -> Vec<String> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "vpcId").is_some())
        .filter_map(|node| child_text(node, "routeTableId"))
        .collect()
}

/// The selection forms a request can name `route_table_id` by, each as the form fields it
/// carries: the id list, the filter families the operation documents for a table, its VPC, the
/// subnet an association of it binds and the gateway a route of it targets
/// (`DescribeRouteTablesRequest$Filters`), and the documented default of naming nothing at all.
///
/// The association and route filters are given only where the table carries such a row: a filter
/// compares against the rows the table holds, so a table with none is no candidate for it.
fn selection_forms(
    route_table_id: &str,
    vpc_id: &str,
    association_subnet_id: Option<&str>,
    route_gateway_id: Option<&str>,
) -> Vec<(&'static str, Vec<Param>)> {
    let mut forms = vec![
        (
            "named by RouteTableIds",
            vec![param("RouteTableId.1", route_table_id)],
        ),
        (
            "the route-table-id filter",
            filters(&[("route-table-id", &[route_table_id])]),
        ),
        ("the vpc-id filter", filters(&[("vpc-id", &[vpc_id])])),
        ("no selection at all", Vec::new()),
    ];
    if let Some(subnet_id) = association_subnet_id {
        forms.push((
            "the association.subnet-id filter",
            filters(&[("association.subnet-id", &[subnet_id])]),
        ));
    }
    if let Some(gateway_id) = route_gateway_id {
        forms.push((
            "the route.gateway-id filter",
            filters(&[("route.gateway-id", &[gateway_id])]),
        ));
    }
    forms
}

/// Every selection form reports `route_table_id` exactly as `expected`.
async fn assert_reported_under_every_form(
    case: &str,
    router: &MultiServiceRouter,
    forms: &[(&'static str, Vec<Param>)],
    route_table_id: &str,
    expected: &ReportedTable,
) {
    for (form, params) in forms {
        let case = format!("{case}, {form}");
        let body = ok(&case, router, "DescribeRouteTables", params).await;
        let reported = reported(&case, &body, route_table_id).unwrap_or_else(|| {
            panic!("case {case:?}: expected {route_table_id} in the report, got {body}")
        });
        assert_eq!(
            reported, *expected,
            "case {case:?}: expected {expected:?} for {route_table_id}, got {reported:?} in \
             {body}"
        );
    }
}

/// The attachments `DescribeInternetGateways` reports for one gateway, as `(vpcId, state)`.
async fn reported_attachments(
    case: &str,
    router: &MultiServiceRouter,
    internet_gateway_id: &str,
) -> Vec<(String, String)> {
    let body = ok(
        case,
        router,
        "DescribeInternetGateways",
        &indexed("InternetGatewayId", &[internet_gateway_id]),
    )
    .await;
    let parsed = document(case, &body);
    let gateway = parsed
        .descendants()
        .find(|node| {
            node.is_element()
                && child_text(*node, "internetGatewayId").as_deref() == Some(internet_gateway_id)
        })
        .unwrap_or_else(|| panic!("case {case:?}: {internet_gateway_id} is not in {body}"));
    set_items(gateway, "attachmentSet")
        .into_iter()
        .map(|attachment| {
            (
                child_text(attachment, "vpcId").unwrap_or_default(),
                child_text(attachment, "state").unwrap_or_default(),
            )
        })
        .collect()
}

/// The id of the prefix list this Region publishes for the endpoint service `service_name`, read
/// off `DescribePrefixLists` — the operation that OWNS that value — rather than written out here.
/// It is the destination of the route a gateway endpoint adds to each table it is associated
/// with.
async fn published_prefix_list_id(
    case: &str,
    router: &MultiServiceRouter,
    service_name: &str,
) -> String {
    let body = ok(case, router, "DescribePrefixLists", &[]).await;
    let parsed = document(case, &body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child_text(*node, "prefixListId").is_some())
        .find(|node| child_text(*node, "prefixListName").as_deref() == Some(service_name))
        .and_then(|node| child_text(node, "prefixListId"))
        .unwrap_or_else(|| {
            panic!("case {case:?}: {REGION} publishes no prefix list for {service_name}: {body}")
        })
}

/// A route table of `vpc_id` carrying `tags`, as its id.
async fn create_route_table(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    tags: &[(&str, &str)],
) -> String {
    let mut params = vec![param("VpcId", vpc_id)];
    params.extend(tag_specification("route-table", tags));
    let body = ok(case, router, "CreateRouteTable", &params).await;
    only(case, &body, "routeTableId")
}

/// Every mutation a client makes to one route table is reflected by every later read of it,
/// under every form the request can select that table by.
#[tokio::test]
async fn a_read_reports_the_route_table_as_the_store_holds_it() {
    assert_spellings_are_modelled();
    let router = emulator();
    let case = "a table built up call by call";

    let body = ok(case, &router, "CreateVpc", &[param("CidrBlock", VPC_CIDR)]).await;
    let vpc_id = only(case, &body, "vpcId");
    let body = ok(
        case,
        &router,
        "CreateSubnet",
        &[param("VpcId", &vpc_id), param("CidrBlock", SUBNET_CIDR)],
    )
    .await;
    let subnet_id = only(case, &body, "subnetId");
    let table_id = create_route_table(case, &router, &vpc_id, &[("Name", TABLE_NAME)]).await;
    // The table the association moves to, so the swap is observed on both sides.
    let spare_id = create_route_table(case, &router, &vpc_id, &[]).await;

    let body = ok(case, &router, "CreateInternetGateway", &[]).await;
    let gateway_id = only(case, &body, "internetGatewayId");
    ok(
        case,
        &router,
        "AttachInternetGateway",
        &[
            param("InternetGatewayId", &gateway_id),
            param("VpcId", &vpc_id),
        ],
    )
    .await;
    ok(
        case,
        &router,
        "CreateRoute",
        &[
            param("RouteTableId", &table_id),
            param("DestinationCidrBlock", DEFAULT_ROUTE),
            param("GatewayId", &gateway_id),
        ],
    )
    .await;
    let body = ok(
        case,
        &router,
        "AssociateRouteTable",
        &[param("RouteTableId", &table_id), param("SubnetId", &subnet_id)],
    )
    .await;
    let association_id = only(case, &body, "associationId");

    // A GATEWAY VPC endpoint associated with the table: its own route is one the read has to
    // carry beside the routes a client created by hand.
    let service_name = format!("com.amazonaws.{REGION}.s3");
    let prefix_list_id = published_prefix_list_id(case, &router, &service_name).await;
    let body = ok(
        case,
        &router,
        "CreateVpcEndpoint",
        &[
            param("VpcId", &vpc_id),
            param("ServiceName", &service_name),
            param("VpcEndpointType", "Gateway"),
            param("RouteTableId.1", &table_id),
        ],
    )
    .await;
    let endpoint_id = only(case, &body, "vpcEndpointId");

    // The projection the table must answer with, as the state of its default route stands.
    let expected = |default_route_state: &str| ReportedTable {
        routes: BTreeMap::from([
            (
                VPC_CIDR.to_string(),
                (
                    LOCAL.to_string(),
                    ORIGIN_CREATE_ROUTE_TABLE.to_string(),
                    ACTIVE.to_string(),
                ),
            ),
            (
                DEFAULT_ROUTE.to_string(),
                (
                    gateway_id.clone(),
                    ORIGIN_CREATE_ROUTE.to_string(),
                    default_route_state.to_string(),
                ),
            ),
            (
                prefix_list_id.clone(),
                (
                    endpoint_id.clone(),
                    ORIGIN_CREATE_ROUTE.to_string(),
                    ACTIVE.to_string(),
                ),
            ),
        ]),
        associations: vec![(
            association_id.clone(),
            subnet_id.clone(),
            Some(false),
            ASSOCIATED.to_string(),
        )],
        tags: BTreeMap::from([(String::from("Name"), TABLE_NAME.to_string())]),
    };

    let forms = selection_forms(&table_id, &vpc_id, Some(&subnet_id), Some(&gateway_id));
    assert_reported_under_every_form(
        "every route and the association as created",
        &router,
        &forms,
        &table_id,
        &expected(ACTIVE),
    )
    .await;

    // The target of the default route goes away: the ROUTE is untouched, its state is not.
    ok(
        case,
        &router,
        "DetachInternetGateway",
        &[
            param("InternetGatewayId", &gateway_id),
            param("VpcId", &vpc_id),
        ],
    )
    .await;
    let attachments = reported_attachments("after the detach", &router, &gateway_id).await;
    assert!(
        attachments.is_empty(),
        "case {case:?}: expected a detached gateway to report no attachment, got {attachments:?}"
    );
    assert_reported_under_every_form(
        "the detached gateway's route blackholed",
        &router,
        &forms,
        &table_id,
        &expected(BLACKHOLE),
    )
    .await;

    // And comes back: the state follows the target in both directions, so the read is a function
    // of the store rather than of what happened to it.
    ok(
        case,
        &router,
        "AttachInternetGateway",
        &[
            param("InternetGatewayId", &gateway_id),
            param("VpcId", &vpc_id),
        ],
    )
    .await;
    let attachments = reported_attachments("after the re-attach", &router, &gateway_id).await;
    assert_eq!(
        attachments,
        vec![(vpc_id.clone(), ATTACHMENT_AVAILABLE.to_string())],
        "case {case:?}: expected the re-attached gateway to report its one attachment, got \
         {attachments:?}"
    );
    assert_reported_under_every_form(
        "the re-attached gateway's route active again",
        &router,
        &forms,
        &table_id,
        &expected(ACTIVE),
    )
    .await;

    // The association moves to the other table of the VPC: both sides of the swap are read back.
    let body = ok(
        case,
        &router,
        "ReplaceRouteTableAssociation",
        &[
            param("AssociationId", &association_id),
            param("RouteTableId", &spare_id),
        ],
    )
    .await;
    let new_association_id = only(case, &body, "newAssociationId");
    let mut moved_from = expected(ACTIVE);
    moved_from.associations.clear();
    assert_reported_under_every_form(
        "the table the association moved off",
        &router,
        &selection_forms(&table_id, &vpc_id, None, Some(&gateway_id)),
        &table_id,
        &moved_from,
    )
    .await;
    let moved_to = ReportedTable {
        routes: BTreeMap::from([(
            VPC_CIDR.to_string(),
            (
                LOCAL.to_string(),
                ORIGIN_CREATE_ROUTE_TABLE.to_string(),
                ACTIVE.to_string(),
            ),
        )]),
        associations: vec![(
            new_association_id,
            subnet_id.clone(),
            Some(false),
            ASSOCIATED.to_string(),
        )],
        tags: BTreeMap::new(),
    };
    assert_reported_under_every_form(
        "the table the association moved to",
        &router,
        &selection_forms(&spare_id, &vpc_id, Some(&subnet_id), None),
        &spare_id,
        &moved_to,
    )
    .await;

    // The selection follows the move as well: the subnet's association now selects the table
    // that holds it and no other.
    let case = "the subnet's association after the swap";
    let body = ok(
        case,
        &router,
        "DescribeRouteTables",
        &filters(&[("association.subnet-id", &[subnet_id.as_str()])]),
    )
    .await;
    let selected = selected_tables(case, &body);
    assert_eq!(
        selected,
        vec![spare_id.clone()],
        "case {case:?}: expected only {spare_id} selected by the subnet's association, got \
         {selected:?} in {body}"
    );
}

/// A route table id the store holds no table for is REFUSED when the request names it, and is
/// simply absent from a filtered read — whether it was deleted or never existed.
#[tokio::test]
async fn a_route_table_the_store_no_longer_holds_is_refused_by_id() {
    assert_spellings_are_modelled();
    // (case, how many tables the client creates, which of them is deleted, whether the deleted
    // table carried a route of its own)
    let cases: [(&str, usize, usize, bool); 4] = [
        ("the only table the client created", 1, 0, false),
        ("the first of three, carrying a route of its own", 3, 0, true),
        ("the middle of three", 3, 1, false),
        ("the last of three", 3, 2, true),
    ];

    for (case, count, deleted_at, carries_route) in cases {
        // One emulator per row, so the tables a row creates are its own.
        let router = emulator();
        let body = ok(case, &router, "CreateVpc", &[param("CidrBlock", VPC_CIDR)]).await;
        let vpc_id = only(case, &body, "vpcId");
        let mut tables = Vec::new();
        for _ in 0..count {
            tables.push(create_route_table(case, &router, &vpc_id, &[]).await);
        }
        let doomed = tables[deleted_at].clone();
        if carries_route {
            let body = ok(case, &router, "CreateInternetGateway", &[]).await;
            let gateway_id = only(case, &body, "internetGatewayId");
            ok(
                case,
                &router,
                "AttachInternetGateway",
                &[
                    param("InternetGatewayId", &gateway_id),
                    param("VpcId", &vpc_id),
                ],
            )
            .await;
            ok(
                case,
                &router,
                "CreateRoute",
                &[
                    param("RouteTableId", &doomed),
                    param("DestinationCidrBlock", DEFAULT_ROUTE),
                    param("GatewayId", &gateway_id),
                ],
            )
            .await;
        }

        // The table is readable right up to the delete, so the refusal below is the delete's
        // doing and not a table that was never there.
        let body = ok(
            case,
            &router,
            "DescribeRouteTables",
            &[param("RouteTableId.1", &doomed)],
        )
        .await;
        assert!(
            reported(case, &body, &doomed).is_some(),
            "case {case:?}: expected {doomed} readable before the delete, got {body}"
        );
        ok(
            case,
            &router,
            "DeleteRouteTable",
            &[param("RouteTableId", &doomed)],
        )
        .await;

        // A well-formed id of the same space the account never held a table for: the refusal is
        // about the store not holding the table, not about the delete.
        let never_held = "rtb-0a1b2c3d4e5f6a7b8";
        let survivors: Vec<String> = tables
            .iter()
            .filter(|table| **table != doomed)
            .cloned()
            .collect();
        // (why the id names no table, the id list the request carries, the id the refusal must
        // name)
        let mut refused: Vec<(String, Vec<Param>, String)> = vec![
            (
                "the deleted id on its own".to_string(),
                vec![param("RouteTableId.1", &doomed)],
                doomed.clone(),
            ),
            (
                "an id the account never held".to_string(),
                vec![param("RouteTableId.1", never_held)],
                never_held.to_string(),
            ),
        ];
        if let Some(survivor) = survivors.first() {
            // One unknown id refuses the whole request: a surviving table beside it is not an
            // answer to a request that also named one the store does not hold.
            refused.push((
                "the deleted id beside a surviving one".to_string(),
                indexed("RouteTableId", &[survivor.as_str(), doomed.as_str()]),
                doomed.clone(),
            ));
        }
        for (why, params, named) in &refused {
            let case = format!("{case}, {why}");
            let (status, body) = call(&router, "DescribeRouteTables", params).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the read of {named} refused, got {status} with body \
                 {body}"
            );
            assert_eq!(
                error_code(&body),
                NOT_FOUND_CODE,
                "case {case:?}: expected {NOT_FOUND_CODE}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                not_found_message(named),
                "case {case:?}: expected {:?}, got {:?}",
                not_found_message(named),
                error_message(&body)
            );
        }

        // A FILTER names no id, so it refuses nothing: the deleted table is simply not among the
        // tables it selects, while every surviving table still is.
        let by_id = ok(
            case,
            &router,
            "DescribeRouteTables",
            &filters(&[("route-table-id", &[doomed.as_str()])]),
        )
        .await;
        let selected = selected_tables(case, &by_id);
        assert!(
            selected.is_empty(),
            "case {case:?}: expected the deleted {doomed} to select nothing, got {selected:?} \
             in {by_id}"
        );
        let by_vpc = ok(
            case,
            &router,
            "DescribeRouteTables",
            &filters(&[("vpc-id", &[vpc_id.as_str()])]),
        )
        .await;
        let selected = selected_tables(case, &by_vpc);
        assert!(
            !selected.contains(&doomed),
            "case {case:?}: expected the deleted {doomed} gone from the VPC's tables, got \
             {selected:?} in {by_vpc}"
        );
        for survivor in &survivors {
            assert!(
                selected.contains(survivor),
                "case {case:?}: expected {survivor} still among the VPC's tables, got \
                 {selected:?} in {by_vpc}"
            );
            // And still readable by its own id, with the local route it was created with.
            let body = ok(
                case,
                &router,
                "DescribeRouteTables",
                &[param("RouteTableId.1", survivor)],
            )
            .await;
            let reported = reported(case, &body, survivor).unwrap_or_else(|| {
                panic!("case {case:?}: expected {survivor} still readable, got {body}")
            });
            assert_eq!(
                reported.routes.get(VPC_CIDR).cloned(),
                Some((
                    LOCAL.to_string(),
                    ORIGIN_CREATE_ROUTE_TABLE.to_string(),
                    ACTIVE.to_string()
                )),
                "case {case:?}: expected {survivor} to keep its local route, got {reported:?} \
                 in {body}"
            );
        }
        // The delete took away the one table it named: the VPC still reports its main table and
        // every survivor, and nothing else the client created.
        let unexpected: Vec<&String> = selected
            .iter()
            .filter(|table| !survivors.contains(table))
            .collect();
        assert_eq!(
            unexpected.len(),
            1,
            "case {case:?}: expected the VPC's main table beside the survivors {survivors:?}, \
             got {selected:?} in {by_vpc}"
        );
        // That one is the VPC's main table, which carries the implicit association no client
        // made.
        let main_table = unexpected[0];
        let body = ok(
            case,
            &router,
            "DescribeRouteTables",
            &[param("RouteTableId.1", main_table)],
        )
        .await;
        let main = reported(case, &body, main_table)
            .unwrap_or_else(|| panic!("case {case:?}: expected {main_table} readable, got {body}"));
        // Exactly one association, reported as the main one and binding no subnet: "this command
        // does not return the subnet ID for implicit associations" (`DescribeRouteTables`).
        let implicit: Vec<(Option<bool>, String)> = main
            .associations
            .iter()
            .map(|(_, subnet_id, is_main, _)| (*is_main, subnet_id.clone()))
            .collect();
        assert_eq!(
            implicit,
            vec![(Some(true), String::new())],
            "case {case:?}: expected {main_table} to report exactly one implicit main \
             association binding no subnet, got {main:?}"
        );
        assert!(
            main.associations
                .iter()
                .all(|(_, _, _, state)| state == ASSOCIATED),
            "case {case:?}: expected the implicit association reported {ASSOCIATED:?}, got \
             {main:?}"
        );
        // Nothing above left a stray route table id in the account's own report either.
        let all = ok(case, &router, "DescribeRouteTables", &[]).await;
        assert!(
            !elements(&all, "routeTableId").contains(&doomed),
            "case {case:?}: expected {doomed} gone from the account's tables, got {all}"
        );
    }
}
