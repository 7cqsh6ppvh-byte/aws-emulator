// SPDX-License-Identifier: CC0-1.0

//! `AWS::S3Files::FileSystem`, `AWS::S3Files::AccessPoint`,
//! `AWS::S3Files::FileSystemPolicy` and `AWS::S3Files::MountTarget`: the S3 Files estate a
//! stack declares, created in the S3 Files control plane itself.
//!
//! This is the per-type half of provisioning for four resource types, the half
//! [`super::super::provisioner`] holds for every other type this emulator creates; it lives
//! in its own module beside [`super::efs_resources`] for the reason that module records —
//! the catalogue file is far past the length a change to this repository may touch — and is
//! reached through the same seam ([`super::Owner`]).
//!
//! ## Why the resources are really created
//!
//! Every one of them is addressed by an identifier the owning service MINTS, and by nothing
//! else: `CreateFileSystem` answers the `fs-` id and the ARN built on it
//! (`FileSystemId` is
//! `^(arn:aws[-a-z]*:s3files:[0-9a-z-:]+:file-system/fs-[0-9a-f]{17,40}|fs-[0-9a-f]{17,40})$`),
//! `CreateAccessPoint` the `fsap-` id and its ARN, and `CreateMountTarget` the `fsmt-` id.
//! None of the four types declares a NAME at all — a file system's name is the `Name` tag of
//! its own tag set — so a stack that reported one created while nothing created it publishes
//! a handle no call of that service even admits: feeding it to `GetFileSystem` is refused for
//! the member's modelled pattern, no mount target, access point or policy can be put on it,
//! and the stack's own deletion has nothing to delete.
//!
//! ## What each type's identity is
//!
//! A file system's identity is the ARN its create answered, which is what `Ref` returns for
//! that type; an access point's is the `fsap-` id its create assigned, and a mount target's
//! the `fsmt-` id — that service publishes no ARN for a mount target at all. Every member
//! that takes a file system or an access point admits the ARN form beside the bare id. The
//! calls below address the resource by the BARE id all the same ([`bare_file_system_id`],
//! [`bare_access_point_id`]): the id travels in an `@httpLabel`, which carries no path
//! separator, so a value that is an ARN is reduced to the id inside it rather than written
//! into a URI it would restructure. A FILE SYSTEM POLICY's identity is the file system it is
//! on, which is the only thing that addresses one.
//!
//! ## The properties
//!
//! That service's model spells its members in LOWER camel case while a resource type spells
//! the same members with an initial capital, so each declaration is the create's own members
//! re-cased ([`lower_camel_members`]) — with the POSIX identifiers of an access point's user
//! and of its root directory's creation permissions read as the NUMBERS that model types them
//! as, and its octal mode bits as the TEXT its own `^[0-7]{3,4}$` member takes
//! ([`modelled_as`]). `clientToken` is an idempotency token required by two of the creates
//! and is no property of any type, so it is derived from the resource's own computed identity
//! ([`creation_token`]) — stable across reads and across a re-deployment of the same
//! declaration, which is what that member is for.
//!
//! `PutFileSystemPolicy` takes the policy as the TEXT a string member carries, which is the
//! one rendering of a declared document every provider of this layer shares
//! ([`policy_document_text`]).
//!
//! A declared property none of those calls carries is REFUSED rather than dropped
//! ([`refuse_unapplied_properties`]): a resource reported created with less than its
//! declaration asked for is the shallow success these arms exist to avoid.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::{
    applicable_tags, call_rest_json_named, lower_camel, modelled_declaration, percent_encoded,
    policy_document_text, upper_camel, Created, ModelledScalar, Readiness, Refusal, Removal,
};
use crate::state::provisioner::{lower_camel_members, tags_of};
use crate::state::StoredResource;

/// The resource types this module provisions. Visible to the rest of this service's state
/// because more than one module answers about them: the identity in force is the one the
/// owning service minted, the return-value catalogue publishes each type's attributes, and
/// the replacement rules name the properties a resource of one cannot take anew.
pub(in crate::state) const S3FILES_FILE_SYSTEM: &str = "AWS::S3Files::FileSystem";
/// See [`S3FILES_FILE_SYSTEM`].
pub(in crate::state) const S3FILES_ACCESS_POINT: &str = "AWS::S3Files::AccessPoint";
/// See [`S3FILES_FILE_SYSTEM`].
pub(in crate::state) const S3FILES_FILE_SYSTEM_POLICY: &str = "AWS::S3Files::FileSystemPolicy";
/// See [`S3FILES_FILE_SYSTEM`].
pub(in crate::state) const S3FILES_MOUNT_TARGET: &str = "AWS::S3Files::MountTarget";

/// S3 Files' signing name, which is what routes an in-process call to its own handlers (that
/// model's `sigv4Name` and `awsService.endpointPrefix`, both `s3files`). It speaks
/// `restJson1`, so each call below carries the method and URI the called operation's own
/// model declares.
pub(in crate::state) const S3FILES_SIGNING_NAME: &str = "s3files";

/// That service's ARN namespace, which its own model carries as `awsService.arnNamespace`
/// (`s3files`) — the service segment of a file system's and an access point's ARN.
pub(in crate::state) const S3FILES_ARN_NAMESPACE: &str = "s3files";

/// How many lowercase hexadecimal characters the identifier that service mints carries after
/// its prefix: 17, the shortest width every member naming one admits (`fs-[0-9a-f]{17,40}`,
/// `fsap-[0-9a-f]{17,40}`, `fsmt-[0-9a-f]{17,40}`) and the width a `MountTargetId`'s own
/// length bound (22 to 45, for a 5-character prefix) puts the floor at.
pub(in crate::state) const S3FILES_ID_HEX_DIGITS: usize = 17;

/// The segment of a file system's ARN its id stands under, which is also what separates an
/// access point's ARN from the file system it belongs to.
pub(in crate::state) const FILE_SYSTEM_ARN_SEGMENT: &str = "file-system";
/// The segment an access point's id stands under inside its file system's ARN.
pub(in crate::state) const ACCESS_POINT_ARN_SEGMENT: &str = "access-point";

