// SPDX-License-Identifier: CC0-1.0

//! The wire form of `ServiceNameAndResourceType`, the entry `ListResourceTypes`
//! publishes one of per shareable resource type.
//!
//! This shape's schema and codecs are written out by hand instead of derived with
//! `#[smithy_macros::smithy(shape = ...)]`.
//!
//! WHY: the Resource Access Manager endpoint puts a member on every catalog entry that
//! this service's model does not declare —
//! `smithy_query(query="shape",shape="ServiceNameAndResourceType")` lists `resourceType`,
//! `serviceName` and `resourceRegionScope` and no fourth member — and the derive can emit
//! only the members the shape declares: it refuses a field that corresponds to none. The
//! undeclared member is `restrictToServiceLinkedShares`, the boolean the read reports
//! beside each published type to say whether resources of that type can be shared only
//! through the resource shares an Amazon Web Services service creates on an account's
//! behalf. A client that branches on it reads nothing where the service always sends a
//! boolean.
//!
//! Everything else mirrors the derive exactly: one member schema per member with the
//! model's member order and `member_index` values, the model's shape ids, and the write
//! and read call per member kind. The undeclared member comes last, so the declared
//! members keep the indices the derive gave them. Constraint traits are deliberately NOT
//! carried: they are read only by the request-path validating walk, and this shape appears
//! in no operation input, so there is nothing here for that walk to enforce.
//!
//! This module is a WORKAROUND and should be deleted once the derive can carry a member
//! the wire has and the model does not. The core-library change that would fix it for
//! every service is filed as
//! `issues/things-that-do-not-work/20261113T090000Z-scaffold-codegen-cannot-emit-a-wire-only-member.md`.
//!
//! The `tests` module at the end of this file pins the schema against the shipped model:
//! a member the model declares and this block dropped, renamed or re-indexed fails there
//! rather than silently changing the wire. The members themselves are asserted on the wire
//! by `tests/all/resource_type_catalog_entries.rs` and
//! `tests/all/published_shareable_resource_type_entries.rs`.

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

/// The member name the service-linked-share restriction of a published resource type
/// travels under, which this service's model does not declare.
pub const WIRE_RESTRICT_TO_SERVICE_LINKED_SHARES_MEMBER: &str = "restrictToServiceLinkedShares";

/// One entry of the shareable-resource-type catalog, as the read publishes it.
#[derive(Debug, Clone, Default)]
pub struct ServiceNameAndResourceType {
    pub resource_type: Option<String>,
    pub service_name: Option<String>,
    pub resource_region_scope: Option<String>,
    /// Whether resources of this type can be shared only through the resource shares an
    /// Amazon Web Services service creates on an account's behalf: the member the wire
    /// carries on every entry and the model does not declare (see the note above).
    pub restrict_to_service_linked_shares: Option<bool>,
}

impl ServiceNameAndResourceType {
    const M_RESOURCE_TYPE: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ServiceNameAndResourceType$resourceType",
        "resourceType",
        ::aws_smithy_schema::ShapeType::String,
        0,
    );
    const M_SERVICE_NAME: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ServiceNameAndResourceType$serviceName",
        "serviceName",
        ::aws_smithy_schema::ShapeType::String,
        1,
    );
    const M_RESOURCE_REGION_SCOPE: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ServiceNameAndResourceType$resourceRegionScope",
        "resourceRegionScope",
        ::aws_smithy_schema::ShapeType::String,
        2,
    );
    /// The member the model does not declare; see the note at the top of this module.
    const M_RESTRICT_TO_SERVICE_LINKED_SHARES: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#ServiceNameAndResourceType$restrictToServiceLinkedShares",
        WIRE_RESTRICT_TO_SERVICE_LINKED_SHARES_MEMBER,
        ::aws_smithy_schema::ShapeType::Boolean,
        3,
    );

    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static(
            "com.amazonaws.ram#ServiceNameAndResourceType",
            "com.amazonaws.ram",
            "ServiceNameAndResourceType",
        ),
        ::aws_smithy_schema::ShapeType::Structure,
        &[
            &Self::M_RESOURCE_TYPE,
            &Self::M_SERVICE_NAME,
            &Self::M_RESOURCE_REGION_SCOPE,
            &Self::M_RESTRICT_TO_SERVICE_LINKED_SHARES,
        ],
    );
}

pub static SERVICE_NAME_AND_RESOURCE_TYPE_SCHEMA: &::aws_smithy_schema::Schema =
    &ServiceNameAndResourceType::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for ServiceNameAndResourceType {
    fn serialize_members(
        &self,
        s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        if let Some(v) = self.resource_type.as_ref() {
            s.write_string(&Self::M_RESOURCE_TYPE, v.as_str())?;
        }
        if let Some(v) = self.service_name.as_ref() {
            s.write_string(&Self::M_SERVICE_NAME, v.as_str())?;
        }
        if let Some(v) = self.resource_region_scope.as_ref() {
            s.write_string(&Self::M_RESOURCE_REGION_SCOPE, v.as_str())?;
        }
        if let Some(v) = self.restrict_to_service_linked_shares.as_ref() {
            s.write_boolean(&Self::M_RESTRICT_TO_SERVICE_LINKED_SHARES, *v)?;
        }
        Ok(())
    }
}

impl ::aws_smithy_schema_server::DeserializableStruct for ServiceNameAndResourceType {
    fn deserialize(
        d: &mut dyn ::aws_smithy_schema::serde::ShapeDeserializer,
    ) -> ::std::result::Result<Self, ::aws_smithy_schema::serde::SerdeError> {
        let mut out = Self::default();
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            match member.member_index() {
                Some(0) => out.resource_type = Some(d.read_string(member)?),
                Some(1) => out.service_name = Some(d.read_string(member)?),
                Some(2) => out.resource_region_scope = Some(d.read_string(member)?),
                Some(3) => {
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
        let case = "ServiceNameAndResourceType";
        let members = ServiceNameAndResourceType::SCHEMA.members();
        let names: Vec<String> = members
            .iter()
            .map(|member| member.member_name().unwrap_or("<unnamed>").to_string())
            .collect();
        assert_eq!(
            names.last().map(String::as_str),
            Some(WIRE_RESTRICT_TO_SERVICE_LINKED_SHARES_MEMBER),
            "case {case}: the member the model does not declare is carried last, so the \
             declared members keep the indices the derive gave them; got {names:?}"
        );
        let mut declared = names[..names.len() - 1].to_vec();
        declared.sort();
        assert_eq!(
            declared,
            modelled_members(case),
            "case {case}: the schema must carry exactly the model's members beside the \
             wire-only one, got {names:?}"
        );
        assert_eq!(
            names
                .iter()
                .filter(|name| *name == WIRE_RESTRICT_TO_SERVICE_LINKED_SHARES_MEMBER)
                .count(),
            1,
            "case {case}: the wire-only member is carried once, got {names:?}"
        );
        for (position, member) in members.iter().enumerate() {
            let name = member.member_name().unwrap_or("<unnamed>");
            assert_eq!(
                member.member_index(),
                Some(position),
                "case {case}.{name}: member_index must equal the member's position, got {:?}",
                member.member_index()
            );
        }
    }
}
