// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of the Amazon AppStream 2.0 estate: the four
//! `AWS::AppStream::*` types a template declares — the streaming FLEET, the STACK users
//! connect through, the ASSOCIATION that wires one to the other, and the IMAGE BUILDER an
//! image is produced on. One file of [`super`]'s per-type arms and of its catalogue,
//! dispatched to by its `Provisioner::AppStreamResource` variant, which carries which of the
//! four the declaration is ([`Resource`]).
//!
//! Each is created by that service's own call — `CreateFleet`, `CreateStack`,
//! `AssociateFleet`, `CreateImageBuilder` — read back by its own
//! `DescribeFleets`/`DescribeStacks`/`ListAssociatedFleets`/`DescribeImageBuilders`, and
//! removed by its own `DeleteFleet`/`DeleteStack`/`DisassociateFleet`/`DeleteImageBuilder`,
//! on the awsJson1_1 wire that service's model declares. So a resource a stack creates is the
//! same resource a client's own call would have created, and that service's own read reports
//! it.
//!
//! ## What addresses one resource
//!
//! A fleet, a stack and an image builder are each addressed by the NAME their declaration
//! states: that service mints no identifier for any of them, every call that names one takes
//! its `Name`, and so the resource's physical id is that name — the value the type's `Ref`
//! returns. A declaration that names the resource nowhere takes the generated
//! `<stack>-<logical id>-<unique id>`, fitted to that service's own name rules
//! ([`super::super::template::naming_rules`]).
//!
//! The ASSOCIATION is the one type with no resource of its own: it IS the pair of names
//! `AssociateFleet` records, so nothing about it is addressed by a physical id at all — the
//! two names travel from the declaration onto every call this file makes for it, which is why
//! those arms take the whole stored record rather than just its id.
//!
//! ## What travels onto the call
//!
//! A declared property IS the member of the same name: that model spells every member of
//! these creates exactly as the resource type spells the property, nested structures
//! included. A declared property no arm maps onto the request is REFUSED rather than dropped
//! ([`refuse_unmapped_properties`]), so a stack never reports a resource configured with less
//! than its declaration asked for.
//!
//! The tags CloudFormation gives a resource travel beside the declaration's own on the create
//! itself, as the `Tags` MAP of key to value each of those creates takes. The association
//! takes none: that type publishes no `Tags` property, so there is no tag set for
//! CloudFormation to carry onto it.

use super::*;

/// Which of the four Amazon AppStream 2.0 resources a declaration is, carried by the one
/// `Provisioner` variant these arms are reached through so the four share one set of arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resource {
    /// `AWS::AppStream::Fleet`.
    Fleet,
    /// `AWS::AppStream::Stack`.
    Stack,
    /// `AWS::AppStream::StackFleetAssociation`.
    StackFleetAssociation,
    /// `AWS::AppStream::ImageBuilder`.
    ImageBuilder,
}

/// The streaming FLEET: "a fleet consists of streaming instances that run a specified image
/// when using Always-On or On-Demand".
pub(in crate::state) const APPSTREAM_FLEET: &str = "AWS::AppStream::Fleet";

/// The STACK: the entitlement users connect through, which a fleet is associated with.
pub(in crate::state) const APPSTREAM_STACK: &str = "AWS::AppStream::Stack";

/// The ASSOCIATION of a fleet with a stack, which `AssociateFleet` records and
/// `DisassociateFleet` removes — a binding, not a resource of its own.
pub(in crate::state) const APPSTREAM_STACK_FLEET_ASSOCIATION: &str =
    "AWS::AppStream::StackFleetAssociation";

/// The IMAGE BUILDER: "a virtual machine that is used to create an image".
pub(in crate::state) const APPSTREAM_IMAGE_BUILDER: &str = "AWS::AppStream::ImageBuilder";

