// SPDX-License-Identifier: CC0-1.0

//! The wire form of `TagResourceResponse` and `UntagResourceResponse`, the bodies the
//! two tagging mutations answer with.
//!
//! These shapes' schemas and codecs are written out by hand instead of derived with
//! `#[smithy_macros::smithy(shape = ...)]`.
//!
//! WHY: the Resource Access Manager endpoint reports what a tagging call CHANGED, and
//! this service's model declares neither response with a member to carry it —
//! `smithy_query(query="shape",shape="TagResourceResponse,UntagResourceResponse")` lists
//! no members at all — and the derive can emit only the members the shape declares: it
//! refuses a field that corresponds to none. The undeclared members are `tagsCreated` on
//! the tag response, the pairs the call attached, and `deletedTags` on the untag
//! response, the keys it detached. A client that confirms a tagging call by reading them
//! — to tell the tags it created from the tags that were already there, or to log exactly
//! which of the keys it named were removed — reads nothing where the service always sends
//! a list. This is the same workaround, for the same reason, as
//! [`super::permission_summary_wire`] and [`super::resource_type_wire`] are for the
//! wire-only member of a permission summary and of a catalog entry.
//!
//! These two bodies also name the structure of each entry they carry, in a `__type`
//! member holding the local name of the tag shape, which is the one place in this
//! service where a success body carries a member that is not a modelled one: the tag
//! pairs a resource's own state reports (`ResourceShare$tags`) carry the modelled pair
//! alone. So the entry of a tagging report is its own wire shape, [`ReportedTag`], rather
//! than the modelled `Tag` the rest of the service serializes.
//!
//! Everything else mirrors the derive exactly: one member schema per member, the model's
//! shape ids, the list members' element sub-schemas, and the write call per member kind.
//! Constraint traits are deliberately NOT carried: they are read only by the request-path
//! validating walk, and neither shape appears in an operation input, so there is nothing
//! here for that walk to enforce.
//!
//! This module is a WORKAROUND and should be deleted once the derive can carry a member
//! the wire has and the model does not. The core-library change that would fix it for
//! every service is filed as
//! `issues/things-that-do-not-work/20261113T090000Z-scaffold-codegen-cannot-emit-a-wire-only-member.md`.
//!
//! The `tests` module at the end of this file pins both schemas against the shipped
//! model: a member the model grows and these blocks do not carry fails there rather than
//! silently changing the wire. The members themselves are asserted on the wire by
//! `tests/all/tag_mutation_reports.rs`.

use super::Tag;

/// The namespace every shape of this service lives in, and therefore the namespace of
/// every member schema written out below.
const NAMESPACE: &str = "com.amazonaws.ram";

/// One member schema of a hand-written structure below, at `index` in its member list.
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

/// The member name the pairs a tag call attached travel under, which this service's
/// model does not declare.
pub const WIRE_TAGS_CREATED_MEMBER: &str = "tagsCreated";

/// The member name the keys an untag call detached travel under, which this service's
/// model does not declare.
pub const WIRE_DELETED_TAGS_MEMBER: &str = "deletedTags";

/// The member name an entry of a tagging report names its own structure under.
pub const WIRE_TYPE_MEMBER: &str = "__type";

/// The structure name every entry of a tagging report carries: the local name of the
/// modelled tag shape the entry is one of.
pub const WIRE_TAG_TYPE: &str = "Tag";

/// One entry of a tagging report: a tag pair, named with its own structure.
///
/// Separate from the modelled [`Tag`] because only a tagging report names the structure
/// of its entries; a pair reported as part of a resource's own state carries the modelled
/// members alone (see the note at the top of this module).
#[derive(Debug, Clone, Default)]
pub struct ReportedTag {
    /// The key, which every entry of either report carries.
    pub key: Option<String>,
    /// The value, which an attached pair carries and a DELETED one does not: the value
    /// went with the tag.
    pub value: Option<String>,
}

impl From<Tag> for ReportedTag {
    fn from(tag: Tag) -> Self {
        Self {
            key: tag.key,
            value: tag.value,
        }
    }
}