/// The prefixes the identifiers that service mints carry, which are the forms its own members
/// are constrained to (`fs-`, `fsap-` and `fsmt-` followed by hexadecimal digits).
pub(in crate::state) const FILE_SYSTEM_ID_PREFIX: &str = "fs";
/// See [`FILE_SYSTEM_ID_PREFIX`].
pub(in crate::state) const ACCESS_POINT_ID_PREFIX: &str = "fsap";
/// See [`FILE_SYSTEM_ID_PREFIX`].
pub(in crate::state) const MOUNT_TARGET_ID_PREFIX: &str = "fsmt";

/// The ARN of the file system `file_system_id` names, in the form that service's model
/// documents on `CreateFileSystemResponse$fileSystemArn`
/// (`arn:aws:s3files:<region>:<account>:file-system/<fileSystemId>`).
///
/// Built here, beside the arms that provision these types, so the stand-in the naming rules
/// compute and the ARN the owning service answers are the same shape.
pub(in crate::state) fn file_system_arn(region: &str, file_system_id: &str) -> String {
    ::emulator_server::emulator_arn(
        S3FILES_ARN_NAMESPACE,
        region,
        &format!("{FILE_SYSTEM_ARN_SEGMENT}/{file_system_id}"),
    )
}

/// The ARN of the access point `access_point_id` names on the file system `file_system_id`, in
/// the form `AccessPointArn`'s own pattern fixes
/// (`arn:aws:s3files:…:file-system/fs-…/access-point/fsap-…`): an access point's ARN nests
/// inside its file system's.
pub(in crate::state) fn access_point_arn(
    region: &str,
    file_system_id: &str,
    access_point_id: &str,
) -> String {
    ::emulator_server::emulator_arn(
        S3FILES_ARN_NAMESPACE,
        region,
        &format!(
            "{FILE_SYSTEM_ARN_SEGMENT}/{file_system_id}/{ACCESS_POINT_ARN_SEGMENT}/\
             {access_point_id}"
        ),
    )
}

/// The operations this module asks for, by name — stated rather than spelled at each call so
/// the name a refused resource reports and the URI the call was made on cannot drift apart
/// ([`call_rest_json_named`]).
const CREATE_FILE_SYSTEM: &str = "CreateFileSystem";
const GET_FILE_SYSTEM: &str = "GetFileSystem";
const DELETE_FILE_SYSTEM: &str = "DeleteFileSystem";
const CREATE_ACCESS_POINT: &str = "CreateAccessPoint";
const GET_ACCESS_POINT: &str = "GetAccessPoint";
const DELETE_ACCESS_POINT: &str = "DeleteAccessPoint";
const CREATE_MOUNT_TARGET: &str = "CreateMountTarget";
const GET_MOUNT_TARGET: &str = "GetMountTarget";
const UPDATE_MOUNT_TARGET: &str = "UpdateMountTarget";
const DELETE_MOUNT_TARGET: &str = "DeleteMountTarget";
const PUT_FILE_SYSTEM_POLICY: &str = "PutFileSystemPolicy";
const GET_FILE_SYSTEM_POLICY: &str = "GetFileSystemPolicy";
const DELETE_FILE_SYSTEM_POLICY: &str = "DeleteFileSystemPolicy";
const LIST_TAGS_FOR_RESOURCE: &str = "ListTagsForResource";
const TAG_RESOURCE: &str = "TagResource";
const UNTAG_RESOURCE: &str = "UntagResource";

/// The one code that service answers for a resource it does not hold — the modelled 404 of
/// its reads, its writes and its deletes — which is what says a delete has nothing left to
/// remove and a read nothing to report. Judged on the CODE, never on a message.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The lifecycle state that service reports a resource of any of its types ready in, and the
/// ones it reports one that is still coming up in
/// (`smithy_query(query="shape",shape="LifeCycleState")` -> available | creating | deleting |
/// deleted | error | updating | misconfigured).
const LIFE_CYCLE_AVAILABLE: &str = "available";
/// See [`LIFE_CYCLE_AVAILABLE`].
const LIFE_CYCLE_COMING_UP: &[&str] = &["creating", "updating"];

/// The member every one of that service's reads carries its lifecycle state under.
const STATUS_MEMBER: &str = "status";

/// The members the creates answer the identifiers they minted under.
const FILE_SYSTEM_ID_MEMBER: &str = "fileSystemId";
/// See [`FILE_SYSTEM_ID_MEMBER`].
const FILE_SYSTEM_ARN_MEMBER: &str = "fileSystemArn";
/// See [`FILE_SYSTEM_ID_MEMBER`].
const ACCESS_POINT_ID_MEMBER: &str = "accessPointId";
/// See [`FILE_SYSTEM_ID_MEMBER`].
const ACCESS_POINT_ARN_MEMBER: &str = "accessPointArn";
/// See [`FILE_SYSTEM_ID_MEMBER`].
const MOUNT_TARGET_ID_MEMBER: &str = "mountTargetId";
/// The members a mount target's read answers the network placement that service chose under.
const VPC_ID_MEMBER: &str = "vpcId";
/// See [`VPC_ID_MEMBER`].
const NETWORK_INTERFACE_ID_MEMBER: &str = "networkInterfaceId";
/// See [`VPC_ID_MEMBER`].
const AVAILABILITY_ZONE_ID_MEMBER: &str = "availabilityZoneId";

