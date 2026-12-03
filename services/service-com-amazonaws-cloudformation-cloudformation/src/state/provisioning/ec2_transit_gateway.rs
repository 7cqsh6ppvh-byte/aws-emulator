// SPDX-License-Identifier: CC0-1.0

//! The Amazon EC2 TRANSIT GATEWAY estate a stack declares — the gateway itself, an additional
//! route table of one, and the attachment that joins a VPC to one — each created in Amazon EC2
//! itself.
//!
//! ## The rule this module carries
//!
//! A declared resource of a type whose owning service this emulator serves is CREATED in that
//! service, so the physical id the stack publishes for it — the value a `Ref`, an `Fn::GetAtt`
//! and an `Outputs` entry resolve to — is the identifier that service minted, and the resource
//! is readable through that service's own API. The same rule [`super::ec2_vpc_network`],
//! [`super::ec2_ipam`] and [`super::ec2_network_plumbing`] record for the rest of the VPC
//! estate. A transit gateway has no NAME property at all — `CreateTransitGateway` takes none
//! and "Ref returns the ID of the transit gateway" — so a gateway the stack only RECORDED
//! would publish the `<stack name>-<logical id>-<unique id>` name CloudFormation generates for
//! a resource whose identity IS a name, which is no transit gateway id any EC2 operation
//! accepts: every `AWS::EC2::Route`, route table and attachment the template feeds that value
//! into names a gateway that does not exist, and the stack's own output hands a client a value
//! `DescribeTransitGateways` reports nothing for.
//!
//! These types live in their own module beside the VPC-network ones for the reason that module
//! records: the file that drives the algorithm is far past the length a change to this
//! repository may touch, so a type added now brings its own module. The seam that reaches them
//! is [`super::Owner`].
//!
//! ## What each type's properties are
//!
//! * `AWS::EC2::TransitGateway`'s are `CreateTransitGateway`'s own `Description` beside the
//!   members of its `Options` structure
//!   (`smithy_query(query="shape",shape="TransitGatewayRequestOptions")`): the ASN of the
//!   Amazon side, the four `enable`/`disable` switches, the multicast switch, the ECMP switch
//!   and the CIDR blocks of the gateway, each travelling under the structure's own name
//!   (`Options.DnsSupport`) as that protocol spells a structure, the blocks as the flattened
//!   list it spells a list with. "Ref returns the ID of the transit gateway" and `Fn::GetAtt`
//!   reads that same `Id` beside the `TransitGatewayArn` the create answers. The gateway comes
//!   up in the non-terminal state that service answers the create in, so the stack holds its
//!   creation open until `DescribeTransitGateways` reports it available ([`readiness`]) and
//!   holds its deletion open until that service reports it gone ([`removal`]).
//! * `AWS::EC2::TransitGatewayRouteTable`'s are `CreateTransitGatewayRouteTable`'s own
//!   `TransitGatewayId` beside the tag set. "Ref returns the ID of the transit gateway route
//!   table", which is also the one value `Fn::GetAtt` reads off it, and a created table comes
//!   up transient in the same way.
//! * `AWS::EC2::TransitGatewayAttachment`'s and `AWS::EC2::TransitGatewayVpcAttachment`'s are
//!   `CreateTransitGatewayVpcAttachment`'s own `TransitGatewayId`, `VpcId` and `SubnetIds`
//!   beside the members of its `Options` structure. Both types declare the same attachment and
//!   are created by that one call; "Ref returns the ID of the attachment", which is the `Id`
//!   `Fn::GetAtt` reads, and the attachment reaches `available` only once the gateway it is on
//!   does, which [`readiness`] waits out.
//!
//! Each create carries only members of the call it is made with: a declared property this
//! module does not apply is REFUSED ([`refuse_unmapped_properties`]), so a resource is never
//! reported created with less than its declaration asked for. The ec2Query declaration readers
//! and the one call that tags a resource that exists are [`super::ec2_vpc_network`]'s, shared
//! rather than copied.

use std::collections::BTreeMap;

use serde_json::Value;

