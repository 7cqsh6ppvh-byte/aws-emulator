// SPDX-License-Identifier: CC0-1.0

//! The Amazon VPC IPAM a stack declares — the IPAM itself, a scope of one, and a pool in a
//! scope — each created in Amazon EC2 itself.
//!
//! ## The rule this module carries
//!
//! A declared resource of a type whose owning service this emulator serves is CREATED in that
//! service, so the physical id the stack publishes for it — the value a `Ref`, an
//! `Fn::GetAtt` and an `Outputs` entry resolve to — is the identifier that service minted, and
//! the resource is readable through that service's own API. The same rule
//! [`super::ec2_vpc_network`] records for the rest of the VPC network: an IPAM the stack only
//! RECORDED would publish an `ipam-…` id `DescribeIpams` reports nothing for, its scope would
//! hold no pool, and a VPC declared with `Ipv4IpamPoolId` pointing at the stack's own pool
//! could take no CIDR out of it — the deployed network would report success and manage no
//! address space at all.
//!
//! These three types live in their own module beside the VPC-network ones for the reason that
//! module records: the file that drives the algorithm is far past the length a change to this
//! repository may touch, so a type added now brings its own module. The seam that reaches
//! them is [`super::Owner`].
//!
//! ## What each type's properties are
//!
//! * `AWS::EC2::IPAM`'s are `CreateIpam`'s own members under the same names
//!   (`smithy_query(query="operation",operation="CreateIpam")`): the description, the tier,
//!   the private-GUA flag, the metered account and the operating Regions, which travel as the
//!   flattened `ec2Query` list of that member's structure (`OperatingRegion.1.RegionName`).
//!   "Ref returns the IPAM ID", which EC2 assigns, and the IPAM comes up in a non-terminal
//!   state, so the stack holds its creation open until `DescribeIpams` reports it
//!   `create-complete` ([`readiness`]).
//! * `AWS::EC2::IPAMScope`'s are `CreateIpamScope`'s own `IpamId` and `Description` beside the
//!   tag set. "Ref returns the IPAM scope ID", and a created scope comes up transient in the
//!   same way.
//! * `AWS::EC2::IPAMPool`'s are `CreateIpamPool`'s own members under the same names, with the
//!   allocation resource tags and the source resource written as that protocol spells a list
//!   of structures and a structure. `ProvisionedCidrs` is NOT a member of that create — "the
//!   CIDRs provisioned to the IPAM pool" are provisioned by `ProvisionIpamPoolCidr`, which
//!   that service takes only for a pool that EXISTS — so they are provisioned once the pool is
//!   `create-complete` ([`readiness`]), which is also why a pool's own delete takes them with
//!   it ([`delete`]).
//!
//! Each create carries only members of the call it is made with: a declared property this
//! module does not apply is REFUSED
//! ([`super::ec2_vpc_network::refuse_unmapped_properties`]), so a resource is never reported
//! created with less than its declaration asked for. The ec2Query declaration readers and the
//! one call that tags a resource that exists are [`super::ec2_vpc_network`]'s, shared rather
//! than copied.

use std::collections::BTreeMap;

use serde_json::Value;

use super::ec2_vpc_network::{
    refuse_unmapped_properties, required, scalar, set_entry, tag_resource, EC2_API_VERSION,
    EC2_SIGNING_NAME, NOT_FOUND_SUFFIX,
};
use super::{
    call_query, xml_scalar_children, xml_scalar_children_of_each, Created, Readiness, Refusal,
    Removal,
};
use crate::state::provisioner::{ec2_in_place::retag_ec2_resource, tags_of};
use crate::state::StoredResource;

/// The resource types this module provisions.
pub(in crate::state) const EC2_IPAM: &str = "AWS::EC2::IPAM";
pub(in crate::state) const EC2_IPAM_SCOPE: &str = "AWS::EC2::IPAMScope";
pub(in crate::state) const EC2_IPAM_POOL: &str = "AWS::EC2::IPAMPool";

