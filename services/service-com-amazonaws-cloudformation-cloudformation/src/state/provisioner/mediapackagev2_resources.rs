// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of the AWS Elemental MediaPackage v2 live-video control
//! plane: the five `AWS::MediaPackageV2::*` resources a template declares. One file of
//! [`super`]'s per-type arms and of its catalogue, dispatched to by its
//! `Provisioner::MediaPackageV2Resource` variant, which carries which of the five the
//! declaration is ([`Resource`]).
//!
//! Each of them is created by that service's own call — `CreateChannelGroup`,
//! `CreateChannel`, `PutChannelPolicy`, `CreateOriginEndpoint`, `PutOriginEndpointPolicy` —
//! read back by its own `Get…`, changed by its own `Update…` (or re-put, for a policy) and
//! removed by its own `Delete…`, over the in-process transport a `restJson1` service is
//! reached on ([`call_rest_json_named`] on the URI each operation's own `@http` binding
//! declares). So a resource a stack creates is the same resource a client's own call would
//! have created, and that service's own read reports it.
//!
//! ## What addresses one resource
//!
//! That service's API is a HIERARCHY of names rather than a set of minted ids: every call
//! about a channel takes the channel group beside the channel's own name, and every call
//! about an origin endpoint takes both beside the endpoint's name
//! (`/channelGroup/{ChannelGroupName}/channel/{ChannelName}/originEndpoint/\
//! {OriginEndpointName}`). Those names are what a declaration states, so the address of every
//! call here is read off the resource's own declaration ([`resource_address`]) — the way the
//! Lake Formation data cells filter's is ([`super::lake_formation_data_cells_filters`]) —
//! rather than parsed back out of an identifier.
//!
//! The three NAMED types are identified by the ARN that path makes
//! (`arn:<partition>:mediapackagev2:<region>:<account>:channelGroup/<group>…`), which is what
//! each type's `Ref` returns and what the naming rules already computed from the declaration:
//! nothing about it is that service's to mint. The two POLICY types name no resource of their
//! own — a policy IS the document on a channel or on an endpoint — so what identifies one is
//! the names its call addresses it by, joined
//! ([`super::super::template::composite_identity_properties`]), and neither publishes an
//! attribute.
//!
//! ## What travels onto the call
//!
//! A declared property IS the member of the same name: that model spells every member of
//! these requests exactly as the resource type spells the property, so the declaration's own
//! document is the request body with the parent path lifted into the URI. A declared property
//! no arm maps onto the request is REFUSED rather than dropped
//! ([`refuse_unmapped_properties`]), so a stack never reports a resource configured with less
//! than its declaration asked for.
//!
//! The tags CloudFormation gives a resource travel beside the declaration's own on the create
//! itself, as the tag MAP each of those calls takes — under that member's own wire name,
//! which is `tags` on `CreateChannelGroup` and `CreateChannel` (both carry
//! `@jsonName("tags")`) and `Tags` on `CreateOriginEndpoint`. A POLICY takes none: it is not a
//! taggable resource and neither put models a tag member.
//!
//! ## What the stack publishes
//!
//! The ARN, plus the read-only values the OWNING service decides: the two instants it keeps
//! for the resource and, for a channel group, the `EgressDomain` it announces the group's
//! egress under. None is composed here — each is read off that service's own answer for the
//! resource — and an instant is published as the ISO-8601 text a template value spells one
//! with ([`instant_text`]), since a `restJson1` answer carries a timestamp as a number.

use super::*;

/// Which of the five MediaPackage v2 resources a declaration is, carried by the one
/// `Provisioner` variant these arms are reached through so the five share one set of arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resource {
    /// `AWS::MediaPackageV2::ChannelGroup`.
    ChannelGroup,
    /// `AWS::MediaPackageV2::Channel`.
    Channel,
    /// `AWS::MediaPackageV2::ChannelPolicy`.
    ChannelPolicy,
    /// `AWS::MediaPackageV2::OriginEndpoint`.
    OriginEndpoint,
    /// `AWS::MediaPackageV2::OriginEndpointPolicy`.
    OriginEndpointPolicy,
}

