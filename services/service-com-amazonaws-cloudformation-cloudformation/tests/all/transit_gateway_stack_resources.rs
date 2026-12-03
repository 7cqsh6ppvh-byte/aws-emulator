// SPDX-License-Identifier: CC0-1.0

//! The Amazon EC2 TRANSIT GATEWAY estate a stack declares is CREATED IN AMAZON EC2 — the
//! gateway, an additional route table of one, and the attachment that joins a VPC to it.
//!
//! RULE: **a declared resource of a type whose owning service this emulator serves is created
//! in that service**, so the physical id the stack publishes for it — what a `Ref`, an
//! `Fn::GetAtt` and an `Outputs` entry resolve to — is the identifier that service minted, and
//! the resource is readable through that service's own API. None of these types has a NAME
//! property at all, so a gateway the stack only RECORDED would publish the
//! `<stack name>-<logical id>-<unique id>` name CloudFormation generates for a resource
//! identified BY a name — a value no EC2 operation taking a `TransitGatewayId` accepts, which
//! is why every `AWS::EC2::Route` pointed at it is then refused and the whole stack rolls back.
//!
//! The rows differ along what the rule generalises over: which of the two types that spell an
//! attachment declares it, how the template reads the gateway (`Ref` and `Fn::GetAtt Id`), how
//! it reads the route table's and the attachment's own identifiers, whether the gateway's
//! options and the resources' tags are declared at all, and whether the gateway's own ARN is
//! published as an output.

use crate::stack_lifecycle::{
    call, create_stack, ec2, ec2_tag_value, member, router, settled_stack, xml_text, xml_texts,
};

/// The destination the VPC's default route matches on, which is the route the hub-and-spoke
/// template exists for.
const ALL_IPV4: &str = "0.0.0.0/0";

/// The tag key the first row puts on every resource it declares, so what says the declared tag
/// set reached Amazon EC2 is that service's own read of each resource.
const SUITE_TAG_KEY: &str = "Suite";
const SUITE_TAG_VALUE: &str = "transit-gateway-stack";

/// The `TransitGatewayState` / `TransitGatewayRouteTableState` / `TransitGatewayAttachmentState`
/// member each of these resources is reported in once its creation has finished, and the
/// terminal one a finished deletion leaves it in.
const AVAILABLE: &str = "available";
const DELETED: &str = "deleted";

/// A stack that reads the gateway through `Fn::GetAtt [Gateway, "Id"]` everywhere — the read
/// the failing hub-and-spoke template makes — declares the gateway's options and tags every
/// resource, and spells its attachment `AWS::EC2::TransitGatewayAttachment`.
const READ_BY_GET_ATT: &str = r#"{"Resources":{
    "Vpc":{"Type":"AWS::EC2::VPC","Properties":{"CidrBlock":"10.70.0.0/16"}},
    "Subnet":{"Type":"AWS::EC2::Subnet","Properties":{
      "VpcId":{"Ref":"Vpc"},"CidrBlock":"10.70.0.0/20",
      "AvailabilityZone":{"Fn::Select":[0,{"Fn::GetAZs":""}]}}},
    "Gateway":{"Type":"AWS::EC2::TransitGateway","Properties":{
      "AmazonSideAsn":64512,"Description":"the stack's hub",
      "DefaultRouteTableAssociation":"disable","DefaultRouteTablePropagation":"disable",
      "Tags":[{"Key":"Suite","Value":"transit-gateway-stack"}]}},
    "RouteTable":{"Type":"AWS::EC2::TransitGatewayRouteTable","Properties":{
      "TransitGatewayId":{"Fn::GetAtt":["Gateway","Id"]},
      "Tags":[{"Key":"Suite","Value":"transit-gateway-stack"}]}},
    "Attachment":{"Type":"AWS::EC2::TransitGatewayAttachment","Properties":{
      "TransitGatewayId":{"Fn::GetAtt":["Gateway","Id"]},
      "VpcId":{"Ref":"Vpc"},"SubnetIds":[{"Ref":"Subnet"}],
      "Tags":[{"Key":"Suite","Value":"transit-gateway-stack"}]}},
    "VpcRouteTable":{"Type":"AWS::EC2::RouteTable","Properties":{"VpcId":{"Ref":"Vpc"}}},
    "DefaultRoute":{"Type":"AWS::EC2::Route","DependsOn":["Attachment"],"Properties":{
      "RouteTableId":{"Ref":"VpcRouteTable"},"DestinationCidrBlock":"0.0.0.0/0",
      "TransitGatewayId":{"Fn::GetAtt":["Gateway","Id"]}}}},
  "Outputs":{
    "TransitGatewayId":{"Value":{"Fn::GetAtt":["Gateway","Id"]}},
    "TransitGatewayArn":{"Value":{"Fn::GetAtt":["Gateway","TransitGatewayArn"]}},
    "RouteTableId":{"Value":{"Ref":"RouteTable"}},
    "AttachmentId":{"Value":{"Ref":"Attachment"}},
    "VpcRouteTableId":{"Value":{"Ref":"VpcRouteTable"}}}}"#;