/// The `Fn::GetAtt` attributes the four types publish: a file system's id, ARN and status, an
/// access point's id, ARN and status, and a mount target's id, status and the network
/// placement that service chose for it. (A FILE SYSTEM POLICY publishes none: the only value
/// that identifies one is the file system it is on, which its `Ref` returns.)
///
/// Carried here beside the arms that fill them so the catalogue that computes a stand-in for
/// each ([`crate::state::template::return_values`]) and the create that reports the real
/// value cannot name the same attribute differently.
pub(in crate::state) const FILE_SYSTEM_ID_ATTRIBUTE: &str = "FileSystemId";
/// See [`FILE_SYSTEM_ID_ATTRIBUTE`].
pub(in crate::state) const FILE_SYSTEM_ARN_ATTRIBUTE: &str = "FileSystemArn";
/// See [`FILE_SYSTEM_ID_ATTRIBUTE`].
pub(in crate::state) const ACCESS_POINT_ID_ATTRIBUTE: &str = "AccessPointId";
/// See [`FILE_SYSTEM_ID_ATTRIBUTE`].
pub(in crate::state) const ACCESS_POINT_ARN_ATTRIBUTE: &str = "AccessPointArn";
/// See [`FILE_SYSTEM_ID_ATTRIBUTE`].
pub(in crate::state) const MOUNT_TARGET_ID_ATTRIBUTE: &str = "MountTargetId";
/// See [`FILE_SYSTEM_ID_ATTRIBUTE`].
pub(in crate::state) const STATUS_ATTRIBUTE: &str = "Status";
/// See [`FILE_SYSTEM_ID_ATTRIBUTE`].
pub(in crate::state) const VPC_ID_ATTRIBUTE: &str = "VpcId";
/// See [`FILE_SYSTEM_ID_ATTRIBUTE`].
pub(in crate::state) const NETWORK_INTERFACE_ID_ATTRIBUTE: &str = "NetworkInterfaceId";
/// See [`FILE_SYSTEM_ID_ATTRIBUTE`].
pub(in crate::state) const AVAILABILITY_ZONE_ID_ATTRIBUTE: &str = "AvailabilityZoneId";

/// The member the creates and `TagResource` take a tag list under, and the two names that
/// service's own `Tag` spells a tag's key and value with
/// (`smithy_query(query="shape",shape="Tag")` -> `key`, `value`, both lower case).
const TAGS_MEMBER: &str = "tags";
/// See [`TAGS_MEMBER`].
const TAG_KEY_MEMBER: &str = "key";
/// See [`TAGS_MEMBER`].
const TAG_VALUE_MEMBER: &str = "value";

/// The member the two creates that take one spell their idempotency token with.
const CLIENT_TOKEN_MEMBER: &str = "clientToken";

/// How many characters of the resource's own derived identifier the creation token carries.
/// The member admits 1 to 64 (`ClientToken`, `@length` 1..64), and a derived identifier is
/// already far shorter than that; the bound is applied so a long logical id cannot push the
/// token past what the member takes.
const MAX_CLIENT_TOKEN: usize = 64;

/// The member `PutFileSystemPolicy` takes the policy document under, and the property the
/// type declares it as.
const POLICY_MEMBER: &str = "policy";
/// See [`POLICY_MEMBER`].
const POLICY_PROPERTY: &str = "Policy";

/// The property every type that names the file system it belongs to declares it under.
/// Visible to the rest of this service's state because the return-value catalogue reads it
/// too: an access point's ARN and a policy's identity are both built on the file system the
/// declaration names.
pub(in crate::state) const FILE_SYSTEM_ID_PROPERTY: &str = "FileSystemId";

/// The property a mount target declares the security groups it answers in under, which is the
/// one value of a mount target that service changes in place.
const SECURITY_GROUPS_PROPERTY: &str = "SecurityGroups";
/// See [`SECURITY_GROUPS_PROPERTY`].
const SECURITY_GROUPS_MEMBER: &str = "securityGroups";

/// The code a refusal of this module's own carries for a declaration it cannot act on: the
/// same one every other arm of this layer uses for a property this emulator does not apply.
const NOT_IMPLEMENTED: &str = "NotImplemented";

/// Which of the four types one resource is.
///
/// Visible to the whole of this service's state module because it travels with
/// [`super::Owner`]: the algorithm resolves a type's owner once and passes it back here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::state) enum Kind {
    /// `AWS::S3Files::FileSystem`.
    FileSystem,
    /// `AWS::S3Files::AccessPoint`.
    AccessPoint,
    /// `AWS::S3Files::FileSystemPolicy`.
    FileSystemPolicy,
    /// `AWS::S3Files::MountTarget`.
    MountTarget,
}

/// The kind `resource_type` names, or `None` for a type this module does not own.
pub(super) fn kind_of(resource_type: &str) -> Option<Kind> {
    match resource_type {
        S3FILES_FILE_SYSTEM => Some(Kind::FileSystem),
        S3FILES_ACCESS_POINT => Some(Kind::AccessPoint),
        S3FILES_FILE_SYSTEM_POLICY => Some(Kind::FileSystemPolicy),
        S3FILES_MOUNT_TARGET => Some(Kind::MountTarget),
        _ => None,
    }
}

/// Every property `AWS::S3Files::FileSystem` publishes, which are the members
/// `CreateFileSystem` takes under the same names with an initial capital, less the
/// idempotency token (`smithy_query(query="operation",operation="CreateFileSystem")`). A
/// declared property this list does not carry is one no call here applies, and is refused
/// rather than dropped.
const FILE_SYSTEM_PROPERTIES: &[&str] = &["Bucket", "KmsKeyId", "Prefix", "RoleArn", "Tags"];

/// Those of them that travel as that create's own members, which is all of them bar the tag
/// list the create takes under its own member.
const FILE_SYSTEM_CREATE_MEMBERS: &[&str] = &["Bucket", "KmsKeyId", "Prefix", "RoleArn"];

/// Every property `AWS::S3Files::AccessPoint` publishes, and those of them that travel as
/// `CreateAccessPoint`'s own members.
const ACCESS_POINT_PROPERTIES: &[&str] =
    &["FileSystemId", "PosixUser", "RootDirectory", "Tags"];
/// See [`ACCESS_POINT_PROPERTIES`].
const ACCESS_POINT_CREATE_MEMBERS: &[&str] = &["PosixUser", "RootDirectory"];

/// Every property `AWS::S3Files::FileSystemPolicy` publishes, which are the two members
/// `PutFileSystemPolicy` declares required: the file system the policy is on, and the
/// document itself.
const FILE_SYSTEM_POLICY_PROPERTIES: &[&str] = &["FileSystemId", "Policy"];

/// Every property `AWS::S3Files::MountTarget` publishes, and those of them that travel as
/// `CreateMountTarget`'s own members.
const MOUNT_TARGET_PROPERTIES: &[&str] = &[
    "FileSystemId",
    "IpAddressType",
    "Ipv4Address",
    "Ipv6Address",
    "SecurityGroups",
    "SubnetId",
];
/// See [`MOUNT_TARGET_PROPERTIES`].
const MOUNT_TARGET_CREATE_MEMBERS: &[&str] = &[
    "IpAddressType",
    "Ipv4Address",
    "Ipv6Address",
    "SecurityGroups",
    "SubnetId",
];

