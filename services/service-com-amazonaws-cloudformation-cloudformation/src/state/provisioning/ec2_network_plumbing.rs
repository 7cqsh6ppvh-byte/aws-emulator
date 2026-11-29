// SPDX-License-Identifier: CC0-1.0

//! The Amazon EC2 network PLUMBING a stack declares — the DHCP options set and the
//! association that puts one on a VPC, the network ACL, one entry of it and the association
//! that puts one on a subnet, the customer gateway a VPN connection terminates at, and the
//! customer-managed prefix list — each created in Amazon EC2 itself.
//!
//! ## The rule this module carries
//!
//! A declared resource of a type whose owning service this emulator serves is CREATED in that
//! service, so the physical id the stack publishes for it — the value a `Ref`, an
//! `Fn::GetAtt` and an `Outputs` entry resolve to — is the identifier that service minted, and
//! the resource is readable through that service's own API. The same rule
//! [`super::ec2_vpc_network`] and [`super::ec2_ipam`] record for the rest of the VPC estate: a
//! DHCP options set the stack only RECORDED would publish a `dopt-…` id
//! `DescribeDhcpOptions` answers `InvalidDhcpOptionID.NotFound` for, a network ACL an
//! `acl-…` id `DescribeNetworkAcls` knows nothing about, and a customer gateway or a prefix
//! list a tag-filtered describe of that service reports nothing at all for — so a client that
//! deployed the plumbing with CloudFormation and then drove it through the EC2 API would find
//! none of it there.
//!
//! These types live in their own module beside the VPC-network ones for the reason that module
//! records: the file that drives the algorithm is far past the length a change to this
//! repository may touch, so a type added now brings its own module. The seam that reaches them
//! is [`super::Owner`].
//!
//! ## What each type's properties are
//!
//! * `AWS::EC2::DHCPOptions`'s are the DHCP options a set holds, which `CreateDhcpOptions`
//!   takes as the `DhcpConfigurations` list of `{Key, Values}`
//!   (`smithy_query(query="operation",operation="CreateDhcpOptions")`) — so each property is
//!   one entry of that list under the option NAME Amazon VPC publishes for it
//!   ([`DHCP_CONFIGURATION_KEYS`]). "Ref returns the DHCP options ID", which EC2 assigns.
//! * `AWS::EC2::VPCDHCPOptionsAssociation`'s are the set and the VPC, which are
//!   `AssociateDhcpOptions`'s own members: the resource IS that association, so its removal
//!   puts the VPC back on the `default` set that call documents.
//! * `AWS::EC2::NetworkAcl`'s are `CreateNetworkAcl`'s own `VpcId` beside the tag set. "Ref
//!   returns the ID of the network ACL".
//! * `AWS::EC2::NetworkAclEntry`'s are `CreateNetworkAclEntry`'s own members under the same
//!   names, with the ICMP type and code and the port range written as that protocol spells a
//!   structure (`Icmp.Type`, `PortRange.From`). The entry is addressed by the ACL it is in,
//!   its rule number and its direction — which is what `DeleteNetworkAclEntry` takes — so no
//!   identifier of its own is minted for it.
//! * `AWS::EC2::SubnetNetworkAclAssociation`'s are the subnet and the ACL. A subnet is always
//!   associated with exactly one ACL ("if you don't explicitly associate a subnet with a
//!   network ACL, the subnet is automatically associated with the default network ACL"), so
//!   the resource is `ReplaceNetworkAclAssociation` over the association that subnet already
//!   has, and its removal puts the subnet back on its VPC's default ACL.
//! * `AWS::EC2::CustomerGateway`'s are `CreateCustomerGateway`'s own members under the same
//!   names beside the tag set. "Ref returns the customer gateway ID".
//! * `AWS::EC2::PrefixList`'s are `CreateManagedPrefixList`'s own members, with the entries
//!   written as that protocol spells a list of structures (`Entry.1.Cidr`). "Ref returns the
//!   prefix list ID", and a created list comes up in a non-terminal state, so the stack holds
//!   its creation open until `DescribeManagedPrefixLists` reports it `create-complete`
//!   ([`readiness`]).
//!
//! Each create carries only members of the call it is made with: a declared property this
//! module does not apply is REFUSED ([`refuse_unmapped_properties`]), so a resource is never
//! reported created with less than its declaration asked for. The ec2Query declaration
//! readers and the one call that tags a resource that exists are
//! [`super::ec2_vpc_network`]'s, shared rather than copied.

use std::collections::BTreeMap;

use serde_json::Value;

use super::ec2_ipam::{answered_member, declared_member, reported_member, result_set, structures};
use super::ec2_vpc_network::{
    answered_element, forgiving, refuse_unmapped_properties, reported, required, scalar, set_entry,
    tag_resource, EC2_API_VERSION, EC2_SIGNING_NAME, NOT_FOUND_SUFFIX,
};
use super::{
    call_query, xml_scalar_children_of_each, Created, Readiness, Refusal, Removal,
};
use crate::state::provisioner::{ec2_in_place::retag_ec2_resource, tags_of};
use crate::state::template::{EC2_DHCP_OPTIONS, EC2_NETWORK_ACL};
use crate::state::StoredResource;

