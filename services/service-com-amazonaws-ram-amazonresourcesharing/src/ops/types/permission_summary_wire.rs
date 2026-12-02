// SPDX-License-Identifier: CC0-1.0

//! The wire form of `ResourceSharePermissionSummary`, the summary every managed-permission
//! read projects one of per permission version it reports.
//!
//! This shape's schema and codecs are written out by hand instead of derived with
//! `#[smithy_macros::smithy(shape = ...)]`.
//!
//! WHY: the Resource Access Manager endpoint puts a member on every permission summary
//! that this service's model does not declare —
//! `smithy_query(query="shape",shape="ResourceSharePermissionSummary")` lists `arn`,
//! `version`, `defaultVersion`, `name`, `resourceType`, `status`, `creationTime`,
//! `lastUpdatedTime`, `isResourceTypeDefault`, `permissionType`, `featureSet`,
//! `permissionTemplateParameters`, `tags` and `resourceOwner` and no fifteenth member —
//! and the derive can emit only the members the shape declares: it refuses a field that
//! corresponds to none. The undeclared member is `restrictToServiceLinkedShares`, the
//! boolean the read reports beside each permission to say whether resources of the type
//! the permission governs can be shared only through the resource shares an Amazon Web
//! Services service creates on an account's behalf. A client that branches on it reads
//! nothing where the service always sends a boolean. This is the same workaround, for the
//! same reason, as [`super::resource_type_wire`] is for the shareable-resource-type
//! catalog's entries, which carry that member too.
//!
//! Everything else mirrors the derive exactly: one member schema per member with the
//! model's member order and `member_index` values, the model's shape ids, the list members'
//! element sub-schemas, and the write and read call per member kind. The undeclared member
//! comes last, so the declared members keep the indices the derive gave them. Constraint
//! traits are deliberately NOT carried: they are read only by the request-path validating
//! walk, and this shape appears in no operation input, so there is nothing here for that
//! walk to enforce.
//!
//! This module is a WORKAROUND and should be deleted once the derive can carry a member
//! the wire has and the model does not. The core-library change that would fix it for
//! every service is filed as
//! `issues/things-that-do-not-work/20261113T090000Z-scaffold-codegen-cannot-emit-a-wire-only-member.md`.
//!
//! The `tests` module at the end of this file pins the schema against the shipped model:
//! a member the model declares and this block dropped, renamed or re-indexed fails there
//! rather than silently changing the wire. The members themselves are asserted on the wire
//! by `tests/all/permission_listing.rs` and
//! `tests/all/published_permission_metadata.rs`.

use super::{PermissionTemplateParameter, Tag};

/// The namespace every shape of this service lives in, and therefore the namespace of
/// every member schema written out below.
const NAMESPACE: &str = "com.amazonaws.ram";

/// One member schema of the hand-written structure below, at `index` in its member list.
const fn member_schema(
    shape_id: &'static str,
    name: &'static str,
    shape_type: ::aws_smithy_schema::ShapeType,
    index: usize,
) -> ::aws_smithy_schema::Schema {
    ::aws_smithy_schema::Schema::new_member(
        ::aws_smithy_schema::ShapeId::from_static(shape_id, NAMESPACE, name),
        shape_type,
        name,
        index,
    )
}

/// The element sub-schema of a list member, which the codec reads the element name off.
///
/// Its shape TYPE is a placeholder, exactly as the derive's own sub-member schema is: the
/// element-name lookup a codec performs does not consult it (the element's real shape is
/// named where the element is written — `write_struct(&Tag::SCHEMA, ..)` below), so the
/// derive emits `String` for every element kind and so does this.
const fn list_element_schema(shape_id: &'static str) -> ::aws_smithy_schema::Schema {
    ::aws_smithy_schema::Schema::new_member(
        ::aws_smithy_schema::ShapeId::from_static(shape_id, NAMESPACE, "member"),
        ::aws_smithy_schema::ShapeType::String,
        "member",
        0,
    )
}

/// The member name the service-linked-share restriction of a managed permission travels
/// under, which this service's model does not declare.
pub const WIRE_PERMISSION_RESTRICT_TO_SERVICE_LINKED_SHARES_MEMBER: &str =
    "restrictToServiceLinkedShares";

