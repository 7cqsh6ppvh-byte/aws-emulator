// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of AWS Resource Access Manager: the resource share an
//! `AWS::RAM::ResourceShare` declares, the customer managed permission an
//! `AWS::RAM::Permission` declares, and the attachment of one to the other an
//! `AWS::RAM::PermissionAssociation` declares. One file of [`super`]'s per-type arms,
//! dispatched to by its `Provisioner`.
//!
//! All three are created in the service that OWNS them, so a client that deployed the stack
//! reads each back through RAM's own `GetResourceShares`, `GetPermission`/`ListPermissions`
//! and `ListPermissionAssociations` for the identity the stack published — and a declaration
//! that service refuses (a `ResourceType` no customer managed permission can be created for,
//! say) fails the resource and rolls the stack back rather than publishing an identity
//! nothing holds.
//!
//! Each resource's identity is RAM's: a share is addressed by the `resourceShareArn` it
//! minted (whose resource path carries a uuid of its own) and a permission by the
//! `permission/<name>` ARN it built, which is what each type's `Ref` returns, so the ARN the
//! create answered becomes the resource's physical id. An ATTACHMENT is no resource of that
//! service's own — RAM mints no identifier for one, `AssociateResourceSharePermission` and
//! `DisassociateResourceSharePermission` each naming the share and the permission it binds —
//! so its identity is the pair its own declaration states
//! ([`RAM_PERMISSION_ASSOCIATION_IDENTITY`]).
//!
//! The types' properties are the members of those same operations
//! ([`RAM_RESOURCE_SHARE_MEMBERS`], [`RAM_PERMISSION_MEMBERS`],
//! [`RAM_PERMISSION_ASSOCIATION_MEMBERS`]): `restJson1` carries a member under its own name
//! unless the model renames it, and none of these operations renames one. The one translation
//! is the policy template: the type declares it as the JSON DOCUMENT a template writes
//! in-line, while `CreatePermission$policyTemplate` is "a string in JSON format", so it is
//! carried as that string ([`policy_template_document`]).

use super::*;

/// RAM's signing name, from its model (`sigv4Name: ram`), which speaks `restJson1` — so its
/// calls ride on [`call_rest_json_named`], each on the URI its own operation's `@http`
/// binding declares, naming the operation so a refusal is reported the way that service's own
/// SDK raises it.
pub(in crate::state) const RAM_SIGNING_NAME: &str = "ram";

/// `AWS::RAM::ResourceShare`: the resource share `CreateResourceShare` creates,
/// `UpdateResourceShare` reconfigures and `DeleteResourceShare` removes. "Ref returns the
/// resource share ARN", which is also its one published `Fn::GetAtt` attribute.
pub(in crate::state) const RAM_RESOURCE_SHARE: &str = "AWS::RAM::ResourceShare";

/// `AWS::RAM::Permission`: the customer managed permission `CreatePermission` mints,
/// `CreatePermissionVersion` writes a new default version of and `DeletePermission` removes.
/// "Ref returns the permission ARN", beside the attributes
/// [`RAM_PERMISSION_ATTRIBUTES`] names.
pub(in crate::state) const RAM_PERMISSION: &str = "AWS::RAM::Permission";

/// `AWS::RAM::PermissionAssociation`: the attachment of ONE managed permission to ONE
/// resource share, which `AssociateResourceSharePermission` makes and
/// `DisassociateResourceSharePermission` takes away.
pub(in crate::state) const RAM_PERMISSION_ASSOCIATION: &str = "AWS::RAM::PermissionAssociation";

/// The ARN namespace RAM's own resources live under (its model's `arnNamespace: ram`), and
/// the resource paths a share's and a permission's ARN carry before the part that names it:
/// `resource-share/<id>` and `permission/<name>`.
///
/// Read by the return-value catalogue, which computes a STAND-IN of each ARN's form before
/// anything exists; the deployment then re-points the value at what RAM really answered.
pub(in crate::state) const RAM_ARN_NAMESPACE: &str = "ram";
/// See [`RAM_ARN_NAMESPACE`].
pub(in crate::state) const RAM_RESOURCE_SHARE_ARN_PATH: &str = "resource-share";
/// See [`RAM_ARN_NAMESPACE`].
pub(in crate::state) const RAM_PERMISSION_ARN_PATH: &str = "permission";

/// Every `Fn::GetAtt` attribute an [`RAM_RESOURCE_SHARE`] publishes: the ARN RAM minted for
/// the share, which is also what its `Ref` returns.
pub(in crate::state) const RAM_RESOURCE_SHARE_ATTRIBUTES: &[&str] = &[ARN_ATTRIBUTE];

/// Every `Fn::GetAtt` attribute an [`RAM_PERMISSION`] publishes, in the sorted order a
/// resource's attributes are reported in: the ARN of the permission, whether it is its
/// resource type's default managed permission, which KIND of managed permission it is, and
/// the version in force.
pub(in crate::state) const RAM_PERMISSION_ATTRIBUTES: &[&str] = &[
    ARN_ATTRIBUTE,
    IS_RESOURCE_TYPE_DEFAULT_ATTRIBUTE,
    PERMISSION_TYPE_ATTRIBUTE,
    VERSION_ATTRIBUTE,
];

/// The pair an [`RAM_PERMISSION_ASSOCIATION`]'s identity is composed of, in the order its
/// physical id joins them: the permission being attached and the share it is attached to.
pub(in crate::state) const RAM_PERMISSION_ASSOCIATION_IDENTITY: &[&str] =
    &[PERMISSION_ARN_PROPERTY, RESOURCE_SHARE_ARN_PROPERTY];