/// The resource-type names of the five, which the registry of recognised types, the
/// return-value catalogue and the primary-identifier table each key an entry by
/// ([`super::super::template`] re-exports them), re-exported here so an arm names the type it
/// serves by the same const.
pub(in crate::state) use super::super::template::{
    MEDIAPACKAGEV2_CHANNEL, MEDIAPACKAGEV2_CHANNEL_GROUP, MEDIAPACKAGEV2_CHANNEL_POLICY,
    MEDIAPACKAGEV2_ORIGIN_ENDPOINT, MEDIAPACKAGEV2_ORIGIN_ENDPOINT_POLICY,
};

/// That service's signing name, from its model (`sigv4Name: mediapackagev2`), which is also
/// its `awsService.arnNamespace` — the vendor field of every ARN it mints, and so the
/// namespace the return-value catalogue builds one of these resources' ARNs under.
pub(in crate::state) const MEDIAPACKAGEV2_SIGNING_NAME: &str = "mediapackagev2";

/// The resource-path segments every call and every ARN of that service nests one resource
/// under: a channel group at the top, a channel inside one group, an origin endpoint inside
/// one channel.
///
/// Source: that model's own `@http` bindings
/// (`/channelGroup/{ChannelGroupName}/channel/{ChannelName}/originEndpoint/\
/// {OriginEndpointName}`), which are also the resource path of the ARNs its creates answer —
/// so the return-value catalogue composes an ARN from these same segments.
pub(in crate::state) const CHANNEL_GROUP_SEGMENT: &str = "channelGroup";
pub(in crate::state) const CHANNEL_SEGMENT: &str = "channel";
pub(in crate::state) const ORIGIN_ENDPOINT_SEGMENT: &str = "originEndpoint";

/// The error code that service answers for a resource it does not hold
/// (`ResourceNotFoundException`, the modelled 404 of every read, update and policy call it
/// publishes).
const MEDIAPACKAGEV2_RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The three properties that ADDRESS one resource of this family, each an `@httpLabel` of the
/// calls that reach it: the channel group at the top, the channel inside one group, the origin
/// endpoint inside one channel.
pub(in crate::state) const CHANNEL_GROUP_NAME_PROPERTY: &str = "ChannelGroupName";
pub(in crate::state) const CHANNEL_NAME_PROPERTY: &str = "ChannelName";
pub(in crate::state) const ORIGIN_ENDPOINT_NAME_PROPERTY: &str = "OriginEndpointName";

/// The pair an `AWS::MediaPackageV2::ChannelPolicy` is identified by and the triple an
/// `AWS::MediaPackageV2::OriginEndpointPolicy` is: the names each put, read and delete of the
/// policy addresses it by, in the order that type's own schema states its primary identifier
/// in. They are also the address of the CHANNEL and of the ORIGIN ENDPOINT the policy is on.
pub(in crate::state) const CHANNEL_ADDRESS: &[&str] =
    &[CHANNEL_GROUP_NAME_PROPERTY, CHANNEL_NAME_PROPERTY];
pub(in crate::state) const ORIGIN_ENDPOINT_ADDRESS: &[&str] = &[
    CHANNEL_GROUP_NAME_PROPERTY,
    CHANNEL_NAME_PROPERTY,
    ORIGIN_ENDPOINT_NAME_PROPERTY,
];

/// The `Policy` property both policy types carry the document in, which is the required
/// `Policy` member of either put.
const POLICY_PROPERTY: &str = "Policy";

/// The `Fn::GetAtt` attribute each of the three named types publishes its ARN as.
const ARN_ATTRIBUTE: &str = "Arn";

/// The read-only values the OWNING service decides, as the attributes the types publish them
/// under — identical to the members that service's own answer carries them in, since that
/// model spells each member exactly as the type spells the attribute.
const CREATED_AT_ATTRIBUTE: &str = "CreatedAt";
const MODIFIED_AT_ATTRIBUTE: &str = "ModifiedAt";
const EGRESS_DOMAIN_ATTRIBUTE: &str = "EgressDomain";