/// The `IpamState` / `IpamScopeState` / `IpamPoolState` member each of these resources is
/// ready in, and the two prefixes of a state a NEW one is still coming out of.
///
/// All three catalogs are spelled the same way
/// (`smithy_query(query="shape",shape="IpamState")` -> `create-in-progress`,
/// `create-complete`, `create-failed`, `modify-…`, `delete-…`), so one reading serves the
/// three: a resource is ready in `create-complete` or `modify-complete`, still coming up
/// while its state ends in `-in-progress`, and in any other state is one no wait brings it
/// out of.
const STATE_CREATE_COMPLETE: &str = "create-complete";
const STATE_MODIFY_COMPLETE: &str = "modify-complete";
const STATE_IN_PROGRESS_SUFFIX: &str = "-in-progress";

/// The `IpamPoolCidrState` members a provisioned CIDR is in once it is the pool's: the state
/// the provision answers in and the one the clock owes it
/// (`smithy_query(query="shape",shape="IpamPoolCidrState")`). A CIDR in either is one the
/// pool holds, so neither is provisioned a second time.
const CIDR_PENDING_PROVISION: &str = "pending-provision";
const CIDR_PROVISIONED: &str = "provisioned";

/// The result set a `GetIpamPoolCidrs` answer carries its CIDRs in, and the element one entry
/// of ANY `ec2Query` result set is written as — the two names [`provisioned_cidrs`] scopes and
/// reads by.
const CIDR_SET_ELEMENT: &str = "ipamPoolCidrSet";
const SET_ENTRY_ELEMENT: &str = "item";

/// Which of this module's types one resource is.
///
/// Visible to the whole of this service's state module, because it travels with
/// [`super::Owner`], as the VPC-network kinds do: the algorithm resolves a type's owner once
/// and passes it back to the arms here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::state) enum Kind {
    /// `AWS::EC2::IPAM`.
    Ipam,
    /// `AWS::EC2::IPAMScope`.
    IpamScope,
    /// `AWS::EC2::IPAMPool`.
    IpamPool,
}

/// The kind `resource_type` names, or `None` for a type this module does not own.
pub(super) fn kind_of(resource_type: &str) -> Option<Kind> {
    match resource_type {
        EC2_IPAM => Some(Kind::Ipam),
        EC2_IPAM_SCOPE => Some(Kind::IpamScope),
        EC2_IPAM_POOL => Some(Kind::IpamPool),
        _ => None,
    }
}

/// Every property `AWS::EC2::IPAM` publishes that `CreateIpam` takes, from AWS's
/// CloudFormation resource reference for the type read against that call's member list.
///
/// The type's `DefaultResourceDiscoveryOrganizationalUnitExclusions` is not among them:
/// `CreateIpam` takes no member for it in this model, so a declaration carrying it is refused
/// rather than created without it.
const IPAM_PROPERTIES: &[&str] = &[
    "Description",
    "EnablePrivateGua",
    "MeteredAccount",
    "OperatingRegions",
    "Tags",
    "Tier",
];

/// The `AWS::EC2::IPAM` properties that are `CreateIpam`'s own SCALAR members under the same
/// name, each travelling as that member's own `ec2Query` parameter.
const IPAM_SCALAR_MEMBERS: &[&str] = &[
    "Description",
    "EnablePrivateGua",
    "MeteredAccount",
    "Tier",
];

/// Every property `AWS::EC2::IPAMScope` publishes, from the same reference read against
/// `CreateIpamScope`'s member list.
const IPAM_SCOPE_PROPERTIES: &[&str] = &["Description", "IpamId", "Tags"];

/// Every property `AWS::EC2::IPAMPool` publishes that `CreateIpamPool` takes or this module
/// applies, from the same reference read against that call's member list.
const IPAM_POOL_PROPERTIES: &[&str] = &[
    "AddressFamily",
    "AllocationDefaultNetmaskLength",
    "AllocationMaxNetmaskLength",
    "AllocationMinNetmaskLength",
    "AllocationResourceTags",
    "AutoImport",
    "AwsService",
    "Description",
    "IpamScopeId",
    "Locale",
    "ProvisionedCidrs",
    "PublicIpSource",
    "PubliclyAdvertisable",
    "SourceIpamPoolId",
    "SourceResource",
    "Tags",
];