use super::ec2_ipam::{answered_member, reported_member, result_set};
use super::ec2_vpc_network::{
    list, refuse_unmapped_properties, required, scalar, set_entry, tag_resource, EC2_API_VERSION,
    EC2_SIGNING_NAME, NOT_FOUND_SUFFIX,
};
use super::{call_query, xml_scalar_children, Created, Readiness, Refusal, Removal};
use crate::state::provisioner::{
    ec2_in_place::{applied_in_place, changed_properties, every_change_applied, UNAPPLIED},
    tags_of,
};
use crate::state::StoredResource;

/// The resource types this module provisions.
pub(in crate::state) const EC2_TRANSIT_GATEWAY: &str = "AWS::EC2::TransitGateway";
pub(in crate::state) const EC2_TRANSIT_GATEWAY_ROUTE_TABLE: &str =
    "AWS::EC2::TransitGatewayRouteTable";
pub(in crate::state) const EC2_TRANSIT_GATEWAY_ATTACHMENT: &str =
    "AWS::EC2::TransitGatewayAttachment";
pub(in crate::state) const EC2_TRANSIT_GATEWAY_VPC_ATTACHMENT: &str =
    "AWS::EC2::TransitGatewayVpcAttachment";

/// The `Fn::GetAtt` attribute each of these types publishes for the identifier Amazon EC2
/// assigned it, from each type's own "Return values" section: the gateway and the attachment
/// publish the plain `Id`, the route table its own narrower name. Named here, beside the arms
/// that read the value off the create's answer, so the return-value catalogue
/// ([`crate::state::template`]) and this module cannot name the same attribute differently.
pub(in crate::state) const ID_ATTRIBUTE: &str = "Id";
pub(in crate::state) const ROUTE_TABLE_ID_ATTRIBUTE: &str = "TransitGatewayRouteTableId";

/// The other value an `AWS::EC2::TransitGateway` publishes: "the Amazon Resource Name (ARN) of
/// the transit gateway", which only Amazon EC2 can produce — so the stand-in the naming rules
/// compute for it is re-pointed at what the create answered.
pub(in crate::state) const TRANSIT_GATEWAY_ARN_ATTRIBUTE: &str = "TransitGatewayArn";

/// The `TransitGatewayState` / `TransitGatewayRouteTableState` / `TransitGatewayAttachmentState`
/// members this module reads a created resource's progress by
/// (`smithy_query(query="shape",shape="TransitGatewayState")` → `pending`, `available`,
/// `modifying`, `deleting`, `deleted`): the state a usable resource is in, the states a NEW one
/// is still coming out of, and the terminal state a deletion has finished in.
const STATE_AVAILABLE: &str = "available";
const STATE_DELETED: &str = "deleted";

/// The states one of these resources is still coming UP in, across the three catalogs: the one
/// every create answers in, the one a gateway an edit touched passes through, and the two an
/// attachment of another account's VPC is reported in while the request is in flight
/// (`smithy_query(query="shape",shape="TransitGatewayAttachmentState")`).
const COMING_UP_STATES: &[&str] = &[
    "pending",
    "modifying",
    "initiating",
    "initiatingRequest",
    "pendingAcceptance",
];

/// Which of this module's types one resource is.
///
/// Visible to the whole of this service's state module, because it travels with
/// [`super::Owner`], as the VPC-network kinds do: the algorithm resolves a type's owner once
/// and passes it back to the arms here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::state) enum Kind {
    /// `AWS::EC2::TransitGateway`.
    Gateway,
    /// `AWS::EC2::TransitGatewayRouteTable`.
    RouteTable,
    /// `AWS::EC2::TransitGatewayAttachment`.
    Attachment,
    /// `AWS::EC2::TransitGatewayVpcAttachment`.
    VpcAttachment,
}

/// The kind `resource_type` names, or `None` for a type this module does not own.
pub(super) fn kind_of(resource_type: &str) -> Option<Kind> {
    match resource_type {
        EC2_TRANSIT_GATEWAY => Some(Kind::Gateway),
        EC2_TRANSIT_GATEWAY_ROUTE_TABLE => Some(Kind::RouteTable),
        EC2_TRANSIT_GATEWAY_ATTACHMENT => Some(Kind::Attachment),
        EC2_TRANSIT_GATEWAY_VPC_ATTACHMENT => Some(Kind::VpcAttachment),
        _ => None,
    }
}

