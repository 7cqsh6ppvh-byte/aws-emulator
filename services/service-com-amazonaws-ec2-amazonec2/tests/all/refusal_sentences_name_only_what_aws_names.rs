// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHICH facts a refusal's sentence carries, driven over the wire the
//! service speaks — `ec2Query`, through the crate's shared [`super::ec2_query`] harness.
//!
//! A refusal's message is part of its contract: its fixed text is AWS's, and its variable
//! parts are taken from the request and from the emulator's own state — never more of them
//! and never fewer. Four rules, each asserted over a SET of inputs rather than for the one
//! request that showed it:
//!
//! 1. A security group named by NAME is resolved in the account's DEFAULT VPC, so a name no
//!    group there answers to is refused `InvalidGroup.NotFound` with
//!    `The security group '<name>' does not exist in default VPC '<vpc-id>'` — the VPC id
//!    read out of the account's own state, not out of the request.
//! 2. The id a refusal could not read is worded by the OPERATION that answers it:
//!    `ResetFpgaImageAttribute` words a value outside the published AFI id form with EC2's
//!    common malformed-id sentence, `The fpga-image ID '<id>' is malformed`, and answers an id
//!    INSIDE that form which names no AFI with the other class entirely, so the two stay
//!    distinguishable by message as well as by code.
//! 3. An attachment carries at most one transit gateway route table association, and the
//!    refusal of a second one names the ATTACHMENT only: AWS does not disclose which route
//!    table already holds it.
//! 4. Two subnets of one Availability Zone on a transit gateway VPC attachment are refused
//!    `DuplicateSubnetsInSameZone` with a sentence that is FIXED TEXT throughout — it names
//!    neither subnet and no zone, so nothing from the request is interpolated into it.
//!
//! Each rule's rows differ along what it generalises over: which operation resolves the
//! value, the FORM of the name or id the request sent, which route table a second
//! association names, and which zone and subnet pair share a zone.

use ec2::state::{
    DUPLICATE_SUBNETS_IN_SAME_ZONE, DUPLICATE_SUBNETS_IN_SAME_ZONE_MESSAGE,
    INVALID_FPGA_IMAGE_ID_MALFORMED, INVALID_FPGA_IMAGE_ID_NOT_FOUND, INVALID_GROUP_NOT_FOUND,
    MAX_ECHOED_RESOURCE_ID_CHARS, MAX_SECURITY_GROUP_TEXT_CHARS, RESOURCE_ALREADY_ASSOCIATED,
    TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, emulator, error_code, error_message, filters, indexed};
use super::fpga_image_tasks_and_volume_io::seed_fpga_image;
use super::rbin_retention_rules::poll_until;
use super::wire::{param, Param};

/// The Region every call of this suite is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers a refusal about the request with.
const REFUSAL_STATUS: u16 = 400;

/// Two Availability Zones of [`REGION`], so a case about "two subnets of ONE zone" can be
/// driven in more than one zone and the sentence shown to carry neither.
const ZONES: [&str; 2] = ["us-east-1a", "us-east-1b"];

/// One call of `action` signed for [`REGION`].
async fn invoke(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// One call of `action` that has to succeed, as its body.
async fn ok_body(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// Assert that `action` refused `params` with `code` and exactly `message`.
async fn refused(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
    code: &str,
    message: &str,
) -> String {
    let (status, body) = invoke(router, action, params).await;
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case:?} on {action}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
    );
    let answered_code = error_code(&body);
    assert_eq!(
        answered_code, code,
        "case {case:?} on {action}: expected the code {code:?}, got {answered_code:?} in {body}"
    );
    let answered_message = error_message(&body);
    assert_eq!(
        answered_message, message,
        "case {case:?} on {action}: expected the message {message:?}, got {answered_message:?}"
    );
    answered_message
}

// ---------------------------------------------------------------------------
// RULE 1: a group NAME is resolved in the default VPC, and the refusal names it
// ---------------------------------------------------------------------------

/// The id of the account's default VPC in [`REGION`], read back over the wire the way a
/// caller would — `DescribeVpcs` filtered on the default-VPC attribute.
async fn default_vpc_id(router: &MultiServiceRouter) -> String {
    let body = ok_body(
        "the default VPC",
        router,
        "DescribeVpcs",
        &filters(&[("is-default", &["true"])]),
    )
    .await;
    element(&body, "vpcId").unwrap_or_else(|| panic!("DescribeVpcs reported no default VPC: {body}"))
}