/// A stack that reads the gateway through `Ref` instead, declares no option and no tag at all,
/// spells its attachment `AWS::EC2::TransitGatewayVpcAttachment` with that type's own
/// `Options`, and reads the route table's and the attachment's identifiers through each type's
/// own `Fn::GetAtt` attribute rather than through `Ref`.
const READ_BY_REF: &str = r#"{"Resources":{
    "Vpc":{"Type":"AWS::EC2::VPC","Properties":{"CidrBlock":"10.71.0.0/16"}},
    "Subnet":{"Type":"AWS::EC2::Subnet","Properties":{
      "VpcId":{"Ref":"Vpc"},"CidrBlock":"10.71.0.0/20",
      "AvailabilityZone":{"Fn::Select":[0,{"Fn::GetAZs":""}]}}},
    "Gateway":{"Type":"AWS::EC2::TransitGateway"},
    "RouteTable":{"Type":"AWS::EC2::TransitGatewayRouteTable","Properties":{
      "TransitGatewayId":{"Ref":"Gateway"}}},
    "Attachment":{"Type":"AWS::EC2::TransitGatewayVpcAttachment","Properties":{
      "TransitGatewayId":{"Ref":"Gateway"},
      "VpcId":{"Ref":"Vpc"},"SubnetIds":[{"Ref":"Subnet"}],
      "Options":{"DnsSupport":"disable","Ipv6Support":"enable"}}},
    "VpcRouteTable":{"Type":"AWS::EC2::RouteTable","Properties":{"VpcId":{"Ref":"Vpc"}}},
    "DefaultRoute":{"Type":"AWS::EC2::Route","DependsOn":["Attachment"],"Properties":{
      "RouteTableId":{"Ref":"VpcRouteTable"},"DestinationCidrBlock":"0.0.0.0/0",
      "TransitGatewayId":{"Ref":"Gateway"}}}},
  "Outputs":{
    "TransitGatewayId":{"Value":{"Ref":"Gateway"}},
    "RouteTableId":{"Value":{"Fn::GetAtt":["RouteTable","TransitGatewayRouteTableId"]}},
    "AttachmentId":{"Value":{"Fn::GetAtt":["Attachment","Id"]}},
    "VpcRouteTableId":{"Value":{"Ref":"VpcRouteTable"}}}}"#;

/// One deployment: the case, the stack name, the template, whether its resources carry the
/// declared tag set, and whether it publishes the gateway's ARN.
struct Row {
    case: &'static str,
    stack: &'static str,
    template: &'static str,
    tagged: bool,
    publishes_arn: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the gateway read through Fn::GetAtt Id, with options and tags",
        stack: "transit-gateway-stack-get-att",
        template: READ_BY_GET_ATT,
        tagged: true,
        publishes_arn: true,
    },
    Row {
        case: "the gateway read through Ref, with a VPC attachment and no options or tags",
        stack: "transit-gateway-stack-ref",
        template: READ_BY_REF,
        tagged: false,
        publishes_arn: false,
    },
];

/// The output value of `key`, as the settled stack reported it.
fn published(case: &str, body: &str, key: &str) -> String {
    let keys = xml_texts(body, "OutputKey");
    let values = xml_texts(body, "OutputValue");
    keys.iter()
        .zip(values.iter())
        .find(|(name, _)| name.as_str() == key)
        .map(|(_, value)| value.clone())
        .unwrap_or_else(|| panic!("case {case:?}: the stack published no {key} in {body}"))
}

