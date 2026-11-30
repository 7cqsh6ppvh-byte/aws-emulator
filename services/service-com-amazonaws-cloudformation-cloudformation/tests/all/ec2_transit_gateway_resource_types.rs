// SPDX-License-Identifier: CC0-1.0

//! The `AWS::EC2::TransitGateway*` resource types a template may DECLARE.
//!
//! The rule under test: **a resource type Amazon Web Services publishes in the "AWS resource
//! and property types reference" is a type a template may declare — it is recognised without
//! being registered or activated — so a body declaring it is admitted and deployed, and the
//! `Template format error: Unrecognized resource types: [<types>]` refusal is reserved for a
//! type that reference does NOT publish.** A transit gateway is built from a family of types,
//! not a single one — the gateway, its route table, the attachments of that gateway, the
//! association and propagation records that tie an attachment to a route table, its connect
//! peers and its multicast domain with that domain's associations and group members — and a
//! template that declares any one of them is a template the catalogue has to admit, because a
//! stack refused on one of them deploys none of the rest either.
//!
//! The rows differ along what the rule generalises over: which type of the family the body
//! declares, whether the declaration carries properties at all, the template spelling (JSON
//! and YAML), and how many of the family's types stand in one body — plus the near-miss
//! spellings the reference does not publish, which have to stay unrecognised.

use service_com_amazonaws_cloudformation_cloudformation::state::resource_types::{
    is_published, is_recognized, AWS_RESOURCE_TYPES,
};

use crate::stack_lifecycle::{call, create_stack, member, router, xml_text};

/// The fixed form of the refusal a type CloudFormation does not know is answered with, which
/// no published type may ever see.
const UNRECOGNIZED_PREFIX: &str = "Template format error: Unrecognized resource types: [";

/// Every `AWS::EC2::TransitGateway*` type the CloudFormation "AWS resource and property types
/// reference" publishes under the Amazon EC2 namespace, which is the SOURCE of this list.
const TRANSIT_GATEWAY_TYPES: &[&str] = &[
    "AWS::EC2::TransitGateway",
    "AWS::EC2::TransitGatewayAttachment",
    "AWS::EC2::TransitGatewayConnect",
    "AWS::EC2::TransitGatewayMulticastDomain",
    "AWS::EC2::TransitGatewayMulticastDomainAssociation",
    "AWS::EC2::TransitGatewayMulticastGroupMember",
    "AWS::EC2::TransitGatewayMulticastGroupSource",
    "AWS::EC2::TransitGatewayPeeringAttachment",
    "AWS::EC2::TransitGatewayRoute",
    "AWS::EC2::TransitGatewayRouteTable",
    "AWS::EC2::TransitGatewayRouteTableAssociation",
    "AWS::EC2::TransitGatewayRouteTablePropagation",
    "AWS::EC2::TransitGatewayVpcAttachment",
];

/// Spellings the reference publishes NO type for: a plural, a type of another namespace's
/// wording, and one that names a resource the transit gateway family does not have.
const UNPUBLISHED_SPELLINGS: &[&str] = &[
    "AWS::EC2::TransitGateways",
    "AWS::EC2::TransitGatewayRouteTables",
    "AWS::EC2::TransitGatewayRouteTableAssociations",
    "AWS::EC2::TransitGatewayRouteTableAttachment",
    "AWS::EC2::TransitGatewayPeer",
];

/// Assert one answer admitted the body rather than refusing its resource types.
fn assert_admitted(case: &str, status: u16, body: &str) {
    let message = xml_text(body, "Message").unwrap_or_default();
    assert!(
        !message.starts_with(UNRECOGNIZED_PREFIX),
        "case {case:?}: expected a type Amazon Web Services publishes to be recognised, got \
         {message:?}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for a body declaring a published type, got {status} \
         with body {body}"
    );
}

/// RULE: every operation that submits a template for deployment admits a body declaring one of
/// the family's types, bare of properties — one row per type of the family, which is the whole
/// class the rule covers.
#[tokio::test]
async fn every_transit_gateway_type_may_be_declared() {
    for (index, resource_type) in TRANSIT_GATEWAY_TYPES.iter().enumerate() {
        let template = format!(
            r#"{{"AWSTemplateFormatVersion": "2010-09-09",
                 "Resources": {{"Declared": {{"Type": "{resource_type}"}}}}}}"#
        );
        let stack_name = format!("transit-gateway-type-{index}");
        let router = router();

        let (status, body) = create_stack(&router, &stack_name, &template, &[]).await;
        assert_admitted(resource_type, status, &body);
        let stack_id = xml_text(&body, "StackId").unwrap_or_default();
        assert!(
            stack_id.contains(":stack/"),
            "case {resource_type:?}: expected CreateStack to answer a stack id, got {body}"
        );

        let (status, body) =
            call(&router, "ValidateTemplate", &[member("TemplateBody", &template)]).await;
        assert_admitted(resource_type, status, &body);

        let (status, body) = call(
            &router,
            "CreateChangeSet",
            &[
                member("StackName", &format!("{stack_name}-change-set")),
                member("ChangeSetName", "a-change-set"),
                member("ChangeSetType", "CREATE"),
                member("TemplateBody", &template),
            ],
        )
        .await;
        assert_admitted(resource_type, status, &body);
    }
}

