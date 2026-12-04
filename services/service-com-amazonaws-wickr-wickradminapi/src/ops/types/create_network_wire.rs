// SPDX-License-Identifier: CC0-1.0

//! `CreateNetwork`'s answer, in the form this service's wire carries it: the shape with its
//! schema and its codec written out instead of derived.
//!
//! # Why this module exists
//!
//! `#[smithy_macros::smithy(shape = ...)]` derives a structure's `Schema`, its serializer
//! and its deserializer from the model's member list and admits EXACTLY that list: a Rust
//! field with no member behind it is a compile error, so a member the service really
//! answers with and the on-disk model omits cannot be declared through the derive at all.
//! The create's CONFIRMATION is such a member: `CreateNetworkResponse` declares three
//! members (`smithy_query(query="shape",shape="CreateNetworkResponse")` lists `networkId`,
//! `networkName` and `encryptionKeyArn`), none of them a message, and the wire states the
//! create in one beside them. The shape family models exactly that pairing —
//! `DeleteNetworkResponse` and `DeleteSecurityGroupResponse` each declare a `message`
//! beside the identifiers of what they acted on — so the member is the family's rather than
//! an invention.
//!
//! The items below are the ones the derive emits — one `M_<MEMBER>` member schema per
//! member (index = that member's position in the member list), a `SCHEMA` naming them in
//! that order, the `<STRUCT>_SCHEMA` static and the `SerializableStruct` /
//! `DeserializableStruct` pair — from a member list this file gives, so the extra member can
//! be appended to it. The model's own members keep the names and the order the model gives
//! them, and the member the model does not declare is appended LAST with its shape id in
//! [`RECORDED_NAMESPACE`] rather than in this service's own, so it can neither claim to be
//! modelled nor collide with a member a later model refresh may declare — a refresh then
//! only has to move it into place and put the derive back.
//!
//! # What is deliberately absent
//!
//! For the same reason the derive's own output would be inert here: the constraint traits
//! (the validating walk runs on operation INPUTS only, and this shape is output-only), the
//! `@http` chain (baked on only for an operation's input) and `@jsonName` (no member below
//! declares one: each one's wire name IS its Smithy member name).
//!
//! WHERE THIS MODULE IS DECLARED: `src/ops/types_local/mod.rs`, reached as
//! [`crate::service::types_local`]. `types/mod.rs` carries `@generated`, so a model update
//! rewrites it and lists only the modules the generator rendered, which drops a
//! hand-authored module's `mod` line and stops the crate building.

use crate::ops::types::{member_schema, RECORDED_NAMESPACE, SERVICE_NAMESPACE};

/// `CreateNetwork`'s answer: the identifiers of the network that was minted, and the
/// sentence the create is stated in.
///
/// The modelled members in the model's own order, then the confirmation the wire carries
/// and the model does not declare (see this module's note).
#[derive(Debug, Clone, Default)]
pub struct CreateNetworkOutput {
    pub network_id: Option<String>,
    pub network_name: Option<String>,
    pub encryption_key_arn: Option<String>,
    /// The create's own confirmation, which the model does not declare on this shape.
    pub message: Option<String>,
}

impl CreateNetworkOutput {
    pub const M_NETWORK_ID: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.wickr#CreateNetworkResponse$networkId",
        SERVICE_NAMESPACE,
        "networkId",
        ::aws_smithy_schema::ShapeType::String,
        0,
    );
    pub const M_NETWORK_NAME: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.wickr#CreateNetworkResponse$networkName",
        SERVICE_NAMESPACE,
        "networkName",
        ::aws_smithy_schema::ShapeType::String,
        1,
    );
    pub const M_ENCRYPTION_KEY_ARN: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.wickr#CreateNetworkResponse$encryptionKeyArn",
        SERVICE_NAMESPACE,
        "encryptionKeyArn",
        ::aws_smithy_schema::ShapeType::String,
        2,
    );
    /// The member the model does not declare, appended after the modelled ones.
    pub const M_MESSAGE: ::aws_smithy_schema::Schema = member_schema(
        "com.amazonaws.wickr.recorded#CreateNetworkResponse$message",
        RECORDED_NAMESPACE,
        "message",
        ::aws_smithy_schema::ShapeType::String,
        3,
    );

    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static(
            "com.amazonaws.wickr#CreateNetworkResponse",
            SERVICE_NAMESPACE,
            "CreateNetworkResponse",
        ),
        ::aws_smithy_schema::ShapeType::Structure,
        &[
            &Self::M_NETWORK_ID,
            &Self::M_NETWORK_NAME,
            &Self::M_ENCRYPTION_KEY_ARN,
            &Self::M_MESSAGE,
        ],
    );
}

pub static CREATE_NETWORK_OUTPUT_SCHEMA: &::aws_smithy_schema::Schema =
    &CreateNetworkOutput::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for CreateNetworkOutput {
    fn serialize_members(
        &self,
        s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        // Every member of this shape is optional, so each is written only when it holds a
        // value — the derive's own `is_option` split.
        if let Some(network_id) = self.network_id.as_ref() {
            s.write_string(&Self::M_NETWORK_ID, network_id.as_str())?;
        }
        if let Some(network_name) = self.network_name.as_ref() {
            s.write_string(&Self::M_NETWORK_NAME, network_name.as_str())?;
        }
        if let Some(key_arn) = self.encryption_key_arn.as_ref() {
            s.write_string(&Self::M_ENCRYPTION_KEY_ARN, key_arn.as_str())?;
        }
        if let Some(message) = self.message.as_ref() {
            s.write_string(&Self::M_MESSAGE, message.as_str())?;
        }
        Ok(())
    }
}

impl ::aws_smithy_schema_server::DeserializableStruct for CreateNetworkOutput {
    fn deserialize(
        d: &mut dyn ::aws_smithy_schema::serde::ShapeDeserializer,
    ) -> ::std::result::Result<Self, ::aws_smithy_schema::serde::SerdeError> {
        let mut read = Self::default();
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            match member.member_index() {
                Some(0) => read.network_id = Some(d.read_string(member)?),
                Some(1) => read.network_name = Some(d.read_string(member)?),
                Some(2) => read.encryption_key_arn = Some(d.read_string(member)?),
                Some(3) => read.message = Some(d.read_string(member)?),
                _ => {}
            }
            Ok(())
        })?;
        Ok(read)
    }
}