/// The attributes the two ARN-bearing types publish, spelled once — here rather than in the
/// return-value catalogue, so the arm that computes a stand-in for one before the resource
/// exists and the arm that re-points it at what RAM reported cannot name a key differently.
pub(in crate::state) const ARN_ATTRIBUTE: &str = "Arn";
/// See [`ARN_ATTRIBUTE`].
pub(in crate::state) const IS_RESOURCE_TYPE_DEFAULT_ATTRIBUTE: &str = "IsResourceTypeDefault";
/// See [`ARN_ATTRIBUTE`].
pub(in crate::state) const PERMISSION_TYPE_ATTRIBUTE: &str = "PermissionType";
/// See [`ARN_ATTRIBUTE`].
pub(in crate::state) const VERSION_ATTRIBUTE: &str = "Version";

/// The KIND of managed permission a template can declare: one "you, or another principal in
/// your account created" (`ResourceSharePermissionSummary$permissionType`), which is what
/// `CreatePermission` mints. Read by the return-value catalogue as the stand-in for the
/// attribute before RAM has reported one.
pub(in crate::state) const RAM_PERMISSION_TYPE_CUSTOMER_MANAGED: &str = "CUSTOMER_MANAGED";

/// The version a freshly minted permission is created at, which is also its default version:
/// `CreatePermission` writes version 1 and nothing else can write the first one. Read by the
/// return-value catalogue for the same reason as the kind above.
pub(in crate::state) const RAM_FIRST_PERMISSION_VERSION: &str = "1";

/// Whether a freshly minted CUSTOMER managed permission is its resource type's default: "the
/// default managed permission" of a resource type is one of the permissions Amazon Web
/// Services manages for it, so a customer managed one never is. Read by the return-value
/// catalogue for the same reason.
pub(in crate::state) const RAM_PERMISSION_NOT_RESOURCE_TYPE_DEFAULT: &str = "false";

/// The operations this module calls, as RAM's own model names them, each with the URI its
/// `@http` binding declares.
const CREATE_RESOURCE_SHARE: &str = "CreateResourceShare";
const CREATE_RESOURCE_SHARE_URI: &str = "/createresourceshare";
const UPDATE_RESOURCE_SHARE: &str = "UpdateResourceShare";
const UPDATE_RESOURCE_SHARE_URI: &str = "/updateresourceshare";
const DELETE_RESOURCE_SHARE: &str = "DeleteResourceShare";
const DELETE_RESOURCE_SHARE_URI: &str = "/deleteresourceshare";
const GET_RESOURCE_SHARES: &str = "GetResourceShares";
const GET_RESOURCE_SHARES_URI: &str = "/getresourceshares";
const ASSOCIATE_RESOURCE_SHARE: &str = "AssociateResourceShare";
const ASSOCIATE_RESOURCE_SHARE_URI: &str = "/associateresourceshare";
const DISASSOCIATE_RESOURCE_SHARE: &str = "DisassociateResourceShare";
const DISASSOCIATE_RESOURCE_SHARE_URI: &str = "/disassociateresourceshare";
const CREATE_PERMISSION: &str = "CreatePermission";
const CREATE_PERMISSION_URI: &str = "/createpermission";
const CREATE_PERMISSION_VERSION: &str = "CreatePermissionVersion";
const CREATE_PERMISSION_VERSION_URI: &str = "/createpermissionversion";
const DELETE_PERMISSION: &str = "DeletePermission";
const DELETE_PERMISSION_URI: &str = "/deletepermission";
const GET_PERMISSION: &str = "GetPermission";
const GET_PERMISSION_URI: &str = "/getpermission";
const ASSOCIATE_RESOURCE_SHARE_PERMISSION: &str = "AssociateResourceSharePermission";
const ASSOCIATE_RESOURCE_SHARE_PERMISSION_URI: &str = "/associateresourcesharepermission";
const DISASSOCIATE_RESOURCE_SHARE_PERMISSION: &str = "DisassociateResourceSharePermission";
const DISASSOCIATE_RESOURCE_SHARE_PERMISSION_URI: &str = "/disassociateresourcesharepermission";
const LIST_PERMISSION_ASSOCIATIONS: &str = "ListPermissionAssociations";
const LIST_PERMISSION_ASSOCIATIONS_URI: &str = "/listpermissionassociations";
const RAM_TAG_RESOURCE: &str = "TagResource";
const RAM_TAG_RESOURCE_URI: &str = "/tagresource";
const RAM_UNTAG_RESOURCE: &str = "UntagResource";
const RAM_UNTAG_RESOURCE_URI: &str = "/untagresource";

/// The error code RAM answers for a share or a permission it does not hold
/// (`UnknownResourceException`, the modelled refusal of every one of its reads, updates and
/// deletes), judged on the CODE and never on a message that carries the request's own ARN.
const RAM_UNKNOWN_RESOURCE: &str = "UnknownResourceException";

/// The members each call carries a tag set and a tag-key list as: a `TagList` of `Tag`
/// structures spelled `key`/`value` ([`LOWER_CASED_TAG`]), and the plain list of keys
/// `UntagResource` takes.
const RAM_TAGS_MEMBER: &str = "tags";
const RAM_TAG_KEYS_MEMBER: &str = "tagKeys";

/// The member `TagResource` and `UntagResource` address ANY of this service's taggable
/// resources by — a share or a permission alike — beside the share-only member they also
/// publish.
const RAM_RESOURCE_ARN_MEMBER: &str = "resourceArn";

/// The members RAM reports a share's and a permission's identity in, and the members of a
/// permission summary the type's attributes are read off.
const RESOURCE_SHARE_MEMBER: &str = "resourceShare";
const RESOURCE_SHARE_ARN_MEMBER: &str = "resourceShareArn";
const PERMISSION_MEMBER: &str = "permission";
const PERMISSIONS_MEMBER: &str = "permissions";
const ARN_MEMBER: &str = "arn";
const VERSION_MEMBER: &str = "version";
const PERMISSION_TYPE_MEMBER: &str = "permissionType";
const IS_RESOURCE_TYPE_DEFAULT_MEMBER: &str = "isResourceTypeDefault";
const PERMISSION_ARN_MEMBER: &str = "permissionArn";
const POLICY_TEMPLATE_MEMBER: &str = "policyTemplate";