/// Deploy `template` as `stack`, wait for it to settle and answer the body that reported it.
///
/// The create is POLLED to a status that is no longer in progress, so the wait is for the
/// CONDITION the rule is about rather than for a length of time.
async fn deployed(
    case: &str,
    router: &smithy_server_runtime::MultiServiceRouter,
    stack: &str,
    template: &str,
) -> String {
    let (status, body) = create_stack(router, stack, template, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack answered {status} with {body}"
    );
    let settled = settled_stack(router, case, stack).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the deploy to complete, got {settled}"
    );
    settled
}

/// RULE: every transit gateway resource the stack declared exists in Amazon EC2, under the id
/// the stack published — which is that service's own `tgw-`/`tgw-rtb-`/`tgw-attach-` id and
/// never a name CloudFormation generated — and the route the template pointed at the gateway is
/// really installed with that id.
#[tokio::test]
async fn a_transit_gateway_stack_creates_every_resource_in_ec2() {
    for row in ROWS {
        let case = row.case;
        let router = router();
        let settled = deployed(case, &router, row.stack, row.template).await;

        let gateway_id = published(case, &settled, "TransitGatewayId");
        let route_table_id = published(case, &settled, "RouteTableId");
        let attachment_id = published(case, &settled, "AttachmentId");
        let vpc_route_table_id = published(case, &settled, "VpcRouteTableId");

        // Each published identifier is the FORM Amazon EC2 prints that resource's ids in, and
        // none of them is the `<stack name>-<logical id>-<unique id>` name CloudFormation
        // generates for a resource whose identity is a name.
        for (what, id, prefix) in [
            ("the gateway", &gateway_id, "tgw-"),
            ("the route table", &route_table_id, "tgw-rtb-"),
            ("the attachment", &attachment_id, "tgw-attach-"),
        ] {
            assert!(
                id.starts_with(prefix),
                "case {case:?}: expected {what} to publish a {prefix}… id, got {id:?}"
            );
            assert!(
                !id.contains(row.stack),
                "case {case:?}: expected {what} to publish an Amazon EC2 id rather than a \
                 generated name, got {id:?}"
            );
        }
        assert!(
            !gateway_id.starts_with("tgw-rtb-") && !gateway_id.starts_with("tgw-attach-"),
            "case {case:?}: expected the gateway's own id, got {gateway_id:?}"
        );

        // Each resource is readable through Amazon EC2's own API, under the id the stack
        // published, in the state that service reports a created one in.
        let gateway = described(case, &router, "the gateway", &gateway_id).await;
        assert_eq!(
            xml_text(&gateway, "state").as_deref(),
            Some(AVAILABLE),
            "case {case:?}: expected the gateway to be {AVAILABLE}, got {gateway}"
        );
        let table = described(case, &router, "the route table", &route_table_id).await;
        assert_eq!(
            xml_text(&table, "transitGatewayId").as_deref(),
            Some(gateway_id.as_str()),
            "case {case:?}: expected the route table to be on {gateway_id}, got {table}"
        );
        let attachment = described(case, &router, "the attachment", &attachment_id).await;
        assert_eq!(
            xml_text(&attachment, "transitGatewayId").as_deref(),
            Some(gateway_id.as_str()),
            "case {case:?}: expected the attachment to be on {gateway_id}, got {attachment}"
        );

        // The gateway's own ARN, where the template published it, is the one that service
        // built around the id it minted rather than one CloudFormation computed for a gateway
        // that did not exist yet.
        if row.publishes_arn {
            let published_arn = published(case, &settled, "TransitGatewayArn");
            assert_eq!(
                xml_text(&gateway, "transitGatewayArn").as_deref(),
                Some(published_arn.as_str()),
                "case {case:?}: expected the published ARN to be the one Amazon EC2 reports, \
                 got {published_arn:?} against {gateway}"
            );
            assert!(
                published_arn.starts_with("arn:") && published_arn.ends_with(&gateway_id),
                "case {case:?}: expected an ARN carrying {gateway_id}, got {published_arn:?}"
            );
        }

        // The declared tag set reached that service on every resource it was declared on,
        // which is what says the create carried it rather than dropping it.
        if row.tagged {
            for (what, body) in [
                ("the gateway", &gateway),
                ("the route table", &table),
                ("the attachment", &attachment),
            ] {
                let held = ec2_tag_value(body, SUITE_TAG_KEY);
                assert_eq!(
                    held.as_deref(),
                    Some(SUITE_TAG_VALUE),
                    "case {case:?}: expected {what} to carry the declared tag, got {held:?} \
                     from {body}"
                );
            }
        }

        // The route the template pointed at the gateway is in the VPC's route table, carrying
        // the id Amazon EC2 minted: this is the resource the generated name made impossible.
        let (status, routes) = ec2(
            &router,
            "DescribeRouteTables",
            &[("RouteTableId.1", &vpc_route_table_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeRouteTables answered {status} with {routes}"
        );
        assert!(
            xml_texts(&routes, "transitGatewayId").contains(&gateway_id),
            "case {case:?}: expected a route to {gateway_id}, got {routes}"
        );
        assert!(
            xml_texts(&routes, "destinationCidrBlock").contains(&ALL_IPV4.to_string()),
            "case {case:?}: expected the default route, got {routes}"
        );

        // The teardown asks Amazon EC2 for each of them, in an order it accepts: a gateway an
        // attachment still held would have refused its own delete.
        let (status, body) =
            call(&router, "DeleteStack", &[member("StackName", row.stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteStack answered {status} with {body}"
        );
        let after = settled_stack(&router, case, row.stack).await;
        assert!(
            after.is_empty()
                || xml_text(&after, "StackStatus").as_deref() == Some("DELETE_COMPLETE"),
            "case {case:?}: expected the teardown to reach DELETE_COMPLETE, got {after}"
        );
        for (what, id) in [
            ("the attachment", &attachment_id),
            ("the gateway", &gateway_id),
        ] {
            let gone = gone_from_ec2(case, &router, what, id).await;
            assert!(
                gone,
                "case {case:?}: expected Amazon EC2 to report {what} {id} torn down"
            );
        }
    }
}

/// The describe of one of these resources, by the id the stack published, held to a 200 that
/// names it — the read that says the resource really is in that service.
async fn described(
    case: &str,
    router: &smithy_server_runtime::MultiServiceRouter,
    what: &str,
    id: &str,
) -> String {
    let (action, parameter) = describe_call(id);
    let (status, body) = ec2(router, action, &[(parameter, id)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} for {what} answered {status} with {body}"
    );
    assert!(
        body.contains(id),
        "case {case:?}: expected {action} to report {what} {id}, got {body}"
    );
    body
}

/// Whether Amazon EC2 reports the resource `id` names as torn down: the terminal state a
/// finished deletion leaves it in, or nothing at all.
async fn gone_from_ec2(
    case: &str,
    router: &smithy_server_runtime::MultiServiceRouter,
    what: &str,
    id: &str,
) -> bool {
    let (action, parameter) = describe_call(id);
    let (status, body) = ec2(router, action, &[(parameter, id)]).await;
    if status != 200 {
        // A not-found refusal says the same thing a terminal state does: that service holds
        // nothing to tear down under this id any more.
        let code = xml_text(&body, "Code").unwrap_or_default();
        assert!(
            code.ends_with(".NotFound"),
            "case {case:?}: expected {what} {id} to be reported gone or not found, got \
             {status} with {body}"
        );
        return true;
    }
    !body.contains(id) || xml_text(&body, "state").as_deref() == Some(DELETED)
}

/// The describe action and the indexed parameter one of these ids is read back by, chosen by
/// the FORM of the id — the one place this suite maps a published id to the read that reports
/// it, so the create assertions and the teardown assertions cannot ask differently.
fn describe_call(id: &str) -> (&'static str, &'static str) {
    if id.starts_with("tgw-rtb-") {
        return (
            "DescribeTransitGatewayRouteTables",
            "TransitGatewayRouteTableIds.1",
        );
    }
    if id.starts_with("tgw-attach-") {
        return (
            "DescribeTransitGatewayVpcAttachments",
            "TransitGatewayAttachmentIds.1",
        );
    }
    ("DescribeTransitGateways", "TransitGatewayIds.1")
}