/// The resource types this module provisions that no other module names yet.
pub(in crate::state) const EC2_VPC_DHCP_OPTIONS_ASSOCIATION: &str =
    "AWS::EC2::VPCDHCPOptionsAssociation";
pub(in crate::state) const EC2_NETWORK_ACL_ENTRY: &str = "AWS::EC2::NetworkAclEntry";
pub(in crate::state) const EC2_SUBNET_NETWORK_ACL_ASSOCIATION: &str =
    "AWS::EC2::SubnetNetworkAclAssociation";
pub(in crate::state) const EC2_CUSTOMER_GATEWAY: &str = "AWS::EC2::CustomerGateway";
pub(in crate::state) const EC2_PREFIX_LIST: &str = "AWS::EC2::PrefixList";

/// Which of this module's types one resource is.
///
/// Visible to the whole of this service's state module, because it travels with
/// [`super::Owner`], as the VPC-network kinds do: the algorithm resolves a type's owner once
/// and passes it back to the arms here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::state) enum Kind {
    /// `AWS::EC2::DHCPOptions`.
    DhcpOptions,
    /// `AWS::EC2::VPCDHCPOptionsAssociation`.
    DhcpOptionsAssociation,
    /// `AWS::EC2::NetworkAcl`.
    NetworkAcl,
    /// `AWS::EC2::NetworkAclEntry`.
    NetworkAclEntry,
    /// `AWS::EC2::SubnetNetworkAclAssociation`.
    SubnetNetworkAclAssociation,
    /// `AWS::EC2::CustomerGateway`.
    CustomerGateway,
    /// `AWS::EC2::PrefixList`.
    PrefixList,
}

/// The kind `resource_type` names, or `None` for a type this module does not own.
pub(super) fn kind_of(resource_type: &str) -> Option<Kind> {
    match resource_type {
        EC2_DHCP_OPTIONS => Some(Kind::DhcpOptions),
        EC2_VPC_DHCP_OPTIONS_ASSOCIATION => Some(Kind::DhcpOptionsAssociation),
        EC2_NETWORK_ACL => Some(Kind::NetworkAcl),
        EC2_NETWORK_ACL_ENTRY => Some(Kind::NetworkAclEntry),
        EC2_SUBNET_NETWORK_ACL_ASSOCIATION => Some(Kind::SubnetNetworkAclAssociation),
        EC2_CUSTOMER_GATEWAY => Some(Kind::CustomerGateway),
        EC2_PREFIX_LIST => Some(Kind::PrefixList),
        _ => None,
    }
}

/// Every property `AWS::EC2::DHCPOptions` publishes, from AWS's CloudFormation resource
/// reference for the type, each paired with the DHCP option NAME it is one of in a set — the
/// `Key` of a `DhcpConfigurations` entry, as Amazon VPC publishes the option names
/// (`domain-name`, `domain-name-servers`, `ntp-servers`, `netbios-name-servers`,
/// `netbios-node-type`, `ipv6-address-preferred-lease-time`).
///
/// The catalogue is the ONE place the correspondence lives, so the properties a declaration
/// may carry ([`refuse_unmapped_properties`]) and the configuration entries the create is made
/// with cannot disagree. `Tags` is not one of them: the tag set travels on its own.
const DHCP_CONFIGURATION_KEYS: &[(&str, &str)] = &[
    ("DomainName", "domain-name"),
    ("DomainNameServers", "domain-name-servers"),
    ("Ipv6AddressPreferredLeaseTime", "ipv6-address-preferred-lease-time"),
    ("NetbiosNameServers", "netbios-name-servers"),
    ("NetbiosNodeType", "netbios-node-type"),
    ("NtpServers", "ntp-servers"),
];

/// Every property of that type, which is the catalogue above plus the tag set.
const DHCP_OPTIONS_PROPERTIES: &[&str] = &[
    "DomainName",
    "DomainNameServers",
    "Ipv6AddressPreferredLeaseTime",
    "NetbiosNameServers",
    "NetbiosNodeType",
    "NtpServers",
    "Tags",
];

/// Every property `AWS::EC2::VPCDHCPOptionsAssociation` publishes, which are
/// `AssociateDhcpOptions`'s own members.
const DHCP_OPTIONS_ASSOCIATION_PROPERTIES: &[&str] = &["DhcpOptionsId", "VpcId"];

/// Every property `AWS::EC2::NetworkAcl` publishes: the VPC the ACL is in, and its tag set.
const NETWORK_ACL_PROPERTIES: &[&str] = &["Tags", "VpcId"];

/// Every property `AWS::EC2::NetworkAclEntry` publishes, from the same reference read against
/// `CreateNetworkAclEntry`'s member list — every one of them is that call's own member under
/// the same name.
const NETWORK_ACL_ENTRY_PROPERTIES: &[&str] = &[
    "CidrBlock",
    "Egress",
    "Icmp",
    "Ipv6CidrBlock",
    "NetworkAclId",
    "PortRange",
    "Protocol",
    "RuleAction",
    "RuleNumber",
];

/// The `AWS::EC2::NetworkAclEntry` properties that are that call's own SCALAR members under the
/// same name, each travelling as its own `ec2Query` parameter.
const NETWORK_ACL_ENTRY_SCALAR_MEMBERS: &[&str] = &[
    "CidrBlock",
    "Ipv6CidrBlock",
    "Protocol",
    "RuleAction",
    "RuleNumber",
];