impl ReportedTag {
    /// The entry an untag report carries for `key`: the key alone, because the tag it
    /// named no longer exists to have a value.
    pub fn deleted(key: String) -> Self {
        Self {
            key: Some(key),
            value: None,
        }
    }

    const M_TYPE: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#Tag$__type",
        WIRE_TYPE_MEMBER,
        ::aws_smithy_schema::ShapeType::String,
        0,
    );
    const M_KEY: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#Tag$key",
        "key",
        ::aws_smithy_schema::ShapeType::String,
        1,
    );
    const M_VALUE: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#Tag$value",
        "value",
        ::aws_smithy_schema::ShapeType::String,
        2,
    );

    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static(
            "com.amazonaws.ram#Tag",
            "com.amazonaws.ram",
            "Tag",
        ),
        ::aws_smithy_schema::ShapeType::Structure,
        &[&Self::M_TYPE, &Self::M_KEY, &Self::M_VALUE],
    );
}

impl ::aws_smithy_schema::serde::SerializableStruct for ReportedTag {
    fn serialize_members(
        &self,
        s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        s.write_string(&Self::M_TYPE, WIRE_TAG_TYPE)?;
        if let Some(v) = self.key.as_ref() {
            s.write_string(&Self::M_KEY, v.as_str())?;
        }
        if let Some(v) = self.value.as_ref() {
            s.write_string(&Self::M_VALUE, v.as_str())?;
        }
        Ok(())
    }
}

/// What `TagResource` answers with: the tag pairs the call attached.
#[derive(Debug, Clone, Default)]
pub struct TagResourceOutput {
    /// The pairs this call attached to the target, with the keys and values the request
    /// supplied: the member the wire carries and the model does not declare (see the
    /// note above). Always reported, so an empty list — a call that attached nothing
    /// because the target already carried every pair it named — is told apart from a
    /// list that was not reported at all.
    pub tags_created: Vec<ReportedTag>,
}

impl TagResourceOutput {
    const M_TAGS_CREATED_MEMBER: ::aws_smithy_schema::Schema =
        list_element_schema("com.amazonaws.ram#TagResourceResponse$tagsCreated$member");
    /// The member the model does not declare; see the note at the top of this module.
    const M_TAGS_CREATED: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#TagResourceResponse$tagsCreated",
        WIRE_TAGS_CREATED_MEMBER,
        ::aws_smithy_schema::ShapeType::List,
        0,
    )
    .with_list_member(&Self::M_TAGS_CREATED_MEMBER);

    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static(
            "com.amazonaws.ram#TagResourceResponse",
            "com.amazonaws.ram",
            "TagResourceResponse",
        ),
        ::aws_smithy_schema::ShapeType::Structure,
        &[&Self::M_TAGS_CREATED],
    );
}

pub static TAG_RESOURCE_OUTPUT_SCHEMA: &::aws_smithy_schema::Schema = &TagResourceOutput::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for TagResourceOutput {
    fn serialize_members(
        &self,
        s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        s.write_list(&Self::M_TAGS_CREATED, &|sl| {
            for item in self.tags_created.iter() {
                sl.write_struct(&ReportedTag::SCHEMA, item)?;
            }
            Ok(())
        })?;
        Ok(())
    }
}

/// What `UntagResource` answers with: the tags the call detached.
#[derive(Debug, Clone, Default)]
pub struct UntagResourceOutput {
    /// One entry per key this call detached from the target, carrying that key and no
    /// value — the value is gone with the tag: the member the wire carries and the model
    /// does not declare (see the note above). Always reported, so a call that detached
    /// nothing because the target carried none of the keys it named is told apart from a
    /// list that was not reported at all.
    pub deleted_tags: Vec<ReportedTag>,
}