/// Which of the four a resource type is, or `None` for a type that is not one of this
/// family's — the catalogue [`super::provisioner_for`] falls through to.
///
/// The ONE reading of those names, so the registry of recognised types, the naming rules and
/// the provisioning arms cannot disagree about which type is which resource.
pub(in crate::state) fn resource_of(resource_type: &str) -> Option<Resource> {
    match resource_type {
        APPSTREAM_FLEET => Some(Resource::Fleet),
        APPSTREAM_STACK => Some(Resource::Stack),
        APPSTREAM_STACK_FLEET_ASSOCIATION => Some(Resource::StackFleetAssociation),
        APPSTREAM_IMAGE_BUILDER => Some(Resource::ImageBuilder),
        _ => None,
    }
}

/// Every `AWS::AppStream::*` type a template may declare, in one list: the catalogue of
/// recognised types ([`crate::state::resource_types`]) is checked against it, so a type this
/// file registers is recognised at submit AND provisioned.
#[cfg(test)]
pub(in crate::state) const EVERY_APPSTREAM_TYPE: &[&str] = &[
    APPSTREAM_FLEET,
    APPSTREAM_IMAGE_BUILDER,
    APPSTREAM_STACK,
    APPSTREAM_STACK_FLEET_ASSOCIATION,
];

/// Amazon AppStream 2.0's signing name and `X-Amz-Target` prefix, from its model
/// (`sigv4Name: appstream`, service shape `PhotonAdminProxyService`, protocol `awsJson1_1`) —
/// the wire these calls are written on, as that service's own suites drive it.
const APPSTREAM_SIGNING_NAME: &str = "appstream";
const APPSTREAM_TARGET_PREFIX: &str = "PhotonAdminProxyService";

/// The error code that service answers for a resource it does not hold
/// (`ResourceNotFoundException`, HTTP 404: "the specified resource was not found"), the
/// modelled refusal of every call of it that names one.
const APPSTREAM_NOT_FOUND: &str = "ResourceNotFoundException";

/// The property each taggable type publishes its tag set as, and the member each create takes
/// it as: the `Tags` MAP of tag key to value ([`tags_as_map`]).
const TAGS_PROPERTY: &str = "Tags";
const TAGS_MEMBER: &str = "Tags";

/// The member every call of that service addresses ONE fleet, stack or image builder by, and
/// the member its paged read takes a LIST of them under with the member a record carries its
/// own name in — one spelling for all three types, because that service spells it the same on
/// every one of those calls.
const NAME_MEMBER: &str = "Name";
const NAMES_MEMBER: &str = "Names";

/// The two properties `AWS::AppStream::StackFleetAssociation` publishes, which are the two
/// members `AssociateFleet` and `DisassociateFleet` each take.
const ASSOCIATION_FLEET_NAME: &str = "FleetName";
const ASSOCIATION_STACK_NAME: &str = "StackName";
const ASSOCIATION_PROPERTIES: &[&str] = &[ASSOCIATION_FLEET_NAME, ASSOCIATION_STACK_NAME];

/// The properties whose values ARE the association's physical resource id, in the order they
/// are joined in: the binding has no identity of its own, so what identifies it is what it
/// binds ([`crate::state::template::composite_identity_properties`] reads this row, and
/// `Ref` returns the joined pair).
pub(in crate::state) const APPSTREAM_ASSOCIATION_IDENTITY: &[&str] = ASSOCIATION_PROPERTIES;

/// Everything one of the three NAMED types needs from these arms: the calls that make, read
/// and remove the resource, the members that travel onto the create, and the properties a
/// reported record carries.
#[derive(Debug, Clone, Copy)]
struct Calls {
    /// That service's own create.
    create: &'static str,
    /// The properties these arms MAP onto that create, as the member each pair names.
    create_members: &'static [(&'static str, &'static str)],
    /// The properties these arms map at all, which is what a declaration may state: a
    /// property the type publishes that no arm here maps is REFUSED rather than dropped
    /// ([`refuse_unmapped_properties`]), so a stack never reports a resource configured with
    /// less than its declaration asked for.
    mapped_properties: &'static [&'static str],
    /// That service's own paged read, and the member of its answer carrying the records.
    read: &'static str,
    read_member: &'static str,
    /// That service's own delete.
    delete: &'static str,
    /// The scalar properties a reported record carries, as `(property, member)` pairs, for
    /// drift detection.
    reported: &'static [(&'static str, &'static str)],
}