/// Every property `AWS::EC2::SubnetNetworkAclAssociation` publishes: the two halves of the
/// association it IS.
const SUBNET_NETWORK_ACL_ASSOCIATION_PROPERTIES: &[&str] = &["NetworkAclId", "SubnetId"];

/// Every property `AWS::EC2::CustomerGateway` publishes, from the same reference read against
/// `CreateCustomerGateway`'s member list.
const CUSTOMER_GATEWAY_PROPERTIES: &[&str] = &[
    "BgpAsn",
    "BgpAsnExtended",
    "CertificateArn",
    "DeviceName",
    "IpAddress",
    "Tags",
    "Type",
];

/// The `AWS::EC2::CustomerGateway` properties that are `CreateCustomerGateway`'s own SCALAR
/// members under the same name.
const CUSTOMER_GATEWAY_SCALAR_MEMBERS: &[&str] = &[
    "BgpAsn",
    "BgpAsnExtended",
    "CertificateArn",
    "DeviceName",
    "IpAddress",
    "Type",
];

/// Every property `AWS::EC2::PrefixList` publishes, from the same reference read against
/// `CreateManagedPrefixList`'s member list.
const PREFIX_LIST_PROPERTIES: &[&str] = &[
    "AddressFamily",
    "Entries",
    "MaxEntries",
    "PrefixListName",
    "Tags",
];

/// The `AWS::EC2::PrefixList` properties that are `CreateManagedPrefixList`'s own SCALAR
/// members under the same name; `Entries` is a list of structures and the tag set travels on
/// its own.
const PREFIX_LIST_SCALAR_MEMBERS: &[&str] = &["AddressFamily", "MaxEntries", "PrefixListName"];

/// The `PrefixListState` members a prefix list is READY in and the suffix of the ones it is
/// still coming out of (`smithy_query(query="shape",shape="PrefixListState")` -> the
/// `create-`, `modify-`, `restore-` and `delete-` families, each
/// `-in-progress`/`-complete`/`-failed`).
///
/// A list is usable in `create-complete`, and in `modify-complete` and `restore-complete`,
/// which a list a later call touched is in; it is still coming up while its state ends in
/// `-in-progress`; and in any other state it is one no wait brings out.
const PREFIX_LIST_COMPLETE_SUFFIX: &str = "-complete";
const PREFIX_LIST_IN_PROGRESS_SUFFIX: &str = "-in-progress";

/// The `PrefixListState` a list whose deletion that service has finished is reported in.
const PREFIX_LIST_DELETE_COMPLETE: &str = "delete-complete";

/// The DHCP options set `AssociateDhcpOptions` puts a VPC back on: "specify `default` … to
/// have the VPC use the default DHCP options" — the set a VPC carries when no set of its own is
/// associated with it, which is the state removing this resource has to leave the VPC in.
const DEFAULT_DHCP_OPTIONS: &str = "default";

/// The code and wording Amazon EC2 refuses a subnet it does not hold with, which is what a
/// declaration naming one asks for: the filtered read behind the ACL association answers no
/// association rather than raising, so the refusal is worded here as that service words the
/// class, with the id taken from the declaration.
const SUBNET_NOT_FOUND: &str = "InvalidSubnetID.NotFound";

/// The result-set elements and members of the `ec2Query` answers this module reads, each
/// spelled as that member's own `xmlName`.
const DHCP_OPTIONS_ELEMENT: &str = "dhcpOptions";
const DHCP_OPTIONS_ID_MEMBER: &str = "dhcpOptionsId";
const NETWORK_ACL_ELEMENT: &str = "networkAcl";
const NETWORK_ACL_SET: &str = "networkAclSet";
const NETWORK_ACL_ID_MEMBER: &str = "networkAclId";
const NETWORK_ACL_ASSOCIATION_SET: &str = "associationSet";
const NETWORK_ACL_ASSOCIATION_ID_MEMBER: &str = "networkAclAssociationId";
const CUSTOMER_GATEWAY_ELEMENT: &str = "customerGateway";
const CUSTOMER_GATEWAY_ID_MEMBER: &str = "customerGatewayId";
const PREFIX_LIST_ELEMENT: &str = "prefixList";
const PREFIX_LIST_SET: &str = "prefixListSet";
const SET_ENTRY_ELEMENT: &str = "item";
const SUBNET_ID_MEMBER: &str = "subnetId";
const VPC_ID_MEMBER: &str = "vpcId";
const STATE_MEMBER: &str = "state";

/// Create the resource one of these types declares, in Amazon EC2 itself — so a client that
/// deployed the stack and then calls `ec2 describe-dhcp-options` (or `describe-network-acls`,
/// `describe-customer-gateways`, `describe-managed-prefix-lists`) with the id the stack
/// published reads it back.
///
/// `Err` is EC2's own refusal of the create — a VPC it does not hold, a BGP ASN outside the
/// published range, a prefix list whose `MaxEntries` is below the minimum — which is what the
/// resource fails with. The resource is never passed off as created on a call that did not
/// answer 2xx.
pub(super) async fn create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    match kind {
        Kind::DhcpOptions => create_dhcp_options(ctx, region, resource, propagated).await,
        Kind::DhcpOptionsAssociation => associate_dhcp_options(ctx, region, resource).await,
        Kind::NetworkAcl => create_network_acl(ctx, region, resource, propagated).await,
        Kind::NetworkAclEntry => create_network_acl_entry(ctx, region, resource).await,
        Kind::SubnetNetworkAclAssociation => {
            replace_network_acl_association(ctx, region, resource).await
        }
        Kind::CustomerGateway => {
            create_customer_gateway(ctx, region, resource, propagated).await
        }
        Kind::PrefixList => create_prefix_list(ctx, region, resource, propagated).await,
    }
}

