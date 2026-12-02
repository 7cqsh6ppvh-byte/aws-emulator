// SPDX-License-Identifier: CC0-1.0

//! In WHICH order `CreateTransitGatewayVpcAttachment` resolves the two parents it joins,
//! driven over the wire the service speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST answered with XML).
//!
//! RULE under test: **the action resolves the SUBNETS it would place the attachment's
//! interfaces in before the transit gateway it attaches them to, so a request naming an
//! absent subnet is refused `InvalidSubnetID.NotFound` whatever it named as its gateway,
//! and only a request whose subnets all resolve is told about the gateway.** The syntax
//! screens stay ahead of both lookups, as they are for every id this service resolves: a
//! value outside an id's published form is refused `.Malformed` before anything is read.
//!
//! Why it matters: the code and sentence a client branches on name the parameter it has to
//! fix. A caller that built a subnet list wrong and a gateway id wrong is sent to the
//! gateway by the wrong order and never learns the placement it asked for does not exist.
//!
//! The rows differ along what the rule generalises over: which of the two parents the
//! request gets wrong, HOW it gets the subnet wrong (absent, absent in the second position
//! of the list, outside the id form), and whether the gateway it names is absent, outside
//! the form, or one this account really holds.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ec2_amazonec2 as ec2;

use super::ec2_query::{call, emulator, error_code, error_message, required};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// A `(name, value)` form field.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// A well-formed transit gateway id this account holds no gateway for.
const ABSENT_GATEWAY: &str = "tgw-0a1b2c3d4e5f60718";

/// A value outside the form EC2 prints a transit gateway id in.
const MALFORMED_GATEWAY: &str = "tgw-not-an-id";

/// A well-formed subnet id this account holds no subnet for.
const ABSENT_SUBNET: &str = "subnet-0123456789abcdef0";

/// A value outside the form EC2 prints a subnet id in.
const MALFORMED_SUBNET: &str = "subnet-not-an-id";

/// The VPC, its subnet and a transit gateway this account really holds, each created over
/// the wire so a row that names one of them names a resource the store resolves.
struct Held {
    vpc_id: String,
    subnet_id: String,
    transit_gateway_id: String,
}

/// Create them, in the one Region every call here is signed for.
async fn held(router: &MultiServiceRouter) -> Held {
    let (_status, body) = call(router, REGION, "CreateVpc", &[p("CidrBlock", "10.0.0.0/16")]).await;
    let vpc_id = required("setup", &body, "vpcId");
    let (_status, body) = call(
        router,
        REGION,
        "CreateSubnet",
        &[
            p("VpcId", &vpc_id),
            p("CidrBlock", "10.0.1.0/24"),
            // An attachment admits one subnet per Availability Zone, and every row here
            // attaches at most one.
            p("AvailabilityZone", "us-east-1a"),
        ],
    )
    .await;
    let subnet_id = required("setup", &body, "subnetId");
    let (_status, body) = call(router, REGION, "CreateTransitGateway", &[]).await;
    let transit_gateway_id = required("setup", &body, "transitGatewayId");
    Held {
        vpc_id,
        subnet_id,
        transit_gateway_id,
    }
}

/// One row: the subnet list and the gateway id the request carries, and the refusal it earns.
struct Row {
    case: &'static str,
    /// The `SubnetIds` entries, in the order the request writes them.
    subnets: Vec<String>,
    gateway: String,
    code: &'static str,
    message: String,
}