/// `GetResourceShares` reports the shares an owner holds, so the read of ONE share names the
/// account that owns the ones a stack created: "SELF — the shares that your account shares
/// with other accounts" (`GetResourceShares$resourceOwner`).
const RESOURCE_OWNER_MEMBER: &str = "resourceOwner";
const RESOURCE_OWNER_SELF: &str = "SELF";
const RESOURCE_SHARE_ARNS_MEMBER: &str = "resourceShareArns";
const RESOURCE_SHARES_MEMBER: &str = "resourceShares";

/// The properties of [`RAM_PERMISSION_ASSOCIATION`] that name the two resources it binds.
const PERMISSION_ARN_PROPERTY: &str = "PermissionArn";
const RESOURCE_SHARE_ARN_PROPERTY: &str = "ResourceShareArn";

/// The property [`RAM_RESOURCE_SHARE`] declares the managed permissions attached to it by name
/// in, and the member `AssociateResourceSharePermission` takes the REPLACE flag as.
const PERMISSION_ARNS_PROPERTY: &str = "PermissionArns";
const REPLACE_MEMBER: &str = "replace";

/// The property [`RAM_PERMISSION`] declares its policy document in.
const POLICY_TEMPLATE_PROPERTY: &str = "PolicyTemplate";

/// The properties of [`RAM_RESOURCE_SHARE`] that are members of `CreateResourceShare`'s own
/// request body, each under the member of the same name in lower camel case.
///
/// The tag set is not among them: it is merged with the tags CloudFormation propagates before
/// it is written ([`tags_of`]). `AllowExternalPrincipals` is not either — it is a BOOLEAN on
/// the wire, so it is read in either spelling a template gives one
/// ([`RAM_RESOURCE_SHARE_FLAG_MEMBERS`]).
const RAM_RESOURCE_SHARE_MEMBERS: &[(&str, &str)] = &[
    ("Name", "name"),
    (PERMISSION_ARNS_PROPERTY, "permissionArns"),
    ("Principals", "principals"),
    ("ResourceArns", "resourceArns"),
    ("Sources", "sources"),
];

/// See [`RAM_RESOURCE_SHARE_MEMBERS`]: the one member of that request that is a boolean.
const RAM_RESOURCE_SHARE_FLAG_MEMBERS: &[(&str, &str)] =
    &[("AllowExternalPrincipals", "allowExternalPrincipals")];

/// Every property of [`RAM_RESOURCE_SHARE`] this arm carries onto the owning API, so a
/// declaration stating one outside the set is REFUSED rather than reported as created without
/// it ([`refuse_unmapped_properties`]).
const RAM_RESOURCE_SHARE_MAPPED_PROPERTIES: &[&str] = &[
    "AllowExternalPrincipals",
    "Name",
    PERMISSION_ARNS_PROPERTY,
    "Principals",
    "ResourceArns",
    "Sources",
    "Tags",
];

/// The members `UpdateResourceShare` takes of those: that call reconfigures a share's `name`
/// and its `allowExternalPrincipals` and nothing else, so a changed declaration of either is
/// applied to the share rather than replacing it.
const RAM_RESOURCE_SHARE_UPDATABLE_MEMBERS: &[(&str, &str)] = &[("Name", "name")];

/// The properties of [`RAM_RESOURCE_SHARE`] that are what the share SHARES, each the member of
/// `AssociateResourceShare`/`DisassociateResourceShare` of the same name: a change to one of
/// them is applied by associating what the new declaration adds and disassociating what it no
/// longer names, which is how RAM changes a share that exists.
const RAM_RESOURCE_SHARE_ASSOCIATED_MEMBERS: &[(&str, &str)] = &[
    ("Principals", "principals"),
    ("ResourceArns", "resourceArns"),
    ("Sources", "sources"),
];

/// The scalar properties `GetResourceShares` reports back under the names the type declares,
/// for drift detection. A property that is a LIST on the wire (either set of entities the
/// share shares, the permissions attached to it) is left out, which is the position every arm
/// whose property is not a scalar is in and what [`drift`] documents.
const RAM_RESOURCE_SHARE_REPORTED_PROPERTIES: &[(&str, &str)] = &[
    ("AllowExternalPrincipals", "allowExternalPrincipals"),
    ("Name", "name"),
];

/// The properties of [`RAM_PERMISSION`] that are members of `CreatePermission`'s own request
/// body under the member of the same name in lower camel case.
///
/// The policy template is not among them — it is carried as the JSON STRING that member takes
/// ([`policy_template_document`]) — and neither is the tag set, which is merged with the tags
/// CloudFormation propagates first.
const RAM_PERMISSION_MEMBERS: &[(&str, &str)] =
    &[("Name", "name"), ("ResourceType", "resourceType")];

/// Every property of [`RAM_PERMISSION`] this arm carries onto the owning API.
const RAM_PERMISSION_MAPPED_PROPERTIES: &[&str] =
    &["Name", "PolicyTemplate", "ResourceType", "Tags"];

/// The scalar properties `GetPermission` reports back under the names the type declares, for
/// drift detection. The policy template is left out: the type declares it as a DOCUMENT and
/// that service reports the string it stored, so the two spellings are not comparable — the
/// position every arm whose property is not a scalar of the same form is in.
const RAM_PERMISSION_REPORTED_PROPERTIES: &[(&str, &str)] =
    &[("Name", "name"), ("ResourceType", "resourceType")];

