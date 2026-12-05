// SPDX-License-Identifier: CC0-1.0

//! The `DocumentDescription` every read of an SSM document answers with, and the one member
//! of it the on-disk model does not declare.
//!
//! WHY THIS MODULE EXISTS. `#[smithy_macros::smithy(shape = ...)]` derives a structure's
//! `Schema`, its serializer and its deserializer from the on-disk model's member list, and
//! it admits EXACTLY that list: a Rust field with no member behind it is a compile error, so
//! a member the service really reports but the model omits cannot be declared through the
//! derive at all. Systems Manager reports the identifier it assigned a document when the
//! document was created on every read that carries the document's description, so this
//! module emits for `DocumentDescription` the same items the derive emits: one member schema
//! per member (index = its position in the member list), the struct `SCHEMA` naming them in
//! that order, the `DOCUMENT_DESCRIPTION_SCHEMA` static and the
//! `SerializableStruct`/`DeserializableStruct` pair. It is the same arrangement this crate
//! already makes for the `Command` a Run Command read answers with ([`super::command_wire`]).
//!
//! The model's own members keep the indices and the order the model gives them (the order
//! `smithy_query(query="shape", shape="DocumentDescription")` lists them in); the member it
//! does not declare is appended LAST, with its shape id in a namespace of its own
//! ([`RECORDED_NAMESPACE`]), so it can neither claim to be modelled nor collide with a member
//! the model may declare later — a model refresh only has to move it into place and put the
//! derive back. The id never leaves the process: the codec writes a member's NAME as the key.
//!
//! WHAT IS DELIBERATELY ABSENT, for the same reason the derive's own output would be inert
//! here: the constraint traits (the validating walk runs on operation INPUTS only, and this
//! structure is output-only), the `@http` chain (baked on only for an operation's input) and
//! `@jsonName` (no member here declares one: each one's wire name IS its member name).
//!
//! Nothing here decides a VALUE: every member is written from what the stored document holds
//! (`crate::state::documents::DocumentRecord::description_of`).

use ::aws_smithy_schema::serde::{
    SerdeError, SerializableStruct, ShapeDeserializer, ShapeSerializer,
};
use ::aws_smithy_schema::{Schema, ShapeId, ShapeType};
use ::aws_smithy_schema_server::DeserializableStruct;
use ::aws_smithy_types::DateTime;

use super::{
    AttachmentInformation, DocumentParameter, DocumentRequires, ReviewInformation, Tag,
};

/// The namespace the member the on-disk model does not declare sits in: NOT this service's
/// own, so a hand-written member can never be mistaken for a modelled one.
const RECORDED_NAMESPACE: &str = "com.amazonaws.ssm.recorded";

/// An SSM document, as every operation that reports one describes it.
///
/// The first thirty-one members are `com.amazonaws.ssm#DocumentDescription`'s, in the
/// model's member order. The one after them is the identifier Systems Manager assigned the
/// document when it created it, which the published model does not declare.
#[derive(Debug, Clone, Default)]
pub struct DocumentDescription {
    pub sha1: Option<String>,
    pub hash: Option<String>,
    pub hash_type: Option<String>,
    pub name: Option<String>,
    pub display_name: Option<String>,
    pub version_name: Option<String>,
    pub owner: Option<String>,
    pub created_date: Option<DateTime>,
    pub status: Option<String>,
    pub status_information: Option<String>,
    pub document_version: Option<String>,
    pub description: Option<String>,
    pub parameters: Option<Vec<DocumentParameter>>,
    pub platform_types: Option<Vec<String>>,
    pub document_type: Option<String>,
    pub schema_version: Option<String>,
    pub latest_version: Option<String>,
    pub default_version: Option<String>,
    pub document_format: Option<String>,
    pub target_type: Option<String>,
    pub tags: Option<Vec<Tag>>,
    pub attachments_information: Option<Vec<AttachmentInformation>>,
    pub requires: Option<Vec<DocumentRequires>>,
    pub author: Option<String>,
    pub review_information: Option<Vec<ReviewInformation>>,
    pub approved_version: Option<String>,
    pub pending_review_version: Option<String>,
    pub review_status: Option<String>,
    pub category: Option<Vec<String>>,
    pub category_enum: Option<Vec<String>>,
    pub cloud_providers: Option<Vec<String>>,
    /// `DocumentId`: the identifier Systems Manager assigned the document when it was
    /// created — the member the recorded read carries and the model does not declare.
    pub document_id: Option<String>,
}