/// The FLEET: every property of the type is a member of `CreateFleet` under the same name
/// (`smithy_query(query="operation", operation="CreateFleet")`), the nested
/// `ComputeCapacity`, `VpcConfig`, `DomainJoinInfo` and `SessionScriptS3Location` structures
/// included — that model spells each of their members exactly as the property types spell
/// them.
const FLEET_CALLS: Calls = Calls {
    create: "CreateFleet",
    create_members: &[
        ("ComputeCapacity", "ComputeCapacity"),
        ("Description", "Description"),
        ("DisconnectTimeoutInSeconds", "DisconnectTimeoutInSeconds"),
        ("DisplayName", "DisplayName"),
        ("DomainJoinInfo", "DomainJoinInfo"),
        ("EnableDefaultInternetAccess", "EnableDefaultInternetAccess"),
        ("FleetType", "FleetType"),
        ("IamRoleArn", "IamRoleArn"),
        (
            "IdleDisconnectTimeoutInSeconds",
            "IdleDisconnectTimeoutInSeconds",
        ),
        ("ImageArn", "ImageArn"),
        ("ImageName", "ImageName"),
        ("InstanceType", "InstanceType"),
        ("MaxConcurrentSessions", "MaxConcurrentSessions"),
        ("MaxSessionsPerInstance", "MaxSessionsPerInstance"),
        ("MaxUserDurationInSeconds", "MaxUserDurationInSeconds"),
        ("Platform", "Platform"),
        ("SessionScriptS3Location", "SessionScriptS3Location"),
        ("StreamView", "StreamView"),
        ("UsbDeviceFilterStrings", "UsbDeviceFilterStrings"),
        ("VpcConfig", "VpcConfig"),
    ],
    mapped_properties: &[
        "ComputeCapacity",
        "Description",
        "DisconnectTimeoutInSeconds",
        "DisplayName",
        "DomainJoinInfo",
        "EnableDefaultInternetAccess",
        "FleetType",
        "IamRoleArn",
        "IdleDisconnectTimeoutInSeconds",
        "ImageArn",
        "ImageName",
        "InstanceType",
        "MaxConcurrentSessions",
        "MaxSessionsPerInstance",
        "MaxUserDurationInSeconds",
        NAME_MEMBER,
        "Platform",
        "SessionScriptS3Location",
        "StreamView",
        TAGS_PROPERTY,
        "UsbDeviceFilterStrings",
        "VpcConfig",
    ],
    read: "DescribeFleets",
    read_member: "Fleets",
    delete: "DeleteFleet",
    reported: &[
        ("Description", "Description"),
        ("DisconnectTimeoutInSeconds", "DisconnectTimeoutInSeconds"),
        ("DisplayName", "DisplayName"),
        ("FleetType", "FleetType"),
        ("IamRoleArn", "IamRoleArn"),
        (
            "IdleDisconnectTimeoutInSeconds",
            "IdleDisconnectTimeoutInSeconds",
        ),
        ("ImageArn", "ImageArn"),
        ("ImageName", "ImageName"),
        ("InstanceType", "InstanceType"),
        ("MaxConcurrentSessions", "MaxConcurrentSessions"),
        ("MaxSessionsPerInstance", "MaxSessionsPerInstance"),
        ("MaxUserDurationInSeconds", "MaxUserDurationInSeconds"),
        (NAME_MEMBER, NAME_MEMBER),
        ("Platform", "Platform"),
        ("StreamView", "StreamView"),
    ],
};