/// The `Tags` property the three named types publish, carried onto the create as the tag MAP
/// that call takes rather than as a body property of its own.
const TAGS_PROPERTY: &str = "Tags";

/// The wire name of that tag member where the model puts `@jsonName("tags")` on it
/// (`CreateChannelGroup`, `CreateChannel`); `CreateOriginEndpoint` carries no such trait and
/// takes it as [`TAGS_PROPERTY`].
const LOWER_CASED_TAGS_MEMBER: &str = "tags";

/// The URI segment the policy OF a channel or of an origin endpoint is bound under.
const POLICY_SEGMENT: &str = "policy";

/// Every property of each type these arms carry onto the owning API, so a declaration stating
/// one outside the set is REFUSED rather than reported as created without it
/// ([`refuse_unmapped_properties`]).
///
/// Source: each create's own input shape (`smithy_query(query="operation",
/// operation="CreateChannelGroup,CreateChannel,PutChannelPolicy,CreateOriginEndpoint,\
/// PutOriginEndpointPolicy")`), whose members a resource type spells identically — minus the
/// `ClientToken` and `ETag` members the model marks `cfnExcludeProperty`, which no resource
/// type publishes.
fn mapped_properties(resource_kind: Resource) -> &'static [&'static str] {
    match resource_kind {
        Resource::ChannelGroup => &[CHANNEL_GROUP_NAME_PROPERTY, "Description", TAGS_PROPERTY],
        Resource::Channel => &[
            CHANNEL_GROUP_NAME_PROPERTY,
            CHANNEL_NAME_PROPERTY,
            "Description",
            "InputType",
            "InputSwitchConfiguration",
            "OutputHeaderConfiguration",
            "MultiviewConfiguration",
            "OutputLockingMode",
            TAGS_PROPERTY,
        ],
        Resource::ChannelPolicy => &[
            CHANNEL_GROUP_NAME_PROPERTY,
            CHANNEL_NAME_PROPERTY,
            POLICY_PROPERTY,
        ],
        Resource::OriginEndpoint => &[
            CHANNEL_GROUP_NAME_PROPERTY,
            CHANNEL_NAME_PROPERTY,
            ORIGIN_ENDPOINT_NAME_PROPERTY,
            "ContainerType",
            "Segment",
            "Description",
            "StartoverWindowSeconds",
            "HlsManifests",
            "LowLatencyHlsManifests",
            "DashManifests",
            "MssManifests",
            "ForceEndpointErrorConfiguration",
            "UriSeparator",
            "StreamNameOutputMode",
            TAGS_PROPERTY,
        ],
        Resource::OriginEndpointPolicy => &[
            CHANNEL_GROUP_NAME_PROPERTY,
            CHANNEL_NAME_PROPERTY,
            ORIGIN_ENDPOINT_NAME_PROPERTY,
            POLICY_PROPERTY,
            "CdnAuthConfiguration",
        ],
    }
}

/// The properties that address one resource of this kind, in the order the URI nests them:
/// what every READ, UPDATE and DELETE of the resource takes.
fn address_properties(resource_kind: Resource) -> &'static [&'static str] {
    match resource_kind {
        Resource::ChannelGroup => &[CHANNEL_GROUP_NAME_PROPERTY],
        Resource::Channel | Resource::ChannelPolicy => CHANNEL_ADDRESS,
        Resource::OriginEndpoint | Resource::OriginEndpointPolicy => ORIGIN_ENDPOINT_ADDRESS,
    }
}