/// One member this service's model DOES declare: its shape id in the service's own
/// namespace, its shape type, its wire name and its index in the member list — the member
/// schema the derive would emit for it.
macro_rules! modelled_member {
    ($wire:literal, $shape_type:expr, $index:literal) => {
        Schema::new_member(
            ShapeId::from_static(
                concat!("com.amazonaws.ssm#DocumentDescription$", $wire),
                "com.amazonaws.ssm",
                $wire,
            ),
            $shape_type,
            $wire,
            $index,
        )
    };
}

/// The member the model does NOT declare, in [`RECORDED_NAMESPACE`] so it cannot be
/// mistaken for a modelled one.
macro_rules! recorded_member {
    ($wire:literal, $shape_type:expr, $index:literal) => {
        Schema::new_member(
            ShapeId::from_static(
                concat!("com.amazonaws.ssm.recorded#DocumentDescription$", $wire),
                RECORDED_NAMESPACE,
                $wire,
            ),
            $shape_type,
            $wire,
            $index,
        )
    };
}

impl DocumentDescription {
    pub const M_SHA1: Schema = modelled_member!("Sha1", ShapeType::String, 0);
    pub const M_HASH: Schema = modelled_member!("Hash", ShapeType::String, 1);
    pub const M_HASH_TYPE: Schema = modelled_member!("HashType", ShapeType::String, 2);
    pub const M_NAME: Schema = modelled_member!("Name", ShapeType::String, 3);
    pub const M_DISPLAY_NAME: Schema = modelled_member!("DisplayName", ShapeType::String, 4);
    pub const M_VERSION_NAME: Schema = modelled_member!("VersionName", ShapeType::String, 5);
    pub const M_OWNER: Schema = modelled_member!("Owner", ShapeType::String, 6);
    pub const M_CREATED_DATE: Schema =
        modelled_member!("CreatedDate", ShapeType::Timestamp, 7);
    pub const M_STATUS: Schema = modelled_member!("Status", ShapeType::String, 8);
    pub const M_STATUS_INFORMATION: Schema =
        modelled_member!("StatusInformation", ShapeType::String, 9);
    pub const M_DOCUMENT_VERSION: Schema =
        modelled_member!("DocumentVersion", ShapeType::String, 10);
    pub const M_DESCRIPTION: Schema = modelled_member!("Description", ShapeType::String, 11);
    pub const M_PARAMETERS: Schema = modelled_member!("Parameters", ShapeType::List, 12);
    pub const M_PLATFORM_TYPES: Schema =
        modelled_member!("PlatformTypes", ShapeType::List, 13);
    pub const M_DOCUMENT_TYPE: Schema =
        modelled_member!("DocumentType", ShapeType::String, 14);
    pub const M_SCHEMA_VERSION: Schema =
        modelled_member!("SchemaVersion", ShapeType::String, 15);
    pub const M_LATEST_VERSION: Schema =
        modelled_member!("LatestVersion", ShapeType::String, 16);
    pub const M_DEFAULT_VERSION: Schema =
        modelled_member!("DefaultVersion", ShapeType::String, 17);
    pub const M_DOCUMENT_FORMAT: Schema =
        modelled_member!("DocumentFormat", ShapeType::String, 18);
    pub const M_TARGET_TYPE: Schema = modelled_member!("TargetType", ShapeType::String, 19);
    pub const M_TAGS: Schema = modelled_member!("Tags", ShapeType::List, 20);
    pub const M_ATTACHMENTS_INFORMATION: Schema =
        modelled_member!("AttachmentsInformation", ShapeType::List, 21);
    pub const M_REQUIRES: Schema = modelled_member!("Requires", ShapeType::List, 22);
    pub const M_AUTHOR: Schema = modelled_member!("Author", ShapeType::String, 23);
    pub const M_REVIEW_INFORMATION: Schema =
        modelled_member!("ReviewInformation", ShapeType::List, 24);
    pub const M_APPROVED_VERSION: Schema =
        modelled_member!("ApprovedVersion", ShapeType::String, 25);
    pub const M_PENDING_REVIEW_VERSION: Schema =
        modelled_member!("PendingReviewVersion", ShapeType::String, 26);
    pub const M_REVIEW_STATUS: Schema =
        modelled_member!("ReviewStatus", ShapeType::String, 27);
    pub const M_CATEGORY: Schema = modelled_member!("Category", ShapeType::List, 28);
    pub const M_CATEGORY_ENUM: Schema = modelled_member!("CategoryEnum", ShapeType::List, 29);
    pub const M_CLOUD_PROVIDERS: Schema =
        modelled_member!("CloudProviders", ShapeType::List, 30);

