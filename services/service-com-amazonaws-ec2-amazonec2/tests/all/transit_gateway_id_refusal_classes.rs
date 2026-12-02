// SPDX-License-Identifier: CC0-1.0

//! WHICH question a request naming a transit gateway is refused on — the SYNTAX of the id or
//! the EXISTENCE of the gateway — driven over the wire the service speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST answered with XML).
//!
//! The rule under test: every operation that resolves a `TransitGatewayId` asks whether the
//! value is inside the id form EC2 prints a transit gateway id in BEFORE it looks the gateway
//! up, so a value outside that form — which names no gateway that could ever have existed — is
//! refused HTTP 400 `InvalidTransitGatewayID.Malformed` with `Invalid Transit Gateway id
//! <value>.`, and only a value inside it is looked up and reported absent as
//! `InvalidTransitGatewayID.NotFound` with `Transit Gateway <id> was deleted or does not
//! exist.`. The two classes are what a client branches on: a malformed id is a permanent fault
//! to fix, where a not-found one reads as a resource that may yet appear and is retried.
//!
//! The rows span the OPERATIONS that resolve that member — the attachment create the recorded
//! refusal was taken from, the three creates of resources OF a gateway, the metering policy
//! create, the VPN concentrator create, and the gateway's own delete and modify — and, per
//! operation, the ways a value falls outside the form (a short non-hexadecimal suffix, a suffix
//! of neither published length, an upper-case suffix, the prefix alone, another transit gateway
//! resource's id, another family's id) beside both published lengths of an id the account holds
//! no gateway for and the all-zero placeholder.
//!
//! One row sends a value far longer than any id EC2 issues, where the sentence names only the
//! leading [`MAX_ECHOED_RESOURCE_ID_CHARS`] characters, so no request can grow the answer.
//!
//! The attachment create resolves the SUBNETS it would place its interfaces in before the
//! gateway it attaches them to, so its rows attach a VPC and a subnet this store really holds
//! and are about the gateway alone.

use ec2::state::MAX_ECHOED_RESOURCE_ID_CHARS;
use service_com_amazonaws_ec2_amazonec2 as ec2;

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, emulator, error_code, error_message, required};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// A `(name, value)` form field.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// The VPC and the subnet the attachment rows attach, created over the wire so the only
/// reference such a row gets wrong is the gateway's: that create resolves its subnets before
/// the gateway, so a row naming a subnet this store holds nothing for would be refused about
/// the subnet instead.
async fn attachable_subnet(router: &MultiServiceRouter) -> (String, String) {
    let (_status, body) = call(router, REGION, "CreateVpc", &[p("CidrBlock", "10.0.0.0/16")]).await;
    let vpc_id = required("setup", &body, "vpcId");
    let (_status, body) = call(
        router,
        REGION,
        "CreateSubnet",
        &[
            p("VpcId", &vpc_id),
            p("CidrBlock", "10.0.1.0/24"),
            p("AvailabilityZone", "us-east-1a"),
        ],
    )
    .await;
    let subnet_id = required("setup", &body, "subnetId");
    (vpc_id, subnet_id)
}

/// The sentences EC2 words for the two classes, spelled here independently of the service so
/// the suite pins the WIRE text.
fn malformed(value: &str) -> String {
    format!("Invalid Transit Gateway id {value}.")
}
/// See [`malformed`].
fn not_found(value: &str) -> String {
    format!("Transit Gateway {value} was deleted or does not exist.")
}

/// One operation that resolves a `TransitGatewayId`: its name and the fields that go beside the
/// id, each of its own required members.
struct Resolver {
    case: &'static str,
    action: &'static str,
    beside: Vec<(String, String)>,
}

/// The operations this rule is driven over.
fn resolvers(vpc_id: &str, subnet_id: &str) -> Vec<Resolver> {
    vec![
        Resolver {
            case: "the VPC attachment create",
            action: "CreateTransitGatewayVpcAttachment",
            beside: vec![p("VpcId", vpc_id), p("SubnetIds.1", subnet_id)],
        },
        Resolver {
            case: "the route table create",
            action: "CreateTransitGatewayRouteTable",
            beside: Vec::new(),
        },
        Resolver {
            case: "the policy table create",
            action: "CreateTransitGatewayPolicyTable",
            beside: Vec::new(),
        },
        Resolver {
            case: "the multicast domain create",
            action: "CreateTransitGatewayMulticastDomain",
            beside: Vec::new(),
        },
        Resolver {
            case: "the metering policy create",
            action: "CreateTransitGatewayMeteringPolicy",
            beside: Vec::new(),
        },
        Resolver {
            case: "the VPN concentrator create",
            action: "CreateVpnConcentrator",
            beside: vec![p("Type", "ipsec.1")],
        },
        Resolver {
            case: "the gateway's own delete",
            action: "DeleteTransitGateway",
            beside: Vec::new(),
        },
        Resolver {
            case: "the gateway's own modify",
            action: "ModifyTransitGateway",
            beside: vec![p("Description", "a gateway nothing holds")],
        },
    ]
}