/// The `AWS::EC2::IPAMPool` properties that are `CreateIpamPool`'s own SCALAR members under
/// the same name.
const IPAM_POOL_SCALAR_MEMBERS: &[&str] = &[
    "AddressFamily",
    "AllocationDefaultNetmaskLength",
    "AllocationMaxNetmaskLength",
    "AllocationMinNetmaskLength",
    "AutoImport",
    "AwsService",
    "Description",
    "IpamScopeId",
    "Locale",
    "PublicIpSource",
    "PubliclyAdvertisable",
    "SourceIpamPoolId",
];

/// The members of `IpamPoolSourceResourceRequest`, which the pool's `SourceResource` property
/// is one of (`smithy_query(query="shape",shape="IpamPoolSourceResourceRequest")`): each
/// travels under the member's own name beneath the structure's
/// (`SourceResource.ResourceId`).
const SOURCE_RESOURCE_MEMBERS: &[&str] = &[
    "ResourceId",
    "ResourceOwner",
    "ResourceRegion",
    "ResourceType",
];

/// Create the resource one of these types declares, in Amazon EC2 itself — so a client that
/// deployed the stack and then calls `ec2 describe-ipams` (or `describe-ipam-pools`) with the
/// id the stack published reads it back, and a VPC the stack deployed really takes its CIDR
/// out of the pool the template declared.
///
/// `Err` is EC2's own refusal of the create — an IPAM it does not hold, a scope of another
/// IPAM, a locale outside the IPAM's operating Regions — which is what the resource fails
/// with. The resource is never passed off as created on a call that did not answer 2xx.
pub(super) async fn create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    match kind {
        Kind::Ipam => create_ipam(ctx, region, resource, propagated).await,
        Kind::IpamScope => create_ipam_scope(ctx, region, resource, propagated).await,
        Kind::IpamPool => create_ipam_pool(ctx, region, resource, propagated).await,
    }
}

/// Create the IPAM an `AWS::EC2::IPAM` declares, in Amazon EC2.
///
/// "Ref returns the IPAM ID" — the `ipam-…` id EC2 assigns — and the two default scopes the
/// IPAM comes up with are published as its `PrivateDefaultScopeId` and `PublicDefaultScopeId`
/// attributes, which is what a pool declared straight in a default scope resolves.
async fn create_ipam(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, IPAM_PROPERTIES)?;
    let mut parameters = scalar_parameters(resource, IPAM_SCALAR_MEMBERS);
    // "Operating Regions are Amazon Web Services Regions where the IPAM is allowed to manage
    // IP address CIDRs" (`CreateIpamRequest$OperatingRegions`): a list of structures, which
    // `ec2Query` flattens under the member's own `xmlName` with each entry's members beneath
    // its index.
    for (index, declared) in structures(&resource.properties, "OperatingRegions")
        .iter()
        .enumerate()
    {
        let Some(region_name) = declared_member(declared, "RegionName") else {
            return Err(Refusal {
                code: "InvalidRequest".to_string(),
                message: format!(
                    "{} requires the RegionName of each OperatingRegions entry",
                    resource.resource_type
                ),
            });
        };
        parameters.push((
            format!("OperatingRegion.{}.RegionName", index + 1),
            region_name,
        ));
    }
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateIpam",
        &parameters,
    )
    .await?;
    let reported = xml_scalar_children(&answered, "ipam");
    let ipam_id = answered_member(&reported, "ipamId")?;
    tag_resource(
        ctx,
        region,
        &ipam_id,
        &tags_of(&resource.properties, propagated),
    )
    .await?;
    // The attributes the type publishes beside its `Ref`, each read off the create's own
    // answer: the IPAM's ARN, its two default scopes, its default resource discovery and the
    // two counts.
    let mut attributes = BTreeMap::new();
    attributes.insert("IpamId".to_string(), ipam_id.clone());
    for (attribute, member) in [
        ("Arn", "ipamArn"),
        ("PublicDefaultScopeId", "publicDefaultScopeId"),
        ("PrivateDefaultScopeId", "privateDefaultScopeId"),
        ("ScopeCount", "scopeCount"),
        ("DefaultResourceDiscoveryId", "defaultResourceDiscoveryId"),
        (
            "DefaultResourceDiscoveryAssociationId",
            "defaultResourceDiscoveryAssociationId",
        ),
        (
            "ResourceDiscoveryAssociationCount",
            "resourceDiscoveryAssociationCount",
        ),
    ] {
        if let Some(value) = reported_member(&reported, member) {
            attributes.insert(attribute.to_string(), value);
        }
    }
    Ok(Created {
        physical_resource_id: Some(ipam_id),
        attributes,
    })
}