/// The parameters each operation that resolves a security group by NAME carries that name in,
/// plus whatever else the operation requires.
fn name_resolver_params(action: &str, group_name: &str) -> Vec<Param> {
    match action {
        "DescribeSecurityGroups" => indexed("GroupName", &[group_name]),
        "AuthorizeSecurityGroupIngress" | "RevokeSecurityGroupIngress" => vec![
            param("GroupName", group_name),
            param("IpPermissions.1.IpProtocol", "tcp"),
            param("IpPermissions.1.FromPort", "443"),
            param("IpPermissions.1.ToPort", "443"),
            param("IpPermissions.1.IpRanges.1.CidrIp", "198.51.100.0/32"),
        ],
        _ => vec![param("GroupName", group_name)],
    }
}

/// Every operation of this crate that resolves a security group by NAME alone.
const NAME_RESOLVERS: [&str; 4] = [
    "DescribeSecurityGroups",
    "DeleteSecurityGroup",
    "AuthorizeSecurityGroupIngress",
    "RevokeSecurityGroupIngress",
];

/// RULE 1: a group name no group of the default VPC answers to is refused
/// `InvalidGroup.NotFound`, and the sentence names the name the REQUEST sent AND the default
/// VPC the lookup was made in, read out of the account's state.
#[tokio::test]
async fn a_group_name_that_resolves_to_nothing_names_the_default_vpc() {
    let (router, _engine) = emulator();
    let default_vpc = default_vpc_id(&router).await;

    // Each row is a name no group of the account carries, differing in FORM: a plain word, a
    // name carrying the punctuation a group name admits, one carrying a space, one at the
    // published limit on a group's name, and one past it — which the sentence names the leading
    // `MAX_SECURITY_GROUP_TEXT_CHARS` characters of, the way every refusal of this service
    // bounds the caller-chosen value it echoes.
    let at_the_limit = "g".repeat(MAX_SECURITY_GROUP_TEXT_CHARS);
    let past_the_limit = "h".repeat(MAX_SECURITY_GROUP_TEXT_CHARS * 2);
    let absent_names: [&str; 5] = [
        "no-such-group",
        "tier.1_web-group",
        "tier 1 web group",
        at_the_limit.as_str(),
        past_the_limit.as_str(),
    ];

    for group_name in absent_names {
        let echoed: String = group_name
            .chars()
            .take(MAX_SECURITY_GROUP_TEXT_CHARS)
            .collect();
        let expected =
            format!("The security group '{echoed}' does not exist in default VPC '{default_vpc}'");
        for action in NAME_RESOLVERS {
            let params = name_resolver_params(action, group_name);
            let message = refused(
                group_name,
                &router,
                action,
                &params,
                INVALID_GROUP_NOT_FOUND,
                &expected,
            )
            .await;
            assert!(
                message.ends_with(&format!("'{default_vpc}'")),
                "case {group_name:?} on {action}: the sentence must end with the quoted default \
                 VPC id, got {message:?}"
            );
        }
    }
}

/// RULE 1, the other side: a group that IS in the default VPC resolves by name through the
/// same operations — so the refusal above is about where the lookup is made and not a sentence
/// every name earns.
#[tokio::test]
async fn a_group_of_the_default_vpc_resolves_by_name() {
    let (router, _engine) = emulator();
    let default_vpc = default_vpc_id(&router).await;

    // "Required for a nondefault VPC" (`CreateSecurityGroupRequest$VpcId`): a create that
    // names none falls back to the account's default VPC, which is where a NAME resolves.
    let group_name = "named-in-the-default-vpc";
    let body = ok_body(
        group_name,
        &router,
        "CreateSecurityGroup",
        &[
            param("GroupName", group_name),
            param("GroupDescription", "a group a name resolves to"),
        ],
    )
    .await;
    let group_id = element(&body, "groupId").expect("a created group reports its id");

    let described = ok_body(
        group_name,
        &router,
        "DescribeSecurityGroups",
        &name_resolver_params("DescribeSecurityGroups", group_name),
    )
    .await;
    let reported = elements(&described, "groupId");
    assert_eq!(
        reported,
        vec![group_id.clone()],
        "case {group_name:?}: the name must select the group created in the default VPC \
         {default_vpc}, got {reported:?}"
    );

    // The same name resolves for a WRITER too, which is what shows the shared resolver — and
    // not one operation's own reading — is what the rule lives in.
    let authorized = ok_body(
        group_name,
        &router,
        "AuthorizeSecurityGroupIngress",
        &name_resolver_params("AuthorizeSecurityGroupIngress", group_name),
    )
    .await;
    assert_eq!(
        element(&authorized, "return").as_deref(),
        Some("true"),
        "case {group_name:?}: the authorize resolved by name must succeed, got {authorized}"
    );

    let deleted = ok_body(
        group_name,
        &router,
        "DeleteSecurityGroup",
        &name_resolver_params("DeleteSecurityGroup", group_name),
    )
    .await;
    assert_eq!(
        element(&deleted, "return").as_deref(),
        Some("true"),
        "case {group_name:?}: the delete resolved by name must succeed, got {deleted}"
    );
}