/// The properties the CREATE's URI is built from: the PARENT path the new resource joins,
/// because a create is bound to the collection rather than to the resource (`POST
/// /channelGroup`, `POST /channelGroup/{ChannelGroupName}/channel`, `POST
/// /channelGroup/{ChannelGroupName}/channel/{ChannelName}/originEndpoint`) and the resource's
/// own name travels in the body.
///
/// A POLICY is not in that position: either put is bound to the resource whose policy it is,
/// so its whole address is in the URI.
fn creation_uri_properties(resource_kind: Resource) -> &'static [&'static str] {
    match resource_kind {
        Resource::ChannelGroup => &[],
        Resource::Channel => &[CHANNEL_GROUP_NAME_PROPERTY],
        Resource::OriginEndpoint => CHANNEL_ADDRESS,
        Resource::ChannelPolicy => CHANNEL_ADDRESS,
        Resource::OriginEndpointPolicy => ORIGIN_ENDPOINT_ADDRESS,
    }
}

/// The properties one create carries in its BODY: every mapped property that is neither part
/// of the parent path the create's URI names, nor the tag set (which travels as the map that
/// call takes), nor the policy document (which is rendered as text).
fn body_properties(resource_kind: Resource) -> Vec<&'static str> {
    let in_uri = creation_uri_properties(resource_kind);
    mapped_properties(resource_kind)
        .iter()
        .copied()
        .filter(|property| {
            !in_uri.contains(property)
                && *property != TAGS_PROPERTY
                && *property != POLICY_PROPERTY
        })
        .collect()
}

/// The members one read reports under the names the type declares them as, which is what a
/// drift read compares the declaration against: the properties a declaration can state and
/// that service reports back for the resource, each the member of the same name.
///
/// The manifest LISTS an origin endpoint declares are not among them: that service reports
/// each manifest with the `Url` it composed for it, which no declaration states, so comparing
/// a reported manifest against a declared one would read as drifted on an endpoint nobody
/// touched.
fn drift_properties(resource_kind: Resource) -> &'static [&'static str] {
    match resource_kind {
        Resource::ChannelGroup => &[CHANNEL_GROUP_NAME_PROPERTY, "Description"],
        Resource::Channel => &[
            CHANNEL_GROUP_NAME_PROPERTY,
            CHANNEL_NAME_PROPERTY,
            "Description",
            "InputType",
            "InputSwitchConfiguration",
            "OutputHeaderConfiguration",
            "MultiviewConfiguration",
            "OutputLockingMode",
        ],
        Resource::ChannelPolicy => CHANNEL_ADDRESS,
        Resource::OriginEndpoint => &[
            CHANNEL_GROUP_NAME_PROPERTY,
            CHANNEL_NAME_PROPERTY,
            ORIGIN_ENDPOINT_NAME_PROPERTY,
            "ContainerType",
            "Segment",
            "Description",
            "StartoverWindowSeconds",
            "ForceEndpointErrorConfiguration",
            "UriSeparator",
            "StreamNameOutputMode",
        ],
        Resource::OriginEndpointPolicy => ORIGIN_ENDPOINT_ADDRESS,
    }
}

/// The read-only values the OWNING service decides for a resource of one kind, as the
/// attribute each is published under and whether that value is an INSTANT — which a
/// `restJson1` answer carries as a number and a template value spells as ISO-8601 text.
///
/// The empty list for a POLICY: it is the document on another resource, so there is nothing to
/// report beside the names it is addressed by.
fn reported_attributes(resource_kind: Resource) -> &'static [(&'static str, bool)] {
    match resource_kind {
        Resource::ChannelGroup => &[
            (CREATED_AT_ATTRIBUTE, true),
            (EGRESS_DOMAIN_ATTRIBUTE, false),
            (MODIFIED_AT_ATTRIBUTE, true),
        ],
        Resource::Channel | Resource::OriginEndpoint => {
            &[(CREATED_AT_ATTRIBUTE, true), (MODIFIED_AT_ATTRIBUTE, true)]
        }
        Resource::ChannelPolicy | Resource::OriginEndpointPolicy => &[],
    }
}

/// Whether a resource of this kind IS a resource of that service's own, with an ARN of its
/// own: the three named types are, and a policy is the document on one of them.
fn publishes_an_arn(resource_kind: Resource) -> bool {
    !matches!(
        resource_kind,
        Resource::ChannelPolicy | Resource::OriginEndpointPolicy
    )
}