/// Create the scope an `AWS::EC2::IPAMScope` declares, in Amazon EC2.
///
/// "Ref returns the IPAM scope ID" — the `ipam-scope-…` id EC2 assigns. `IpamId` is required
/// by both sides (the type's own property and `CreateIpamScope$IpamId`), so a declaration
/// stating none is refused rather than sent without it.
async fn create_ipam_scope(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, IPAM_SCOPE_PROPERTIES)?;
    let mut parameters = vec![("IpamId".to_string(), required(resource, "IpamId")?)];
    if let Some(description) = scalar(resource, "Description") {
        parameters.push(("Description".to_string(), description));
    }
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateIpamScope",
        &parameters,
    )
    .await?;
    let reported = xml_scalar_children(&answered, "ipamScope");
    let scope_id = answered_member(&reported, "ipamScopeId")?;
    tag_resource(
        ctx,
        region,
        &scope_id,
        &tags_of(&resource.properties, propagated),
    )
    .await?;
    let mut attributes = BTreeMap::new();
    attributes.insert("IpamScopeId".to_string(), scope_id.clone());
    for (attribute, member) in [
        ("Arn", "ipamScopeArn"),
        ("IpamArn", "ipamArn"),
        ("IpamScopeType", "ipamScopeType"),
        ("IsDefault", "isDefault"),
        ("PoolCount", "poolCount"),
    ] {
        if let Some(value) = reported_member(&reported, member) {
            attributes.insert(attribute.to_string(), value);
        }
    }
    Ok(Created {
        physical_resource_id: Some(scope_id),
        attributes,
    })
}