/// Information about one version of one RAM managed permission, as a read publishes it.
#[derive(Debug, Clone, Default)]
pub struct ResourceSharePermissionSummary {
    pub arn: Option<String>,
    pub version: Option<String>,
    pub default_version: Option<bool>,
    pub name: Option<String>,
    pub resource_type: Option<String>,
    pub status: Option<String>,
    pub creation_time: Option<::aws_smithy_types::DateTime>,
    pub last_updated_time: Option<::aws_smithy_types::DateTime>,
    pub is_resource_type_default: Option<bool>,
    pub permission_type: Option<String>,
    pub feature_set: Option<String>,
    pub permission_template_parameters: Option<Vec<PermissionTemplateParameter>>,
    pub tags: Option<Vec<Tag>>,
    pub resource_owner: Option<String>,
    /// Whether resources of the type this permission governs can be shared only through
    /// the resource shares an Amazon Web Services service creates on an account's behalf:
    /// the member the wire carries on every summary and the model does not declare (see
    /// the note above).
    pub restrict_to_service_linked_shares: Option<bool>,
}

impl ResourceSharePermissionSummary {
    const M_ARN: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$arn",
        "arn",
        ::aws_smithy_schema::ShapeType::String,
        0,
    );
    const M_VERSION: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$version",
        "version",
        ::aws_smithy_schema::ShapeType::String,
        1,
    );
    const M_DEFAULT_VERSION: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$defaultVersion",
        "defaultVersion",
        ::aws_smithy_schema::ShapeType::Boolean,
        2,
    );
    const M_NAME: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$name",
        "name",
        ::aws_smithy_schema::ShapeType::String,
        3,
    );
    const M_RESOURCE_TYPE: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$resourceType",
        "resourceType",
        ::aws_smithy_schema::ShapeType::String,
        4,
    );
    const M_STATUS: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$status",
        "status",
        ::aws_smithy_schema::ShapeType::String,
        5,
    );
    const M_CREATION_TIME: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$creationTime",
        "creationTime",
        ::aws_smithy_schema::ShapeType::Timestamp,
        6,
    );
    const M_LAST_UPDATED_TIME: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$lastUpdatedTime",
        "lastUpdatedTime",
        ::aws_smithy_schema::ShapeType::Timestamp,
        7,
    );
    const M_IS_RESOURCE_TYPE_DEFAULT: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$isResourceTypeDefault",
        "isResourceTypeDefault",
        ::aws_smithy_schema::ShapeType::Boolean,
        8,
    );
    const M_PERMISSION_TYPE: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$permissionType",
        "permissionType",
        ::aws_smithy_schema::ShapeType::String,
        9,
    );
    const M_FEATURE_SET: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$featureSet",
        "featureSet",
        ::aws_smithy_schema::ShapeType::String,
        10,
    );
    const M_PERMISSION_TEMPLATE_PARAMETERS_MEMBER: ::aws_smithy_schema::Schema =
        list_element_schema(
            "com.amazonaws.ram#ResourceSharePermissionSummary$permissionTemplateParameters$member",
        );
    const M_PERMISSION_TEMPLATE_PARAMETERS: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$permissionTemplateParameters",
        "permissionTemplateParameters",
        ::aws_smithy_schema::ShapeType::List,
        11,
    )
    .with_list_member(&Self::M_PERMISSION_TEMPLATE_PARAMETERS_MEMBER);
    const M_TAGS_MEMBER: ::aws_smithy_schema::Schema =
        list_element_schema("com.amazonaws.ram#ResourceSharePermissionSummary$tags$member");
    const M_TAGS: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$tags",
        "tags",
        ::aws_smithy_schema::ShapeType::List,
        12,
    )
    .with_list_member(&Self::M_TAGS_MEMBER);
    const M_RESOURCE_OWNER: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$resourceOwner",
        "resourceOwner",
        ::aws_smithy_schema::ShapeType::String,
        13,
    );
    /// The member the model does not declare; see the note at the top of this module.
    const M_RESTRICT_TO_SERVICE_LINKED_SHARES: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceSharePermissionSummary$restrictToServiceLinkedShares",
        WIRE_PERMISSION_RESTRICT_TO_SERVICE_LINKED_SHARES_MEMBER,
        ::aws_smithy_schema::ShapeType::Boolean,
        14,
    );

    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static(
            "com.amazonaws.ram#ResourceSharePermissionSummary",
            "com.amazonaws.ram",
            "ResourceSharePermissionSummary",
        ),
        ::aws_smithy_schema::ShapeType::Structure,
        &[
            &Self::M_ARN,
            &Self::M_VERSION,
            &Self::M_DEFAULT_VERSION,
            &Self::M_NAME,
            &Self::M_RESOURCE_TYPE,
            &Self::M_STATUS,
            &Self::M_CREATION_TIME,
            &Self::M_LAST_UPDATED_TIME,
            &Self::M_IS_RESOURCE_TYPE_DEFAULT,
            &Self::M_PERMISSION_TYPE,
            &Self::M_FEATURE_SET,
            &Self::M_PERMISSION_TEMPLATE_PARAMETERS,
            &Self::M_TAGS,
            &Self::M_RESOURCE_OWNER,
            &Self::M_RESTRICT_TO_SERVICE_LINKED_SHARES,
        ],
    );
}