/// Which of the five a resource type is, or `None` for a type that is none of them — which is
/// what leaves every other type to the answer [`super::provisioner_for`] already gave it.
pub(super) fn mediapackagev2_provisioner_for(resource_type: &str) -> Option<Resource> {
    match resource_type {
        MEDIAPACKAGEV2_CHANNEL_GROUP => Some(Resource::ChannelGroup),
        MEDIAPACKAGEV2_CHANNEL => Some(Resource::Channel),
        MEDIAPACKAGEV2_CHANNEL_POLICY => Some(Resource::ChannelPolicy),
        MEDIAPACKAGEV2_ORIGIN_ENDPOINT => Some(Resource::OriginEndpoint),
        MEDIAPACKAGEV2_ORIGIN_ENDPOINT_POLICY => Some(Resource::OriginEndpointPolicy),
        _ => None,
    }
}

/// Create the MediaPackage v2 resource a declaration of one of the five types asks for, so a
/// client that read the stack's outputs finds it in that service's own `Get…` and
/// `ListTagsForResource`.
///
/// Everything the declaration states is resolved by that service exactly as it is for a
/// client's own call: an `InputType` outside the set its model admits, a channel whose group
/// no channel group of the account resolves, an endpoint whose manifests repeat a name, a
/// policy on a channel that is not there — each is that service's refusal, which fails the
/// resource and rolls the stack back rather than publishing an ARN for a resource nothing
/// holds.
///
/// The identity is the ARN that service answered, which is the one the naming rules already
/// computed from the declaration — that service's ARNs being a function of the names alone.
pub(super) async fn create_mediapackagev2_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, mapped_properties(resource_kind))?;
    let parent = named_address(creation_uri_properties(resource_kind), resource)?;
    let mut request = Map::new();
    for property in body_properties(resource_kind) {
        if let Some(value) = resource.properties.get(property) {
            request.insert(property.to_string(), value.clone());
        }
    }
    // A policy document may be spelled as the JSON text or as the document itself in a YAML
    // template, and the member either put takes is text either way.
    if !publishes_an_arn(resource_kind) {
        request.insert(
            POLICY_PROPERTY.to_string(),
            Value::String(policy_document(resource)?),
        );
    }
    // Each create of a NAMED resource takes a tag MAP of its own, so a resource a stack
    // creates carries the tags CloudFormation gives it beside the ones its declaration asks
    // for — the set a client then reads back with `ListTagsForResource`.
    if let Some(member) = tags_member(resource_kind) {
        let tags = tags_as_map(&tags_of(&resource.properties, propagated));
        if !tags.is_empty() {
            request.insert(member.to_string(), Value::Object(tags));
        }
    }

    let (operation, method, uri) = creation_call(resource_kind, &parent);
    let answered = call_mediapackagev2(
        ctx,
        region,
        operation,
        method,
        &uri,
        Some(&Value::Object(request)),
    )
    .await?;
    if !publishes_an_arn(resource_kind) {
        // A policy's identity is the names it is addressed by, which the naming rules already
        // computed, and it publishes nothing beside them.
        return Ok(Created::default());
    }
    let arn = reported_text(&answered, ARN_ATTRIBUTE)
        .filter(|arn| !arn.is_empty())
        .ok_or_else(|| Refusal {
            // There would be no handle a client could call that service with, so this is a
            // failed create rather than a created resource.
            code: "InternalFailure".to_string(),
            message: format!(
                "the AWS Elemental MediaPackage v2 control plane answered {operation} without \
                 an {ARN_ATTRIBUTE}"
            ),
        })?;
    Ok(Created {
        physical_resource_id: Some(arn.clone()),
        attributes: attributes_of(resource_kind, &answered, &arn),
    })
}