/// The properties of [`RAM_PERMISSION_ASSOCIATION`] that are members of
/// `AssociateResourceSharePermission`'s own request body, each under the member of the same
/// name in lower camel case.
const RAM_PERMISSION_ASSOCIATION_MEMBERS: &[(&str, &str)] = &[
    (PERMISSION_ARN_PROPERTY, PERMISSION_ARN_MEMBER),
    ("PermissionTemplateParameters", "permissionTemplateParameters"),
    (RESOURCE_SHARE_ARN_PROPERTY, RESOURCE_SHARE_ARN_MEMBER),
];

/// See [`RAM_PERMISSION_ASSOCIATION_MEMBERS`]: the one member of that request that is a
/// NUMBER on the wire, and the one that is a boolean — each read in the one spelling its
/// member takes, because a template states a value either in JSON's own spelling or as the
/// text a parameter reference resolves to.
const RAM_PERMISSION_ASSOCIATION_NUMERIC_MEMBERS: &[(&str, &str)] =
    &[("PermissionVersion", "permissionVersion")];
const RAM_PERMISSION_ASSOCIATION_FLAG_MEMBERS: &[(&str, &str)] = &[("Replace", REPLACE_MEMBER)];

/// Every property of [`RAM_PERMISSION_ASSOCIATION`] this arm carries onto the owning API.
const RAM_PERMISSION_ASSOCIATION_MAPPED_PROPERTIES: &[&str] = &[
    PERMISSION_ARN_PROPERTY,
    "PermissionTemplateParameters",
    "PermissionVersion",
    "Replace",
    RESOURCE_SHARE_ARN_PROPERTY,
];

/// Create the resource share an `AWS::RAM::ResourceShare` declares, in RAM — so a client that
/// deployed the stack reads the share back through that service's own `GetResourceShares` for
/// the ARN the stack published, and the principals and resources the declaration named really
/// are associated with it.
///
/// The declaration IS the request ([`RAM_RESOURCE_SHARE_MEMBERS`]), with the declared tags
/// beside the ones CloudFormation gives the resource ([`tags_of`]) as the `TagList` that
/// call's own `tags` member takes. The identity is RAM's: the `resourceShareArn` it answered
/// becomes this resource's physical id — the type's primary identifier, which its `Ref`
/// returns — and is the type's one published attribute.
pub(in crate::state) async fn create_ram_resource_share(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, RAM_RESOURCE_SHARE_MAPPED_PROPERTIES)?;
    let properties = declared_properties(resource);
    let mut request = Map::new();
    copy_members(&properties, RAM_RESOURCE_SHARE_MEMBERS, &mut request);
    copy_flag_members(&properties, RAM_RESOURCE_SHARE_FLAG_MEMBERS, &mut request);
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert(
            RAM_TAGS_MEMBER.to_string(),
            tags_as_list(&tags, LOWER_CASED_TAG),
        );
    }
    let answered = call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        CREATE_RESOURCE_SHARE,
        "POST",
        CREATE_RESOURCE_SHARE_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let arn = answered
        .get(RESOURCE_SHARE_MEMBER)
        .and_then(|share| reported_text(share, RESOURCE_SHARE_ARN_MEMBER))
        .unwrap_or_default();
    if arn.is_empty() {
        // There would be no handle a client could call RAM with, and nothing for the stack to
        // publish, so this is a failed create rather than a created resource.
        return Err(Refusal {
            code: "InternalFailure".to_string(),
            message: "the Resource Access Manager control plane answered a created resource \
                      share without an ARN"
                .to_string(),
        });
    }
    Ok(Created {
        physical_resource_id: Some(arn.clone()),
        attributes: [(ARN_ATTRIBUTE.to_string(), arn)].into_iter().collect(),
    })
}

/// Apply a changed declaration to the share the stack created.
///
/// The share's own configuration — the `Name` it is called and whether principals outside the
/// organization may be associated with it — travels on `UpdateResourceShare`, the one call
/// that reconfigures a share that exists. What the share SHARES is not part of that call:
/// RAM changes it through `AssociateResourceShare` and `DisassociateResourceShare`, so the
/// entities the new declaration adds are associated and the ones it no longer names are
/// disassociated ([`reconcile_share_associations`]). The permissions attached to the share
/// travel the same way, through that service's own permission attach and detach
/// ([`reconcile_share_permissions`]). Its tags travel separately
/// ([`retag_ram_resource_share`]).
pub(in crate::state) async fn update_ram_resource_share(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let arn = resource.physical_resource_id.clone();
    let declared_properties = declared.as_object().cloned().unwrap_or_else(Map::new);
    let mut request = Map::new();
    copy_members(
        &declared_properties,
        RAM_RESOURCE_SHARE_UPDATABLE_MEMBERS,
        &mut request,
    );
    copy_flag_members(
        &declared_properties,
        RAM_RESOURCE_SHARE_FLAG_MEMBERS,
        &mut request,
    );
    request.insert(
        RESOURCE_SHARE_ARN_MEMBER.to_string(),
        Value::String(arn.clone()),
    );
    call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        UPDATE_RESOURCE_SHARE,
        "POST",
        UPDATE_RESOURCE_SHARE_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    reconcile_share_associations(ctx, region, &arn, &resource.properties, declared).await?;
    reconcile_share_permissions(ctx, region, &arn, &resource.properties, declared).await?;
    Ok(Created::attributes(
        [(ARN_ATTRIBUTE.to_string(), arn)].into_iter().collect(),
    ))
}