/// Every property `AWS::EC2::TransitGateway` publishes that `CreateTransitGateway` takes, from
/// AWS's CloudFormation resource reference for the type read against that call's member list.
///
/// The type's `AssociationDefaultRouteTableId` and `PropagationDefaultRouteTableId` are not
/// among them: `CreateTransitGateway` takes no member for either — the default tables are the
/// ones that service creates WITH the gateway — so a declaration carrying one is refused rather
/// than created without it.
const GATEWAY_PROPERTIES: &[&str] = &[
    "AmazonSideAsn",
    "AutoAcceptSharedAttachments",
    "DefaultRouteTableAssociation",
    "DefaultRouteTablePropagation",
    "Description",
    "DnsSupport",
    "MulticastSupport",
    "SecurityGroupReferencingSupport",
    "Tags",
    "TransitGatewayCidrBlocks",
    "VpnEcmpSupport",
];

/// The `AWS::EC2::TransitGateway` properties that are SCALAR members of that call's `Options`
/// structure under the same name, each travelling beneath the structure's own name as
/// `ec2Query` spells a structure (`Options.AmazonSideAsn`).
const GATEWAY_OPTION_MEMBERS: &[&str] = &[
    "AmazonSideAsn",
    "AutoAcceptSharedAttachments",
    "DefaultRouteTableAssociation",
    "DefaultRouteTablePropagation",
    "DnsSupport",
    "MulticastSupport",
    "SecurityGroupReferencingSupport",
    "VpnEcmpSupport",
];

/// The one `AWS::EC2::TransitGateway` property that is a LIST member of that structure, which
/// `ec2Query` flattens under the member's own name numbered from one.
const GATEWAY_CIDR_BLOCKS: &str = "TransitGatewayCidrBlocks";

/// Every property `AWS::EC2::TransitGatewayRouteTable` publishes: the gateway the table is a
/// resource of, and its tag set.
const ROUTE_TABLE_PROPERTIES: &[&str] = &["Tags", "TransitGatewayId"];

/// Every property `AWS::EC2::TransitGatewayAttachment` publishes, from the same reference read
/// against `CreateTransitGatewayVpcAttachment`'s member list: each is that call's own member
/// under the same name.
const ATTACHMENT_PROPERTIES: &[&str] =
    &["Options", "SubnetIds", "Tags", "TransitGatewayId", "VpcId"];

/// Every property `AWS::EC2::TransitGatewayVpcAttachment` publishes, which is that same set.
///
/// Its `AddSubnetIds` and `RemoveSubnetIds` are not among them: they are what an UPDATE of an
/// attachment that exists adds and removes (`ModifyTransitGatewayVpcAttachment`'s own members),
/// which this module does not apply, so a declaration carrying either is refused rather than
/// created without it.
const VPC_ATTACHMENT_PROPERTIES: &[&str] = ATTACHMENT_PROPERTIES;

/// The members of `CreateTransitGatewayVpcAttachmentRequestOptions`
/// (`smithy_query(query="shape",shape="CreateTransitGatewayVpcAttachmentRequestOptions")`),
/// which the attachment's `Options` property is one of: each travels under the member's own
/// name beneath the structure's (`Options.DnsSupport`).
const ATTACHMENT_OPTION_MEMBERS: &[&str] = &[
    "ApplianceModeSupport",
    "DnsSupport",
    "Ipv6Support",
    "SecurityGroupReferencingSupport",
];

/// The `ResourceType` a tag specification names an ATTACHMENT's tags for
/// (`smithy_query(query="shape",shape="ResourceType")`), which is the only type
/// `CreateTransitGatewayVpcAttachment` tags.
const ATTACHMENT_TAG_RESOURCE_TYPE: &str = "transit-gateway-attachment";

/// Create the resource one of these types declares, in Amazon EC2 itself — so a client that
/// deployed the stack and then calls `ec2 describe-transit-gateways` (or
/// `describe-transit-gateway-attachments`) with the id the stack published reads it back, and an
/// `AWS::EC2::Route` the template points at the gateway really routes to it.
///
/// `Err` is EC2's own refusal of the create — a gateway it does not hold, a subnet outside the
/// VPC being attached, a second attachment of one VPC — which is what the resource fails with.
/// The resource is never passed off as created on a call that did not answer 2xx.
pub(super) async fn create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    match kind {
        Kind::Gateway => create_gateway(ctx, region, resource, propagated).await,
        Kind::RouteTable => create_route_table(ctx, region, resource, propagated).await,
        Kind::Attachment | Kind::VpcAttachment => {
            create_vpc_attachment(ctx, region, kind, resource, propagated).await
        }
    }
}