// ---------------------------------------------------------------------------
// RULE 2: the attribute reset words an unreadable AFI id its own way
// ---------------------------------------------------------------------------

/// The parameters `ResetFpgaImageAttribute` carries one AFI id in.
fn reset_params(fpga_image_id: &str) -> Vec<Param> {
    vec![
        param("FpgaImageId", fpga_image_id),
        param("Attribute", "loadPermission"),
    ]
}

/// RULE 2: every value the attribute reset cannot read as an AFI id is refused
/// `InvalidFpgaImageID.Malformed` with EC2's common malformed-id sentence, naming the
/// `fpga-image` resource type and the value the REQUEST sent, bounded by the echo this crate
/// holds every refused id to.
#[tokio::test]
async fn the_attribute_reset_words_an_unreadable_afi_id_as_malformed() {
    let (router, engine) = emulator();

    // A stored AFI, so a refusal has something it could have changed had the id been read as a
    // lookup instead of as a form.
    let (stored_id, _) = seed_fpga_image(&engine, "reset-malformed-wording");

    // Each row falls outside the id form EC2 issues for a DIFFERENT reason.
    let far_too_long = format!("afi-{}", "a".repeat(MAX_ECHOED_RESOURCE_ID_CHARS * 2));
    let rows: Vec<(&str, String)> = vec![
        ("not an id of any kind", "not-an-afi-id".to_string()),
        ("the prefix alone", "afi-".to_string()),
        ("another resource kind's prefix", "ami-0123456789abcdef0".to_string()),
        ("an upper-case suffix", "afi-0123456789ABCDEF0".to_string()),
        (
            "a suffix one digit short of the long form",
            "afi-0123456789abcdef".to_string(),
        ),
        ("the null id", format!("afi-{}", "0".repeat(17))),
        ("a value longer than the echo", far_too_long),
    ];

    for (case, fpga_image_id) in rows {
        let echoed: String = fpga_image_id
            .chars()
            .take(MAX_ECHOED_RESOURCE_ID_CHARS)
            .collect();
        let expected = format!("The fpga-image ID '{echoed}' is malformed");
        refused(
            case,
            &router,
            "ResetFpgaImageAttribute",
            &reset_params(&fpga_image_id),
            INVALID_FPGA_IMAGE_ID_MALFORMED,
            &expected,
        )
        .await;
    }

    // An id INSIDE the published form that names no AFI is the OTHER class, in the other
    // sentence — in each of the two published lengths — so a caller can tell a client-side
    // formatting mistake from a resource that is missing.
    for (case, fpga_image_id) in [
        ("the long id form, nothing stored under it", "afi-0123456789abcdef0"),
        ("the short id form, nothing stored under it", "afi-01234567"),
    ] {
        refused(
            case,
            &router,
            "ResetFpgaImageAttribute",
            &reset_params(fpga_image_id),
            INVALID_FPGA_IMAGE_ID_NOT_FOUND,
            &format!("Image ID '{fpga_image_id}' not found."),
        )
        .await;
    }

    // The id of a STORED AFI resolves, and the same id is answered as a missing AFI once the
    // AFI is gone: what the two classes tell apart is the id's FORM against the resource.
    let reset = ok_body(
        "the stored AFI",
        &router,
        "ResetFpgaImageAttribute",
        &reset_params(&stored_id),
    )
    .await;
    assert_eq!(
        element(&reset, "return").as_deref(),
        Some("true"),
        "the reset of a stored AFI must succeed, got {reset}"
    );
    ok_body(
        "the delete",
        &router,
        "DeleteFpgaImage",
        &[param("FpgaImageId", &stored_id)],
    )
    .await;
    refused(
        "an identifier this service issued whose AFI is gone",
        &router,
        "ResetFpgaImageAttribute",
        &reset_params(&stored_id),
        INVALID_FPGA_IMAGE_ID_NOT_FOUND,
        &format!("Image ID '{stored_id}' not found."),
    )
    .await;
}

// ---------------------------------------------------------------------------
// RULE 3 and RULE 4: the transit gateway attachment surface
// ---------------------------------------------------------------------------