/// RULE (the same rule over bodies that carry properties, several types at once, and the YAML
/// spelling): a template is admitted when every type it declares is published, whichever shape
/// the body takes.
#[tokio::test]
async fn a_transit_gateway_body_is_admitted_whatever_shape_it_takes() {
    struct Row {
        case: &'static str,
        stack_name: &'static str,
        template: String,
    }
    let rows = vec![
        // The gateway with its route table and a VPC attachment, each carrying properties and
        // referring to the one before it — the shape a real transit gateway stack takes.
        Row {
            case: "the gateway, its route table and a VPC attachment",
            stack_name: "transit-gateway-stack",
            template: r#"{"Resources": {
                "Gateway": {"Type": "AWS::EC2::TransitGateway",
                  "Properties": {"Description": "inspection", "AmazonSideAsn": 64512}},
                "RouteTable": {"Type": "AWS::EC2::TransitGatewayRouteTable",
                  "Properties": {"TransitGatewayId": {"Ref": "Gateway"}}},
                "Attachment": {"Type": "AWS::EC2::TransitGatewayVpcAttachment",
                  "Properties": {"TransitGatewayId": {"Ref": "Gateway"},
                    "VpcId": "vpc-00000000000000001",
                    "SubnetIds": ["subnet-00000000000000001"]}}}}"#
                .to_string(),
        },
        // The association and the propagation that tie that attachment to that route table:
        // the two types the recorded transit gateway routing body declares.
        Row {
            case: "the route table association beside its propagation",
            stack_name: "transit-gateway-routing",
            template: r#"{"Resources": {
                "Association": {"Type": "AWS::EC2::TransitGatewayRouteTableAssociation",
                  "Properties": {"TransitGatewayRouteTableId": "tgw-rtb-00000000000000001",
                    "TransitGatewayAttachmentId": "tgw-attach-00000000000000001"}},
                "Propagation": {"Type": "AWS::EC2::TransitGatewayRouteTablePropagation",
                  "Properties": {"TransitGatewayRouteTableId": "tgw-rtb-00000000000000001",
                    "TransitGatewayAttachmentId": "tgw-attach-00000000000000001"}}}}"#
                .to_string(),
        },
        // The multicast family, in the YAML spelling.
        Row {
            case: "the multicast domain and its records, in YAML",
            stack_name: "transit-gateway-multicast",
            template: "\
Resources:
  Domain:
    Type: AWS::EC2::TransitGatewayMulticastDomain
    Properties:
      TransitGatewayId: tgw-00000000000000001
  DomainAssociation:
    Type: AWS::EC2::TransitGatewayMulticastDomainAssociation
    Properties:
      TransitGatewayMulticastDomainId: tgw-mcast-domain-00000000000000001
      TransitGatewayAttachmentId: tgw-attach-00000000000000001
      SubnetId: subnet-00000000000000001
  GroupMember:
    Type: AWS::EC2::TransitGatewayMulticastGroupMember
    Properties:
      TransitGatewayMulticastDomainId: tgw-mcast-domain-00000000000000001
      GroupIpAddress: 224.0.0.1
      NetworkInterfaceId: eni-00000000000000001
"
            .to_string(),
        },
        // A declared transit gateway type beside a resource of another namespace: the
        // catalogue admits every type a body declares or none of them.
        Row {
            case: "a peering attachment beside a resource of another namespace",
            stack_name: "transit-gateway-mixed",
            template: r#"{"Resources": {
                "Peering": {"Type": "AWS::EC2::TransitGatewayPeeringAttachment",
                  "Properties": {"TransitGatewayId": "tgw-00000000000000001",
                    "PeerTransitGatewayId": "tgw-00000000000000002",
                    "PeerAccountId": "000000000000", "PeerRegion": "us-east-1"}},
                "Topic": {"Type": "AWS::SNS::Topic",
                  "Properties": {"TopicName": "transit-gateway-topic"}}}}"#
                .to_string(),
        },
    ];

    for row in rows {
        let router = router();
        let (status, body) = create_stack(&router, row.stack_name, &row.template, &[]).await;
        assert_admitted(row.case, status, &body);
    }
}

/// The catalogue entries the rule rests on: every type of the family is published and
/// recognised, and a spelling the reference does not publish stays unrecognised — the
/// catalogue is a list of names, not a shape test.
#[test]
fn the_catalogue_publishes_every_transit_gateway_type() {
    for resource_type in TRANSIT_GATEWAY_TYPES {
        assert!(
            AWS_RESOURCE_TYPES.contains(resource_type),
            "expected {resource_type:?} in the published catalogue, it is absent"
        );
        assert!(
            is_published(resource_type) && is_recognized(resource_type),
            "expected {resource_type:?} to be a type a template may declare, it is not"
        );
    }
    for spelling in UNPUBLISHED_SPELLINGS {
        assert!(
            !is_recognized(spelling),
            "expected {spelling:?} to stay unrecognised, it is recognised"
        );
    }
}