/// Bring what the share SHARES to what the new declaration names, through RAM's own
/// `AssociateResourceShare` and `DisassociateResourceShare`.
///
/// Each of the three entity lists ([`RAM_RESOURCE_SHARE_ASSOCIATED_MEMBERS`]) is compared
/// member by member ([`declared_list`], the crate's one reading of a list-valued property): an
/// entity the new declaration adds is associated, one it no longer names is disassociated, and
/// where the two already agree nothing is called at all — which is what makes this safe to ask
/// on every deployment.
async fn reconcile_share_associations(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    share_arn: &str,
    held: &Value,
    declared: &Value,
) -> Result<(), Refusal> {
    let mut associate = Map::new();
    let mut disassociate = Map::new();
    for (property, member) in RAM_RESOURCE_SHARE_ASSOCIATED_MEMBERS {
        let before = declared_list(held, property);
        let after = declared_list(declared, property);
        let added: Vec<Value> = after
            .iter()
            .filter(|entity| !before.contains(entity))
            .cloned()
            .collect();
        let removed: Vec<Value> = before
            .iter()
            .filter(|entity| !after.contains(entity))
            .cloned()
            .collect();
        if !added.is_empty() {
            associate.insert((*member).to_string(), Value::Array(added));
        }
        if !removed.is_empty() {
            disassociate.insert((*member).to_string(), Value::Array(removed));
        }
    }
    for (call, uri, mut body) in [
        (ASSOCIATE_RESOURCE_SHARE, ASSOCIATE_RESOURCE_SHARE_URI, associate),
        (
            DISASSOCIATE_RESOURCE_SHARE,
            DISASSOCIATE_RESOURCE_SHARE_URI,
            disassociate,
        ),
    ] {
        if body.is_empty() {
            continue;
        }
        body.insert(
            RESOURCE_SHARE_ARN_MEMBER.to_string(),
            Value::String(share_arn.to_string()),
        );
        call_rest_json_named(
            ctx,
            RAM_SIGNING_NAME,
            region,
            call,
            "POST",
            uri,
            Some(&Value::Object(body)),
        )
        .await?;
    }
    Ok(())
}

/// Bring the permissions attached to the share BY NAME to the ones the new declaration names,
/// through RAM's own permission attach and detach — the only calls that change the managed
/// permissions of a share that exists.
///
/// A permission the new declaration adds is attached REPLACING whatever the share holds for
/// the same resource type, because "a resource share can have only one permission per
/// resource type" and the declaration is what says which one it is to be
/// (`AssociateResourceSharePermission$replace`).
async fn reconcile_share_permissions(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    share_arn: &str,
    held: &Value,
    declared: &Value,
) -> Result<(), Refusal> {
    let before = declared_list(held, PERMISSION_ARNS_PROPERTY);
    let after = declared_list(declared, PERMISSION_ARNS_PROPERTY);
    for added in after.iter().filter(|arn| !before.contains(arn)) {
        let Some(permission_arn) = scalar_text(added) else {
            continue;
        };
        attach_share_permission(ctx, region, share_arn, &permission_arn, true).await?;
    }
    for removed in before.iter().filter(|arn| !after.contains(arn)) {
        let Some(permission_arn) = scalar_text(removed) else {
            continue;
        };
        detach_share_permission(ctx, region, share_arn, &permission_arn).await?;
    }
    Ok(())
}

/// Bring the tags of the share a resource record names to the ones this deployment gives it,
/// through RAM's own `TagResource` and `UntagResource`.
///
/// The set is the declaration's own `Tags` beside the ones CloudFormation propagates
/// ([`tags_of`]) — the same set the CREATE applied — so a key outside it is one this
/// deployment no longer gives the resource and is removed, and one in it with another value is
/// re-valued. A share that service no longer holds has no tags to reconcile.
pub(in crate::state) async fn retag_ram_resource_share(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    let Some(share) = read_ram_resource_share(ctx, region, &resource.physical_resource_id).await?
    else {
        return Ok(());
    };
    retag_ram_resource(
        ctx,
        region,
        &resource.physical_resource_id,
        &reported_tags(&share),
        &tags_of(declared, propagated),
    )
    .await
}