/// How the owning model types the members of these declarations that are NOT text: the POSIX
/// identifiers of an access point's user and of its root directory's creation permissions
/// (`smithy_query(query="shape",shape="PosixUser,CreationPermissions")` -> `uid`, `gid`,
/// `secondaryGids`, `ownerUid` and `ownerGid` are all `long`, while `permissions` is a STRING
/// of octal digits — and the resource type publishes every one of them as a string, so the
/// reading has to go both ways).
///
/// Read through the one walk every provisioning arm whose owning model types a member as a
/// number or a boolean shares ([`modelled_declaration`]), so a template that quoted one — or
/// fed it through a `Ref` to a `String` parameter — reaches that service as the type its model
/// declares. The names are the LOWER camel ones, because the walk runs over the re-cased
/// document the request carries.
fn modelled_as(member: &str) -> ModelledScalar {
    match member {
        "uid" | "gid" | "secondaryGids" | "ownerUid" | "ownerGid" => ModelledScalar::Number,
        // The octal mode bits, which that model types as text: a template that wrote them
        // unquoted states the number a `^[0-7]{3,4}$` member takes as its digits.
        "permissions" => ModelledScalar::TextThroughout,
        _ => ModelledScalar::AsWritten,
    }
}

/// The bare `fs-` identifier inside `value`, which may be the id itself or the ARN that
/// carries it.
///
/// Every member of that service's API naming a file system admits both forms, but the id
/// travels in an `@httpLabel` on the calls that address one — a label carries no path
/// separator — so an ARN is reduced to the id inside it rather than written into a URI it
/// would restructure. Visible to the rest of this service's state because the return-value
/// catalogue builds an access point's ARN on the same segment.
pub(in crate::state) fn bare_file_system_id(value: &str) -> &str {
    let after = value
        .split_once(&format!("{FILE_SYSTEM_ARN_SEGMENT}/"))
        .map_or(value, |(_, after)| after);
    after.split('/').next().unwrap_or(after)
}

/// The bare `fsap-` identifier inside `value`, which may be the id itself or the ARN that
/// carries it — the same reading [`bare_file_system_id`] gives a file system's.
pub(in crate::state) fn bare_access_point_id(value: &str) -> &str {
    let after = value
        .split_once(&format!("{ACCESS_POINT_ARN_SEGMENT}/"))
        .map_or(value, |(_, after)| after);
    after.split('/').next().unwrap_or(after)
}

/// Create the resource one of the four declarations asks for, in S3 Files itself — so a
/// client that deployed the stack can pass `!Ref <resource>` straight to that service's own
/// API, and the handle the stack publishes is the one it answered with.
///
/// The identity that service minted REPLACES the stand-in the naming rules computed: it is
/// what `Ref` and the type's identifier attribute resolve to, and what every call of that
/// service on the resource takes.
///
/// `Err` is that service's own refusal — a bucket it will not back a file system with, a file
/// system it does not hold, a subnet it cannot place a mount target in — which is what the
/// resource fails with.
pub(super) async fn create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(&resource.properties, &resource.resource_type, kind)?;
    match kind {
        Kind::FileSystem => create_file_system(ctx, region, resource, propagated).await,
        Kind::AccessPoint => create_access_point(ctx, region, resource, propagated).await,
        Kind::FileSystemPolicy => put_file_system_policy(ctx, region, resource).await,
        Kind::MountTarget => create_mount_target(ctx, region, resource).await,
    }
}

/// Create the file system an `AWS::S3Files::FileSystem` declares.
///
/// The create carries its own members, the tags the declaration and CloudFormation give the
/// resource, and the idempotency token this resource's identity derives
/// ([`creation_token`]). What the stack publishes is the ARN that service answered — the
/// identity this type's `Ref` returns — with the id inside it and the status it reported
/// beside it.
async fn create_file_system(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let mut request = declared_members(&resource.properties, FILE_SYSTEM_CREATE_MEMBERS)?;
    request.insert(
        CLIENT_TOKEN_MEMBER.to_string(),
        Value::String(creation_token(resource)),
    );
    let tags = declared_and_propagated_tags(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert(TAGS_MEMBER.to_string(), tag_list(&tags));
    }
    let answered = call(
        ctx,
        region,
        CREATE_FILE_SYSTEM,
        "PUT",
        "/file-systems",
        Some(&Value::Object(request)),
    )
    .await?;
    let file_system_id =
        answered_identifier(&answered, FILE_SYSTEM_ID_MEMBER, CREATE_FILE_SYSTEM)?;
    let file_system_arn =
        answered_identifier(&answered, FILE_SYSTEM_ARN_MEMBER, CREATE_FILE_SYSTEM)?;
    let mut attributes = BTreeMap::new();
    attributes.insert(FILE_SYSTEM_ID_ATTRIBUTE.to_string(), file_system_id);
    attributes.insert(
        FILE_SYSTEM_ARN_ATTRIBUTE.to_string(),
        file_system_arn.clone(),
    );
    if let Some(status) = reported_text(&answered, STATUS_MEMBER) {
        attributes.insert(STATUS_ATTRIBUTE.to_string(), status);
    }
    Ok(Created {
        physical_resource_id: Some(file_system_arn),
        attributes,
    })
}