/// Create the transit gateway an `AWS::EC2::TransitGateway` declares, in Amazon EC2.
///
/// "Ref returns the ID of the transit gateway" — the `tgw-…` id EC2 assigns — which is what
/// this answers as the resource's physical id and as its `Id` attribute, so every reference the
/// template makes to the gateway carries the identifier that service's own API takes.
async fn create_gateway(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, GATEWAY_PROPERTIES)?;
    let mut parameters: Vec<(String, String)> = Vec::new();
    // "The description of the transit gateway" is the call's own top-level member; every other
    // declared property is a member of its `Options` structure.
    if let Some(description) = scalar(resource, "Description") {
        parameters.push(("Description".to_string(), description));
    }
    for member in GATEWAY_OPTION_MEMBERS {
        if let Some(value) = scalar(resource, member) {
            parameters.push((format!("Options.{member}"), value));
        }
    }
    for (index, block) in list(resource, GATEWAY_CIDR_BLOCKS).iter().enumerate() {
        parameters.push((
            format!("Options.{GATEWAY_CIDR_BLOCKS}.{}", index + 1),
            block.clone(),
        ));
    }
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateTransitGateway",
        &parameters,
    )
    .await?;
    let reported = xml_scalar_children(&answered, "transitGateway");
    let transit_gateway_id = answered_member(&reported, "transitGatewayId")?;
    tag_resource(
        ctx,
        region,
        &transit_gateway_id,
        &tags_of(&resource.properties, propagated),
    )
    .await?;
    let mut attributes = BTreeMap::new();
    attributes.insert(ID_ATTRIBUTE.to_string(), transit_gateway_id.clone());
    // "The Amazon Resource Name (ARN) of the transit gateway", which that service built around
    // the id it minted: recorded under the attribute the type publishes it as and under every
    // spelling of the name a resource's ARN is read off
    // ([`crate::state::template::arn_attributes`]), so none of them is left holding the ARN the
    // naming rules computed for a gateway that did not exist yet.
    if let Some(arn) = reported_member(&reported, "transitGatewayArn") {
        attributes.insert(TRANSIT_GATEWAY_ARN_ATTRIBUTE.to_string(), arn.clone());
        attributes.extend(crate::state::template::arn_attributes(
            &resource.resource_type,
            &arn,
        ));
    }
    Ok(Created {
        physical_resource_id: Some(transit_gateway_id),
        attributes,
    })
}

/// Create the route table an `AWS::EC2::TransitGatewayRouteTable` declares, in Amazon EC2.
///
/// "Ref returns the ID of the transit gateway route table" — the `tgw-rtb-…` id EC2 assigns.
/// `TransitGatewayId` is required by both sides (the type's own property and
/// `CreateTransitGatewayRouteTable$TransitGatewayId`), so a declaration stating none is refused
/// rather than sent without it.
async fn create_route_table(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, ROUTE_TABLE_PROPERTIES)?;
    let parameters = vec![(
        "TransitGatewayId".to_string(),
        required(resource, "TransitGatewayId")?,
    )];
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateTransitGatewayRouteTable",
        &parameters,
    )
    .await?;
    let reported = xml_scalar_children(&answered, "transitGatewayRouteTable");
    let route_table_id = answered_member(&reported, "transitGatewayRouteTableId")?;
    tag_resource(
        ctx,
        region,
        &route_table_id,
        &tags_of(&resource.properties, propagated),
    )
    .await?;
    let mut attributes = BTreeMap::new();
    attributes.insert(
        ROUTE_TABLE_ID_ATTRIBUTE.to_string(),
        route_table_id.clone(),
    );
    Ok(Created {
        physical_resource_id: Some(route_table_id),
        attributes,
    })
}