/// Delete the resource share a stack created, addressed by the ARN RAM minted for it — this
/// resource's physical id and the one handle that call takes. A share it no longer holds
/// (`UnknownResourceException`, judged on the CODE and never on a message that carries the
/// request's own ARN) is already in the state the delete asks for.
pub(in crate::state) async fn delete_ram_resource_share(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let uri = format!(
        "{DELETE_RESOURCE_SHARE_URI}?{RESOURCE_SHARE_ARN_MEMBER}={}",
        percent_encoded(physical_resource_id)
    );
    match call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        DELETE_RESOURCE_SHARE,
        "DELETE",
        &uri,
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == RAM_UNKNOWN_RESOURCE => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The share's configuration as RAM reports it, for drift detection. One that service no
/// longer holds was deleted.
pub(in crate::state) async fn describe_ram_resource_share(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(read_ram_resource_share(ctx, region, physical_resource_id)
        .await?
        .map(|share| reported_as_properties(&share, RAM_RESOURCE_SHARE_REPORTED_PROPERTIES)))
}

/// The share record RAM holds under `physical_resource_id`, or `None` when it holds none.
///
/// `GetResourceShares` reports the shares an OWNER holds and takes the ARNs to report, so the
/// read of one share names this account as the owner and that one ARN; a share that service
/// does not hold is reported as the empty list rather than as a refusal, which is the same
/// absence its `UnknownResourceException` states.
async fn read_ram_resource_share(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({
        RESOURCE_OWNER_MEMBER: RESOURCE_OWNER_SELF,
        RESOURCE_SHARE_ARNS_MEMBER: [physical_resource_id],
    });
    let answered = match call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        GET_RESOURCE_SHARES,
        "POST",
        GET_RESOURCE_SHARES_URI,
        Some(&request),
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == RAM_UNKNOWN_RESOURCE => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    Ok(answered
        .get(RESOURCE_SHARES_MEMBER)
        .and_then(Value::as_array)
        .and_then(|shares| shares.first())
        .cloned())
}

/// Create the customer managed permission an `AWS::RAM::Permission` declares, in RAM — so a
/// client that deployed the stack reads it back through that service's own `GetPermission` and
/// `ListPermissions` for the ARN the stack published, and a share can really attach it.
///
/// The declaration IS the request ([`RAM_PERMISSION_MEMBERS`]), with the policy document
/// carried as the JSON string `policyTemplate` takes ([`policy_template_document`]) and the
/// declared tags beside the ones CloudFormation gives the resource. The identity is RAM's: the
/// permission ARN it answered becomes this resource's physical id — the type's primary
/// identifier, which its `Ref` returns — and the version, the kind and the
/// resource-type-default flag it reported are the attributes the type publishes beside it.
pub(in crate::state) async fn create_ram_permission(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, RAM_PERMISSION_MAPPED_PROPERTIES)?;
    let properties = declared_properties(resource);
    let mut request = Map::new();
    copy_members(&properties, RAM_PERMISSION_MEMBERS, &mut request);
    if let Some(template) = properties.get(POLICY_TEMPLATE_PROPERTY) {
        request.insert(
            POLICY_TEMPLATE_MEMBER.to_string(),
            policy_template_document(template),
        );
    }
    let tags = tags_of(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert(
            RAM_TAGS_MEMBER.to_string(),
            tags_as_list(&tags, LOWER_CASED_TAG),
        );
    }
    let answered = call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        CREATE_PERMISSION,
        "POST",
        CREATE_PERMISSION_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    let reported = answered.get(PERMISSION_MEMBER);
    let arn = reported
        .and_then(|permission| reported_text(permission, ARN_MEMBER))
        .unwrap_or_default();
    if arn.is_empty() {
        return Err(Refusal {
            code: "InternalFailure".to_string(),
            message: "the Resource Access Manager control plane answered a created managed \
                      permission without an ARN"
                .to_string(),
        });
    }
    Ok(Created {
        physical_resource_id: Some(arn.clone()),
        attributes: reported_permission_attributes(reported, &arn),
    })
}

/// Apply a changed declaration to the permission the stack created, through
/// `CreatePermissionVersion` — the one call that changes the policy a managed permission that
/// exists carries.
///
/// That call writes a new version of the permission and "it is automatically set as the
/// default version", so a share created naming the permission from here on attaches the policy
/// the template now declares, while a share attached to an earlier version keeps that one —
/// which is what RAM does for a client's own call. The permission's `Name` and its
/// `ResourceType` are not part of it: neither can be changed on a permission that exists,
/// which is why a declaration restating one replaces the resource
/// ([`super::template::replacement_properties`]). Its tags travel separately
/// ([`retag_ram_permission`]).
pub(in crate::state) async fn update_ram_permission(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let arn = resource.physical_resource_id.clone();
    let before = resource.properties.get(POLICY_TEMPLATE_PROPERTY);
    let changed = declared
        .get(POLICY_TEMPLATE_PROPERTY)
        .filter(|after| before != Some(*after));
    let Some(after) = changed else {
        // Nothing of the permission's own configuration changed — a declaration whose only
        // change is its tags reaches here, and the tag set travels on its own.
        let answered = read_ram_permission(ctx, region, &arn).await?;
        return Ok(Created::attributes(reported_permission_attributes(
            answered.as_ref(),
            &arn,
        )));
    };
    let request = serde_json::json!({
        PERMISSION_ARN_MEMBER: arn,
        POLICY_TEMPLATE_MEMBER: policy_template_document(after),
    });
    let answered = call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        CREATE_PERMISSION_VERSION,
        "POST",
        CREATE_PERMISSION_VERSION_URI,
        Some(&request),
    )
    .await?;
    Ok(Created::attributes(reported_permission_attributes(
        answered.get(PERMISSION_MEMBER),
        &arn,
    )))
}

/// Bring the tags of the permission a resource record names to the ones this deployment gives
/// it, through RAM's own `TagResource` and `UntagResource` — which address any of this
/// service's taggable resources by the generic `resourceArn`, this resource's physical id.
pub(in crate::state) async fn retag_ram_permission(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    let Some(permission) = read_ram_permission(ctx, region, &resource.physical_resource_id).await?
    else {
        return Ok(());
    };
    retag_ram_resource(
        ctx,
        region,
        &resource.physical_resource_id,
        &reported_tags(&permission),
        &tags_of(declared, propagated),
    )
    .await
}