/// The STACK: every property of the type is a member of `CreateStack` under the same name
/// (`smithy_query(query="operation", operation="CreateStack")`).
///
/// Two properties of the type are deliberately NOT mapped: `AttributesToDelete` and
/// `DeleteStorageConnectors` are members of that service's `UpdateStack` alone — they ask for
/// something to be taken OFF a stack that already exists — so a create cannot carry either,
/// and a declaration stating one is refused rather than silently dropped.
const STACK_CALLS: Calls = Calls {
    create: "CreateStack",
    create_members: &[
        ("AccessEndpoints", "AccessEndpoints"),
        ("ApplicationSettings", "ApplicationSettings"),
        ("Description", "Description"),
        ("DisplayName", "DisplayName"),
        ("EmbedHostDomains", "EmbedHostDomains"),
        ("FeedbackURL", "FeedbackURL"),
        ("RedirectURL", "RedirectURL"),
        ("StorageConnectors", "StorageConnectors"),
        ("StreamingExperienceSettings", "StreamingExperienceSettings"),
        ("UserSettings", "UserSettings"),
    ],
    mapped_properties: &[
        "AccessEndpoints",
        "ApplicationSettings",
        "Description",
        "DisplayName",
        "EmbedHostDomains",
        "FeedbackURL",
        NAME_MEMBER,
        "RedirectURL",
        "StorageConnectors",
        "StreamingExperienceSettings",
        TAGS_PROPERTY,
        "UserSettings",
    ],
    read: "DescribeStacks",
    read_member: "Stacks",
    delete: "DeleteStack",
    reported: &[
        ("Description", "Description"),
        ("DisplayName", "DisplayName"),
        ("FeedbackURL", "FeedbackURL"),
        (NAME_MEMBER, NAME_MEMBER),
        ("RedirectURL", "RedirectURL"),
    ],
};

/// The IMAGE BUILDER: every property of the type is a member of `CreateImageBuilder` under
/// the same name (`smithy_query(query="operation", operation="CreateImageBuilder")`).
const IMAGE_BUILDER_CALLS: Calls = Calls {
    create: "CreateImageBuilder",
    create_members: &[
        ("AccessEndpoints", "AccessEndpoints"),
        ("AppstreamAgentVersion", "AppstreamAgentVersion"),
        ("Description", "Description"),
        ("DisplayName", "DisplayName"),
        ("DomainJoinInfo", "DomainJoinInfo"),
        ("EnableDefaultInternetAccess", "EnableDefaultInternetAccess"),
        ("IamRoleArn", "IamRoleArn"),
        ("ImageArn", "ImageArn"),
        ("ImageName", "ImageName"),
        ("InstanceType", "InstanceType"),
        ("VpcConfig", "VpcConfig"),
    ],
    mapped_properties: &[
        "AccessEndpoints",
        "AppstreamAgentVersion",
        "Description",
        "DisplayName",
        "DomainJoinInfo",
        "EnableDefaultInternetAccess",
        "IamRoleArn",
        "ImageArn",
        "ImageName",
        "InstanceType",
        NAME_MEMBER,
        TAGS_PROPERTY,
        "VpcConfig",
    ],
    read: "DescribeImageBuilders",
    read_member: "ImageBuilders",
    delete: "DeleteImageBuilder",
    reported: &[
        ("AppstreamAgentVersion", "AppstreamAgentVersion"),
        ("Description", "Description"),
        ("DisplayName", "DisplayName"),
        ("IamRoleArn", "IamRoleArn"),
        ("ImageArn", "ImageArn"),
        ("InstanceType", "InstanceType"),
        (NAME_MEMBER, NAME_MEMBER),
    ],
};

/// The member an image builder's record carries its state in, and the state its instance is
/// up in: "the initial state of the builder is PENDING. When it is ready, the state is
/// RUNNING" (`CreateImageBuilder`'s own documentation), so a builder the create has just
/// answered for is still coming up.
const IMAGE_BUILDER_STATE_MEMBER: &str = "State";
const IMAGE_BUILDER_RUNNING: &str = "RUNNING";

/// The `ImageBuilderState` values a builder is still on its way through, from that service's
/// own `ImageBuilderState` enumeration (`smithy_query(query="shape",
/// shape="ImageBuilderState")`): a builder reported in one of them has not finished coming up,
/// and a wait will bring it out. Every other state is one no wait moves it out of.
const IMAGE_BUILDER_COMING_UP: &[&str] = &[
    "PENDING",
    "PENDING_IMAGE_IMPORT",
    "PENDING_QUALIFICATION",
    "PENDING_SYNCING_APPS",
    "SYNCING_APPS",
    "UPDATING_AGENT",
];