/// Create the DHCP options set an `AWS::EC2::DHCPOptions` declares, in Amazon EC2.
///
/// Each declared property is ONE entry of `CreateDhcpOptions`'s `DhcpConfigurations` list,
/// under the option name that configuration carries ([`DHCP_CONFIGURATION_KEYS`]): the list is
/// what the set IS, so a declaration that states no option at all is created as the empty set
/// that service makes of it. "Ref returns the DHCP options ID" — the `dopt-…` id EC2 assigns,
/// which is also the type's one published attribute.
async fn create_dhcp_options(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, DHCP_OPTIONS_PROPERTIES)?;
    let mut parameters = Vec::new();
    let mut entry = 0;
    for (property, option) in DHCP_CONFIGURATION_KEYS {
        let values = super::ec2_vpc_network::list(resource, property);
        if values.is_empty() {
            continue;
        }
        entry += 1;
        parameters.push((
            format!("DhcpConfiguration.{entry}.Key"),
            (*option).to_string(),
        ));
        for (index, value) in values.into_iter().enumerate() {
            parameters.push((
                format!("DhcpConfiguration.{entry}.Value.{}", index + 1),
                value,
            ));
        }
    }
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateDhcpOptions",
        &parameters,
    )
    .await?;
    let dhcp_options_id = reported(&answered, DHCP_OPTIONS_ELEMENT, DHCP_OPTIONS_ID_MEMBER)?;
    tag_resource(
        ctx,
        region,
        &dhcp_options_id,
        &tags_of(&resource.properties, propagated),
    )
    .await?;
    // The one attribute the type publishes beside its `Ref`: "DhcpOptionsId — the ID of the
    // DHCP options set", which IS the id EC2 assigned.
    let mut attributes = BTreeMap::new();
    attributes.insert("DhcpOptionsId".to_string(), dhcp_options_id.clone());
    Ok(Created {
        physical_resource_id: Some(dhcp_options_id),
        attributes,
    })
}

/// Put the DHCP options set an `AWS::EC2::VPCDHCPOptionsAssociation` declares on the VPC it
/// declares, in Amazon EC2 — so the instances of that VPC really take the options the template
/// asked for.
///
/// The type publishes no `Fn::GetAtt` attribute and the association is addressed by the pair it
/// binds rather than by an id of its own, so the resource keeps the identifier CloudFormation
/// computed for it.
async fn associate_dhcp_options(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, DHCP_OPTIONS_ASSOCIATION_PROPERTIES)?;
    let parameters = vec![
        (
            "DhcpOptionsId".to_string(),
            required(resource, "DhcpOptionsId")?,
        ),
        ("VpcId".to_string(), required(resource, "VpcId")?),
    ];
    call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "AssociateDhcpOptions",
        &parameters,
    )
    .await?;
    Ok(Created::attributes(BTreeMap::new()))
}

/// Create the network ACL an `AWS::EC2::NetworkAcl` declares, in Amazon EC2.
///
/// "Ref returns the ID of the network ACL" — the `acl-…` id EC2 assigns, which is also the
/// type's one published attribute (`Id`). The ACL comes up with the deny-everything entries
/// that service gives a new one; what opens it is the entry resources a template declares
/// beside it ([`create_network_acl_entry`]).
async fn create_network_acl(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, NETWORK_ACL_PROPERTIES)?;
    let parameters = vec![("VpcId".to_string(), required(resource, "VpcId")?)];
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateNetworkAcl",
        &parameters,
    )
    .await?;
    let network_acl_id = reported(&answered, NETWORK_ACL_ELEMENT, NETWORK_ACL_ID_MEMBER)?;
    tag_resource(
        ctx,
        region,
        &network_acl_id,
        &tags_of(&resource.properties, propagated),
    )
    .await?;
    let mut attributes = BTreeMap::new();
    attributes.insert("Id".to_string(), network_acl_id.clone());
    Ok(Created {
        physical_resource_id: Some(network_acl_id),
        attributes,
    })
}