/// The values OUTSIDE the published id form: each a distinct way a value falls outside it.
const OUTSIDE_THE_FORM: [(&str, &str); 6] = [
    ("a short non-hexadecimal suffix", "tgw-xyz"),
    ("a suffix of neither published length", "tgw-0a1b2c3d4e"),
    ("an upper-case suffix", "tgw-0A1B2C3D"),
    ("the prefix alone", "tgw-"),
    ("another transit gateway resource's id", "tgw-rtb-0a1b2c3d4e5f60718"),
    ("another resource family's id", "vpc-0a1b2c3d4e5f60718"),
];

/// The values INSIDE it that name no gateway of the account: both published lengths and the
/// all-zero placeholder the mint can never produce.
const INSIDE_THE_FORM: [(&str, &str); 3] = [
    ("a long id naming no gateway", "tgw-0a1b2c3d4e5f60718"),
    ("a short id naming no gateway", "tgw-0a1b2c3d"),
    ("the all-zero placeholder", "tgw-00000000000000000"),
];

/// RULE: the syntax question is asked before the existence one, and each half carries its own
/// code and sentence, on every operation that resolves the member.
#[tokio::test]
async fn a_transit_gateway_id_is_refused_by_class_before_it_is_looked_up() {
    let (router, _engine) = emulator();
    let (vpc_id, subnet_id) = attachable_subnet(&router).await;

    for resolver in resolvers(&vpc_id, &subnet_id) {
        for (shape, value) in OUTSIDE_THE_FORM {
            let case = format!("{} given {shape}", resolver.case);
            let mut params = resolver.beside.clone();
            params.push(p("TransitGatewayId", value));
            let (status, body) = call(&router, REGION, resolver.action, &params).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 from {}, got {status} with body {body}",
                resolver.action
            );
            let code = error_code(&body);
            assert_eq!(
                code,
                ec2::state::INVALID_TRANSIT_GATEWAY_ID_MALFORMED,
                "case {case:?}: expected {}, got {code:?} in {body}",
                ec2::state::INVALID_TRANSIT_GATEWAY_ID_MALFORMED
            );
            let message = error_message(&body);
            let expected = malformed(value);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
        for (shape, value) in INSIDE_THE_FORM {
            let case = format!("{} given {shape}", resolver.case);
            let mut params = resolver.beside.clone();
            params.push(p("TransitGatewayId", value));
            let (status, body) = call(&router, REGION, resolver.action, &params).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 from {}, got {status} with body {body}",
                resolver.action
            );
            let code = error_code(&body);
            assert_eq!(
                code,
                ec2::state::INVALID_TRANSIT_GATEWAY_ID_NOT_FOUND,
                "case {case:?}: expected {}, got {code:?} in {body}",
                ec2::state::INVALID_TRANSIT_GATEWAY_ID_NOT_FOUND
            );
            let message = error_message(&body);
            let expected = not_found(value);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}

/// The CLASS never swaps: a value outside the form is never reported as a gateway that does not
/// exist, and one inside it is never reported as unreadable — read as an invariant over the
/// same rows.
#[tokio::test]
async fn the_class_never_swaps_between_syntax_and_existence() {
    let (router, _engine) = emulator();
    let (vpc_id, subnet_id) = attachable_subnet(&router).await;

    for resolver in resolvers(&vpc_id, &subnet_id) {
        for (shape, value, syntax) in OUTSIDE_THE_FORM
            .iter()
            .map(|(shape, value)| (*shape, *value, true))
            .chain(
                INSIDE_THE_FORM
                    .iter()
                    .map(|(shape, value)| (*shape, *value, false)),
            )
        {
            let case = format!("{} given {shape}", resolver.case);
            let mut params = resolver.beside.clone();
            params.push(p("TransitGatewayId", value));
            let (_status, body) = call(&router, REGION, resolver.action, &params).await;
            let code = error_code(&body);
            assert_eq!(
                code.ends_with(".Malformed"),
                syntax,
                "case {case:?}: expected a {} refusal, got {code:?} in {body}",
                if syntax { "syntax" } else { "existence" }
            );
            assert_eq!(
                code.ends_with(".NotFound"),
                !syntax,
                "case {case:?}: expected a {} refusal, got {code:?} in {body}",
                if syntax { "syntax" } else { "existence" }
            );
        }
    }
}

/// A value far longer than any id EC2 issues is named only to its leading
/// [`MAX_ECHOED_RESOURCE_ID_CHARS`] characters, so no request can grow the answer it earns.
#[tokio::test]
async fn an_overlong_value_is_echoed_only_to_the_bound() {
    let (router, _engine) = emulator();

    let overlong = format!("tgw-{}", "z".repeat(MAX_ECHOED_RESOURCE_ID_CHARS * 2));
    let echoed: String = overlong.chars().take(MAX_ECHOED_RESOURCE_ID_CHARS).collect();
    let (status, body) = call(
        &router,
        REGION,
        "CreateTransitGatewayRouteTable",
        &[p("TransitGatewayId", &overlong)],
    )
    .await;
    assert_eq!(
        status, 400,
        "an overlong value: expected HTTP 400, got {status} with body {body}"
    );
    let message = error_message(&body);
    assert_eq!(
        message,
        malformed(&echoed),
        "an overlong value: the refusal must name only the leading \
         {MAX_ECHOED_RESOURCE_ID_CHARS} characters, got {message:?}"
    );
}