/// Create the access point an `AWS::S3Files::AccessPoint` declares.
///
/// `clientToken` is required by the create and is no property of the type, so the declaration
/// has this resource's own derived token ([`creation_token`]): a re-deployment of the same
/// declaration is then the same create, which is what the member is for.
///
/// This type's identity is the `fsap-` id that service assigned — what its `Ref` returns —
/// with the ARN built on it published beside it, where a FILE SYSTEM's identity is its ARN.
async fn create_access_point(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    let mut request = declared_members(&resource.properties, ACCESS_POINT_CREATE_MEMBERS)?;
    request.insert(
        FILE_SYSTEM_ID_MEMBER.to_string(),
        Value::String(declared_file_system_id(&resource.properties, &resource.resource_type)?),
    );
    request.insert(
        CLIENT_TOKEN_MEMBER.to_string(),
        Value::String(creation_token(resource)),
    );
    let tags = declared_and_propagated_tags(&resource.properties, propagated);
    if !tags.is_empty() {
        request.insert(TAGS_MEMBER.to_string(), tag_list(&tags));
    }
    let answered = call(
        ctx,
        region,
        CREATE_ACCESS_POINT,
        "PUT",
        "/access-points",
        Some(&Value::Object(request)),
    )
    .await?;
    let access_point_id =
        answered_identifier(&answered, ACCESS_POINT_ID_MEMBER, CREATE_ACCESS_POINT)?;
    let access_point_arn =
        answered_identifier(&answered, ACCESS_POINT_ARN_MEMBER, CREATE_ACCESS_POINT)?;
    let mut attributes = BTreeMap::new();
    attributes.insert(
        ACCESS_POINT_ID_ATTRIBUTE.to_string(),
        access_point_id.clone(),
    );
    attributes.insert(ACCESS_POINT_ARN_ATTRIBUTE.to_string(), access_point_arn);
    if let Some(status) = reported_text(&answered, STATUS_MEMBER) {
        attributes.insert(STATUS_ATTRIBUTE.to_string(), status);
    }
    Ok(Created {
        physical_resource_id: Some(access_point_id),
        attributes,
    })
}

/// Create the mount target an `AWS::S3Files::MountTarget` declares.
///
/// The address, the network interface and the VPC are that service's to choose inside the
/// declared subnet, so what the stack publishes for them is what the create answered, under
/// the `fsmt-` id that service minted as the resource's identity.
async fn create_mount_target(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    let mut request = declared_members(&resource.properties, MOUNT_TARGET_CREATE_MEMBERS)?;
    request.insert(
        FILE_SYSTEM_ID_MEMBER.to_string(),
        Value::String(declared_file_system_id(&resource.properties, &resource.resource_type)?),
    );
    let answered = call(
        ctx,
        region,
        CREATE_MOUNT_TARGET,
        "PUT",
        "/mount-targets",
        Some(&Value::Object(request)),
    )
    .await?;
    let mount_target_id =
        answered_identifier(&answered, MOUNT_TARGET_ID_MEMBER, CREATE_MOUNT_TARGET)?;
    Ok(Created {
        physical_resource_id: Some(mount_target_id.clone()),
        attributes: mount_target_attributes(&answered, &mount_target_id),
    })
}

/// The attributes an `AWS::S3Files::MountTarget` publishes, read off one of that service's
/// own answers about the mount target: the id it minted, the status it reports and the
/// network placement it chose.
fn mount_target_attributes(answered: &Value, mount_target_id: &str) -> BTreeMap<String, String> {
    let mut attributes = BTreeMap::new();
    attributes.insert(
        MOUNT_TARGET_ID_ATTRIBUTE.to_string(),
        mount_target_id.to_string(),
    );
    for (attribute, member) in [
        (AVAILABILITY_ZONE_ID_ATTRIBUTE, AVAILABILITY_ZONE_ID_MEMBER),
        (NETWORK_INTERFACE_ID_ATTRIBUTE, NETWORK_INTERFACE_ID_MEMBER),
        (STATUS_ATTRIBUTE, STATUS_MEMBER),
        (VPC_ID_ATTRIBUTE, VPC_ID_MEMBER),
    ] {
        if let Some(reported) = reported_text(answered, member) {
            attributes.insert(attribute.to_string(), reported);
        }
    }
    attributes
}

/// Put the policy an `AWS::S3Files::FileSystemPolicy` declares on its file system, which is
/// that type's whole deployment: `PutFileSystemPolicy` "Creates or replaces the IAM resource
/// policy for an S3 File System", so the one call is this type's create and its update alike.
///
/// The resource's identity is the file system the policy is on — the only value that addresses
/// one, and one the DECLARATION itself states rather than anything that service assigns — so
/// the handle the naming rules already computed for it stands, and nothing is published for a
/// type whose `Ref` returns that file system and which publishes no attribute of its own.
async fn put_file_system_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    let file_system_id =
        declared_file_system_id(&resource.properties, &resource.resource_type)?;
    let policy = resource
        .properties
        .get(POLICY_PROPERTY)
        .filter(|value| !value.is_null())
        .ok_or_else(|| Refusal {
            code: NOT_IMPLEMENTED.to_string(),
            message: format!(
                "{} declares no {POLICY_PROPERTY}",
                resource.resource_type
            ),
        })?;
    let request = serde_json::json!({ POLICY_MEMBER: policy_document_text(policy) });
    call(
        ctx,
        region,
        PUT_FILE_SYSTEM_POLICY,
        "PUT",
        &format!("/file-systems/{}/policy", percent_encoded(&file_system_id)),
        Some(&request),
    )
    .await?;
    Ok(Created::default())
}

/// Whether S3 Files reports the created resource ready.
///
/// Each of the three creates that mint a resource answers it `creating`, in which that
/// service serves no mount — and refuses a mount target or an access point on a file system
/// that is not `available` — so this asks rather than assumes: `available` is ready,
/// `creating` and `updating` are states a new resource comes out of, and every other state is
/// one no wait brings it out of (a resource that failed, one being torn down out of this
/// stack's reach, one that service no longer holds at all).
///
/// A FILE SYSTEM POLICY is in force the moment its put answers: it is a document on a file
/// system rather than a resource with a lifecycle of its own, and that service reports no
/// state for one.
pub(super) async fn readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
) -> Result<Readiness, Refusal> {
    if kind == Kind::FileSystemPolicy {
        return Ok(Readiness::Ready);
    }
    let Some(read) = read(ctx, region, kind, physical_resource_id).await? else {
        return Ok(Readiness::Failed(format!(
            "S3 Files holds no {} {physical_resource_id}",
            resource_noun(kind)
        )));
    };
    let status = reported_text(&read, STATUS_MEMBER).unwrap_or_default();
    if status == LIFE_CYCLE_AVAILABLE {
        return Ok(Readiness::Ready);
    }
    if LIFE_CYCLE_COMING_UP.contains(&status.as_str()) {
        return Ok(Readiness::Pending(status));
    }
    Ok(Readiness::Failed(format!(
        "S3 Files reports the {} {physical_resource_id} in status {status}",
        resource_noun(kind)
    )))
}