/// Add the ONE entry an `AWS::EC2::NetworkAclEntry` declares to the ACL it names, in Amazon
/// EC2 — so the subnets that ACL governs really allow and deny what the template declared.
///
/// Every property of the type is `CreateNetworkAclEntry`'s own member under the same name,
/// with the ICMP type and code and the port range written as that protocol spells a structure.
/// `Egress` decides which of the ACL's two rule lists the entry goes in and the call requires
/// it, so a declaration that leaves it out is sent as the INBOUND entry that type's own default
/// documents ("if `Egress` is `false`, this is an ingress rule").
///
/// The entry is addressed by the ACL, the rule number and the direction rather than by an
/// identifier of its own, so the resource keeps the identifier CloudFormation computed for it.
async fn create_network_acl_entry(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, NETWORK_ACL_ENTRY_PROPERTIES)?;
    let mut parameters = vec![
        (
            "NetworkAclId".to_string(),
            required(resource, "NetworkAclId")?,
        ),
        ("Egress".to_string(), declared_egress(resource)),
    ];
    for member in NETWORK_ACL_ENTRY_SCALAR_MEMBERS {
        if let Some(value) = scalar(resource, member) {
            parameters.push(((*member).to_string(), value));
        }
    }
    push_declared_members(&mut parameters, resource, "Icmp", "Icmp", &["Code", "Type"]);
    push_declared_members(
        &mut parameters,
        resource,
        "PortRange",
        "PortRange",
        &["From", "To"],
    );
    call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateNetworkAclEntry",
        &parameters,
    )
    .await?;
    Ok(Created::attributes(BTreeMap::new()))
}

/// Put the network ACL an `AWS::EC2::SubnetNetworkAclAssociation` declares on the subnet it
/// declares, in Amazon EC2.
///
/// A subnet is associated with exactly one ACL at a time, so this is a REPLACEMENT of the
/// association that subnet already has rather than a new binding:
/// `ReplaceNetworkAclAssociation` "changes which network ACL a subnet is associated with" and
/// answers the id of the association it made. "Ref returns the ID of the association" — that
/// new id — which is also the type's one published attribute (`AssociationId`).
async fn replace_network_acl_association(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, SUBNET_NETWORK_ACL_ASSOCIATION_PROPERTIES)?;
    let subnet_id = required(resource, "SubnetId")?;
    let network_acl_id = required(resource, "NetworkAclId")?;
    let Some(held) = subnet_association(ctx, region, &subnet_id).await? else {
        return Err(Refusal {
            code: SUBNET_NOT_FOUND.to_string(),
            message: format!("The subnet ID '{subnet_id}' does not exist"),
        });
    };
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "ReplaceNetworkAclAssociation",
        &[
            ("AssociationId".to_string(), held.association_id),
            ("NetworkAclId".to_string(), network_acl_id),
        ],
    )
    .await?;
    let association_id = answered_element(&answered, "newAssociationId")?;
    let mut attributes = BTreeMap::new();
    attributes.insert("AssociationId".to_string(), association_id.clone());
    Ok(Created {
        physical_resource_id: Some(association_id),
        attributes,
    })
}

/// Create the customer gateway an `AWS::EC2::CustomerGateway` declares, in Amazon EC2.
///
/// Every property but the tag set is `CreateCustomerGateway`'s own member under the same name,
/// so the BGP ASN, the device's address and the connection type the declaration states are
/// resolved by that service exactly as they are for a client's own call — an ASN outside the
/// published range is its refusal, which fails the resource rather than publishing a gateway
/// nothing holds. "Ref returns the customer gateway ID", which is also the type's one published
/// attribute (`CustomerGatewayId`).
async fn create_customer_gateway(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, CUSTOMER_GATEWAY_PROPERTIES)?;
    let mut parameters = vec![("Type".to_string(), required(resource, "Type")?)];
    for member in CUSTOMER_GATEWAY_SCALAR_MEMBERS {
        if *member == "Type" {
            continue;
        }
        if let Some(value) = scalar(resource, member) {
            parameters.push(((*member).to_string(), value));
        }
    }
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateCustomerGateway",
        &parameters,
    )
    .await?;
    let customer_gateway_id = reported(
        &answered,
        CUSTOMER_GATEWAY_ELEMENT,
        CUSTOMER_GATEWAY_ID_MEMBER,
    )?;
    tag_resource(
        ctx,
        region,
        &customer_gateway_id,
        &tags_of(&resource.properties, propagated),
    )
    .await?;
    let mut attributes = BTreeMap::new();
    attributes.insert(
        "CustomerGatewayId".to_string(),
        customer_gateway_id.clone(),
    );
    Ok(Created {
        physical_resource_id: Some(customer_gateway_id),
        attributes,
    })
}