/// Create the VPC attachment an `AWS::EC2::TransitGatewayAttachment` or an
/// `AWS::EC2::TransitGatewayVpcAttachment` declares, in Amazon EC2.
///
/// Both types declare the same attachment and `CreateTransitGatewayVpcAttachment` is the one
/// call that makes it; "Ref returns the ID of the attachment" — the `tgw-attach-…` id EC2
/// assigns — and the three members the call cannot be made without are required by the types
/// themselves, so a declaration short of one is refused rather than sent without it.
///
/// An attachment's tag set travels as the create's OWN `TagSpecifications` member, which is
/// where "the tags to apply to the VPC attachment" belong: the attachment comes into being
/// carrying them, so no second call is needed to put them on it.
async fn create_vpc_attachment(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, published_properties(kind))?;
    let mut parameters = vec![
        (
            "TransitGatewayId".to_string(),
            required(resource, "TransitGatewayId")?,
        ),
        ("VpcId".to_string(), required(resource, "VpcId")?),
    ];
    let subnet_ids = list(resource, "SubnetIds");
    if subnet_ids.is_empty() {
        return Err(Refusal {
            code: "InvalidRequest".to_string(),
            message: format!(
                "{} requires the SubnetIds property",
                resource.resource_type
            ),
        });
    }
    for (index, subnet_id) in subnet_ids.iter().enumerate() {
        parameters.push((format!("SubnetIds.{}", index + 1), subnet_id.clone()));
    }
    // "The VPC attachment options", one structure whose members travel beneath its own name.
    if let Some(declared) = resource.properties.get("Options") {
        for member in ATTACHMENT_OPTION_MEMBERS {
            if let Some(value) = super::ec2_ipam::declared_member(declared, member) {
                parameters.push((format!("Options.{member}"), value));
            }
        }
    }
    for (index, (key, value)) in tags_of(&resource.properties, propagated).iter().enumerate() {
        if index == 0 {
            parameters.push((
                "TagSpecifications.1.ResourceType".to_string(),
                ATTACHMENT_TAG_RESOURCE_TYPE.to_string(),
            ));
        }
        let position = index + 1;
        parameters.push((
            format!("TagSpecifications.1.Tag.{position}.Key"),
            key.clone(),
        ));
        parameters.push((
            format!("TagSpecifications.1.Tag.{position}.Value"),
            value.clone(),
        ));
    }
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateTransitGatewayVpcAttachment",
        &parameters,
    )
    .await?;
    let reported = xml_scalar_children(&answered, "transitGatewayVpcAttachment");
    let attachment_id = answered_member(&reported, "transitGatewayAttachmentId")?;
    let mut attributes = BTreeMap::new();
    attributes.insert(ID_ATTRIBUTE.to_string(), attachment_id.clone());
    Ok(Created {
        physical_resource_id: Some(attachment_id),
        attributes,
    })
}

/// Every property the type of `kind` publishes, which is what a declaration may carry.
fn published_properties(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Gateway => GATEWAY_PROPERTIES,
        Kind::RouteTable => ROUTE_TABLE_PROPERTIES,
        Kind::Attachment => ATTACHMENT_PROPERTIES,
        Kind::VpcAttachment => VPC_ATTACHMENT_PROPERTIES,
    }
}

/// The properties of each of these types a resource that already exists can take a NEW VALUE
/// for.
///
/// A GATEWAY and a ROUTE TABLE take only their TAG SET: every other property of each is a
/// member of its create, which this module reconciles through the one pair of calls that tags
/// an Amazon EC2 resource that exists ([`retag`]). An ATTACHMENT takes NONE: its subnets are
/// added and removed rather than stated (`ModifyTransitGatewayVpcAttachment`'s own members,
/// which [`VPC_ATTACHMENT_PROPERTIES`] records this module does not apply) and its tag set
/// travels with the create itself — so a changed declaration is reported as not applied rather
/// than as a success that dropped the caller's change.
fn updatable_properties(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Gateway | Kind::RouteTable => &["Tags"],
        Kind::Attachment | Kind::VpcAttachment => &[],
    }
}