impl UntagResourceOutput {
    const M_DELETED_TAGS_MEMBER: ::aws_smithy_schema::Schema =
        list_element_schema("com.amazonaws.ram#UntagResourceResponse$deletedTags$member");
    /// The member the model does not declare; see the note at the top of this module.
    const M_DELETED_TAGS: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.ram#UntagResourceResponse$deletedTags",
        WIRE_DELETED_TAGS_MEMBER,
        ::aws_smithy_schema::ShapeType::List,
        0,
    )
    .with_list_member(&Self::M_DELETED_TAGS_MEMBER);

    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static(
            "com.amazonaws.ram#UntagResourceResponse",
            "com.amazonaws.ram",
            "UntagResourceResponse",
        ),
        ::aws_smithy_schema::ShapeType::Structure,
        &[&Self::M_DELETED_TAGS],
    );
}

pub static UNTAG_RESOURCE_OUTPUT_SCHEMA: &::aws_smithy_schema::Schema =
    &UntagResourceOutput::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for UntagResourceOutput {
    fn serialize_members(
        &self,
        s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        s.write_list(&Self::M_DELETED_TAGS, &|sl| {
            for item in self.deleted_tags.iter() {
                sl.write_struct(&ReportedTag::SCHEMA, item)?;
            }
            Ok(())
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    //! The hand-written schemas above, pinned against the shipped model.
    //!
    //! Hand-written means they can drift from the model, so this is what the derive's own
    //! member walk did for them: a member the model declares and these blocks do not
    //! carry, and an index that is not the member's position, fail here rather than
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
        let shape = &model["shapes"][format!("{NAMESPACE}#{shape}")];
        assert!(
            !shape.is_null(),
            "the model declares the shape this module writes out"
        );
        let mut names: Vec<String> = shape["members"]
            .as_object()
            .map(|members| members.keys().cloned().collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    /// An entry of a tagging report carries the members the model declares for a tag,
    /// plus the member naming its structure, and every member's index is its own
    /// position.
    #[test]
    fn a_reported_tag_carries_the_modelled_tag_members_and_its_structure_name() {
        let names: Vec<String> = ReportedTag::SCHEMA
            .members()
            .iter()
            .map(|member| member.member_name().unwrap_or("<unnamed>").to_string())
            .collect();
        let mut declared: Vec<String> = names
            .iter()
            .filter(|name| *name != WIRE_TYPE_MEMBER)
            .cloned()
            .collect();
        declared.sort();
        assert_eq!(
            declared,
            modelled_members("Tag"),
            "case ReportedTag: the entry must carry the model's tag members beside the one \
             naming its structure, got {names:?}"
        );
        assert_eq!(
            names.iter().filter(|name| *name == WIRE_TYPE_MEMBER).count(),
            1,
            "case ReportedTag: the structure name is carried once, got {names:?}"
        );
        for (position, member) in ReportedTag::SCHEMA.members().iter().enumerate() {
            let name = member.member_name().unwrap_or("<unnamed>");
            assert_eq!(
                member.member_index(),
                Some(position),
                "case ReportedTag.{name}: member_index must equal the member's position, got {:?}",
                member.member_index()
            );
        }
    }

    /// Each schema carries exactly the members the model declares, plus the one member
    /// the wire carries that the model does not, last; and every member's index is its
    /// own position, which is what the codecs match a wire key by.
    #[test]
    fn the_hand_written_schemas_carry_the_modelled_members_plus_the_wire_only_one() {
        let cases: Vec<(&str, &::aws_smithy_schema::Schema, &str)> = vec![
            (
                "TagResourceResponse",
                TAG_RESOURCE_OUTPUT_SCHEMA,
                WIRE_TAGS_CREATED_MEMBER,
            ),
            (
                "UntagResourceResponse",
                UNTAG_RESOURCE_OUTPUT_SCHEMA,
                WIRE_DELETED_TAGS_MEMBER,
            ),
        ];
        for (case, schema, wire_only) in cases {
            let members = schema.members();
            let names: Vec<String> = members
                .iter()
                .map(|member| member.member_name().unwrap_or("<unnamed>").to_string())
                .collect();
            assert_eq!(
                names.last().map(String::as_str),
                Some(wire_only),
                "case {case}: the member the model does not declare is carried last, so any \
                 declared member keeps the index the derive gave it; got {names:?}"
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
                names.iter().filter(|name| *name == wire_only).count(),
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
}