/// Apply a changed declaration to the MediaPackage v2 resource the stack created, through the
/// one call of that service that changes a resource of that kind.
///
/// `UpdateChannelGroup` takes a group's new `Description`; `UpdateChannel` takes a channel's
/// description, its input-switch and output-header configurations and its multiview
/// configuration; `UpdateOriginEndpoint` takes the whole packaging configuration of an
/// endpoint; and a POLICY is re-put by the same call that created it, which "attaches an IAM
/// policy to the specified channel". Every other property of each type is fixed when the
/// resource is made ([`super::super::template::replacement_properties`]).
pub(super) async fn update_mediapackagev2_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let address = resource_address(resource_kind, resource)?;
    let mut request = Map::new();
    for property in update_properties(resource_kind) {
        if let Some(value) = declared.get(*property) {
            request.insert((*property).to_string(), value.clone());
        }
    }
    if !publishes_an_arn(resource_kind) {
        let document = declared
            .get(POLICY_PROPERTY)
            .and_then(document_text)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| Refusal {
                code: MISSING_PROPERTY_CODE.to_string(),
                message: format!("{} declares no {POLICY_PROPERTY}", resource.resource_type),
            })?;
        request.insert(POLICY_PROPERTY.to_string(), Value::String(document));
    }
    let (operation, method, uri) = update_call(resource_kind, &address);
    let answered = call_mediapackagev2(
        ctx,
        region,
        operation,
        method,
        &uri,
        Some(&Value::Object(request)),
    )
    .await?;
    if !publishes_an_arn(resource_kind) {
        return Ok(Some(Created::default()));
    }
    // What the resource now reports is read off that service's own answer, so the attributes
    // the stack publishes after a change are the ones a client's own read answers.
    let arn = reported_text(&answered, ARN_ATTRIBUTE)
        .filter(|arn| !arn.is_empty())
        .unwrap_or_else(|| resource.physical_resource_id.clone());
    Ok(Some(Created::attributes(attributes_of(
        resource_kind,
        &answered,
        &arn,
    ))))
}

/// Delete the MediaPackage v2 resource a stack created, addressed by the names its
/// declaration carries — which are what every call of that service on the resource takes.
///
/// One that service no longer holds (`ResourceNotFoundException`, judged on the CODE and never
/// on a message that carries the request's own names) is already in the state the delete asks
/// for.
pub(super) async fn delete_mediapackagev2_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let address = resource_address(resource_kind, resource)?;
    let (operation, uri) = delete_call(resource_kind, &address);
    match call_mediapackagev2(ctx, region, operation, "DELETE", &uri, None).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == MEDIAPACKAGEV2_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The resource's configuration as that service reports it, for drift detection: its own read
/// of the resource the declaration addresses, under the properties the type declares those
/// members as. One that service no longer holds was deleted, which is what `None` reports.
///
/// A property the read does not report is not evidence of anything ([`super::drift`]), which
/// is why only the members each read really answers are mapped.
pub(super) async fn describe_mediapackagev2_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let Some(reported) = reported_resource(ctx, region, resource_kind, resource).await? else {
        return Ok(None);
    };
    let mut actual = Map::new();
    for property in drift_properties(resource_kind) {
        if let Some(value) = reported.get(*property) {
            actual.insert((*property).to_string(), value.clone());
        }
    }
    // A policy's one property is the document, which that read answers as TEXT while the
    // declaration may spell it as the document itself — so it is reported as the text both
    // sides render to.
    if !publishes_an_arn(resource_kind) {
        if let Some(document) = reported.get(POLICY_PROPERTY).and_then(document_text) {
            actual.insert(POLICY_PROPERTY.to_string(), Value::String(document));
        }
    }
    Ok(Some(Value::Object(actual)))
}