    /// The member the model does not declare, appended after the modelled ones.
    pub const M_DOCUMENT_ID: Schema = recorded_member!("DocumentId", ShapeType::String, 31);

    pub const SCHEMA: Schema = Schema::new_struct(
        ShapeId::from_static(
            "com.amazonaws.ssm#DocumentDescription",
            "com.amazonaws.ssm",
            "DocumentDescription",
        ),
        ShapeType::Structure,
        &[
            &Self::M_SHA1,
            &Self::M_HASH,
            &Self::M_HASH_TYPE,
            &Self::M_NAME,
            &Self::M_DISPLAY_NAME,
            &Self::M_VERSION_NAME,
            &Self::M_OWNER,
            &Self::M_CREATED_DATE,
            &Self::M_STATUS,
            &Self::M_STATUS_INFORMATION,
            &Self::M_DOCUMENT_VERSION,
            &Self::M_DESCRIPTION,
            &Self::M_PARAMETERS,
            &Self::M_PLATFORM_TYPES,
            &Self::M_DOCUMENT_TYPE,
            &Self::M_SCHEMA_VERSION,
            &Self::M_LATEST_VERSION,
            &Self::M_DEFAULT_VERSION,
            &Self::M_DOCUMENT_FORMAT,
            &Self::M_TARGET_TYPE,
            &Self::M_TAGS,
            &Self::M_ATTACHMENTS_INFORMATION,
            &Self::M_REQUIRES,
            &Self::M_AUTHOR,
            &Self::M_REVIEW_INFORMATION,
            &Self::M_APPROVED_VERSION,
            &Self::M_PENDING_REVIEW_VERSION,
            &Self::M_REVIEW_STATUS,
            &Self::M_CATEGORY,
            &Self::M_CATEGORY_ENUM,
            &Self::M_CLOUD_PROVIDERS,
            &Self::M_DOCUMENT_ID,
        ],
    );
}

pub static DOCUMENT_DESCRIPTION_SCHEMA: &Schema = &DocumentDescription::SCHEMA;

