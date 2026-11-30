// SPDX-License-Identifier: CC0-1.0

//! The WORKLOAD summary the catalogue listing answers with, and the catalogue metadata it
//! carries that the on-disk model does not declare.
//!
//! WHY THIS MODULE EXISTS. `#[smithy_macros::smithy(shape = ...)]` derives a structure's
//! `Schema`, its serializer and its deserializer from the on-disk model's member list, and
//! it admits EXACTLY that list: a Rust field with no member behind it is a compile error,
//! so a member the service really reports but the model omits cannot be declared through
//! the derive at all. `ListWorkloads` reports, beside a catalogue entry's name, display
//! name, status and account constraints, the catalogue METADATA of that entry — what it
//! deploys, the document published for it and the team that publishes it — and
//! `smithy_query(query="shape",shape="WorkloadDataSummary")` lists four members, none of
//! those three. So this module emits for [`WorkloadDataSummary`] the same items the derive
//! emits: one `M_<MEMBER>` member schema per member (index = its position in the member
//! list), the struct `SCHEMA` naming them in that order, the `<SHAPE>_SCHEMA` static and
//! the `SerializableStruct`/`DeserializableStruct` pair.
//!
//! This is the mechanism `deployment_pattern_version_wire` beside it already uses for the
//! member a deployment pattern VERSION carries beyond the model, and it follows the same
//! rules: the model's own members keep the names, the indices and the order the model
//! gives them; the members it does not declare are appended LAST, in the order the
//! recorded listing carries them, and their shape ids sit in a namespace of their own
//! ([`RECORDED_NAMESPACE`]) so none of them can claim to be modelled or collide with a
//! shape a later model refresh may declare — that refresh then only has to move the
//! members into place and put the derive back. The ids never leave the process: the codec
//! writes a member's NAME as the key.
//!
//! WHAT IS DELIBERATELY ABSENT, for the same reason the derive's own output would be inert
//! here: the constraint traits (the validating walk runs on operation INPUTS only, and no
//! operation in this model takes a workload summary as input) and the `@http` chain (baked
//! on only for an operation's input). No member below declares a `@jsonName`: each one's
//! wire name IS its member name.
//!
//! Nothing here decides a VALUE: every member is projected from the catalogue entry the
//! summary is built from (`crate::state::Workload::to_summary`).
#![allow(unused_imports)]

use super::*;

/// The namespace the ids of the members this service reports and the model does not
/// declare sit in: NOT this service's own, so nothing written here can be mistaken for a
/// modelled shape. The same namespace `deployment_pattern_version_wire` uses.
const RECORDED_NAMESPACE: &str = "com.amazonaws.launchwizard.recorded";

/// The namespace of this service's own modelled shapes.
const SERVICE_NAMESPACE: &str = "com.amazonaws.launchwizard";

/// One member's schema, as the vendored codegen emits it: the member's shape id, its shape
/// type, its wire name and its index in the member list.
const fn member_schema(
    shape_id: &'static str,
    namespace: &'static str,
    name: &'static str,
    shape_type: ::aws_smithy_schema::ShapeType,
    index: usize,
) -> ::aws_smithy_schema::Schema {
    ::aws_smithy_schema::Schema::new_member(
        ::aws_smithy_schema::ShapeId::from_static(shape_id, namespace, name),
        shape_type,
        name,
        index,
    )
}

/// Describes one workload of the catalogue, as the page `ListWorkloads` serves reports it.
///
/// The first four members are `com.amazonaws.launchwizard#WorkloadDataSummary`'s, in the
/// model's member order. The last three are the ones Launch Wizard reports beyond the
/// published model: the catalogue metadata of the entry, which both workload views carry —
/// `WorkloadData` declares the first two of them, so only the owner is a member no
/// modelled shape of this service declares.
#[derive(Debug, Clone, Default)]
pub struct WorkloadDataSummary {
    pub workload_name: Option<String>,
    pub display_name: Option<String>,
    pub status: Option<String>,
    pub account_constraints: Option<Vec<AccountConstraint>>,
    /// What the entry deploys. `WorkloadData$description`'s counterpart on the summary.
    pub description: Option<String>,
    /// The document the catalogue publishes for the entry.
    /// `WorkloadData$documentationUrl`'s counterpart on the summary.
    pub documentation_url: Option<String>,
    /// The team that publishes the entry.
    pub workload_owner_display_name: Option<String>,
}