/// Create the pool an `AWS::EC2::IPAMPool` declares, in Amazon EC2.
///
/// "Ref returns the IPAM pool ID" — the `ipam-pool-…` id EC2 assigns. The CIDRs the
/// declaration provisions to the pool are NOT part of this call: `ProvisionIpamPoolCidr` takes
/// a pool that exists, so they are provisioned once that service reports the pool
/// `create-complete` ([`readiness`]).
async fn create_ipam_pool(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, IPAM_POOL_PROPERTIES)?;
    // Both members the create cannot be made without, refused here rather than sent missing;
    // each then travels as its own parameter below.
    let _scope_id = required(resource, "IpamScopeId")?;
    let _address_family = required(resource, "AddressFamily")?;
    let mut parameters = scalar_parameters(resource, IPAM_POOL_SCALAR_MEMBERS);
    // "Tags that are required for resources that use CIDRs from this IPAM pool"
    // (`CreateIpamPoolRequest$AllocationResourceTags`): a list of key/value structures, each
    // entry's members beneath its index under the member's own `xmlName`.
    for (index, declared) in structures(&resource.properties, "AllocationResourceTags")
        .iter()
        .enumerate()
    {
        let position = index + 1;
        for member in ["Key", "Value"] {
            if let Some(value) = declared_member(declared, member) {
                parameters.push((
                    format!("AllocationResourceTag.{position}.{member}"),
                    value,
                ));
            }
        }
    }
    // "The resource used to provision CIDRs to a resource planning pool"
    // (`CreateIpamPoolRequest$SourceResource`): one structure, whose members travel beneath
    // its own name.
    if let Some(declared) = resource.properties.get("SourceResource") {
        for member in SOURCE_RESOURCE_MEMBERS {
            if let Some(value) = declared_member(declared, member) {
                parameters.push((format!("SourceResource.{member}"), value));
            }
        }
    }
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateIpamPool",
        &parameters,
    )
    .await?;
    let reported = xml_scalar_children(&answered, "ipamPool");
    let pool_id = answered_member(&reported, "ipamPoolId")?;
    tag_resource(
        ctx,
        region,
        &pool_id,
        &tags_of(&resource.properties, propagated),
    )
    .await?;
    let mut attributes = BTreeMap::new();
    attributes.insert("IpamPoolId".to_string(), pool_id.clone());
    for (attribute, member) in [
        ("Arn", "ipamPoolArn"),
        ("IpamArn", "ipamArn"),
        ("IpamScopeArn", "ipamScopeArn"),
        ("IpamScopeType", "ipamScopeType"),
        ("PoolDepth", "poolDepth"),
        ("State", "state"),
    ] {
        if let Some(value) = reported_member(&reported, member) {
            attributes.insert(attribute.to_string(), value);
        }
    }
    Ok(Created {
        physical_resource_id: Some(pool_id),
        attributes,
    })
}

/// Whether Amazon EC2 reports the created resource ready, and the CIDRs a POOL's declaration
/// provisions to it provisioned.
///
/// All three creates answer the resource in a `create-in-progress` state, in which that
/// service refuses a scope's pool and a pool's CIDR, so this asks rather than assumes: a state
/// that ends in `-in-progress` is one a new resource comes out of, `create-complete` (and
/// `modify-complete`, which a resource an update touched is in) is ready, and every other
/// state is one no wait brings it out of — a resource that failed, one being torn down out of
/// this stack's reach, one that service no longer holds at all.
///
/// A POOL that IS complete then takes the CIDRs its declaration asks for
/// ([`provision_declared_cidrs`]): `ProvisionIpamPoolCidr` is no member of the create and that
/// service takes it only for a pool that exists, so they are provisioned here rather than
/// dropped — and one it REFUSES is the resource's own failure in that service's words.
pub(super) async fn readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
    declared: Option<&Value>,
) -> Result<Readiness, Refusal> {
    let Some(state) = reported_state(ctx, region, kind, physical_resource_id).await? else {
        return Ok(Readiness::Failed(format!(
            "Amazon EC2 holds no {noun} for {physical_resource_id}",
            noun = resource_noun(kind),
        )));
    };
    if state == STATE_CREATE_COMPLETE || state == STATE_MODIFY_COMPLETE {
        if kind == Kind::IpamPool {
            if let Some(declared) = declared {
                if let Some(refusal) =
                    provision_declared_cidrs(ctx, region, physical_resource_id, declared).await?
                {
                    return Ok(Readiness::Refused(refusal));
                }
            }
        }
        return Ok(Readiness::Ready);
    }
    if state.ends_with(STATE_IN_PROGRESS_SUFFIX) {
        return Ok(Readiness::Pending(state));
    }
    Ok(Readiness::Failed(format!(
        "Amazon EC2 reports the {noun} {physical_resource_id} in state {state}",
        noun = resource_noun(kind),
    )))
}

/// Whether Amazon EC2 has finished removing a deleted resource.
///
/// Each of these deletes moves the resource into a `delete-in-progress` state rather than
/// taking it away as it answers, and that service reports when it has finished — so the stack
/// holds the deletion open until the resource is gone there or reports `delete-complete`, and
/// a client that reads the deletion as complete finds nothing still being torn down.
pub(super) async fn removal(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
) -> Result<Removal, Refusal> {
    match reported_state(ctx, region, kind, physical_resource_id).await? {
        None => Ok(Removal::Gone),
        Some(state) if state == DELETE_COMPLETE => Ok(Removal::Gone),
        Some(state) => Ok(Removal::Pending(state)),
    }
}