/// The attributes S3 Files publishes for a resource it now reports available.
///
/// Each create answers every published return value of its own type except the STATUS, which
/// is the status the resource was created in — so the status is read again once that service
/// reports the resource up, and every other value the resource already carries.
pub(super) async fn ready_attributes(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
) -> Result<BTreeMap<String, String>, Refusal> {
    if kind == Kind::FileSystemPolicy {
        return Ok(BTreeMap::new());
    }
    let Some(read) = read(ctx, region, kind, physical_resource_id).await? else {
        return Ok(BTreeMap::new());
    };
    let mut attributes = BTreeMap::new();
    if let Some(status) = reported_text(&read, STATUS_MEMBER) {
        attributes.insert(STATUS_ATTRIBUTE.to_string(), status);
    }
    Ok(attributes)
}

/// Whether S3 Files has finished removing a deleted resource.
///
/// Each of its deletes takes the resource away as it answers — a read of the handle then
/// answers the modelled 404 — so nothing waits for any of them.
pub(super) fn removal() -> Removal {
    Removal::Gone
}

/// Apply a CHANGED declaration to the resource the stack already has, through the call S3
/// Files publishes for changing it — so the resource keeps the identity that service minted
/// and nothing is replaced.
///
/// `Ok(None)` is a change no call of that service can make, which is reported as not applied
/// rather than as a success that dropped the caller's change: a FILE SYSTEM is immutable
/// beside its tags (`CreateFileSystem` is the only call that takes a bucket, a prefix, a key
/// or a role, and that service publishes no update of one), and so is an ACCESS POINT
/// (`CreateAccessPoint` is the only call that takes a POSIX user or a root directory). A
/// MOUNT TARGET takes its security groups anew, and a FILE SYSTEM POLICY its whole document.
pub(super) async fn update(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    // The DECLARED document, not the record's: by the time this is reached the resource
    // carries the properties it was CREATED with, so a property the new declaration
    // introduces is only in `declared`.
    refuse_unapplied_properties(declared, &resource.resource_type, kind)?;
    match kind {
        // Every property of either beside its tags is create-only, and the tag set one is to
        // end up carrying is reconciled by its own arm ([`retag`]).
        Kind::FileSystem | Kind::AccessPoint => Ok(None),
        Kind::FileSystemPolicy => {
            let restated = StoredResource {
                properties: declared.clone(),
                ..resource.clone()
            };
            put_file_system_policy(ctx, region, &restated)
                .await
                .map(Some)
        }
        Kind::MountTarget => update_mount_target(ctx, region, resource, declared).await,
    }
}

/// Apply a changed mount-target declaration: the security groups in effect, which is the one
/// value of a mount target S3 Files changes in place (`UpdateMountTarget` — "Updates the mount
/// target resource, specifically security group configurations"). Every other property is
/// create-only and replaces the resource instead.
///
/// `Ok(None)` is a declaration that DROPS the set: that call declares the member required, so
/// there is no request it could make for a mount target that is to carry no declared set.
async fn update_mount_target(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let Some(groups) = declared
        .get(SECURITY_GROUPS_PROPERTY)
        .filter(|value| !value.is_null())
    else {
        return Ok(None);
    };
    let mount_target_id = resource.physical_resource_id.clone();
    let request = serde_json::json!({ SECURITY_GROUPS_MEMBER: groups.clone() });
    let answered = call(
        ctx,
        region,
        UPDATE_MOUNT_TARGET,
        "PUT",
        &format!("/mount-targets/{}", percent_encoded(&mount_target_id)),
        Some(&request),
    )
    .await?;
    Ok(Some(Created::attributes(mount_target_attributes(
        &answered,
        &mount_target_id,
    ))))
}

/// Bring the tag set of a file system or an access point that ALREADY EXISTS into line with
/// what the deployment now asks for, through that service's own `TagResource` and
/// `UntagResource`.
///
/// The creates' `tags` member applies to the resource that call creates and to no resource
/// that already exists, and no other call of that service carries a tag — so this is where
/// the set a resource is to end up carrying is reconciled. Read from that service's own
/// `ListTagsForResource` rather than from the stack's record, so the set the resource ends up
/// with is the declared one whatever else touched it.
///
/// A MOUNT TARGET and a FILE SYSTEM POLICY are not taggable at all: neither type publishes a
/// tag property, and the `ResourceId` of those calls admits only a file system and an access
/// point (`^(arn:aws[-a-z]*:s3files:…|fs(ap)?-[0-9a-f]{17,40})$`).
pub(super) async fn retag(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    if !matches!(kind, Kind::FileSystem | Kind::AccessPoint) {
        return Ok(());
    }
    let resource_id = tagged_resource_id(kind, &resource.physical_resource_id);
    let wanted = declared_and_propagated_tags(declared, propagated);
    let held = match listed_tags(ctx, region, &resource_id).await? {
        Some(held) => held,
        // That service no longer holds the resource, so there is no tag set to reconcile.
        None => return Ok(()),
    };
    let removed: Vec<String> = held
        .keys()
        .filter(|key| !wanted.iter().any(|(wanted, _)| wanted == *key))
        .cloned()
        .collect();
    let added: Vec<(String, String)> = wanted
        .iter()
        .filter(|(key, value)| held.get(key) != Some(value))
        .cloned()
        .collect();
    if !removed.is_empty() {
        let keys = removed
            .iter()
            .map(|key| format!("tagKeys={}", percent_encoded(key)))
            .collect::<Vec<String>>()
            .join("&");
        call(
            ctx,
            region,
            UNTAG_RESOURCE,
            "DELETE",
            &format!(
                "/resource-tags/{}?{keys}",
                percent_encoded(&resource_id)
            ),
            None,
        )
        .await?;
    }
    if !added.is_empty() {
        let request = serde_json::json!({ TAGS_MEMBER: tag_list(&added) });
        call(
            ctx,
            region,
            TAG_RESOURCE,
            "POST",
            &format!("/resource-tags/{}", percent_encoded(&resource_id)),
            Some(&request),
        )
        .await?;
    }
    Ok(())
}