/// That service's own report of ONE resource, by the names the declaration addresses it by, or
/// `None` where it no longer holds one under them — judged on its own not-found CODE.
async fn reported_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let address = resource_address(resource_kind, resource)?;
    let (operation, uri) = read_call(resource_kind, &address);
    match call_mediapackagev2(ctx, region, operation, "GET", &uri, None).await {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if refusal.code == MEDIAPACKAGEV2_RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The attributes one answered resource gives the stack: the ARN that service reported, plus
/// the read-only values it decided for the resource ([`reported_attributes`]).
///
/// A read-only value that service does not report is published EMPTY rather than invented:
/// what the type publishes is what that service answers for the resource.
fn attributes_of(resource_kind: Resource, reported: &Value, arn: &str) -> BTreeMap<String, String> {
    let mut attributes = BTreeMap::new();
    attributes.insert(ARN_ATTRIBUTE.to_string(), arn.to_string());
    for (attribute, is_instant) in reported_attributes(resource_kind) {
        let value = reported
            .get(*attribute)
            .and_then(|value| {
                if *is_instant {
                    instant_text(value)
                } else {
                    scalar_text(value)
                }
            })
            .unwrap_or_default();
        attributes.insert((*attribute).to_string(), value);
    }
    attributes
}

/// The values of `properties`, in order, read off a declaration: the names that address one
/// resource of that hierarchy.
///
/// A declaration that states none of them addresses no resource at all, which is a declaration
/// that could not be created: the refusal names the property it is missing, as
/// [`required_property`] words it.
fn named_address(
    properties: &[&str],
    resource: &StoredResource,
) -> Result<Vec<String>, Refusal> {
    properties
        .iter()
        .map(|property| required_property(resource, property))
        .collect()
}

/// The names that address the resource a declaration describes, in the order the URI nests
/// them — the whole address of the resource, which every read, update and delete of it takes.
fn resource_address(
    resource_kind: Resource,
    resource: &StoredResource,
) -> Result<Vec<String>, Refusal> {
    named_address(address_properties(resource_kind), resource)
}

/// The call that creates a resource of one kind, as that service's own model names and binds
/// it: the operation, the HTTP method, and the URI the PARENT path makes.
fn creation_call(
    resource_kind: Resource,
    parent: &[String],
) -> (&'static str, &'static str, String) {
    let parent = resource_path(parent);
    match resource_kind {
        Resource::ChannelGroup => (
            "CreateChannelGroup",
            "POST",
            format!("{parent}/{CHANNEL_GROUP_SEGMENT}"),
        ),
        Resource::Channel => (
            "CreateChannel",
            "POST",
            format!("{parent}/{CHANNEL_SEGMENT}"),
        ),
        Resource::ChannelPolicy => (
            "PutChannelPolicy",
            "PUT",
            format!("{parent}/{POLICY_SEGMENT}"),
        ),
        Resource::OriginEndpoint => (
            "CreateOriginEndpoint",
            "POST",
            format!("{parent}/{ORIGIN_ENDPOINT_SEGMENT}"),
        ),
        Resource::OriginEndpointPolicy => (
            "PutOriginEndpointPolicy",
            "POST",
            format!("{parent}/{POLICY_SEGMENT}"),
        ),
    }
}

/// The call that reads ONE resource of one kind, which is where the values a drift read
/// compares the declaration against are read from.
///
/// The CHANNEL reads and the channel's own delete and update are bound to a path with a
/// TRAILING slash in that model, which is the URI a client's own SDK sends.
fn read_call(resource_kind: Resource, address: &[String]) -> (&'static str, String) {
    let path = resource_path(address);
    match resource_kind {
        Resource::ChannelGroup => ("GetChannelGroup", path),
        Resource::Channel => ("GetChannel", format!("{path}/")),
        Resource::ChannelPolicy => ("GetChannelPolicy", format!("{path}/{POLICY_SEGMENT}")),
        Resource::OriginEndpoint => ("GetOriginEndpoint", path),
        Resource::OriginEndpointPolicy => {
            ("GetOriginEndpointPolicy", format!("{path}/{POLICY_SEGMENT}"))
        }
    }
}

/// The call that removes a resource of one kind.
fn delete_call(resource_kind: Resource, address: &[String]) -> (&'static str, String) {
    let path = resource_path(address);
    match resource_kind {
        Resource::ChannelGroup => ("DeleteChannelGroup", path),
        Resource::Channel => ("DeleteChannel", format!("{path}/")),
        Resource::ChannelPolicy => ("DeleteChannelPolicy", format!("{path}/{POLICY_SEGMENT}")),
        Resource::OriginEndpoint => ("DeleteOriginEndpoint", path),
        Resource::OriginEndpointPolicy => (
            "DeleteOriginEndpointPolicy",
            format!("{path}/{POLICY_SEGMENT}"),
        ),
    }
}

/// The call that changes a resource of one kind in place, and the method it is bound to.
fn update_call(
    resource_kind: Resource,
    address: &[String],
) -> (&'static str, &'static str, String) {
    let path = resource_path(address);
    match resource_kind {
        Resource::ChannelGroup => ("UpdateChannelGroup", "PUT", path),
        Resource::Channel => ("UpdateChannel", "PUT", format!("{path}/")),
        Resource::ChannelPolicy => {
            ("PutChannelPolicy", "PUT", format!("{path}/{POLICY_SEGMENT}"))
        }
        Resource::OriginEndpoint => ("UpdateOriginEndpoint", "PUT", path),
        Resource::OriginEndpointPolicy => (
            "PutOriginEndpointPolicy",
            "POST",
            format!("{path}/{POLICY_SEGMENT}"),
        ),
    }
}

/// The properties one UPDATE of each kind takes, as that call's own input shape names them.
///
/// `UpdateOriginEndpoint` takes the whole packaging configuration — its `ContainerType` is a
/// REQUIRED member of that call — so a declaration restating any of it is applied to the
/// endpoint. A POLICY's own document is handled beside the rest, as text, so it is not here;
/// an ORIGIN ENDPOINT POLICY's `CdnAuthConfiguration` IS, because the re-put takes the whole
/// policy and leaving it out of one would take the CDN authorization away from the endpoint
/// ([`update_mediapackagev2_resource`]).
fn update_properties(resource_kind: Resource) -> &'static [&'static str] {
    match resource_kind {
        Resource::ChannelGroup => &["Description"],
        Resource::Channel => &[
            "Description",
            "InputSwitchConfiguration",
            "OutputHeaderConfiguration",
            "MultiviewConfiguration",
        ],
        Resource::OriginEndpoint => &[
            "ContainerType",
            "Segment",
            "Description",
            "StartoverWindowSeconds",
            "HlsManifests",
            "LowLatencyHlsManifests",
            "DashManifests",
            "MssManifests",
            "ForceEndpointErrorConfiguration",
            "UriSeparator",
            "StreamNameOutputMode",
        ],
        Resource::ChannelPolicy => &[],
        Resource::OriginEndpointPolicy => &["CdnAuthConfiguration"],
    }
}