/// The `delete-complete` member of all three state catalogs: the state a resource whose
/// deletion that service has finished is reported in.
const DELETE_COMPLETE: &str = "delete-complete";

/// Apply a CHANGED declaration to the resource the stack already has, through the call Amazon
/// EC2 publishes for changing it.
///
/// `Ok(None)` is a change no call of that service can make, which is reported as not applied
/// rather than as a success that dropped the caller's change: every property of a SCOPE and of
/// a POOL this module sends is create-only beside the two each service's modify takes, which
/// this emulator does not apply here, and an IPAM's changed members are
/// `ModifyIpam`'s — asked for by an arm of its own only when a declaration changes them. The
/// tag set one is to end up carrying is reconciled by [`retag`] in every case.
pub(super) async fn update(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    if kind != Kind::Ipam {
        return Ok(None);
    }
    // "Modify the configurations of an IPAM" (`ModifyIpam`) takes the description, the tier,
    // the private-GUA flag and the metered account under the same names a create takes them
    // under; the operating Regions are added and removed rather than stated, which is a
    // change this module does not apply — so a declaration that changes them is reported as
    // not applied rather than as a success that dropped it.
    if declared_operating_regions(declared) != declared_operating_regions(&resource.properties) {
        return Ok(None);
    }
    let mut parameters = vec![(
        "IpamId".to_string(),
        resource.physical_resource_id.clone(),
    )];
    let mut changed = false;
    for member in IPAM_SCALAR_MEMBERS {
        let now = declared_scalar_of(declared, member);
        if now == declared_scalar_of(&resource.properties, member) {
            continue;
        }
        // A member the new declaration DROPS cannot be taken away: `ModifyIpam` states what a
        // member is to become, and there is no value that un-states one.
        let Some(value) = now else {
            return Ok(None);
        };
        parameters.push(((*member).to_string(), value));
        changed = true;
    }
    if !changed {
        return Ok(None);
    }
    call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "ModifyIpam",
        &parameters,
    )
    .await?;
    // The IPAM keeps the identity EC2 minted and every attribute its create published, so the
    // resource is answered unchanged.
    Ok(Some(Created {
        physical_resource_id: Some(resource.physical_resource_id.clone()),
        attributes: resource.attributes.clone(),
    }))
}

/// Bring the tags of the resource a record names to the ones this deployment gives it, through
/// Amazon EC2's own `CreateTags` and `DeleteTags` ([`retag_ec2_resource`]).
///
/// All three types publish a `Tags` property and all three resources are taggable in that
/// service, each under the id its create answered — which IS the resource's physical id.
pub(super) async fn retag(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    retag_ec2_resource(
        ctx,
        region,
        &resource.physical_resource_id,
        &tags_of(declared, propagated),
    )
    .await
}