/// Delete the resource a stack created, addressed by the identifier S3 Files minted for it —
/// and, for a FILE SYSTEM POLICY, by taking the document off the file system it was put on,
/// which is what removing that resource from the stack asks for.
///
/// A resource that service no longer holds is already in the state the delete asks for, judged
/// on the one not-found CODE its deletes answer and never on a message.
pub(super) async fn delete(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let identifier = resource.physical_resource_id.clone();
    let (operation, uri) = match kind {
        Kind::FileSystem => (
            DELETE_FILE_SYSTEM,
            format!(
                "/file-systems/{}",
                percent_encoded(bare_file_system_id(&identifier))
            ),
        ),
        Kind::AccessPoint => (
            DELETE_ACCESS_POINT,
            format!(
                "/access-points/{}",
                percent_encoded(bare_access_point_id(&identifier))
            ),
        ),
        Kind::FileSystemPolicy => (
            DELETE_FILE_SYSTEM_POLICY,
            format!(
                "/file-systems/{}/policy",
                percent_encoded(bare_file_system_id(&identifier))
            ),
        ),
        Kind::MountTarget => (
            DELETE_MOUNT_TARGET,
            format!("/mount-targets/{}", percent_encoded(&identifier)),
        ),
    };
    match call(ctx, region, operation, "DELETE", &uri, None).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The resource's configuration as S3 Files reports it, for drift detection.
///
/// Every read that service answers carries the create's own members under those same names in
/// LOWER camel case, so the answer maps onto the property vocabulary by upper-casing each
/// member's initial ([`reported_configuration`]). A resource that service no longer holds was
/// deleted, which is what `None` says ([`super::ActualConfiguration::read`]).
pub(super) async fn actual_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let Some(read) = read(ctx, region, kind, &resource.physical_resource_id).await? else {
        return Ok(None);
    };
    Ok(Some(reported_configuration(kind, &read)))
}

/// The declaration S3 Files' own read reports back, in the property vocabulary: each
/// published property whose member the answer carries, under the property's own name, with
/// every member name INSIDE it upper-cased the same way — so a file system's and an access
/// point's `[{key, value}]` tag list reads back as the `[{Key, Value}]` a template declares.
fn reported_configuration(kind: Kind, read: &Value) -> Value {
    let mut configuration = Map::new();
    for property in reported_properties(kind) {
        let member = lower_camel(property);
        if let Some(value) = read.get(&member) {
            configuration.insert((*property).to_string(), reported_value(value));
        }
    }
    Value::Object(configuration)
}

/// One member of an answer read back in the property vocabulary: a structure's own members
/// are upper-cased the same way the property that holds it is, so what comes back reads as
/// the document the template declared.
fn reported_value(value: &Value) -> Value {
    match value {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .map(|(name, nested)| (upper_camel(name), reported_value(nested)))
                .collect(),
        ),
        Value::Array(entries) => Value::Array(entries.iter().map(reported_value).collect()),
        scalar => scalar.clone(),
    }
}

/// The properties one of these resources' reads reports back, which are the ones its own
/// create took. A FILE SYSTEM POLICY's read answers the file system and the document, which
/// are exactly its two properties.
fn reported_properties(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::FileSystem => FILE_SYSTEM_PROPERTIES,
        Kind::AccessPoint => ACCESS_POINT_PROPERTIES,
        Kind::FileSystemPolicy => FILE_SYSTEM_POLICY_PROPERTIES,
        Kind::MountTarget => MOUNT_TARGET_PROPERTIES,
    }
}