/// Apply a CHANGED declaration to the resource the stack created.
///
/// Nothing but the tag set can have been applied to a gateway or a route table, and that is
/// reconciled after the configuration change ([`retag`]), so such a change IS applied; every
/// other change — and every change to an attachment — is reported as not applied
/// (`Ok(None)`), which [`super::reconcile`] turns into the resource's failure rather than a
/// success that dropped it.
pub(super) fn update(
    kind: Kind,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let changed = changed_properties(&resource.properties, declared);
    if !every_change_applied(&changed, updatable_properties(kind)) {
        return Ok(UNAPPLIED);
    }
    Ok(applied_in_place())
}

/// Bring the tags of the resource a record names to the ones this deployment gives it, through
/// Amazon EC2's own `CreateTags` and `DeleteTags` ([`retag_ec2_resource`]).
///
/// A GATEWAY and a ROUTE TABLE are each addressed by the id its create answered — which IS the
/// resource's physical id.
///
/// An ATTACHMENT is asked nothing, and no tag change is passed off as applied by that: an
/// attachment takes NO property anew at all ([`updatable_properties`] answers the empty set),
/// so a declaration that states a different tag set is reported as not applied by [`update`]
/// — the resource's own failure — and this is never reached with a set to write. Its tags
/// travel with the create that makes it, which is where "the tags to apply to the VPC
/// attachment" belong.
pub(super) async fn retag(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    match kind {
        Kind::Gateway | Kind::RouteTable => {
            crate::state::provisioner::ec2_in_place::retag_ec2_resource(
                ctx,
                region,
                &resource.physical_resource_id,
                &tags_of(declared, propagated),
            )
            .await
        }
        Kind::Attachment | Kind::VpcAttachment => Ok(()),
    }
}

/// Whether Amazon EC2 reports the created resource ready for a client to use.
///
/// Every one of these creates answers the resource in a non-terminal state — nothing routes
/// through a transit gateway, a route table of one takes no route and an attachment carries no
/// traffic until that service reports it `available` — so this asks rather than assumes: a
/// state a new resource is still coming out of ([`COMING_UP_STATES`]) is waited out,
/// [`STATE_AVAILABLE`] is ready, and every other state is one no wait brings it out of (a
/// resource being torn down out of this stack's reach, a rejected or failed attachment, one
/// that service no longer holds at all).
pub(super) async fn readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
) -> Result<Readiness, Refusal> {
    let Some(state) = reported_state(ctx, region, kind, physical_resource_id).await? else {
        return Ok(Readiness::Failed(format!(
            "Amazon EC2 holds no {noun} for {physical_resource_id}",
            noun = resource_noun(kind),
        )));
    };
    if state == STATE_AVAILABLE {
        return Ok(Readiness::Ready);
    }
    if COMING_UP_STATES.contains(&state.as_str()) {
        return Ok(Readiness::Pending(state));
    }
    Ok(Readiness::Failed(format!(
        "Amazon EC2 reports the {noun} {physical_resource_id} in state {state}",
        noun = resource_noun(kind),
    )))
}

/// Whether Amazon EC2 has finished removing a deleted resource.
///
/// Each of these deletes moves the resource into a `deleting` state rather than taking it away
/// as it answers, and that service reports when it has finished — so the stack holds the
/// deletion open until the resource is gone there or reports [`STATE_DELETED`], and a client
/// that reads the deletion as complete finds nothing still being torn down.
pub(super) async fn removal(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
) -> Result<Removal, Refusal> {
    match reported_state(ctx, region, kind, physical_resource_id).await? {
        None => Ok(Removal::Gone),
        Some(state) if state == STATE_DELETED => Ok(Removal::Gone),
        Some(state) => Ok(Removal::Pending(state)),
    }
}