impl SerializableStruct for DocumentDescription {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        // Every member of this shape is optional, so each one is written only when the
        // projection supplied it — the derive's `is_option` split.
        if let Some(value) = self.sha1.as_ref() {
            s.write_string(&Self::M_SHA1, value.as_str())?;
        }
        if let Some(value) = self.hash.as_ref() {
            s.write_string(&Self::M_HASH, value.as_str())?;
        }
        if let Some(value) = self.hash_type.as_ref() {
            s.write_string(&Self::M_HASH_TYPE, value.as_str())?;
        }
        if let Some(value) = self.name.as_ref() {
            s.write_string(&Self::M_NAME, value.as_str())?;
        }
        if let Some(value) = self.display_name.as_ref() {
            s.write_string(&Self::M_DISPLAY_NAME, value.as_str())?;
        }
        if let Some(value) = self.version_name.as_ref() {
            s.write_string(&Self::M_VERSION_NAME, value.as_str())?;
        }
        if let Some(value) = self.owner.as_ref() {
            s.write_string(&Self::M_OWNER, value.as_str())?;
        }
        if let Some(value) = self.created_date.as_ref() {
            s.write_timestamp(&Self::M_CREATED_DATE, value)?;
        }
        if let Some(value) = self.status.as_ref() {
            s.write_string(&Self::M_STATUS, value.as_str())?;
        }
        if let Some(value) = self.status_information.as_ref() {
            s.write_string(&Self::M_STATUS_INFORMATION, value.as_str())?;
        }
        if let Some(value) = self.document_version.as_ref() {
            s.write_string(&Self::M_DOCUMENT_VERSION, value.as_str())?;
        }
        if let Some(value) = self.description.as_ref() {
            s.write_string(&Self::M_DESCRIPTION, value.as_str())?;
        }
        if let Some(value) = self.parameters.as_ref() {
            s.write_list(&Self::M_PARAMETERS, &|element| {
                for held in value.iter() {
                    element.write_struct(&DocumentParameter::SCHEMA, held)?;
                }
                Ok(())
            })?;
        }
        if let Some(value) = self.platform_types.as_ref() {
            s.write_list(&Self::M_PLATFORM_TYPES, &|element| {
                for held in value.iter() {
                    element.write_string(&Self::M_PLATFORM_TYPES, held.as_str())?;
                }
                Ok(())
            })?;
        }
        if let Some(value) = self.document_type.as_ref() {
            s.write_string(&Self::M_DOCUMENT_TYPE, value.as_str())?;
        }
        if let Some(value) = self.schema_version.as_ref() {
            s.write_string(&Self::M_SCHEMA_VERSION, value.as_str())?;
        }
        if let Some(value) = self.latest_version.as_ref() {
            s.write_string(&Self::M_LATEST_VERSION, value.as_str())?;
        }
        if let Some(value) = self.default_version.as_ref() {
            s.write_string(&Self::M_DEFAULT_VERSION, value.as_str())?;
        }
        if let Some(value) = self.document_format.as_ref() {
            s.write_string(&Self::M_DOCUMENT_FORMAT, value.as_str())?;
        }
        if let Some(value) = self.target_type.as_ref() {
            s.write_string(&Self::M_TARGET_TYPE, value.as_str())?;
        }
        if let Some(value) = self.tags.as_ref() {
            s.write_list(&Self::M_TAGS, &|element| {
                for held in value.iter() {
                    element.write_struct(&Tag::SCHEMA, held)?;
                }
                Ok(())
            })?;
        }
        if let Some(value) = self.attachments_information.as_ref() {
            s.write_list(&Self::M_ATTACHMENTS_INFORMATION, &|element| {
                for held in value.iter() {
                    element.write_struct(&AttachmentInformation::SCHEMA, held)?;
                }
                Ok(())
            })?;
        }
        if let Some(value) = self.requires.as_ref() {
            s.write_list(&Self::M_REQUIRES, &|element| {
                for held in value.iter() {
                    element.write_struct(&DocumentRequires::SCHEMA, held)?;
                }
                Ok(())
            })?;
        }
        if let Some(value) = self.author.as_ref() {
            s.write_string(&Self::M_AUTHOR, value.as_str())?;
        }
        if let Some(value) = self.review_information.as_ref() {
            s.write_list(&Self::M_REVIEW_INFORMATION, &|element| {
                for held in value.iter() {
                    element.write_struct(&ReviewInformation::SCHEMA, held)?;
                }
                Ok(())
            })?;
        }
        if let Some(value) = self.approved_version.as_ref() {
            s.write_string(&Self::M_APPROVED_VERSION, value.as_str())?;
        }
        if let Some(value) = self.pending_review_version.as_ref() {
            s.write_string(&Self::M_PENDING_REVIEW_VERSION, value.as_str())?;
        }
        if let Some(value) = self.review_status.as_ref() {
            s.write_string(&Self::M_REVIEW_STATUS, value.as_str())?;
        }
        if let Some(value) = self.category.as_ref() {
            s.write_list(&Self::M_CATEGORY, &|element| {
                for held in value.iter() {
                    element.write_string(&Self::M_CATEGORY, held.as_str())?;
                }
                Ok(())
            })?;
        }
        if let Some(value) = self.category_enum.as_ref() {
            s.write_list(&Self::M_CATEGORY_ENUM, &|element| {
                for held in value.iter() {
                    element.write_string(&Self::M_CATEGORY_ENUM, held.as_str())?;
                }
                Ok(())
            })?;
        }
        if let Some(value) = self.cloud_providers.as_ref() {
            s.write_list(&Self::M_CLOUD_PROVIDERS, &|element| {
                for held in value.iter() {
                    element.write_string(&Self::M_CLOUD_PROVIDERS, held.as_str())?;
                }
                Ok(())
            })?;
        }
        if let Some(value) = self.document_id.as_ref() {
            s.write_string(&Self::M_DOCUMENT_ID, value.as_str())?;
        }
        Ok(())
    }
}