/// The resource as S3 Files' own read of it reports it, or `None` for one that service no
/// longer holds.
///
/// Each read is that service's per-resource GET, addressed by the bare identifier inside the
/// handle the stack holds.
async fn read(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    identifier: &str,
) -> Result<Option<Value>, Refusal> {
    let (operation, uri) = match kind {
        Kind::FileSystem => (
            GET_FILE_SYSTEM,
            format!(
                "/file-systems/{}",
                percent_encoded(bare_file_system_id(identifier))
            ),
        ),
        Kind::AccessPoint => (
            GET_ACCESS_POINT,
            format!(
                "/access-points/{}",
                percent_encoded(bare_access_point_id(identifier))
            ),
        ),
        Kind::FileSystemPolicy => (
            GET_FILE_SYSTEM_POLICY,
            format!(
                "/file-systems/{}/policy",
                percent_encoded(bare_file_system_id(identifier))
            ),
        ),
        Kind::MountTarget => (
            GET_MOUNT_TARGET,
            format!("/mount-targets/{}", percent_encoded(identifier)),
        ),
    };
    match call(ctx, region, operation, "GET", &uri, None).await {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The tag set S3 Files reports for `resource_id`, keyed by tag key, or `None` for a resource
/// that service no longer holds.
async fn listed_tags(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_id: &str,
) -> Result<Option<BTreeMap<String, String>>, Refusal> {
    match call(
        ctx,
        region,
        LIST_TAGS_FOR_RESOURCE,
        "GET",
        &format!("/resource-tags/{}", percent_encoded(resource_id)),
        None,
    )
    .await
    {
        Ok(answered) => Ok(Some(
            answered
                .get(TAGS_MEMBER)
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|tag| {
                    let key = tag.get(TAG_KEY_MEMBER).and_then(Value::as_str)?;
                    let value = tag
                        .get(TAG_VALUE_MEMBER)
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    Some((key.to_string(), value.to_string()))
                })
                .collect(),
        )),
        Err(refusal) if refusal.code == RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// One call to S3 Files on the `restJson1` wire its model declares, named as the operation it
/// is ([`call_rest_json_named`]) so a refusal a failed resource carries is the one that
/// service's own SDK would raise.
///
/// The refusal travels exactly as that service worded it: its resource providers report its
/// own message ([`super::Owner::handler_message`]), so nothing is added around it here either.
async fn call(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    method: &'static str,
    uri: &str,
    body: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json_named(ctx, S3FILES_SIGNING_NAME, region, operation, method, uri, body).await
}

/// The members of `members` a declaration states, as the request carries them: the property is
/// the member with its initial letter upper-cased, so each value goes through under the
/// member's own name with every member name INSIDE it re-cased the same way
/// ([`lower_camel_members`]) and read as the types the owning model declares them as
/// ([`modelled_as`]). A property declared as `null` states no value at all, so it is left out
/// rather than sent as a null member.
fn declared_members(
    properties: &Value,
    members: &[&str],
) -> Result<Map<String, Value>, Refusal> {
    let mut request = Map::new();
    for property in members {
        let Some(value) = properties.get(*property).filter(|value| !value.is_null()) else {
            continue;
        };
        let member = lower_camel(property);
        let recased = lower_camel_members(value, 0)?;
        request.insert(
            member.clone(),
            modelled_declaration(&member, &recased, &modelled_as),
        );
    }
    Ok(request)
}

/// The bare file-system id the declaration of an access point, a mount target or a policy
/// names its file system by — the handle the stack published for that file system, which is
/// its ARN, reduced to the id the calls addressing one take ([`bare_file_system_id`]).
///
/// A declaration stating none is refused rather than sent without it: the member is required
/// by every one of those calls, so a resource reported created without it would be one nothing
/// created.
fn declared_file_system_id(properties: &Value, resource_type: &str) -> Result<String, Refusal> {
    properties
        .get(FILE_SYSTEM_ID_PROPERTY)
        .and_then(Value::as_str)
        .filter(|declared| !declared.is_empty())
        .map(|declared| bare_file_system_id(declared).to_string())
        .ok_or_else(|| Refusal {
            code: NOT_IMPLEMENTED.to_string(),
            message: format!("{resource_type} declares no {FILE_SYSTEM_ID_PROPERTY}"),
        })
}

/// The identifier that service's tagging calls address a file system or an access point by:
/// the `ResourceId` member admits the ARN and the bare id alike, and the id travels in an
/// `@httpLabel`, so the bare one is what is written into the URI.
fn tagged_resource_id(kind: Kind, physical_resource_id: &str) -> String {
    match kind {
        Kind::AccessPoint => bare_access_point_id(physical_resource_id).to_string(),
        _ => bare_file_system_id(physical_resource_id).to_string(),
    }
}

/// One tag set as the `[{key, value}]` list that service's own `Tag` spells
/// (`smithy_query(query="shape",shape="Tag")`), which is not the `[{Key, Value}]` most AWS
/// models use.
fn tag_list(tags: &[(String, String)]) -> Value {
    Value::Array(
        tags.iter()
            .map(|(key, value)| {
                serde_json::json!({ TAG_KEY_MEMBER: key, TAG_VALUE_MEMBER: value })
            })
            .collect(),
    )
}

/// The tags one of these resources is created with: the ones its own declaration asks for and
/// the ones CloudFormation propagates to the resource — less the keys in AWS's reserved
/// namespace, which that service refuses on every call that takes a tag set ("The tag key
/// can't start with `aws:`").
///
/// The merge itself is [`tags_of`], the one place that rule is written.
fn declared_and_propagated_tags(
    properties: &Value,
    propagated: &[(String, String)],
) -> Vec<(String, String)> {
    applicable_tags(&tags_of(properties, propagated))
}

/// The idempotency token the create of a file system or an access point is made under: the
/// identifier inside the identity CloudFormation computed for this resource, which is a
/// function of the stack and the logical id — so the same declaration deployed again is the
/// same create, and two resources of one stack never share a token.
///
/// The computed identity of these two types is an ARN, whose own leading segments are the same
/// for every resource of the account and Region; the identifier it ENDS in is what tells two
/// resources apart, so that is what the token carries.
fn creation_token(resource: &StoredResource) -> String {
    let derived = resource
        .physical_resource_id
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let token: String = derived.chars().take(MAX_CLIENT_TOKEN).collect();
    if token.is_empty() {
        return resource
            .logical_id
            .chars()
            .take(MAX_CLIENT_TOKEN)
            .collect();
    }
    token
}

/// The identifier S3 Files minted for the resource it answered with.
///
/// An answer carrying none would leave no handle a client could call that service with and
/// nothing for the stack to publish, so it is a failed create rather than a created resource.
fn answered_identifier(
    answered: &Value,
    member: &str,
    operation: &str,
) -> Result<String, Refusal> {
    reported_text(answered, member).ok_or_else(|| Refusal {
        code: "InternalFailure".to_string(),
        message: format!("S3 Files answered {operation} without a {member}"),
    })
}

/// One text member of an answer, or `None` where that service reported none.
fn reported_text(answered: &Value, member: &str) -> Option<String> {
    answered
        .get(member)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// What one of the four resources is CALLED in a sentence about it, for the reports a
/// readiness answer words.
fn resource_noun(kind: Kind) -> &'static str {
    match kind {
        Kind::FileSystem => "file system",
        Kind::AccessPoint => "access point",
        Kind::FileSystemPolicy => "file system policy",
        Kind::MountTarget => "mount target",
    }
}

/// The refusal for the declared properties this module does not apply, naming EVERY one of
/// them: refusing is what keeps a resource from being reported as created — or as updated —
/// with less than its declaration asked for, and naming them all means one deployment tells
/// the caller about every property rather than one per attempt.
fn refuse_unapplied_properties(
    properties: &Value,
    resource_type: &str,
    kind: Kind,
) -> Result<(), Refusal> {
    let Value::Object(properties) = properties else {
        return Ok(());
    };
    let published = reported_properties(kind);
    let unapplied: BTreeSet<&str> = properties
        .keys()
        .map(String::as_str)
        .filter(|property| !published.contains(property))
        .collect();
    if unapplied.is_empty() {
        return Ok(());
    }
    let named = unapplied.iter().copied().collect::<Vec<&str>>().join(", ");
    let noun = if unapplied.len() == 1 {
        "property"
    } else {
        "properties"
    };
    Err(Refusal {
        code: NOT_IMPLEMENTED.to_string(),
        message: format!("this emulator does not apply the {named} {noun} of {resource_type}"),
    })
}

#[cfg(test)]
mod tests;
