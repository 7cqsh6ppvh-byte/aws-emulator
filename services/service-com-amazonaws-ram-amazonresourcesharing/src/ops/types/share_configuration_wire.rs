// SPDX-License-Identifier: CC0-1.0

//! The wire form of `ResourceShareConfiguration`, the configuration structure every
//! read and write of a resource share projects beside the share's identity.
//!
//! This shape's schema and codecs are written out by hand instead of derived with
//! `#[smithy_macros::smithy(shape = ...)]`.
//!
//! WHY: the Resource Access Manager endpoint puts a member on every share configuration
//! that this service's model does not declare —
//! `smithy_query(query="shape",shape="ResourceShareConfiguration")` lists
//! `retainSharingOnAccountLeaveOrganization` and no second member — and the derive can
//! emit only the members the shape declares: it refuses a field that corresponds to none.
//! The undeclared member is `exclusiveAccountAccess`, the boolean the configuration
//! reports to say whether the share grants access only inside the account that owns it. A
//! client that branches on it reads nothing where the service always sends a boolean. This
//! is the same workaround, for the same reason, as [`super::resource_type_wire`] and
//! [`super::permission_summary_wire`] are for the members the shareable-resource-type
//! catalog's entries and the managed-permission summaries carry.
//!
//! Everything else mirrors the derive exactly: one member schema per member with the
//! model's member order and `member_index` values, the model's shape ids, and the write
//! and read call per member kind. The undeclared member comes last, so the declared
//! members keep the indices the derive gave them. Constraint traits are deliberately NOT
//! carried: they are read only by the request-path validating walk, and the two members
//! are plain booleans the model constrains in no way, so that walk has nothing to enforce
//! on them.
//!
//! This module is a WORKAROUND and should be deleted once the derive can carry a member
//! the wire has and the model does not. The core-library change that would fix it for
//! every service is filed as
//! `issues/things-that-do-not-work/20261113T090000Z-scaffold-codegen-cannot-emit-a-wire-only-member.md`.
//!
//! The `tests` module at the end of this file pins the schema against the shipped model:
//! a member the model declares and this block dropped, renamed or re-indexed fails there
//! rather than silently changing the wire. The members themselves are asserted on the wire
//! by `tests/all/share_tags_and_configuration.rs` and
//! `tests/all/share_exclusive_account_access.rs`.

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

/// The member name the exclusive-account-access flag of a share configuration travels
/// under, which this service's model does not declare.
pub const WIRE_EXCLUSIVE_ACCOUNT_ACCESS_MEMBER: &str = "exclusiveAccountAccess";

/// The configuration of a resource share, as a read publishes it and a write accepts it.
#[derive(Debug, Clone, Default)]
pub struct ResourceShareConfiguration {
    pub retain_sharing_on_account_leave_organization: Option<bool>,
    /// Whether the share grants access only inside the account that owns it: the member
    /// the wire carries on every configuration and the model does not declare (see the
    /// note above).
    pub exclusive_account_access: Option<bool>,
}

impl ResourceShareConfiguration {
    const M_RETAIN_SHARING_ON_ACCOUNT_LEAVE_ORGANIZATION: ::aws_smithy_schema::Schema =
        member_schema(
            "com.amazonaws.ram#ResourceShareConfiguration$retainSharingOnAccountLeaveOrganization",
            "retainSharingOnAccountLeaveOrganization",
            ::aws_smithy_schema::ShapeType::Boolean,
            0,
        );
    /// The member the model does not declare; see the note at the top of this module.
    const M_EXCLUSIVE_ACCOUNT_ACCESS: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ResourceShareConfiguration$exclusiveAccountAccess",
        WIRE_EXCLUSIVE_ACCOUNT_ACCESS_MEMBER,
        ::aws_smithy_schema::ShapeType::Boolean,
        1,
    );

    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static(
            "com.amazonaws.ram#ResourceShareConfiguration",
            "com.amazonaws.ram",
            "ResourceShareConfiguration",
        ),
        ::aws_smithy_schema::ShapeType::Structure,
        &[
            &Self::M_RETAIN_SHARING_ON_ACCOUNT_LEAVE_ORGANIZATION,
            &Self::M_EXCLUSIVE_ACCOUNT_ACCESS,
        ],
    );
}

pub static RESOURCE_SHARE_CONFIGURATION_SCHEMA: &::aws_smithy_schema::Schema =
    &ResourceShareConfiguration::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for ResourceShareConfiguration {
    fn serialize_members(
        &self,
        s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        if let Some(v) = self.retain_sharing_on_account_leave_organization.as_ref() {
            s.write_boolean(&Self::M_RETAIN_SHARING_ON_ACCOUNT_LEAVE_ORGANIZATION, *v)?;
        }
        if let Some(v) = self.exclusive_account_access.as_ref() {
            s.write_boolean(&Self::M_EXCLUSIVE_ACCOUNT_ACCESS, *v)?;
        }
        Ok(())
    }
}

impl ::aws_smithy_schema_server::DeserializableStruct for ResourceShareConfiguration {
    fn deserialize(
        d: &mut dyn ::aws_smithy_schema::serde::ShapeDeserializer,
    ) -> ::std::result::Result<Self, ::aws_smithy_schema::serde::SerdeError> {
        let mut out = Self::default();
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            match member.member_index() {
                Some(0) => {
                    out.retain_sharing_on_account_leave_organization =
                        Some(d.read_boolean(member)?);
                }
                Some(1) => out.exclusive_account_access = Some(d.read_boolean(member)?),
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
    const LOCAL_NAME: &str = "ResourceShareConfiguration";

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
        let members = ResourceShareConfiguration::SCHEMA.members();
        let names: Vec<String> = members
            .iter()
            .map(|member| member.member_name().unwrap_or("<unnamed>").to_string())
            .collect();
        assert_eq!(
            names.last().map(String::as_str),
            Some(WIRE_EXCLUSIVE_ACCOUNT_ACCESS_MEMBER),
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
                .filter(|name| *name == WIRE_EXCLUSIVE_ACCOUNT_ACCESS_MEMBER)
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