/// A transit gateway created over the wire, as `(its id, its default association route table)`.
async fn create_transit_gateway(router: &MultiServiceRouter) -> (String, String) {
    let body = ok_body("the gateway", router, "CreateTransitGateway", &[]).await;
    let transit_gateway_id =
        element(&body, "transitGatewayId").expect("a created gateway reports its id");
    let route_table_id = element(&body, "associationDefaultRouteTableId")
        .expect("a gateway created with the documented defaults has an association route table");
    (transit_gateway_id, route_table_id)
}

/// A second route table of `transit_gateway_id`, created over the wire.
async fn create_route_table(router: &MultiServiceRouter, transit_gateway_id: &str) -> String {
    let body = ok_body(
        "a second route table",
        router,
        "CreateTransitGatewayRouteTable",
        &[param("TransitGatewayId", transit_gateway_id)],
    )
    .await;
    element(&body, "transitGatewayRouteTableId").expect("a created route table reports its id")
}

/// A VPC created over the wire.
async fn create_vpc(router: &MultiServiceRouter, cidr_block: &str) -> String {
    let body = ok_body(
        "the network",
        router,
        "CreateVpc",
        &[param("CidrBlock", cidr_block)],
    )
    .await;
    element(&body, "vpcId").expect("a created VPC reports its id")
}

/// A subnet of `vpc_id` in `zone`, created over the wire.
async fn create_subnet(
    router: &MultiServiceRouter,
    vpc_id: &str,
    cidr_block: &str,
    zone: &str,
) -> String {
    let body = ok_body(
        "the subnet",
        router,
        "CreateSubnet",
        &[
            param("VpcId", vpc_id),
            param("CidrBlock", cidr_block),
            param("AvailabilityZone", zone),
        ],
    )
    .await;
    element(&body, "subnetId").expect("a created subnet reports its id")
}

/// The `TransitGatewayRouteTableId=` / `TransitGatewayAttachmentId=` pair an association
/// request carries.
fn association_params(route_table_id: &str, attachment_id: &str) -> Vec<Param> {
    vec![
        param("TransitGatewayRouteTableId", route_table_id),
        param("TransitGatewayAttachmentId", attachment_id),
    ]
}

/// RULE 3: a second association of one attachment is refused `Resource.AlreadyAssociated`
/// with a sentence that names the ATTACHMENT and nothing else — not the route table that
/// already holds it — whichever route table the second request names, and the refused table
/// lists no association.
#[tokio::test]
async fn a_second_route_table_association_names_only_the_attachment() {
    let (router, _engine) = emulator();
    let (transit_gateway_id, first_table) = create_transit_gateway(&router).await;
    let second_table = create_route_table(&router, &transit_gateway_id).await;
    let vpc_id = create_vpc(&router, "10.70.0.0/16").await;
    let subnet_id = create_subnet(&router, &vpc_id, "10.70.1.0/24", ZONES[0]).await;
    let body = ok_body(
        "the attachment",
        &router,
        "CreateTransitGatewayVpcAttachment",
        &[
            param("TransitGatewayId", &transit_gateway_id),
            param("VpcId", &vpc_id),
            param("SubnetIds.1", &subnet_id),
        ],
    )
    .await;
    let attachment_id =
        element(&body, "transitGatewayAttachmentId").expect("a created attachment reports its id");

    ok_body(
        "the first association",
        &router,
        "AssociateTransitGatewayRouteTable",
        &association_params(&first_table, &attachment_id),
    )
    .await;

    let expected =
        format!("Transit Gateway Attachment {attachment_id} is already associated to a route table.");
    for (case, route_table_id) in [
        ("the table that already holds it", &first_table),
        ("another table of the same gateway", &second_table),
    ] {
        let message = refused(
            case,
            &router,
            "AssociateTransitGatewayRouteTable",
            &association_params(route_table_id, &attachment_id),
            RESOURCE_ALREADY_ASSOCIATED,
            &expected,
        )
        .await;
        assert!(
            !message.contains(first_table.as_str()) && !message.contains(second_table.as_str()),
            "case {case:?}: the sentence must name no route table, got {message:?}"
        );
    }

    // The first association is left exactly as it was, and the refused table holds none: the
    // refusals wrote nothing.
    for (case, route_table_id, wanted) in [
        ("the holding table", &first_table, 1),
        ("the refused table", &second_table, 0),
    ] {
        let body = ok_body(
            case,
            &router,
            "GetTransitGatewayRouteTableAssociations",
            &[param("TransitGatewayRouteTableId", route_table_id)],
        )
        .await;
        let reported = elements(&body, "transitGatewayAttachmentId");
        assert_eq!(
            reported.len(),
            wanted,
            "case {case:?}: expected {wanted} association(s), got {reported:?}"
        );
    }
}