/// Delete the resource a stack created, addressed by the identifier Amazon EC2 minted for it.
///
/// A resource that service no longer holds is already in the state the delete asks for, judged
/// on the CODE its delete answers for one it does not hold and never on a message.
///
/// A POOL is deleted with the option that takes its provisioned CIDRs with it: "enables you to
/// quickly delete an IPAM pool and all resources within that pool, including provisioned
/// CIDRs" (`DeleteIpamPoolRequest$Cascade`). Those CIDRs are the ones this stack's own
/// declaration provisioned ([`provision_declared_cidrs`]), so the resource CloudFormation
/// created is the resource this delete takes away — without the option, a pool the template
/// asked for CIDRs in could never be deleted by the stack that created it.
pub(super) async fn delete(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let id = resource.physical_resource_id.clone();
    let (action, member, parameters) = match kind {
        Kind::Ipam => ("DeleteIpam", "IpamId", Vec::new()),
        Kind::IpamScope => ("DeleteIpamScope", "IpamScopeId", Vec::new()),
        Kind::IpamPool => (
            "DeleteIpamPool",
            "IpamPoolId",
            vec![("Cascade".to_string(), "true".to_string())],
        ),
    };
    let mut request = vec![(member.to_string(), id)];
    request.extend(parameters);
    match call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        action,
        &request,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code.ends_with(NOT_FOUND_SUFFIX) => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// Provision the CIDRs an `AWS::EC2::IPAMPool` declares to the pool, and answer the refusal
/// that stopped one.
///
/// "The CIDRs provisioned to the IPAM pool" (`AWS::EC2::IPAMPool.ProvisionedCidrs`) are no
/// member of `CreateIpamPool`, so each is one `ProvisionIpamPoolCidr` call. What the pool
/// ALREADY holds is read first, so a readiness pass that runs again provisions nothing twice —
/// a CIDR in either state of a provision is one the pool holds.
async fn provision_declared_cidrs(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    pool_id: &str,
    declared: &Value,
) -> Result<Option<Refusal>, Refusal> {
    let wanted: Vec<String> = structures(declared, "ProvisionedCidrs")
        .iter()
        .filter_map(|entry| declared_member(entry, "Cidr"))
        .collect();
    if wanted.is_empty() {
        return Ok(None);
    }
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "GetIpamPoolCidrs",
        &[("IpamPoolId".to_string(), pool_id.to_string())],
    )
    .await?;
    let held = provisioned_cidrs(&answered);
    for cidr in wanted {
        if held.contains(&cidr) {
            continue;
        }
        if let Err(refusal) = call_query(
            ctx,
            EC2_SIGNING_NAME,
            region,
            EC2_API_VERSION,
            "ProvisionIpamPoolCidr",
            &[
                ("IpamPoolId".to_string(), pool_id.to_string()),
                ("Cidr".to_string(), cidr),
            ],
        )
        .await
        {
            return Ok(Some(refusal));
        }
    }
    Ok(None)
}

/// The CIDRs a `GetIpamPoolCidrs` answer reports the pool holding, in either state of a
/// provision.
///
/// Each entry of the answer's `<ipamPoolCidrSet>` carries its own `<cidr>` and `<state>`,
/// read by the one reader of a result set's entries this service keeps
/// ([`xml_scalar_children_of_each`], which parses the document with `quick_xml` rather than
/// scanning its text) — scoped to that set first, the way [`set_entry`] scopes a read of one
/// entry, so an entry of another set the same answer carries is not folded in. A CIDR in a
/// state of a DEPROVISION is one the pool is giving up, so it is not read as held.
fn provisioned_cidrs(document: &str) -> Vec<String> {
    let Some(set) = result_set(document, CIDR_SET_ELEMENT) else {
        return Vec::new();
    };
    xml_scalar_children_of_each(set, SET_ENTRY_ELEMENT)
        .into_iter()
        .filter_map(|entry| {
            let member = |name: &str| {
                entry
                    .get(name)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            let state = member("state");
            if state != CIDR_PROVISIONED && state != CIDR_PENDING_PROVISION {
                return None;
            }
            Some(member("cidr")).filter(|cidr| !cidr.is_empty())
        })
        .collect()
}

/// The `<…Set>` element `set` names, as the well-formed fragment it is — from its start tag to
/// its own end tag — or `None` for an answer that carries no such set.
///
/// The one place a read of this module scopes itself to a result set before handing the
/// fragment to a reader, which is what [`set_entry`] does for a read of ONE entry: the
/// fragment ENDS at the set's own end tag, so nothing after it is read as one of its entries.
pub(super) fn result_set<'answer>(document: &'answer str, set: &str) -> Option<&'answer str> {
    let opened = document.find(&format!("<{set}>"))?;
    let fragment = document.get(opened..)?;
    let close = format!("</{set}>");
    let end = fragment
        .find(&close)
        .map_or(fragment.len(), |closed| closed + close.len());
    fragment.get(..end)
}