/// The wire name of the tag MAP one create takes, or `None` for a kind that takes no tags at
/// all.
fn tags_member(resource_kind: Resource) -> Option<&'static str> {
    match resource_kind {
        Resource::ChannelGroup | Resource::Channel => Some(LOWER_CASED_TAGS_MEMBER),
        Resource::OriginEndpoint => Some(TAGS_PROPERTY),
        Resource::ChannelPolicy | Resource::OriginEndpointPolicy => None,
    }
}

/// The URI path an address names: the hierarchy's own segments with each name written as ONE
/// path segment ([`percent_encoded`]), so a name outside that model's own pattern is refused
/// by the called operation's validation rather than addressing a different path.
///
/// The EMPTY address is the root collection, whose path is empty — which is what makes a
/// channel group's create `POST /channelGroup`.
pub(in crate::state) fn resource_path(address: &[String]) -> String {
    let segments = [
        CHANNEL_GROUP_SEGMENT,
        CHANNEL_SEGMENT,
        ORIGIN_ENDPOINT_SEGMENT,
    ];
    address
        .iter()
        .zip(segments)
        .map(|(name, segment)| format!("/{segment}/{}", percent_encoded(name)))
        .collect()
}

/// Call one operation of that service on the `restJson1` wire its model declares, on the URI
/// that operation's own `@http` binding states and naming the operation so a refusal is
/// reported the way that service's own SDK raises it.
async fn call_mediapackagev2(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    method: &'static str,
    uri: &str,
    request: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json_named(
        ctx,
        MEDIAPACKAGEV2_SIGNING_NAME,
        region,
        operation,
        method,
        uri,
        request,
    )
    .await
}