impl Resource {
    /// The calls, members and reported properties of one of the three NAMED types, or `None`
    /// for the ASSOCIATION, which declares no resource of its own and so has no such table.
    fn calls(self) -> Option<&'static Calls> {
        match self {
            Self::Fleet => Some(&FLEET_CALLS),
            Self::Stack => Some(&STACK_CALLS),
            Self::ImageBuilder => Some(&IMAGE_BUILDER_CALLS),
            Self::StackFleetAssociation => None,
        }
    }
}

/// Create the resource one of these declarations asks for, in Amazon AppStream 2.0 — so a
/// client that deployed the stack finds it in that service's own read under the name the stack
/// published, rather than holding a name nothing created.
///
/// The declaration IS the request, with the tag set CloudFormation gives the resource beside
/// the declaration's own sent as the `Tags` map each create takes. The resource is recorded in
/// the service that OWNS it, so everything the declaration states is resolved there exactly as
/// it is for a client's own call: an `ImageName` naming no image in the account's catalog, a
/// role that service cannot assume, a name another fleet or stack already holds, and a fleet
/// or stack the association names that does not exist are all that service's refusals, which
/// fail the resource and roll the stack back rather than publishing a name for a resource
/// nothing holds.
pub(super) async fn create_appstream_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let Some(calls) = resource_kind.calls() else {
        return associate_fleet(ctx, region, resource).await;
    };
    refuse_unmapped_properties(resource, calls.mapped_properties)?;
    let properties = resource
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    let mut request = Map::new();
    // The name is the resource's physical id and travels as the member every call of that
    // service addresses one by, so one reading of the name serves the create, the read and
    // the delete.
    request.insert(
        NAME_MEMBER.to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    copy_members(&properties, calls.create_members, &mut request);
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        // `Tags` is modelled `len 1..50`, so an untagged resource carries no map at all
        // rather than an empty one.
        request.insert(
            TAGS_MEMBER.to_string(),
            Value::Object(tags_as_map(&tags)),
        );
    }
    call_appstream(ctx, region, calls.create, &Value::Object(request))
        .await
        .map_err(|refusal| not_found_reported(refusal, resource))?;
    // None of the three types publishes an `Fn::GetAtt` attribute, so the name the stack
    // already holds is the whole of what it publishes for the resource.
    Ok(Created::attributes(BTreeMap::new()))
}

/// How the resource provider of one of these types reports a call Amazon AppStream 2.0 refused
/// as NOT-FOUND: in the resource-provider plugin's own not-found sentence
/// ([`provider_resource_not_found`]), naming the CLOUDFORMATION TYPE the provider manages and
/// the identifier the handler holds for the resource it was asked to create — and carrying
/// nothing of that service's own wording, which names the image, the fleet or the stack in
/// AppStream's own terms and no CloudFormation type at all.
///
/// All four types are deployed by a provider written against that plugin, which raises the
/// plugin's own not-found exception for the resource it manages rather than passing on the
/// service's: the refusal says the resource the handler was given is not there, and the plugin
/// words that one way for every type so tooling triaging a rolled-back deployment reads it
/// without knowing which service answered.
///
/// Judged on the CODE that service answered ([`APPSTREAM_NOT_FOUND`]) and never on its
/// message, which carries the request's own values. Every other refusal is reported as that
/// service worded it, and the code travels untouched either way, so the `HandlerErrorCode`
/// class the event carries is the one the refusal falls in.
fn not_found_reported(refusal: Refusal, resource: &StoredResource) -> Refusal {
    if refusal.code != APPSTREAM_NOT_FOUND {
        return refusal;
    }
    Refusal {
        message: provider_resource_not_found(
            &resource.resource_type,
            &resource.physical_resource_id,
        ),
        code: refusal.code,
    }
}