/// Delete the resource a stack created, addressed by the identifier Amazon EC2 minted for it —
/// this resource's physical id, which is what `Ref` returns for the type.
///
/// A resource that service no longer holds is already in the state the delete asks for, judged
/// on the CODE its delete answers for one it does not hold ([`NOT_FOUND_SUFFIX`]) and never on
/// a message.
pub(super) async fn delete(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let (action, member) = match kind {
        Kind::Gateway => ("DeleteTransitGateway", "TransitGatewayId"),
        Kind::RouteTable => (
            "DeleteTransitGatewayRouteTable",
            "TransitGatewayRouteTableId",
        ),
        Kind::Attachment | Kind::VpcAttachment => (
            "DeleteTransitGatewayVpcAttachment",
            "TransitGatewayAttachmentId",
        ),
    };
    match call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        action,
        &[(
            member.to_string(),
            resource.physical_resource_id.clone(),
        )],
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code.ends_with(NOT_FOUND_SUFFIX) => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The state Amazon EC2 reports one of these resources in, or `None` for one it does not hold.
///
/// The one read behind [`readiness`] and [`removal`], so the two ask that service the same
/// question and read its answer the same way: each describe is given the ONE id, so its result
/// set holds one entry, and the entry's own `<state>` is read out of that set rather than as
/// the first element of that name anywhere in the document.
async fn reported_state(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
) -> Result<Option<String>, Refusal> {
    let (action, parameter, set) = match kind {
        Kind::Gateway => (
            "DescribeTransitGateways",
            "TransitGatewayIds.1",
            "transitGatewaySet",
        ),
        Kind::RouteTable => (
            "DescribeTransitGatewayRouteTables",
            "TransitGatewayRouteTableIds.1",
            "transitGatewayRouteTables",
        ),
        Kind::Attachment | Kind::VpcAttachment => (
            "DescribeTransitGatewayVpcAttachments",
            "TransitGatewayAttachmentIds.1",
            "transitGatewayVpcAttachments",
        ),
    };
    let answered = match call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        action,
        &[(parameter.to_string(), physical_resource_id.to_string())],
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code.ends_with(NOT_FOUND_SUFFIX) => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    // A describe of an id that service holds nothing for answers an EMPTY result set rather
    // than a refusal for these kinds, so an answer carrying no entry is a resource it does not
    // hold.
    if result_set(&answered, set).is_none() {
        return Ok(None);
    }
    Ok(set_entry(&answered, set, "state"))
}

/// What one of these resources is called in a sentence about it.
fn resource_noun(kind: Kind) -> &'static str {
    match kind {
        Kind::Gateway => "transit gateway",
        Kind::RouteTable => "transit gateway route table",
        Kind::Attachment | Kind::VpcAttachment => "transit gateway attachment",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every member an arm sends is a published property of the type it sends it for, so the
    /// set a declaration may carry and the set the create applies cannot drift apart.
    #[test]
    fn every_sent_member_is_a_published_property() {
        for member in GATEWAY_OPTION_MEMBERS {
            assert!(
                GATEWAY_PROPERTIES.contains(member),
                "case {member:?}: expected the sent member to be a published property of \
                 {EC2_TRANSIT_GATEWAY}, got none"
            );
        }
        assert!(
            GATEWAY_PROPERTIES.contains(&GATEWAY_CIDR_BLOCKS),
            "case {GATEWAY_CIDR_BLOCKS:?}: expected the sent list to be a published property \
             of {EC2_TRANSIT_GATEWAY}, got none"
        );
        for property in ["TransitGatewayId", "VpcId", "SubnetIds", "Options"] {
            assert!(
                ATTACHMENT_PROPERTIES.contains(&property),
                "case {property:?}: expected the sent member to be a published property of \
                 {EC2_TRANSIT_GATEWAY_ATTACHMENT}, got none"
            );
        }
    }

    /// RULE: every type this module owns is resolved to its own kind, and a type it does not
    /// own to none — the rows differing along which of the four types the name is.
    #[test]
    fn each_declared_type_resolves_to_its_own_kind() {
        let rows: &[(&str, Option<Kind>)] = &[
            (EC2_TRANSIT_GATEWAY, Some(Kind::Gateway)),
            (EC2_TRANSIT_GATEWAY_ROUTE_TABLE, Some(Kind::RouteTable)),
            (EC2_TRANSIT_GATEWAY_ATTACHMENT, Some(Kind::Attachment)),
            (
                EC2_TRANSIT_GATEWAY_VPC_ATTACHMENT,
                Some(Kind::VpcAttachment),
            ),
            ("AWS::EC2::TransitGatewayRouteTableAssociation", None),
            ("AWS::EC2::RouteTable", None),
        ];
        for (resource_type, expected) in rows {
            let resolved = kind_of(resource_type);
            assert_eq!(
                resolved, *expected,
                "case {resource_type:?}: expected {expected:?}, got {resolved:?}"
            );
        }
    }
}
