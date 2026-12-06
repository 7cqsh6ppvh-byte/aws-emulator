// SPDX-License-Identifier: CC0-1.0

//! The schema and the serializer for the RECOMMENDATION responses, whose timestamp members
//! carry a format the vendored derive cannot attach.
//!
//! WHY THIS MODULE EXISTS. `StartRecommendationResponse$createdAt` / `$updatedAt` and
//! `GetRecommendationResponse$createdAt` / `$updatedAt` each carry
//! `@timestampFormat("date-time")` on the MEMBER
//! (`smithy_query(query="operation",operation="StartRecommendation,GetRecommendation",model_path="services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/smithy-model/com-amazonaws-bedrockagentcore-amazonbedrockagentcore.json")`),
//! so on this service's restJson1 wire each of those members is an RFC 3339 / ISO-8601
//! STRING. `vendor/smithy-macros` never emits `.with_timestamp_format(..)` onto a member
//! schema, so a member the derive built went onto the wire as a bare epoch number — not even
//! the modelled JSON type, so an SDK deserializing it rejects or mis-parses the response.
//! This is the same gap, and the same compensation, as [`super::date_time_wire`] and
//! [`super::payment_intent_wire`]: the recommendation family is declared here rather than
//! beside them so each file holds one resource family's wire declarations.
//!
//! WHAT IS DELIBERATELY ABSENT, for the same reasons the sibling modules state: constraint
//! traits (the validating walk runs on operation INPUTS, and both shapes here are
//! output-only), `with_list_member(..)` (read only by the XML codecs; this service's sole
//! protocol is restJson1), `@jsonName`/`@xmlName` (no member below declares either, so each
//! one's wire name IS its Smithy member name) and a `DeserializableStruct` impl (an
//! operation's `Output` only has to be serializable, and nothing in this emulator reads a
//! response back).
//!
//! Each member list below is the model's, member for member: same shape ids, same wire
//! names, same order (the member index is that position), same shape types.

use ::aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use ::aws_smithy_schema::traits::TimestampFormat;
use ::aws_smithy_schema::{Schema, ShapeId, ShapeType};

use super::{GetRecommendationOutput, StartRecommendationOutput};

/// The namespace every shape of this service lives in.
const NS: &str = "com.amazonaws.bedrockagentcore";

impl StartRecommendationOutput {
    pub const M_RECOMMENDATION_ID: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#StartRecommendationResponse$recommendationId",
            NS,
            "recommendationId",
        ),
        ShapeType::String,
        "recommendationId",
        0,
    );

    pub const M_RECOMMENDATION_ARN: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#StartRecommendationResponse$recommendationArn",
            NS,
            "recommendationArn",
        ),
        ShapeType::String,
        "recommendationArn",
        1,
    );

    pub const M_NAME: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#StartRecommendationResponse$name",
            NS,
            "name",
        ),
        ShapeType::String,
        "name",
        2,
    );

    pub const M_DESCRIPTION: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#StartRecommendationResponse$description",
            NS,
            "description",
        ),
        ShapeType::String,
        "description",
        3,
    );

    pub const M_TYPE: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#StartRecommendationResponse$type",
            NS,
            "type",
        ),
        ShapeType::String,
        "type",
        4,
    );

    pub const M_RECOMMENDATION_CONFIG: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#StartRecommendationResponse$recommendationConfig",
            NS,
            "recommendationConfig",
        ),
        ShapeType::Union,
        "recommendationConfig",
        5,
    );

    pub const M_STATUS: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#StartRecommendationResponse$status",
            NS,
            "status",
        ),
        ShapeType::String,
        "status",
        6,
    );

    /// Carries `@timestampFormat("date-time")`, hence the format the derive cannot attach.
    pub const M_CREATED_AT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#StartRecommendationResponse$createdAt",
            NS,
            "createdAt",
        ),
        ShapeType::Timestamp,
        "createdAt",
        7,
    )
    .with_timestamp_format(TimestampFormat::DateTime);

    /// Carries `@timestampFormat("date-time")`, hence the format the derive cannot attach.
    pub const M_UPDATED_AT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#StartRecommendationResponse$updatedAt",
            NS,
            "updatedAt",
        ),
        ShapeType::Timestamp,
        "updatedAt",
        8,
    )
    .with_timestamp_format(TimestampFormat::DateTime);

    pub const SCHEMA: Schema = Schema::new_struct(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#StartRecommendationResponse",
            NS,
            "StartRecommendationResponse",
        ),
        ShapeType::Structure,
        &[
            &Self::M_RECOMMENDATION_ID,
            &Self::M_RECOMMENDATION_ARN,
            &Self::M_NAME,
            &Self::M_DESCRIPTION,
            &Self::M_TYPE,
            &Self::M_RECOMMENDATION_CONFIG,
            &Self::M_STATUS,
            &Self::M_CREATED_AT,
            &Self::M_UPDATED_AT,
        ],
    );
}

pub static START_RECOMMENDATION_OUTPUT_SCHEMA: &Schema = &StartRecommendationOutput::SCHEMA;