/// Record the association an `AWS::AppStream::StackFleetAssociation` declares, through that
/// service's own `AssociateFleet` — the call that IS this resource.
///
/// Both names come from the declaration: the binding has no identity of its own beyond the
/// pair, so nothing is read off the physical id here.
async fn associate_fleet(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, ASSOCIATION_PROPERTIES)?;
    call_appstream(
        ctx,
        region,
        "AssociateFleet",
        &Value::Object(association_members(resource)),
    )
    .await
    .map_err(|refusal| not_found_reported(refusal, resource))?;
    Ok(Created::attributes(BTreeMap::new()))
}

/// The two members every call on an association takes, read off the stored declaration: the
/// fleet's name and the stack's. A declaration missing one sends none for it, and that
/// service's own refusal of the incomplete request is what fails the resource.
fn association_members(resource: &StoredResource) -> Map<String, Value> {
    let mut request = Map::new();
    if let Some(properties) = resource.properties.as_object() {
        copy_members(
            properties,
            &[
                (ASSOCIATION_FLEET_NAME, ASSOCIATION_FLEET_NAME),
                (ASSOCIATION_STACK_NAME, ASSOCIATION_STACK_NAME),
            ],
            &mut request,
        );
    }
    request
}

/// Delete the resource a stack created, by the name it was created under — or, for the
/// association, by the pair of names it IS. A resource that service no longer holds (judged on
/// the error CODE and never on a message, which carries the request's own values) is already
/// in the state the delete asks for.
pub(super) async fn delete_appstream_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let (operation, request) = match resource_kind.calls() {
        Some(calls) => {
            let mut request = Map::new();
            request.insert(
                NAME_MEMBER.to_string(),
                Value::String(resource.physical_resource_id.clone()),
            );
            (calls.delete, request)
        }
        None => ("DisassociateFleet", association_members(resource)),
    };
    match call_appstream(ctx, region, operation, &Value::Object(request)).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == APPSTREAM_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The resource's configuration as Amazon AppStream 2.0 reports it, for drift detection: that
/// service's own read of the name the stack published, under the properties the type declares
/// those members as. A resource it no longer holds was deleted, which is what `None` reports.
pub(super) async fn describe_appstream_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let Some(calls) = resource_kind.calls() else {
        return reported_association(ctx, region, resource).await;
    };
    Ok(
        reported_record(ctx, region, calls, &resource.physical_resource_id)
            .await?
            .map(|record| reported_as_properties(&record, calls.reported)),
    )
}

/// Whether Amazon AppStream 2.0 has finished bringing up the resource a stack created.
///
/// Only an IMAGE BUILDER has anything to wait for: its create answers the builder `PENDING`,
/// in which no image can be produced on it, and that service reports it `RUNNING` once its
/// instance is up. A fleet is created stopped and a stack and an association are complete the
/// moment their call answers, so each of those is ready with nothing asked of that service.
pub(super) async fn appstream_readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<Readiness, Refusal> {
    if resource_kind != Resource::ImageBuilder {
        return Ok(Readiness::Ready);
    }
    let Some(builder) =
        reported_record(ctx, region, &IMAGE_BUILDER_CALLS, physical_resource_id).await?
    else {
        return Ok(Readiness::Failed(format!(
            "Amazon AppStream 2.0 holds no image builder {physical_resource_id}"
        )));
    };
    let state = reported_text(&builder, IMAGE_BUILDER_STATE_MEMBER).unwrap_or_default();
    if state == IMAGE_BUILDER_RUNNING {
        return Ok(Readiness::Ready);
    }
    if IMAGE_BUILDER_COMING_UP.contains(&state.as_str()) {
        return Ok(Readiness::Pending(state));
    }
    Ok(Readiness::Failed(format!(
        "image builder {physical_resource_id} is {state}"
    )))
}