/// RULE 4: two subnets of one Availability Zone are refused `DuplicateSubnetsInSameZone` with
/// AWS's fixed sentence — the same text for either zone and for either way of asking (the
/// create naming both subnets, the modification adding the second to an attachment that
/// already holds the first) — and no attachment is left carrying both.
#[tokio::test]
async fn two_subnets_of_one_zone_are_refused_with_one_fixed_sentence() {
    let (router, _engine) = emulator();
    let (transit_gateway_id, _) = create_transit_gateway(&router).await;
    let vpc_id = create_vpc(&router, "10.71.0.0/16").await;

    // Two subnets in EACH of two zones, so the rule is driven in more than one zone and the
    // sentence can be shown to name none of them.
    let mut pairs: Vec<(&str, String, String)> = Vec::new();
    for (index, zone) in ZONES.into_iter().enumerate() {
        let first = create_subnet(
            &router,
            &vpc_id,
            &format!("10.71.{}.0/24", index * 2 + 1),
            zone,
        )
        .await;
        let second = create_subnet(
            &router,
            &vpc_id,
            &format!("10.71.{}.0/24", index * 2 + 2),
            zone,
        )
        .await;
        pairs.push((zone, first, second));
    }

    for (zone, first, second) in &pairs {
        let case = format!("the create, both subnets of {zone}");
        let message = refused(
            &case,
            &router,
            "CreateTransitGatewayVpcAttachment",
            &[
                param("TransitGatewayId", &transit_gateway_id),
                param("VpcId", &vpc_id),
                param("SubnetIds.1", first),
                param("SubnetIds.2", second),
            ],
            DUPLICATE_SUBNETS_IN_SAME_ZONE,
            DUPLICATE_SUBNETS_IN_SAME_ZONE_MESSAGE,
        )
        .await;
        assert!(
            !message.contains(first.as_str())
                && !message.contains(second.as_str())
                && !message.contains(zone),
            "case {case:?}: the sentence must carry no variable part, got {message:?}"
        );
    }

    // The same rule, asked of the MODIFICATION: an attachment carrying the first subnet of a
    // zone refuses the second one of it in that same sentence.
    let (zone, first, second) = &pairs[0];
    let body = ok_body(
        "one subnet per zone",
        &router,
        "CreateTransitGatewayVpcAttachment",
        &[
            param("TransitGatewayId", &transit_gateway_id),
            param("VpcId", &vpc_id),
            param("SubnetIds.1", first),
        ],
    )
    .await;
    let attachment_id =
        element(&body, "transitGatewayAttachmentId").expect("a created attachment reports its id");

    // A modification acts on an attachment that is IN SERVICE, a state the clock owes it: look
    // again until it is there rather than waiting for a span.
    let waiting = format!("the attachment {attachment_id} to reach service");
    poll_until("the modification", &waiting, || {
        let router = &router;
        let attachment_id = attachment_id.clone();
        async move {
            let body = ok_body(
                "the attachment's state",
                router,
                "DescribeTransitGatewayVpcAttachments",
                &indexed("TransitGatewayAttachmentIds", &[&attachment_id]),
            )
            .await;
            element(&body, "state").as_deref() == Some(TRANSIT_GATEWAY_ATTACHMENT_STATE_AVAILABLE)
        }
    })
    .await;

    let case = format!("the modification, adding the second subnet of {zone}");
    let message = refused(
        &case,
        &router,
        "ModifyTransitGatewayVpcAttachment",
        &[
            param("TransitGatewayAttachmentId", &attachment_id),
            param("AddSubnetIds.1", second),
        ],
        DUPLICATE_SUBNETS_IN_SAME_ZONE,
        DUPLICATE_SUBNETS_IN_SAME_ZONE_MESSAGE,
    )
    .await;
    assert!(
        !message.contains(second.as_str()) && !message.contains(zone),
        "case {case:?}: the sentence must carry no variable part, got {message:?}"
    );

    // Nothing was added: the attachment still carries the one subnet it was created with.
    let body = ok_body(
        "the attachment after the refusals",
        &router,
        "DescribeTransitGatewayVpcAttachments",
        &indexed("TransitGatewayAttachmentIds", &[&attachment_id]),
    )
    .await;
    assert!(
        body.contains(first.as_str()),
        "case {case:?}: the attachment must still carry {first}, got {body}"
    );
    assert!(
        !body.contains(second.as_str()),
        "case {case:?}: the refused modification must add {second} to nothing, got {body}"
    );
}