impl SerializableStruct for StartRecommendationOutput {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        s.write_string(&Self::M_RECOMMENDATION_ID, self.recommendation_id.as_str())?;
        s.write_string(
            &Self::M_RECOMMENDATION_ARN,
            self.recommendation_arn.as_str(),
        )?;
        s.write_string(&Self::M_NAME, self.name.as_str())?;
        if let Some(description) = self.description.as_ref() {
            s.write_string(&Self::M_DESCRIPTION, description.as_str())?;
        }
        s.write_string(&Self::M_TYPE, self.r#type.as_str())?;
        s.write_struct(&Self::M_RECOMMENDATION_CONFIG, &self.recommendation_config)?;
        s.write_string(&Self::M_STATUS, self.status.as_str())?;
        s.write_timestamp(&Self::M_CREATED_AT, &self.created_at)?;
        s.write_timestamp(&Self::M_UPDATED_AT, &self.updated_at)?;
        Ok(())
    }
}

impl GetRecommendationOutput {
    pub const M_RECOMMENDATION_ID: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse$recommendationId",
            NS,
            "recommendationId",
        ),
        ShapeType::String,
        "recommendationId",
        0,
    );

    pub const M_RECOMMENDATION_ARN: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse$recommendationArn",
            NS,
            "recommendationArn",
        ),
        ShapeType::String,
        "recommendationArn",
        1,
    );

    pub const M_NAME: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse$name",
            NS,
            "name",
        ),
        ShapeType::String,
        "name",
        2,
    );

    pub const M_DESCRIPTION: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse$description",
            NS,
            "description",
        ),
        ShapeType::String,
        "description",
        3,
    );

    pub const M_TYPE: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse$type",
            NS,
            "type",
        ),
        ShapeType::String,
        "type",
        4,
    );

    pub const M_RECOMMENDATION_CONFIG: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse$recommendationConfig",
            NS,
            "recommendationConfig",
        ),
        ShapeType::Union,
        "recommendationConfig",
        5,
    );

    pub const M_STATUS: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse$status",
            NS,
            "status",
        ),
        ShapeType::String,
        "status",
        6,
    );

    /// Carries `@timestampFormat("date-time")`, hence the format the derive cannot attach.
    pub const M_CREATED_AT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse$createdAt",
            NS,
            "createdAt",
        ),
        ShapeType::Timestamp,
        "createdAt",
        7,
    )
    .with_timestamp_format(TimestampFormat::DateTime);

    /// Carries `@timestampFormat("date-time")`, hence the format the derive cannot attach.
    pub const M_UPDATED_AT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse$updatedAt",
            NS,
            "updatedAt",
        ),
        ShapeType::Timestamp,
        "updatedAt",
        8,
    )
    .with_timestamp_format(TimestampFormat::DateTime);

    pub const M_RECOMMENDATION_RESULT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse$recommendationResult",
            NS,
            "recommendationResult",
        ),
        ShapeType::Union,
        "recommendationResult",
        9,
    );

    pub const M_KMS_KEY_ARN: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse$kmsKeyArn",
            NS,
            "kmsKeyArn",
        ),
        ShapeType::String,
        "kmsKeyArn",
        10,
    );

    pub const SCHEMA: Schema = Schema::new_struct(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#GetRecommendationResponse",
            NS,
            "GetRecommendationResponse",
        ),
        ShapeType::Structure,
        &[
            &Self::M_RECOMMENDATION_ID,
            &Self::M_RECOMMENDATION_ARN,
            &Self::M_NAME,
            &Self::M_DESCRIPTION,
            &Self::M_TYPE,
            &Self::M_RECOMMENDATION_CONFIG,
            &Self::M_STATUS,
            &Self::M_CREATED_AT,
            &Self::M_UPDATED_AT,
            &Self::M_RECOMMENDATION_RESULT,
            &Self::M_KMS_KEY_ARN,
        ],
    );
}

pub static GET_RECOMMENDATION_OUTPUT_SCHEMA: &Schema = &GetRecommendationOutput::SCHEMA;

impl SerializableStruct for GetRecommendationOutput {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        s.write_string(&Self::M_RECOMMENDATION_ID, self.recommendation_id.as_str())?;
        s.write_string(
            &Self::M_RECOMMENDATION_ARN,
            self.recommendation_arn.as_str(),
        )?;
        s.write_string(&Self::M_NAME, self.name.as_str())?;
        if let Some(description) = self.description.as_ref() {
            s.write_string(&Self::M_DESCRIPTION, description.as_str())?;
        }
        s.write_string(&Self::M_TYPE, self.r#type.as_str())?;
        s.write_struct(&Self::M_RECOMMENDATION_CONFIG, &self.recommendation_config)?;
        s.write_string(&Self::M_STATUS, self.status.as_str())?;
        s.write_timestamp(&Self::M_CREATED_AT, &self.created_at)?;
        s.write_timestamp(&Self::M_UPDATED_AT, &self.updated_at)?;
        if let Some(recommendation_result) = self.recommendation_result.as_ref() {
            s.write_struct(&Self::M_RECOMMENDATION_RESULT, recommendation_result)?;
        }
        if let Some(kms_key_arn) = self.kms_key_arn.as_ref() {
            s.write_string(&Self::M_KMS_KEY_ARN, kms_key_arn.as_str())?;
        }
        Ok(())
    }
}