/// The state Amazon EC2 reports one of these resources in, or `None` for one it does not hold.
///
/// The one read behind [`readiness`] and [`removal`], so the two ask that service the same
/// question and read its answer the same way: each describe is given the ONE id, so its result
/// set holds one entry.
async fn reported_state(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
) -> Result<Option<String>, Refusal> {
    let (action, parameter, set) = match kind {
        Kind::Ipam => ("DescribeIpams", "IpamId.1", "ipamSet"),
        Kind::IpamScope => ("DescribeIpamScopes", "IpamScopeId.1", "ipamScopeSet"),
        Kind::IpamPool => ("DescribeIpamPools", "IpamPoolId.1", "ipamPoolSet"),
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
    Ok(set_entry(&answered, set, "state"))
}

/// What one of these resources is called in a sentence about it.
fn resource_noun(kind: Kind) -> &'static str {
    match kind {
        Kind::Ipam => "IPAM",
        Kind::IpamScope => "IPAM scope",
        Kind::IpamPool => "IPAM pool",
    }
}

/// The declared SCALAR properties of `members` as the `ec2Query` parameters of the create,
/// each under its own member name.
fn scalar_parameters(resource: &StoredResource, members: &[&str]) -> Vec<(String, String)> {
    members
        .iter()
        .filter_map(|member| {
            scalar(resource, member).map(|value| ((*member).to_string(), value))
        })
        .collect()
}

/// The entries of the declared LIST-OF-STRUCTURES property `property`, each as the document it
/// is.
///
/// A property a template wrote as ONE structure rather than a list is the one-entry list of
/// itself, so a declaration spelled that way is not dropped — the reading
/// [`super::ec2_vpc_network::list`] makes for a list of scalars, over structures.
pub(super) fn structures(properties: &Value, property: &str) -> Vec<Value> {
    match properties.get(property) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(entries)) => entries
            .iter()
            .filter(|entry| !entry.is_null())
            .cloned()
            .collect(),
        Some(value) => vec![value.clone()],
    }
}

/// One member of a declared STRUCTURE, as the text an `ec2Query` parameter carries.
pub(super) fn declared_member(declared: &Value, member: &str) -> Option<String> {
    let value = declared.get(member)?;
    if value.is_null() {
        return None;
    }
    match value.as_str() {
        Some("") => None,
        Some(text) => Some(text.to_string()),
        None => Some(value.to_string()),
    }
}

/// One declared SCALAR property of a property document, for the comparison [`update`] makes
/// between the declaration in force and the one this deployment carries.
fn declared_scalar_of(properties: &Value, property: &str) -> Option<String> {
    declared_member(properties, property)
}

/// The operating Regions one declaration names, as the list of Region names it is: what
/// [`update`] compares to decide whether a changed declaration asks for a set this module does
/// not apply.
fn declared_operating_regions(properties: &Value) -> Vec<String> {
    structures(properties, "OperatingRegions")
        .iter()
        .filter_map(|entry| declared_member(entry, "RegionName"))
        .collect()
}

/// One member of the structure a create ANSWERED, as the non-empty text it holds — the id EC2
/// assigned.
pub(super) fn answered_member(
    reported: &::serde_json::Map<String, Value>,
    member: &str,
) -> Result<String, Refusal> {
    reported_member(reported, member).ok_or_else(|| Refusal {
        code: "InvalidRequest".to_string(),
        message: format!("Amazon EC2 answered no {member}"),
    })
}

/// One member of that structure as the text it holds, or `None` for one the answer does not
/// carry: a number and a boolean are read as the text the answer spells them with, which is
/// what an attribute is.
pub(super) fn reported_member(
    reported: &::serde_json::Map<String, Value>,
    member: &str,
) -> Option<String> {
    let value = reported.get(member)?;
    let text = match value.as_str() {
        Some(text) => text.to_string(),
        None => value.to_string(),
    };
    (!text.is_empty()).then_some(text)
}