/// Create the customer-managed prefix list an `AWS::EC2::PrefixList` declares, in Amazon EC2.
///
/// The declaration's entries travel as `CreateManagedPrefixList`'s own `Entries` list, which
/// `ec2Query` flattens under that member's `xmlName` (`Entry.1.Cidr`). "Ref returns the prefix
/// list ID", and the type's published attributes are the ARN, the owner and the version that
/// service keeps for the list beside that id. A new list comes up in a non-terminal state, so
/// the stack holds its creation open until that service reports it complete ([`readiness`]).
async fn create_prefix_list(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, PREFIX_LIST_PROPERTIES)?;
    let mut parameters = Vec::new();
    for member in PREFIX_LIST_SCALAR_MEMBERS {
        parameters.push(((*member).to_string(), required(resource, member)?));
    }
    for (index, declared) in structures(&resource.properties, "Entries")
        .iter()
        .enumerate()
    {
        let position = index + 1;
        let Some(cidr) = declared_member(declared, "Cidr") else {
            return Err(Refusal {
                code: "InvalidRequest".to_string(),
                message: format!(
                    "{} requires the Cidr of each Entries entry",
                    resource.resource_type
                ),
            });
        };
        parameters.push((format!("Entry.{position}.Cidr"), cidr));
        if let Some(description) = declared_member(declared, "Description") {
            parameters.push((format!("Entry.{position}.Description"), description));
        }
    }
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateManagedPrefixList",
        &parameters,
    )
    .await?;
    let reported_list = super::xml_scalar_children(&answered, PREFIX_LIST_ELEMENT);
    let prefix_list_id = answered_member(&reported_list, "prefixListId")?;
    tag_resource(
        ctx,
        region,
        &prefix_list_id,
        &tags_of(&resource.properties, propagated),
    )
    .await?;
    // The attributes the type publishes beside its `Ref`: "Arn — the ARN of the prefix list",
    // "OwnerId — the ID of the owner of the prefix list", "PrefixListId — the ID of the prefix
    // list" and "Version — the version of the prefix list" — every one of them a value that
    // service keeps, read off the record its create answered.
    let mut attributes = BTreeMap::new();
    attributes.insert("PrefixListId".to_string(), prefix_list_id.clone());
    for (attribute, member) in [
        ("Arn", "prefixListArn"),
        ("OwnerId", "ownerId"),
        ("Version", "version"),
    ] {
        if let Some(value) = reported_member(&reported_list, member) {
            attributes.insert(attribute.to_string(), value);
        }
    }
    Ok(Created {
        physical_resource_id: Some(prefix_list_id),
        attributes,
    })
}

/// Whether Amazon EC2 reports the created resource ready.
///
/// A DHCP options set, an association, a network ACL, one of its entries and a customer gateway
/// all EXIST from the moment their own call answers: that service reports no state a new one is
/// still coming out of. A PREFIX LIST is the one that does — `CreateManagedPrefixList` answers
/// it `create-in-progress`, in which the list holds none of its entries yet — so this asks that
/// service about one rather than assuming ([`prefix_list_state`]).
pub(super) async fn readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
) -> Result<Readiness, Refusal> {
    if kind != Kind::PrefixList {
        return Ok(Readiness::Ready);
    }
    let Some(state) = prefix_list_state(ctx, region, physical_resource_id).await? else {
        return Ok(Readiness::Failed(format!(
            "Amazon EC2 holds no prefix list for {physical_resource_id}"
        )));
    };
    if state.ends_with(PREFIX_LIST_COMPLETE_SUFFIX) && state != PREFIX_LIST_DELETE_COMPLETE {
        return Ok(Readiness::Ready);
    }
    if state.ends_with(PREFIX_LIST_IN_PROGRESS_SUFFIX) {
        return Ok(Readiness::Pending(state));
    }
    Ok(Readiness::Failed(format!(
        "Amazon EC2 reports prefix list {physical_resource_id} in state {state}"
    )))
}

/// Whether the service that owns a deleted resource has finished removing it.
///
/// Each of these deletes takes the resource away as it answers — and the two ASSOCIATIONS are
/// removed by putting the VPC or the subnet back on the default the removal owes it — except
/// the PREFIX LIST, which `DeleteManagedPrefixList` moves into `delete-in-progress` and that
/// service reports `delete-complete` when it has finished with. So the stack holds that
/// resource's deletion open until it is gone there.
pub(super) async fn removal(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
) -> Result<Removal, Refusal> {
    if kind != Kind::PrefixList {
        return Ok(Removal::Gone);
    }
    match prefix_list_state(ctx, region, physical_resource_id).await? {
        None => Ok(Removal::Gone),
        Some(state) if state == PREFIX_LIST_DELETE_COMPLETE => Ok(Removal::Gone),
        Some(state) => Ok(Removal::Pending(state)),
    }
}

/// The `PrefixListState` Amazon EC2 reports the list `prefix_list_id` in, or `None` for one it
/// does not hold.
///
/// The one read behind [`readiness`] and [`removal`], so the two ask that service the same
/// question and read its answer the same way: the describe is given the ONE id, so its result
/// set holds one entry.
async fn prefix_list_state(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    prefix_list_id: &str,
) -> Result<Option<String>, Refusal> {
    let answered = match call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "DescribeManagedPrefixLists",
        &[("PrefixListId.1".to_string(), prefix_list_id.to_string())],
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code.ends_with(NOT_FOUND_SUFFIX) => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    Ok(set_entry(&answered, PREFIX_LIST_SET, STATE_MEMBER))
}

/// The properties of each of these types a resource that already exists can take a NEW VALUE
/// for, read against the call Amazon EC2 publishes for changing one on the resource that
/// exists.
///
/// * a DHCP OPTIONS SET, a NETWORK ACL and a CUSTOMER GATEWAY take only their TAG SET: every
///   other property of each is a member of its create that no call of that service changes
///   afterwards.
/// * an ASSOCIATION of either kind takes NONE: both of its properties are the binding it IS, so
///   restating either asks for a different association.
/// * a NETWORK ACL ENTRY takes none either: `ReplaceNetworkAclEntry` restates one, which this
///   emulator does not apply, so a changed declaration replaces the entry instead.
/// * a PREFIX LIST takes its tag set; its entries, name and maximum are changed by
///   `ModifyManagedPrefixList`, which this emulator does not apply here.
fn updatable_properties(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::DhcpOptions | Kind::NetworkAcl | Kind::CustomerGateway | Kind::PrefixList => {
            &["Tags"]
        }
        Kind::DhcpOptionsAssociation
        | Kind::NetworkAclEntry
        | Kind::SubnetNetworkAclAssociation => &[],
    }
}

