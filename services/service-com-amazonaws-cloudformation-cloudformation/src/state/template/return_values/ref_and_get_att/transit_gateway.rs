// SPDX-License-Identifier: CC0-1.0

//! What `Ref` returns for one of the four Amazon EC2 TRANSIT GATEWAY types and what
//! `Fn::GetAtt` reads off it — one concern of [`super`], carried here so that family's rows live
//! together.
//!
//! Each type's identity is assigned by Amazon EC2 the same way the VPC-network types' is: "Ref
//! returns the ID of the transit gateway" (`tgw-`), "the ID of the transit gateway route table"
//! (`tgw-rtb-`) and "the ID of the attachment" (`tgw-attach-`, whichever of the two types that
//! spell an attachment declared it), and each type's identifier attribute IS that id.
//!
//! None of them has a NAME property for a naming rule to compute an identifier out of, which is
//! why what is computed here is the `<prefix>-` + 17 hexadecimal form that service prints such
//! an id in rather than the `<stack name>-<logical id>-<unique id>` name CloudFormation
//! generates for a resource identified BY a name — a value no EC2 operation taking a
//! `TransitGatewayId` would accept. It is only the STAND-IN a declaration is resolved against
//! before the resource exists: [`crate::state::provisioning::ec2_transit_gateway`] creates each
//! resource in that service and the deployment re-points the stand-in — and the attributes built
//! around it — at the identifier the create really answered. A gateway's other published value,
//! the ARN only that service can produce, carries the service-assigned stand-in until then,
//! exactly as a prefix list's ARN does.

use super::*;

use crate::state::provisioning::ec2_transit_gateway::{
    ID_ATTRIBUTE, ROUTE_TABLE_ID_ATTRIBUTE, TRANSIT_GATEWAY_ARN_ATTRIBUTE,
};

/// The id prefix Amazon EC2 prints each of these resources' identifiers under, as the id form
/// every operation of that family takes
/// (`crate::state::provisioning::ec2_transit_gateway` creates them, and that service's own
/// `TransitGatewayId`, `TransitGatewayRouteTableId` and `TransitGatewayAttachmentId` are these
/// prefixes followed by the hexadecimal body an EC2 id carries).
const GATEWAY_PREFIX: &str = "tgw";
const ROUTE_TABLE_PREFIX: &str = "tgw-rtb";
const ATTACHMENT_PREFIX: &str = "tgw-attach";

/// What `Ref` returns for a resource of one of these types, and what `Fn::GetAtt` reads off it.
///
/// `attributes` is the map the caller is building for the resource, so a row here adds to the
/// one map every row of the table adds to.
pub(super) fn transit_gateway_return_values(
    resource_type: &str,
    name: &str,
    mut attributes: BTreeMap<String, String>,
) -> (String, BTreeMap<String, String>) {
    let (prefix, identifier_attribute) = match resource_type {
        EC2_TRANSIT_GATEWAY => (GATEWAY_PREFIX, ID_ATTRIBUTE),
        EC2_TRANSIT_GATEWAY_ROUTE_TABLE => (ROUTE_TABLE_PREFIX, ROUTE_TABLE_ID_ATTRIBUTE),
        // Both types that spell an attachment publish the plain `Id`, and both are the one
        // attachment `CreateTransitGatewayVpcAttachment` makes.
        _ => (ATTACHMENT_PREFIX, ID_ATTRIBUTE),
    };
    let id = ec2_network_identity(prefix, identifier_attribute, name, &mut attributes);
    if resource_type == EC2_TRANSIT_GATEWAY {
        attributes.insert(
            TRANSIT_GATEWAY_ARN_ATTRIBUTE.to_string(),
            service_assigned_document(name, TRANSIT_GATEWAY_ARN_ATTRIBUTE),
        );
    }
    (id, attributes)
}