/// Every row, built against the resources this account really holds.
fn rows(held: &Held) -> Vec<Row> {
    let absent_subnet = ec2::state::INVALID_SUBNET_ID_NOT_FOUND;
    let absent_gateway = ec2::state::INVALID_TRANSIT_GATEWAY_ID_NOT_FOUND;
    vec![
        Row {
            case: "neither parent resolves",
            subnets: vec![ABSENT_SUBNET.to_string()],
            gateway: ABSENT_GATEWAY.to_string(),
            code: absent_subnet,
            message: format!("The subnet ID '{ABSENT_SUBNET}' does not exist"),
        },
        Row {
            case: "the subnet does not resolve and the gateway does",
            subnets: vec![ABSENT_SUBNET.to_string()],
            gateway: held.transit_gateway_id.clone(),
            code: absent_subnet,
            message: format!("The subnet ID '{ABSENT_SUBNET}' does not exist"),
        },
        Row {
            case: "the second subnet of the list does not resolve",
            subnets: vec![held.subnet_id.clone(), ABSENT_SUBNET.to_string()],
            gateway: ABSENT_GATEWAY.to_string(),
            code: absent_subnet,
            message: format!("The subnet ID '{ABSENT_SUBNET}' does not exist"),
        },
        Row {
            case: "every subnet resolves and the gateway does not",
            subnets: vec![held.subnet_id.clone()],
            gateway: ABSENT_GATEWAY.to_string(),
            code: absent_gateway,
            message: format!("Transit Gateway {ABSENT_GATEWAY} was deleted or does not exist."),
        },
        Row {
            case: "a subnet outside the id form, beside an absent gateway",
            subnets: vec![MALFORMED_SUBNET.to_string()],
            gateway: ABSENT_GATEWAY.to_string(),
            code: ec2::state::INVALID_SUBNET_ID_MALFORMED,
            message: format!("The subnet ID '{MALFORMED_SUBNET}' is malformed"),
        },
        Row {
            case: "a gateway outside the id form, beside an absent subnet",
            subnets: vec![ABSENT_SUBNET.to_string()],
            gateway: MALFORMED_GATEWAY.to_string(),
            code: ec2::state::INVALID_TRANSIT_GATEWAY_ID_MALFORMED,
            message: format!("Invalid Transit Gateway id {MALFORMED_GATEWAY}."),
        },
    ]
}

#[tokio::test]
async fn an_attachment_create_resolves_its_subnets_before_its_transit_gateway() {
    let (router, _engine) = emulator();
    let held = held(&router).await;

    for row in rows(&held) {
        let case = row.case;
        let mut params = vec![
            p("TransitGatewayId", &row.gateway),
            p("VpcId", &held.vpc_id),
        ];
        for (index, subnet) in row.subnets.iter().enumerate() {
            params.push(p(&format!("SubnetIds.{}", index + 1), subnet));
        }
        let (status, body) =
            call(&router, REGION, "CreateTransitGatewayVpcAttachment", &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, row.code,
            "case {case:?}: expected {:?}, got {code:?} in {body}",
            row.code
        );
        let message = error_message(&body);
        assert_eq!(
            message, row.message,
            "case {case:?}: expected {:?}, got {message:?}",
            row.message
        );
    }
}

/// The attachment a request naming both parents correctly asks for is still created, so the
/// order above is an order of REFUSALS and not a new refusal of its own.
#[tokio::test]
async fn an_attachment_whose_parents_both_resolve_is_created() {
    let (router, _engine) = emulator();
    let held = held(&router).await;

    let (status, body) = call(
        &router,
        REGION,
        "CreateTransitGatewayVpcAttachment",
        &[
            p("TransitGatewayId", &held.transit_gateway_id),
            p("VpcId", &held.vpc_id),
            p("SubnetIds.1", &held.subnet_id),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "expected the attachment to be created, got {status} with body {body}"
    );
    let reported = required("a create naming both parents", &body, "transitGatewayId");
    assert_eq!(
        reported, held.transit_gateway_id,
        "expected the attachment to carry the gateway it was given, got {reported:?} in {body}"
    );
    let reported = required("a create naming both parents", &body, "vpcId");
    assert_eq!(
        reported, held.vpc_id,
        "expected the attachment to carry the VPC it was given, got {reported:?} in {body}"
    );
}