/// Apply a CHANGED declaration to the resource of one of these types the stack created.
///
/// Which properties can be applied is the type's own ([`updatable_properties`]), and a change
/// to one OUTSIDE that set is reported as not applied — `Ok(None)`, which
/// [`super::reconcile`] turns into the resource's failure rather than a success that dropped
/// the caller's change. The TAG SET travels on its own ([`retag`]), so a declaration whose only
/// change is its tags reaches this with nothing left to ask of that service.
pub(super) fn update(
    kind: Kind,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let updatable = updatable_properties(kind);
    let changed_elsewhere = declared_properties(declared)
        .into_iter()
        .chain(declared_properties(&resource.properties))
        .any(|property| {
            !updatable.contains(&property.as_str())
                && declared.get(&property) != resource.properties.get(&property)
        });
    if changed_elsewhere {
        return Ok(None);
    }
    Ok(Some(Created {
        physical_resource_id: Some(resource.physical_resource_id.clone()),
        attributes: resource.attributes.clone(),
    }))
}

/// The names one property document declares, so a change is judged over the union of what the
/// record carries and what this deployment states — a property the new declaration DROPS is a
/// change as much as one it restates.
fn declared_properties(properties: &Value) -> Vec<String> {
    match properties {
        Value::Object(members) => members.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

/// Bring the tags of the resource a record names to the ones this deployment gives it, through
/// Amazon EC2's own `CreateTags` and `DeleteTags` ([`retag_ec2_resource`]).
///
/// Only the four types that publish a `Tags` property and whose resource that service tags are
/// asked about: neither association nor a network ACL ENTRY is a resource `CreateTags`
/// addresses, and neither type publishes tags at all.
pub(super) async fn retag(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    if !updatable_properties(kind).contains(&"Tags") {
        return Ok(());
    }
    retag_ec2_resource(
        ctx,
        region,
        &resource.physical_resource_id,
        &tags_of(declared, propagated),
    )
    .await
}

/// Delete the resource a stack created, addressed the way Amazon EC2 addresses one.
///
/// A resource that service no longer holds is already in the state the delete asks for, judged
/// on the CODE its delete answers for one it does not hold ([`NOT_FOUND_SUFFIX`]) and never on
/// a message. The two ASSOCIATIONS are not deleted but put BACK: a VPC always has a DHCP
/// options set and a subnet always has a network ACL, so removing the resource is restoring the
/// default each carries when no declaration of its own is in force.
pub(super) async fn delete(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let id = resource.physical_resource_id.clone();
    match kind {
        Kind::DhcpOptions => forgiving(
            call_query(
                ctx,
                EC2_SIGNING_NAME,
                region,
                EC2_API_VERSION,
                "DeleteDhcpOptions",
                &[("DhcpOptionsId".to_string(), id)],
            )
            .await,
        )
        .map(|_| ()),
        // "Specify `default` … to have the VPC use the default DHCP options", which is the set
        // the VPC carries when this stack's declaration is no longer in force.
        Kind::DhcpOptionsAssociation => forgiving(
            call_query(
                ctx,
                EC2_SIGNING_NAME,
                region,
                EC2_API_VERSION,
                "AssociateDhcpOptions",
                &[
                    (
                        "DhcpOptionsId".to_string(),
                        DEFAULT_DHCP_OPTIONS.to_string(),
                    ),
                    ("VpcId".to_string(), required(resource, "VpcId")?),
                ],
            )
            .await,
        )
        .map(|_| ()),
        Kind::NetworkAcl => forgiving(
            call_query(
                ctx,
                EC2_SIGNING_NAME,
                region,
                EC2_API_VERSION,
                "DeleteNetworkAcl",
                &[("NetworkAclId".to_string(), id)],
            )
            .await,
        )
        .map(|_| ()),
        // The entry is addressed by the ACL it is in, its rule number and its direction — the
        // three members `DeleteNetworkAclEntry` takes — which the declaration this resource was
        // created from carries.
        Kind::NetworkAclEntry => forgiving(
            call_query(
                ctx,
                EC2_SIGNING_NAME,
                region,
                EC2_API_VERSION,
                "DeleteNetworkAclEntry",
                &[
                    (
                        "NetworkAclId".to_string(),
                        required(resource, "NetworkAclId")?,
                    ),
                    (
                        "RuleNumber".to_string(),
                        required(resource, "RuleNumber")?,
                    ),
                    ("Egress".to_string(), declared_egress(resource)),
                ],
            )
            .await,
        )
        .map(|_| ()),
        Kind::SubnetNetworkAclAssociation => {
            restore_default_network_acl(ctx, region, resource).await
        }
        Kind::CustomerGateway => forgiving(
            call_query(
                ctx,
                EC2_SIGNING_NAME,
                region,
                EC2_API_VERSION,
                "DeleteCustomerGateway",
                &[("CustomerGatewayId".to_string(), id)],
            )
            .await,
        )
        .map(|_| ()),
        Kind::PrefixList => forgiving(
            call_query(
                ctx,
                EC2_SIGNING_NAME,
                region,
                EC2_API_VERSION,
                "DeleteManagedPrefixList",
                &[("PrefixListId".to_string(), id)],
            )
            .await,
        )
        .map(|_| ()),
    }
}

/// Put the subnet an `AWS::EC2::SubnetNetworkAclAssociation` governed back on its VPC's DEFAULT
/// network ACL — "if you don't explicitly associate a subnet with a network ACL, the subnet is
/// automatically associated with the default network ACL", which is the state removing this
/// resource owes the subnet.
///
/// A subnet Amazon EC2 no longer associates with anything, and a VPC it reports no default ACL
/// for, are both already in the state this asks for: there is nothing left to put back.
async fn restore_default_network_acl(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let subnet_id = required(resource, "SubnetId")?;
    let Some(held) = subnet_association(ctx, region, &subnet_id).await? else {
        return Ok(());
    };
    let Some(default_network_acl_id) =
        default_network_acl(ctx, region, &held.vpc_id).await?
    else {
        return Ok(());
    };
    forgiving(
        call_query(
            ctx,
            EC2_SIGNING_NAME,
            region,
            EC2_API_VERSION,
            "ReplaceNetworkAclAssociation",
            &[
                ("AssociationId".to_string(), held.association_id),
                ("NetworkAclId".to_string(), default_network_acl_id),
            ],
        )
        .await,
    )
    .map(|_| ())
}

/// The network ACL association one subnet has right now: its own id, and the VPC the ACL
/// holding it is in.
struct SubnetAssociation {
    association_id: String,
    vpc_id: String,
}

/// The association the subnet `subnet_id` has right now, or `None` for a subnet Amazon EC2
/// reports no association for.
///
/// Read through the `association.subnet-id` filter `DescribeNetworkAcls` documents, which
/// answers the ACL that subnet is associated with; the ACL's own association set lists EVERY
/// subnet on it, so the entry for this one is picked out by its `subnetId` rather than by
/// position.
async fn subnet_association(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    subnet_id: &str,
) -> Result<Option<SubnetAssociation>, Refusal> {
    let answered = match call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "DescribeNetworkAcls",
        &[
            (
                "Filter.1.Name".to_string(),
                "association.subnet-id".to_string(),
            ),
            ("Filter.1.Value.1".to_string(), subnet_id.to_string()),
        ],
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code.ends_with(NOT_FOUND_SUFFIX) => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let Some(vpc_id) = set_entry(&answered, NETWORK_ACL_SET, VPC_ID_MEMBER) else {
        return Ok(None);
    };
    let Some(associations) = result_set(&answered, NETWORK_ACL_ASSOCIATION_SET) else {
        return Ok(None);
    };
    Ok(
        xml_scalar_children_of_each(associations, SET_ENTRY_ELEMENT)
            .into_iter()
            .find(|entry| {
                entry.get(SUBNET_ID_MEMBER).and_then(Value::as_str) == Some(subnet_id)
            })
            .and_then(|entry| {
                reported_member(&entry, NETWORK_ACL_ASSOCIATION_ID_MEMBER).map(
                    |association_id| SubnetAssociation {
                        association_id,
                        vpc_id,
                    },
                )
            }),
    )
}

/// The id of the DEFAULT network ACL of the VPC `vpc_id`, or `None` for a VPC Amazon EC2
/// reports none for.
///
/// Read through the `vpc-id` and `default` filters `DescribeNetworkAcls` documents: "Indicates
/// whether the ACL is the default network ACL for the VPC" is the one that names it, so the
/// answer carries the one ACL every VPC comes with.
async fn default_network_acl(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    vpc_id: &str,
) -> Result<Option<String>, Refusal> {
    let answered = match call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "DescribeNetworkAcls",
        &[
            ("Filter.1.Name".to_string(), "vpc-id".to_string()),
            ("Filter.1.Value.1".to_string(), vpc_id.to_string()),
            ("Filter.2.Name".to_string(), "default".to_string()),
            ("Filter.2.Value.1".to_string(), "true".to_string()),
        ],
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code.ends_with(NOT_FOUND_SUFFIX) => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    Ok(set_entry(&answered, NETWORK_ACL_SET, NETWORK_ACL_ID_MEMBER))
}

/// Whether the entry a declaration states is an EGRESS one, as the `ec2Query` parameter
/// `CreateNetworkAclEntry` requires: the declared value, or the INBOUND default that type
/// documents for a declaration that states none.
fn declared_egress(resource: &StoredResource) -> String {
    scalar(resource, "Egress").unwrap_or_else(|| "false".to_string())
}

/// The members of a declared STRUCTURE property as the `ec2Query` parameters beneath the
/// member's own name (`PortRange.From`), for a structure a declaration may leave out
/// altogether.
fn push_declared_members(
    parameters: &mut Vec<(String, String)>,
    resource: &StoredResource,
    property: &str,
    member: &str,
    members: &[&str],
) {
    let Some(declared) = resource.properties.get(property) else {
        return;
    };
    for name in members {
        if let Some(value) = declared_member(declared, name) {
            parameters.push((format!("{member}.{name}"), value));
        }
    }
}