/// Delete the customer managed permission a stack created, addressed by the ARN RAM built for
/// it — this resource's physical id and the one handle that call takes. A permission it no
/// longer holds is already in the state the delete asks for.
pub(in crate::state) async fn delete_ram_permission(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let uri = format!(
        "{DELETE_PERMISSION_URI}?{PERMISSION_ARN_MEMBER}={}",
        percent_encoded(physical_resource_id)
    );
    match call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        DELETE_PERMISSION,
        "DELETE",
        &uri,
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == RAM_UNKNOWN_RESOURCE => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The permission's configuration as RAM reports it, for drift detection. One that service no
/// longer holds was deleted.
pub(in crate::state) async fn describe_ram_permission(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(read_ram_permission(ctx, region, physical_resource_id)
        .await?
        .map(|permission| {
            reported_as_properties(&permission, RAM_PERMISSION_REPORTED_PROPERTIES)
        }))
}

/// The member RAM reports a permission's own status in, and the two statuses a permission on
/// the way out is reported under: "`DELETING` — this permission or version is in the process of
/// being deleted" and "`DELETED` — this permission or version is deleted"
/// (`ResourceSharePermissionDetail$status`).
const PERMISSION_STATUS_MEMBER: &str = "status";
const PERMISSION_STATUS_DELETING: &str = "DELETING";

/// What one read of a permission a stack DELETED says about the teardown.
///
/// `DeletePermission` answers with the permission still reported, in the status it is being
/// deleted in — that call's own `permissionStatus` is what it answers — so the permission is
/// still there when the delete answers and the deletion is finished once RAM reports it out of
/// that status. Holding the stack operation open on it is what keeps a client that polls the
/// stack to its terminal status from reading a permission the stack has deleted as one that is
/// still attachable.
pub(in crate::state) async fn ram_permission_removal(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Removal, Refusal> {
    let Some(permission) = read_ram_permission(ctx, region, physical_resource_id).await? else {
        return Ok(Removal::Gone);
    };
    match reported_text(&permission, PERMISSION_STATUS_MEMBER) {
        Some(status) if status == PERMISSION_STATUS_DELETING => Ok(Removal::Pending(status)),
        _ => Ok(Removal::Gone),
    }
}

/// The permission detail RAM holds under `physical_resource_id`, or `None` when it holds none
/// (`UnknownResourceException`, judged on the CODE and never on a message).
async fn read_ram_permission(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({ PERMISSION_ARN_MEMBER: physical_resource_id });
    match call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        GET_PERMISSION,
        "POST",
        GET_PERMISSION_URI,
        Some(&request),
    )
    .await
    {
        Ok(answered) => Ok(answered.get(PERMISSION_MEMBER).cloned()),
        Err(refusal) if refusal.code == RAM_UNKNOWN_RESOURCE => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// Attach the managed permission an `AWS::RAM::PermissionAssociation` declares to the share it
/// declares, in RAM — so a client that deployed the stack reads the attachment back through
/// that service's own `ListPermissionAssociations` and `ListResourceSharePermissions`.
///
/// The declaration IS the request ([`RAM_PERMISSION_ASSOCIATION_MEMBERS`]). The attachment is
/// no resource of that service's own, so there is no identifier to publish: the resource keeps
/// the identity its own declaration composes — the permission and the share it binds — and the
/// type publishes no `Fn::GetAtt` attribute.
pub(in crate::state) async fn associate_ram_share_permission(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, RAM_PERMISSION_ASSOCIATION_MAPPED_PROPERTIES)?;
    let properties = declared_properties(resource);
    let mut request = Map::new();
    copy_members(&properties, RAM_PERMISSION_ASSOCIATION_MEMBERS, &mut request);
    copy_numeric_members(
        &properties,
        RAM_PERMISSION_ASSOCIATION_NUMERIC_MEMBERS,
        &mut request,
    );
    copy_flag_members(
        &properties,
        RAM_PERMISSION_ASSOCIATION_FLAG_MEMBERS,
        &mut request,
    );
    call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        ASSOCIATE_RESOURCE_SHARE_PERMISSION,
        "POST",
        ASSOCIATE_RESOURCE_SHARE_PERMISSION_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    Ok(Created::attributes(BTreeMap::new()))
}

/// Take the attachment an `AWS::RAM::PermissionAssociation` declares away, by the PAIR it
/// binds — which its own declaration states and this resource's identity is composed of. An
/// attachment RAM no longer holds, or a share or permission that is already gone, is already in
/// the state the delete asks for.
pub(in crate::state) async fn disassociate_ram_share_permission(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let permission_arn = declared_scalar(&resource.properties, PERMISSION_ARN_PROPERTY);
    let share_arn = declared_scalar(&resource.properties, RESOURCE_SHARE_ARN_PROPERTY);
    if permission_arn.is_empty() || share_arn.is_empty() {
        // The declaration named no pair at all, so there is no attachment to take away.
        return Ok(());
    }
    detach_share_permission(ctx, region, &share_arn, &permission_arn).await
}

/// The attachment as RAM reports it, for drift detection: the row
/// `ListPermissionAssociations` carries for the permission the declaration names, filtered to
/// the share it names. No row at all is the attachment being gone, which is the `DELETED`
/// drift status.
pub(in crate::state) async fn describe_ram_share_permission(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let permission_arn = declared_scalar(&resource.properties, PERMISSION_ARN_PROPERTY);
    let share_arn = declared_scalar(&resource.properties, RESOURCE_SHARE_ARN_PROPERTY);
    if permission_arn.is_empty() || share_arn.is_empty() {
        return Ok(None);
    }
    let request = serde_json::json!({
        PERMISSION_ARN_MEMBER: permission_arn,
        RESOURCE_SHARE_ARN_MEMBER: share_arn,
    });
    let answered = match call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        LIST_PERMISSION_ASSOCIATIONS,
        "POST",
        LIST_PERMISSION_ASSOCIATIONS_URI,
        Some(&request),
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == RAM_UNKNOWN_RESOURCE => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let attached = answered
        .get(PERMISSIONS_MEMBER)
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter().any(|row| {
                reported_text(row, RESOURCE_SHARE_ARN_MEMBER).as_deref()
                    == Some(share_arn.as_str())
            })
        });
    if !attached {
        return Ok(None);
    }
    Ok(Some(serde_json::json!({
        PERMISSION_ARN_PROPERTY: permission_arn,
        RESOURCE_SHARE_ARN_PROPERTY: share_arn,
    })))
}

/// Attach one managed permission to one share, replacing the share's other attachment for the
/// same resource type where `replace` says so.
async fn attach_share_permission(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    share_arn: &str,
    permission_arn: &str,
    replace: bool,
) -> Result<(), Refusal> {
    let request = serde_json::json!({
        RESOURCE_SHARE_ARN_MEMBER: share_arn,
        PERMISSION_ARN_MEMBER: permission_arn,
        REPLACE_MEMBER: replace,
    });
    call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        ASSOCIATE_RESOURCE_SHARE_PERMISSION,
        "POST",
        ASSOCIATE_RESOURCE_SHARE_PERMISSION_URI,
        Some(&request),
    )
    .await
    .map(|_| ())
}