impl WorkloadDataSummary {
    pub const M_WORKLOAD_NAME: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.launchwizard#WorkloadDataSummary$workloadName",
        SERVICE_NAMESPACE,
        "workloadName",
        ::aws_smithy_schema::ShapeType::String,
        0,
    );
    pub const M_DISPLAY_NAME: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.launchwizard#WorkloadDataSummary$displayName",
        SERVICE_NAMESPACE,
        "displayName",
        ::aws_smithy_schema::ShapeType::String,
        1,
    );
    pub const M_STATUS: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.launchwizard#WorkloadDataSummary$status",
        SERVICE_NAMESPACE,
        "status",
        ::aws_smithy_schema::ShapeType::String,
        2,
    );
    pub const M_ACCOUNT_CONSTRAINTS: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.launchwizard#WorkloadDataSummary$accountConstraints",
        SERVICE_NAMESPACE,
        "accountConstraints",
        ::aws_smithy_schema::ShapeType::List,
        3,
    );
    /// The members the model does not declare, appended after the modelled ones.
    pub const M_DESCRIPTION: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.launchwizard.recorded#WorkloadDataSummary$description",
        RECORDED_NAMESPACE,
        "description",
        ::aws_smithy_schema::ShapeType::String,
        4,
    );
    /// See [`WorkloadDataSummary::M_DESCRIPTION`].
    pub const M_DOCUMENTATION_URL: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.launchwizard.recorded#WorkloadDataSummary$documentationUrl",
        RECORDED_NAMESPACE,
        "documentationUrl",
        ::aws_smithy_schema::ShapeType::String,
        5,
    );
    /// See [`WorkloadDataSummary::M_DESCRIPTION`].
    pub const M_WORKLOAD_OWNER_DISPLAY_NAME: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.launchwizard.recorded#WorkloadDataSummary$workloadOwnerDisplayName",
        RECORDED_NAMESPACE,
        "workloadOwnerDisplayName",
        ::aws_smithy_schema::ShapeType::String,
        6,
    );

    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static(
            "com.amazonaws.launchwizard#WorkloadDataSummary",
            SERVICE_NAMESPACE,
            "WorkloadDataSummary",
        ),
        ::aws_smithy_schema::ShapeType::Structure,
        &[
            &Self::M_WORKLOAD_NAME,
            &Self::M_DISPLAY_NAME,
            &Self::M_STATUS,
            &Self::M_ACCOUNT_CONSTRAINTS,
            &Self::M_DESCRIPTION,
            &Self::M_DOCUMENTATION_URL,
            &Self::M_WORKLOAD_OWNER_DISPLAY_NAME,
        ],
    );
}

pub static WORKLOAD_DATA_SUMMARY_SCHEMA: &::aws_smithy_schema::Schema =
    &WorkloadDataSummary::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for WorkloadDataSummary {
    fn serialize_members(
        &self,
        s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        // Every member of this shape is optional, so each is written only when the
        // reported entry carries it — the derive's own `is_option` split. The list is
        // written whenever the entry carries one, empty included: its modelled list
        // admits zero elements, so `[]` is a value rather than an absence.
        if let ::std::option::Option::Some(name) = self.workload_name.as_ref() {
            s.write_string(&Self::M_WORKLOAD_NAME, name.as_str())?;
        }
        if let ::std::option::Option::Some(display_name) = self.display_name.as_ref() {
            s.write_string(&Self::M_DISPLAY_NAME, display_name.as_str())?;
        }
        if let ::std::option::Option::Some(status) = self.status.as_ref() {
            s.write_string(&Self::M_STATUS, status.as_str())?;
        }
        if let ::std::option::Option::Some(constraints) = self.account_constraints.as_ref() {
            s.write_list(&Self::M_ACCOUNT_CONSTRAINTS, &|element| {
                for constraint in constraints.iter() {
                    element.write_struct(&Self::M_ACCOUNT_CONSTRAINTS, constraint)?;
                }
                Ok(())
            })?;
        }
        if let ::std::option::Option::Some(description) = self.description.as_ref() {
            s.write_string(&Self::M_DESCRIPTION, description.as_str())?;
        }
        if let ::std::option::Option::Some(url) = self.documentation_url.as_ref() {
            s.write_string(&Self::M_DOCUMENTATION_URL, url.as_str())?;
        }
        if let ::std::option::Option::Some(owner) = self.workload_owner_display_name.as_ref() {
            s.write_string(&Self::M_WORKLOAD_OWNER_DISPLAY_NAME, owner.as_str())?;
        }
        Ok(())
    }
}

impl ::aws_smithy_schema_server::DeserializableStruct for WorkloadDataSummary {
    fn deserialize(
        d: &mut dyn ::aws_smithy_schema::serde::ShapeDeserializer,
    ) -> ::std::result::Result<Self, ::aws_smithy_schema::serde::SerdeError> {
        let mut summary = Self::default();
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            match member.member_index() {
                ::std::option::Option::Some(0) => {
                    summary.workload_name = ::std::option::Option::Some(d.read_string(member)?);
                }
                ::std::option::Option::Some(1) => {
                    summary.display_name = ::std::option::Option::Some(d.read_string(member)?);
                }
                ::std::option::Option::Some(2) => {
                    summary.status = ::std::option::Option::Some(d.read_string(member)?);
                }
                ::std::option::Option::Some(3) => {
                    let mut constraints: ::std::vec::Vec<AccountConstraint> =
                        ::std::vec::Vec::new();
                    d.read_list(&Self::M_ACCOUNT_CONSTRAINTS, &mut |element| {
                        constraints.push(
                            <AccountConstraint
                                as ::aws_smithy_schema_server::DeserializableStruct>::deserialize(
                                element,
                            )?,
                        );
                        Ok(())
                    })?;
                    summary.account_constraints = ::std::option::Option::Some(constraints);
                }
                ::std::option::Option::Some(4) => {
                    summary.description = ::std::option::Option::Some(d.read_string(member)?);
                }
                ::std::option::Option::Some(5) => {
                    summary.documentation_url =
                        ::std::option::Option::Some(d.read_string(member)?);
                }
                ::std::option::Option::Some(6) => {
                    summary.workload_owner_display_name =
                        ::std::option::Option::Some(d.read_string(member)?);
                }
                _ => {}
            }
            Ok(())
        })?;
        Ok(summary)
    }
}