pub static RESOURCE_SHARE_PERMISSION_SUMMARY_SCHEMA: &::aws_smithy_schema::Schema =
    &ResourceSharePermissionSummary::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for ResourceSharePermissionSummary {
    fn serialize_members(
        &self,
        s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        if let Some(v) = self.arn.as_ref() {
            s.write_string(&Self::M_ARN, v.as_str())?;
        }
        if let Some(v) = self.version.as_ref() {
            s.write_string(&Self::M_VERSION, v.as_str())?;
        }
        if let Some(v) = self.default_version.as_ref() {
            s.write_boolean(&Self::M_DEFAULT_VERSION, *v)?;
        }
        if let Some(v) = self.name.as_ref() {
            s.write_string(&Self::M_NAME, v.as_str())?;
        }
        if let Some(v) = self.resource_type.as_ref() {
            s.write_string(&Self::M_RESOURCE_TYPE, v.as_str())?;
        }
        if let Some(v) = self.status.as_ref() {
            s.write_string(&Self::M_STATUS, v.as_str())?;
        }
        if let Some(v) = self.creation_time.as_ref() {
            s.write_timestamp(&Self::M_CREATION_TIME, v)?;
        }
        if let Some(v) = self.last_updated_time.as_ref() {
            s.write_timestamp(&Self::M_LAST_UPDATED_TIME, v)?;
        }
        if let Some(v) = self.is_resource_type_default.as_ref() {
            s.write_boolean(&Self::M_IS_RESOURCE_TYPE_DEFAULT, *v)?;
        }
        if let Some(v) = self.permission_type.as_ref() {
            s.write_string(&Self::M_PERMISSION_TYPE, v.as_str())?;
        }
        if let Some(v) = self.feature_set.as_ref() {
            s.write_string(&Self::M_FEATURE_SET, v.as_str())?;
        }
        if let Some(v) = self.permission_template_parameters.as_ref() {
            s.write_list(&Self::M_PERMISSION_TEMPLATE_PARAMETERS, &|sl| {
                for item in v.iter() {
                    sl.write_struct(&PermissionTemplateParameter::SCHEMA, item)?;
                }
                Ok(())
            })?;
        }
        if let Some(v) = self.tags.as_ref() {
            s.write_list(&Self::M_TAGS, &|sl| {
                for item in v.iter() {
                    sl.write_struct(&Tag::SCHEMA, item)?;
                }
                Ok(())
            })?;
        }
        if let Some(v) = self.resource_owner.as_ref() {
            s.write_string(&Self::M_RESOURCE_OWNER, v.as_str())?;
        }
        if let Some(v) = self.restrict_to_service_linked_shares.as_ref() {
            s.write_boolean(&Self::M_RESTRICT_TO_SERVICE_LINKED_SHARES, *v)?;
        }
        Ok(())
    }
}