/// Take one managed permission off one share. A share or permission RAM no longer holds is
/// already in the state the detach asks for, judged on the CODE that service answers for a
/// resource it does not hold.
async fn detach_share_permission(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    share_arn: &str,
    permission_arn: &str,
) -> Result<(), Refusal> {
    let request = serde_json::json!({
        RESOURCE_SHARE_ARN_MEMBER: share_arn,
        PERMISSION_ARN_MEMBER: permission_arn,
    });
    match call_rest_json_named(
        ctx,
        RAM_SIGNING_NAME,
        region,
        DISASSOCIATE_RESOURCE_SHARE_PERMISSION,
        "POST",
        DISASSOCIATE_RESOURCE_SHARE_PERMISSION_URI,
        Some(&request),
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == RAM_UNKNOWN_RESOURCE => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// Bring the tags of one of this service's taggable resources — a share or a permission alike,
/// both addressed by the generic `resourceArn` its tagging calls take — from `held` to
/// `desired`.
///
/// Where the two already agree nothing is called at all ([`tag_delta`]).
async fn retag_ram_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_arn: &str,
    held: &[(String, String)],
    desired: &[(String, String)],
) -> Result<(), Refusal> {
    let (added, removed) = tag_delta(held, desired);
    if !added.is_empty() {
        let request = serde_json::json!({
            RAM_RESOURCE_ARN_MEMBER: resource_arn,
            RAM_TAGS_MEMBER: tags_as_list(&added, LOWER_CASED_TAG),
        });
        call_rest_json_named(
            ctx,
            RAM_SIGNING_NAME,
            region,
            RAM_TAG_RESOURCE,
            "POST",
            RAM_TAG_RESOURCE_URI,
            Some(&request),
        )
        .await?;
    }
    if !removed.is_empty() {
        let request = serde_json::json!({
            RAM_RESOURCE_ARN_MEMBER: resource_arn,
            RAM_TAG_KEYS_MEMBER: tag_keys_as_list(&removed),
        });
        call_rest_json_named(
            ctx,
            RAM_SIGNING_NAME,
            region,
            RAM_UNTAG_RESOURCE,
            "POST",
            RAM_UNTAG_RESOURCE_URI,
            Some(&request),
        )
        .await?;
    }
    Ok(())
}

/// The tags one reported share or permission carries, as the ordered pairs the reconciliation
/// compares: RAM reports them as the `[{key, value}]` list its own `TagList` is
/// ([`LOWER_CASED_TAG`]), which is the spelling this service's tagging calls take as well.
fn reported_tags(reported: &Value) -> Vec<(String, String)> {
    reported
        .get(RAM_TAGS_MEMBER)
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(|tag| {
                    let key = tag.get(LOWER_CASED_TAG.0).and_then(scalar_text)?;
                    if key.is_empty() {
                        return None;
                    }
                    Some((
                        key,
                        tag.get(LOWER_CASED_TAG.1)
                            .and_then(scalar_text)
                            .unwrap_or_default(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The attributes one reported permission gives the resource: the ARN it is addressed by, the
/// version in force, the kind of managed permission it is and whether it is its resource
/// type's default.
///
/// A value the answer does not carry falls back to what a freshly minted customer managed
/// permission has, which is what a create of one answers.
fn reported_permission_attributes(
    permission: Option<&Value>,
    arn: &str,
) -> BTreeMap<String, String> {
    let mut attributes = BTreeMap::new();
    attributes.insert(ARN_ATTRIBUTE.to_string(), arn.to_string());
    attributes.insert(
        VERSION_ATTRIBUTE.to_string(),
        permission
            .and_then(|permission| reported_text(permission, VERSION_MEMBER))
            .unwrap_or_else(|| RAM_FIRST_PERMISSION_VERSION.to_string()),
    );
    attributes.insert(
        PERMISSION_TYPE_ATTRIBUTE.to_string(),
        permission
            .and_then(|permission| reported_text(permission, PERMISSION_TYPE_MEMBER))
            .unwrap_or_else(|| RAM_PERMISSION_TYPE_CUSTOMER_MANAGED.to_string()),
    );
    attributes.insert(
        IS_RESOURCE_TYPE_DEFAULT_ATTRIBUTE.to_string(),
        permission
            .and_then(|permission| permission.get(IS_RESOURCE_TYPE_DEFAULT_MEMBER))
            .and_then(scalar_text)
            .unwrap_or_else(|| RAM_PERMISSION_NOT_RESOURCE_TYPE_DEFAULT.to_string()),
    );
    attributes
}

/// The policy document a declaration states, as the JSON STRING `policyTemplate` takes: "a
/// string in JSON format string that contains the following elements of a resource-based
/// policy" (`CreatePermission$policyTemplate`), where the type declares the document itself.
///
/// A declaration that already states the template as TEXT — which is what a `Ref` to a
/// template parameter resolves to — is carried exactly as it came, so the owning operation's
/// own validation is what judges a string that is no policy rather than this re-encoding it.
fn policy_template_document(declared: &Value) -> Value {
    match declared {
        Value::String(_) => declared.clone(),
        other => serde_json::to_string(other)
            .map(Value::String)
            .unwrap_or_else(|_| other.clone()),
    }
}

/// A resource's declared property document as the map the request is copied out of.
///
/// Takes the stored RECORD rather than a property document, which is what every arm here is
/// handed for a create: the per-module readings of a bare declaration
/// ([`super::redshift_serverless`]'s among them) take the document instead.
fn declared_properties(resource: &StoredResource) -> Map<String, Value> {
    resource
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new)
}