/// The record Amazon AppStream 2.0 reports for ONE fleet, stack or image builder, by the name
/// it was created under, or `None` where it holds none.
///
/// Each of those reads takes a LIST of names and answers the records it holds for them, so a
/// resource that is gone is simply absent from the answer; the record whose own `Name` is the
/// one asked for is this resource's. The request names no `MaxResults`, which is what makes
/// one answer the whole set for a single name.
async fn reported_record(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    calls: &Calls,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let mut request = Map::new();
    request.insert(
        NAMES_MEMBER.to_string(),
        Value::Array(vec![Value::String(physical_resource_id.to_string())]),
    );
    let answered = match call_appstream(ctx, region, calls.read, &Value::Object(request)).await {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == APPSTREAM_NOT_FOUND => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    Ok(answered
        .get(calls.read_member)
        .and_then(Value::as_array)
        .and_then(|records| {
            records
                .iter()
                .find(|record| {
                    reported_text(record, NAME_MEMBER).as_deref() == Some(physical_resource_id)
                })
                .cloned()
        }))
}

/// The association as Amazon AppStream 2.0 reports it: that service publishes no read of ONE
/// binding, so the association is read out of the fleets it reports for the stack the
/// declaration names — a fleet that is no longer among them is a binding that is gone.
///
/// The request names no `NextToken`, and that read's own page is the whole set for a stack this
/// emulator associates fleets with, so a binding cannot be missed and reported as gone.
async fn reported_association(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let declared = association_members(resource);
    let Some(fleet_name) = declared
        .get(ASSOCIATION_FLEET_NAME)
        .and_then(Value::as_str)
        .map(ToString::to_string)
    else {
        return Ok(None);
    };
    let mut request = Map::new();
    if let Some(stack_name) = declared.get(ASSOCIATION_STACK_NAME) {
        request.insert(ASSOCIATION_STACK_NAME.to_string(), stack_name.clone());
    }
    let answered = match call_appstream(
        ctx,
        region,
        "ListAssociatedFleets",
        &Value::Object(request),
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == APPSTREAM_NOT_FOUND => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let associated = answered
        .get(NAMES_MEMBER)
        .and_then(Value::as_array)
        .is_some_and(|names| {
            names
                .iter()
                .any(|name| name.as_str() == Some(fleet_name.as_str()))
        });
    Ok(associated.then(|| Value::Object(declared)))
}

/// Call one Amazon AppStream 2.0 operation in process, on the awsJson wire that service
/// publishes.
async fn call_appstream(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    request: &Value,
) -> Result<Value, Refusal> {
    call_json_rpc(
        ctx,
        APPSTREAM_SIGNING_NAME,
        region,
        AWS_JSON_1_1,
        &format!("{APPSTREAM_TARGET_PREFIX}.{operation}"),
        request,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A type this family registers is a type a template may DECLARE: a registered type the
    /// catalogue of recognised types does not carry would be refused at submit with
    /// "Unrecognized resource types", so no stack could ever reach the arms that provision it.
    #[test]
    fn every_registered_type_is_recognized() {
        for resource_type in EVERY_APPSTREAM_TYPE {
            assert!(
                crate::state::resource_types::is_recognized(resource_type),
                "case {resource_type:?}: expected the catalogue of recognised types to carry \
                 it, it does not"
            );
        }
    }

    /// And it is a type something PROVISIONS: a recognised type with no provisioner would
    /// deploy as declared-only, and a client that deployed it would read nothing back from the
    /// control plane that is supposed to own it.
    #[test]
    fn every_registered_type_has_a_provisioner() {
        for resource_type in EVERY_APPSTREAM_TYPE {
            assert!(
                resource_of(resource_type).is_some()
                    && crate::state::provisioner::provisioner_for(resource_type).is_some(),
                "case {resource_type:?}: expected a provisioner, got none"
            );
        }
    }

    /// Every property an arm maps onto its create, and every property it reports back, is one
    /// the type publishes — so the request a declaration builds and the configuration drift
    /// compares cannot drift from the mapped list.
    #[test]
    fn mapped_members_are_published_properties() {
        for resource_type in EVERY_APPSTREAM_TYPE {
            let resource_kind =
                resource_of(resource_type).expect("every registered type has a kind");
            let Some(calls) = resource_kind.calls() else {
                continue;
            };
            for (property, _) in calls.create_members.iter().chain(calls.reported) {
                assert!(
                    calls.mapped_properties.contains(property),
                    "case {resource_type:?}: expected {property:?} to be a property the type \
                     publishes, the mapped list is {:?}",
                    calls.mapped_properties
                );
            }
        }
    }
}