impl DeserializableStruct for DocumentDescription {
    fn deserialize(d: &mut dyn ShapeDeserializer) -> Result<Self, SerdeError> {
        let mut out = Self::default();
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            match member.member_index() {
                Some(0) => out.sha1 = Some(d.read_string(&Self::M_SHA1)?),
                Some(1) => out.hash = Some(d.read_string(&Self::M_HASH)?),
                Some(2) => out.hash_type = Some(d.read_string(&Self::M_HASH_TYPE)?),
                Some(3) => out.name = Some(d.read_string(&Self::M_NAME)?),
                Some(4) => out.display_name = Some(d.read_string(&Self::M_DISPLAY_NAME)?),
                Some(5) => out.version_name = Some(d.read_string(&Self::M_VERSION_NAME)?),
                Some(6) => out.owner = Some(d.read_string(&Self::M_OWNER)?),
                Some(7) => out.created_date = Some(d.read_timestamp(&Self::M_CREATED_DATE)?),
                Some(8) => out.status = Some(d.read_string(&Self::M_STATUS)?),
                Some(9) => {
                    out.status_information = Some(d.read_string(&Self::M_STATUS_INFORMATION)?)
                }
                Some(10) => {
                    out.document_version = Some(d.read_string(&Self::M_DOCUMENT_VERSION)?)
                }
                Some(11) => out.description = Some(d.read_string(&Self::M_DESCRIPTION)?),
                Some(12) => {
                    let mut parameters: Vec<DocumentParameter> = Vec::new();
                    d.read_list(&Self::M_PARAMETERS, &mut |element| {
                        parameters.push(DocumentParameter::deserialize(element)?);
                        Ok(())
                    })?;
                    out.parameters = Some(parameters);
                }
                Some(13) => {
                    let mut platforms: Vec<String> = Vec::new();
                    d.read_list(&Self::M_PLATFORM_TYPES, &mut |element| {
                        platforms.push(element.read_string(&Self::M_PLATFORM_TYPES)?);
                        Ok(())
                    })?;
                    out.platform_types = Some(platforms);
                }
                Some(14) => out.document_type = Some(d.read_string(&Self::M_DOCUMENT_TYPE)?),
                Some(15) => out.schema_version = Some(d.read_string(&Self::M_SCHEMA_VERSION)?),
                Some(16) => out.latest_version = Some(d.read_string(&Self::M_LATEST_VERSION)?),
                Some(17) => {
                    out.default_version = Some(d.read_string(&Self::M_DEFAULT_VERSION)?)
                }
                Some(18) => {
                    out.document_format = Some(d.read_string(&Self::M_DOCUMENT_FORMAT)?)
                }
                Some(19) => out.target_type = Some(d.read_string(&Self::M_TARGET_TYPE)?),
                Some(20) => {
                    let mut tags: Vec<Tag> = Vec::new();
                    d.read_list(&Self::M_TAGS, &mut |element| {
                        tags.push(Tag::deserialize(element)?);
                        Ok(())
                    })?;
                    out.tags = Some(tags);
                }
                Some(21) => {
                    let mut attachments: Vec<AttachmentInformation> = Vec::new();
                    d.read_list(&Self::M_ATTACHMENTS_INFORMATION, &mut |element| {
                        attachments.push(AttachmentInformation::deserialize(element)?);
                        Ok(())
                    })?;
                    out.attachments_information = Some(attachments);
                }
                Some(22) => {
                    let mut requires: Vec<DocumentRequires> = Vec::new();
                    d.read_list(&Self::M_REQUIRES, &mut |element| {
                        requires.push(DocumentRequires::deserialize(element)?);
                        Ok(())
                    })?;
                    out.requires = Some(requires);
                }
                Some(23) => out.author = Some(d.read_string(&Self::M_AUTHOR)?),
                Some(24) => {
                    let mut reviews: Vec<ReviewInformation> = Vec::new();
                    d.read_list(&Self::M_REVIEW_INFORMATION, &mut |element| {
                        reviews.push(ReviewInformation::deserialize(element)?);
                        Ok(())
                    })?;
                    out.review_information = Some(reviews);
                }
                Some(25) => {
                    out.approved_version = Some(d.read_string(&Self::M_APPROVED_VERSION)?)
                }
                Some(26) => {
                    out.pending_review_version =
                        Some(d.read_string(&Self::M_PENDING_REVIEW_VERSION)?)
                }
                Some(27) => out.review_status = Some(d.read_string(&Self::M_REVIEW_STATUS)?),
                Some(28) => {
                    let mut categories: Vec<String> = Vec::new();
                    d.read_list(&Self::M_CATEGORY, &mut |element| {
                        categories.push(element.read_string(&Self::M_CATEGORY)?);
                        Ok(())
                    })?;
                    out.category = Some(categories);
                }
                Some(29) => {
                    let mut categories: Vec<String> = Vec::new();
                    d.read_list(&Self::M_CATEGORY_ENUM, &mut |element| {
                        categories.push(element.read_string(&Self::M_CATEGORY_ENUM)?);
                        Ok(())
                    })?;
                    out.category_enum = Some(categories);
                }
                Some(30) => {
                    let mut providers: Vec<String> = Vec::new();
                    d.read_list(&Self::M_CLOUD_PROVIDERS, &mut |element| {
                        providers.push(element.read_string(&Self::M_CLOUD_PROVIDERS)?);
                        Ok(())
                    })?;
                    out.cloud_providers = Some(providers);
                }
                Some(31) => out.document_id = Some(d.read_string(&Self::M_DOCUMENT_ID)?),
                _ => {}
            }
            Ok(())
        })?;
        Ok(out)
    }
}