impl ::aws_smithy_schema_server::DeserializableStruct for ResourceSharePermissionSummary {
    fn deserialize(
        d: &mut dyn ::aws_smithy_schema::serde::ShapeDeserializer,
    ) -> ::std::result::Result<Self, ::aws_smithy_schema::serde::SerdeError> {
        let mut out = Self::default();
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            match member.member_index() {
                Some(0) => out.arn = Some(d.read_string(member)?),
                Some(1) => out.version = Some(d.read_string(member)?),
                Some(2) => out.default_version = Some(d.read_boolean(member)?),
                Some(3) => out.name = Some(d.read_string(member)?),
                Some(4) => out.resource_type = Some(d.read_string(member)?),
                Some(5) => out.status = Some(d.read_string(member)?),
                Some(6) => out.creation_time = Some(d.read_timestamp(member)?),
                Some(7) => out.last_updated_time = Some(d.read_timestamp(member)?),
                Some(8) => out.is_resource_type_default = Some(d.read_boolean(member)?),
                Some(9) => out.permission_type = Some(d.read_string(member)?),
                Some(10) => out.feature_set = Some(d.read_string(member)?),
                Some(11) => {
                    let mut items: Vec<PermissionTemplateParameter> = Vec::new();
                    d.read_list(member, &mut |dl| {
                        items.push(<PermissionTemplateParameter as
                            ::aws_smithy_schema_server::DeserializableStruct>::deserialize(dl)?);
                        Ok(())
                    })?;
                    out.permission_template_parameters = Some(items);
                }
                Some(12) => {
                    let mut items: Vec<Tag> = Vec::new();
                    d.read_list(member, &mut |dl| {
                        items.push(
                            <Tag as ::aws_smithy_schema_server::DeserializableStruct>::deserialize(
                                dl,
                            )?,
                        );
                        Ok(())
                    })?;
                    out.tags = Some(items);
                }
                Some(13) => out.resource_owner = Some(d.read_string(member)?),
                Some(14) => {
                    out.restrict_to_service_linked_shares = Some(d.read_boolean(member)?);
                }
                _ => {}
            }
            Ok(())
        })?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    //! The hand-written schema above, pinned against the shipped model.
    //!
    //! Hand-written means it can drift from the model, so this is what the derive's own
    //! member walk did for it: a member the model declares and this block dropped or
    //! renamed, and an index that is not the member's position, fail here rather than
    //! silently changing the wire.

    use super::*;

    /// The local name of the shape this module writes out.
    const LOCAL_NAME: &str = "ResourceSharePermissionSummary";

    /// This service's Smithy model, as it ships beside this crate. Read at test time
    /// rather than embedded: it is JSON that no non-test build needs.
    const MODEL_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/com-amazonaws-ram-amazonresourcesharing.json"
    );

    /// The members the MODEL declares for `shape`, sorted — read from the model itself,
    /// so no second hand-kept list of them can go stale.
    fn modelled_members(shape: &str) -> Vec<String> {
        let model = std::fs::read_to_string(MODEL_PATH)
            .expect("the model that generated this crate ships beside it");
        let model: serde_json::Value =
            serde_json::from_str(&model).expect("the model that generated this crate is JSON");
        let mut names: Vec<String> = model["shapes"][format!("{NAMESPACE}#{shape}")]["members"]
            .as_object()
            .unwrap_or_else(|| panic!("the model declares {shape} with members"))
            .keys()
            .cloned()
            .collect();
        names.sort();
        names
    }

    /// The schema carries exactly the members the model declares, plus the one member the
    /// wire carries that the model does not, last; and every member's index is its own
    /// position, which is what the codecs match a wire key by.
    #[test]
    fn the_hand_written_schema_carries_the_modelled_members_plus_the_wire_only_one() {
        let members = ResourceSharePermissionSummary::SCHEMA.members();
        let names: Vec<String> = members
            .iter()
            .map(|member| member.member_name().unwrap_or("<unnamed>").to_string())
            .collect();
        assert_eq!(
            names.last().map(String::as_str),
            Some(WIRE_PERMISSION_RESTRICT_TO_SERVICE_LINKED_SHARES_MEMBER),
            "case {LOCAL_NAME}: the member the model does not declare is carried last, so the \
             declared members keep the indices the derive gave them; got {names:?}"
        );
        let mut declared = names[..names.len() - 1].to_vec();
        declared.sort();
        assert_eq!(
            declared,
            modelled_members(LOCAL_NAME),
            "case {LOCAL_NAME}: the schema must carry exactly the model's members beside the \
             wire-only one, got {names:?}"
        );
        assert_eq!(
            names
                .iter()
                .filter(|name| *name == WIRE_PERMISSION_RESTRICT_TO_SERVICE_LINKED_SHARES_MEMBER)
                .count(),
            1,
            "case {LOCAL_NAME}: the wire-only member is carried once, got {names:?}"
        );
        for (position, member) in members.iter().enumerate() {
            let name = member.member_name().unwrap_or("<unnamed>");
            assert_eq!(
                member.member_index(),
                Some(position),
                "case {LOCAL_NAME}.{name}: member_index must equal the member's position, got {:?}",
                member.member_index()
            );
        }
    }
}
