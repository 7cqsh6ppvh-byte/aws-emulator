// SPDX-License-Identifier: CC0-1.0

//! The schema and the serializer for the PAYMENT INTENT shapes, whose timestamp members
//! carry a format the vendored derive cannot attach.
//!
//! WHY THIS MODULE EXISTS. `PaymentIntent$createdAt` / `$updatedAt`, `Capture$createdAt` /
//! `$updatedAt` and `CreateBuyerApprovalUrlResponse$expiresAt` all target
//! `com.amazonaws.bedrockagentcore#DateTimestamp`, which carries
//! `@timestampFormat("date-time")`
//! (`smithy_query(query="shape",shape="PaymentIntent,Capture,DateTimestamp",model_path="services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/smithy-model/com-amazonaws-bedrockagentcore-amazonbedrockagentcore.json")`),
//! so on this service's restJson1 wire each of those members is an RFC 3339 / ISO-8601
//! STRING. `vendor/smithy-macros` never emits `.with_timestamp_format(..)` onto a member
//! schema, so a member the derive built went onto the wire as a bare epoch number — not even
//! the modelled JSON type. This is the same gap, and the same compensation, as
//! [`super::date_time_wire`]: the payment-intent family is declared here rather than beside
//! the tools and payment-session shapes so each file holds one resource family's wire
//! declarations.
//!
//! WHAT IS DELIBERATELY ABSENT, for the same reasons the sibling module states: constraint
//! traits (the validating walk runs on operation INPUTS, and every shape here is
//! output-only), `with_list_member(..)` (read only by the XML codecs; this service's sole
//! protocol is restJson1) and `@jsonName`/`@xmlName` (no member below declares either, so
//! each one's wire name IS its Smithy member name).
//!
//! `PaymentIntent` and `Capture` are NESTED shapes rather than operation outputs, so they
//! carry a `DeserializableStruct` impl as well: the derived operation outputs that nest them
//! require it of every member type. Nothing in this emulator reads such a response back.
//!
//! Each member list below is the model's, member for member: same shape ids, same wire
//! names, same order (the member index is that position), same shape types.

use ::aws_smithy_schema::serde::{
    SerdeError, SerializableStruct, ShapeDeserializer, ShapeSerializer,
};
use ::aws_smithy_schema::traits::TimestampFormat;
use ::aws_smithy_schema::{Schema, ShapeId, ShapeType};
use ::aws_smithy_schema_server::{missing_member, DeserializableStruct};

use super::{
    Capture, CreateBuyerApprovalUrlOutput, PaymentIntent, PaymentIntentAmount,
    PaymentIntentCheckoutDetails,
};

/// The namespace every shape of this service lives in.
const NS: &str = "com.amazonaws.bedrockagentcore";

impl Capture {
    pub const M_CAPTURE_ID: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#Capture$captureId",
            NS,
            "captureId",
        ),
        ShapeType::String,
        "captureId",
        0,
    );

    pub const M_CAPTURE_AMOUNT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#Capture$captureAmount",
            NS,
            "captureAmount",
        ),
        ShapeType::Structure,
        "captureAmount",
        1,
    );

    pub const M_STATUS: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#Capture$status",
            NS,
            "status",
        ),
        ShapeType::String,
        "status",
        2,
    );

    pub const M_PARTNER_CAPTURE_REFERENCE: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#Capture$partnerCaptureReference",
            NS,
            "partnerCaptureReference",
        ),
        ShapeType::String,
        "partnerCaptureReference",
        3,
    );

    /// Targets `DateTimestamp`, hence the format the derive cannot attach.
    pub const M_CREATED_AT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#Capture$createdAt",
            NS,
            "createdAt",
        ),
        ShapeType::Timestamp,
        "createdAt",
        4,
    )
    .with_timestamp_format(TimestampFormat::DateTime);

    /// Targets `DateTimestamp`, hence the format the derive cannot attach.
    pub const M_UPDATED_AT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#Capture$updatedAt",
            NS,
            "updatedAt",
        ),
        ShapeType::Timestamp,
        "updatedAt",
        5,
    )
    .with_timestamp_format(TimestampFormat::DateTime);

    pub const SCHEMA: Schema = Schema::new_struct(
        ShapeId::from_static("com.amazonaws.bedrockagentcore#Capture", NS, "Capture"),
        ShapeType::Structure,
        &[
            &Self::M_CAPTURE_ID,
            &Self::M_CAPTURE_AMOUNT,
            &Self::M_STATUS,
            &Self::M_PARTNER_CAPTURE_REFERENCE,
            &Self::M_CREATED_AT,
            &Self::M_UPDATED_AT,
        ],
    );
}

pub static CAPTURE_SCHEMA: &Schema = &Capture::SCHEMA;

impl SerializableStruct for Capture {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        s.write_string(&Self::M_CAPTURE_ID, self.capture_id.as_str())?;
        s.write_struct(&Self::M_CAPTURE_AMOUNT, &self.capture_amount)?;
        s.write_string(&Self::M_STATUS, self.status.as_str())?;
        if let Some(reference) = self.partner_capture_reference.as_ref() {
            s.write_string(&Self::M_PARTNER_CAPTURE_REFERENCE, reference.as_str())?;
        }
        s.write_timestamp(&Self::M_CREATED_AT, &self.created_at)?;
        s.write_timestamp(&Self::M_UPDATED_AT, &self.updated_at)?;
        Ok(())
    }
}

impl DeserializableStruct for Capture {
    fn deserialize(d: &mut dyn ShapeDeserializer) -> Result<Self, SerdeError> {
        let mut capture_id = None;
        let mut capture_amount = None;
        let mut status = None;
        let mut partner_capture_reference = None;
        let mut created_at = None;
        let mut updated_at = None;
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            match member.member_index() {
                Some(0) => capture_id = Some(d.read_string(&Self::M_CAPTURE_ID)?),
                Some(1) => capture_amount = Some(PaymentIntentAmount::deserialize(d)?),
                Some(2) => status = Some(d.read_string(&Self::M_STATUS)?),
                Some(3) => {
                    partner_capture_reference =
                        Some(d.read_string(&Self::M_PARTNER_CAPTURE_REFERENCE)?);
                }
                Some(4) => created_at = Some(d.read_timestamp(&Self::M_CREATED_AT)?),
                Some(5) => updated_at = Some(d.read_timestamp(&Self::M_UPDATED_AT)?),
                _ => {}
            }
            Ok(())
        })?;
        Ok(Self {
            capture_id: capture_id.ok_or_else(|| missing_member("captureId"))?,
            capture_amount: capture_amount.ok_or_else(|| missing_member("captureAmount"))?,
            status: status.ok_or_else(|| missing_member("status"))?,
            partner_capture_reference,
            created_at: created_at.ok_or_else(|| missing_member("createdAt"))?,
            updated_at: updated_at.ok_or_else(|| missing_member("updatedAt"))?,
        })
    }
}

impl PaymentIntent {
    pub const M_PAYMENT_INTENT_ID: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$paymentIntentId",
            NS,
            "paymentIntentId",
        ),
        ShapeType::String,
        "paymentIntentId",
        0,
    );

    pub const M_PAYMENT_MANAGER_ARN: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$paymentManagerArn",
            NS,
            "paymentManagerArn",
        ),
        ShapeType::String,
        "paymentManagerArn",
        1,
    );

    pub const M_VERSION: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$version",
            NS,
            "version",
        ),
        ShapeType::Integer,
        "version",
        2,
    );

    pub const M_BUYER_APPROVAL_STATUS: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$buyerApprovalStatus",
            NS,
            "buyerApprovalStatus",
        ),
        ShapeType::String,
        "buyerApprovalStatus",
        3,
    );

    pub const M_PAYMENT_CONNECTOR_ID: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$paymentConnectorId",
            NS,
            "paymentConnectorId",
        ),
        ShapeType::String,
        "paymentConnectorId",
        4,
    );

    pub const M_CHECKOUT_DETAILS: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$checkoutDetails",
            NS,
            "checkoutDetails",
        ),
        ShapeType::Structure,
        "checkoutDetails",
        5,
    );

    pub const M_STATUS: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$status",
            NS,
            "status",
        ),
        ShapeType::String,
        "status",
        6,
    );

    pub const M_CAPTURE_STRATEGY: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$captureStrategy",
            NS,
            "captureStrategy",
        ),
        ShapeType::String,
        "captureStrategy",
        7,
    );

    pub const M_AUTHORIZED_AMOUNT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$authorizedAmount",
            NS,
            "authorizedAmount",
        ),
        ShapeType::Structure,
        "authorizedAmount",
        8,
    );

    pub const M_CAPTURED_AMOUNT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$capturedAmount",
            NS,
            "capturedAmount",
        ),
        ShapeType::Structure,
        "capturedAmount",
        9,
    );

    pub const M_PARTNER_INTENT_REFERENCE: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$partnerIntentReference",
            NS,
            "partnerIntentReference",
        ),
        ShapeType::String,
        "partnerIntentReference",
        10,
    );

    pub const M_PARTNER_AUTHORIZATION_REFERENCE: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$partnerAuthorizationReference",
            NS,
            "partnerAuthorizationReference",
        ),
        ShapeType::String,
        "partnerAuthorizationReference",
        11,
    );

    pub const M_CAPTURES: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$captures",
            NS,
            "captures",
        ),
        ShapeType::List,
        "captures",
        12,
    );

    /// Targets `DateTimestamp`, hence the format the derive cannot attach.
    pub const M_CREATED_AT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$createdAt",
            NS,
            "createdAt",
        ),
        ShapeType::Timestamp,
        "createdAt",
        13,
    )
    .with_timestamp_format(TimestampFormat::DateTime);

    /// Targets `DateTimestamp`, hence the format the derive cannot attach.
    pub const M_UPDATED_AT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent$updatedAt",
            NS,
            "updatedAt",
        ),
        ShapeType::Timestamp,
        "updatedAt",
        14,
    )
    .with_timestamp_format(TimestampFormat::DateTime);

    pub const SCHEMA: Schema = Schema::new_struct(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#PaymentIntent",
            NS,
            "PaymentIntent",
        ),
        ShapeType::Structure,
        &[
            &Self::M_PAYMENT_INTENT_ID,
            &Self::M_PAYMENT_MANAGER_ARN,
            &Self::M_VERSION,
            &Self::M_BUYER_APPROVAL_STATUS,
            &Self::M_PAYMENT_CONNECTOR_ID,
            &Self::M_CHECKOUT_DETAILS,
            &Self::M_STATUS,
            &Self::M_CAPTURE_STRATEGY,
            &Self::M_AUTHORIZED_AMOUNT,
            &Self::M_CAPTURED_AMOUNT,
            &Self::M_PARTNER_INTENT_REFERENCE,
            &Self::M_PARTNER_AUTHORIZATION_REFERENCE,
            &Self::M_CAPTURES,
            &Self::M_CREATED_AT,
            &Self::M_UPDATED_AT,
        ],
    );
}

pub static PAYMENT_INTENT_SCHEMA: &Schema = &PaymentIntent::SCHEMA;

impl SerializableStruct for PaymentIntent {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        s.write_string(&Self::M_PAYMENT_INTENT_ID, self.payment_intent_id.as_str())?;
        s.write_string(
            &Self::M_PAYMENT_MANAGER_ARN,
            self.payment_manager_arn.as_str(),
        )?;
        s.write_integer(&Self::M_VERSION, self.version)?;
        s.write_string(
            &Self::M_BUYER_APPROVAL_STATUS,
            self.buyer_approval_status.as_str(),
        )?;
        s.write_string(
            &Self::M_PAYMENT_CONNECTOR_ID,
            self.payment_connector_id.as_str(),
        )?;
        s.write_struct(&Self::M_CHECKOUT_DETAILS, &self.checkout_details)?;
        s.write_string(&Self::M_STATUS, self.status.as_str())?;
        if let Some(strategy) = self.capture_strategy.as_ref() {
            s.write_string(&Self::M_CAPTURE_STRATEGY, strategy.as_str())?;
        }
        if let Some(amount) = self.authorized_amount.as_ref() {
            s.write_struct(&Self::M_AUTHORIZED_AMOUNT, amount)?;
        }
        if let Some(amount) = self.captured_amount.as_ref() {
            s.write_struct(&Self::M_CAPTURED_AMOUNT, amount)?;
        }
        if let Some(reference) = self.partner_intent_reference.as_ref() {
            s.write_string(&Self::M_PARTNER_INTENT_REFERENCE, reference.as_str())?;
        }
        if let Some(reference) = self.partner_authorization_reference.as_ref() {
            s.write_string(
                &Self::M_PARTNER_AUTHORIZATION_REFERENCE,
                reference.as_str(),
            )?;
        }
        if let Some(captures) = self.captures.as_ref() {
            s.write_list(&Self::M_CAPTURES, &|list| {
                for capture in captures {
                    list.write_struct(&Capture::SCHEMA, capture)?;
                }
                Ok(())
            })?;
        }
        s.write_timestamp(&Self::M_CREATED_AT, &self.created_at)?;
        s.write_timestamp(&Self::M_UPDATED_AT, &self.updated_at)?;
        Ok(())
    }
}

impl DeserializableStruct for PaymentIntent {
    fn deserialize(d: &mut dyn ShapeDeserializer) -> Result<Self, SerdeError> {
        let mut payment_intent_id = None;
        let mut payment_manager_arn = None;
        let mut version = None;
        let mut buyer_approval_status = None;
        let mut payment_connector_id = None;
        let mut checkout_details = None;
        let mut status = None;
        let mut capture_strategy = None;
        let mut authorized_amount = None;
        let mut captured_amount = None;
        let mut partner_intent_reference = None;
        let mut partner_authorization_reference = None;
        let mut captures: Option<Vec<Capture>> = None;
        let mut created_at = None;
        let mut updated_at = None;
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            match member.member_index() {
                Some(0) => payment_intent_id = Some(d.read_string(&Self::M_PAYMENT_INTENT_ID)?),
                Some(1) => {
                    payment_manager_arn = Some(d.read_string(&Self::M_PAYMENT_MANAGER_ARN)?);
                }
                Some(2) => version = Some(d.read_integer(&Self::M_VERSION)?),
                Some(3) => {
                    buyer_approval_status = Some(d.read_string(&Self::M_BUYER_APPROVAL_STATUS)?);
                }
                Some(4) => {
                    payment_connector_id = Some(d.read_string(&Self::M_PAYMENT_CONNECTOR_ID)?);
                }
                Some(5) => {
                    checkout_details = Some(PaymentIntentCheckoutDetails::deserialize(d)?);
                }
                Some(6) => status = Some(d.read_string(&Self::M_STATUS)?),
                Some(7) => capture_strategy = Some(d.read_string(&Self::M_CAPTURE_STRATEGY)?),
                Some(8) => authorized_amount = Some(PaymentIntentAmount::deserialize(d)?),
                Some(9) => captured_amount = Some(PaymentIntentAmount::deserialize(d)?),
                Some(10) => {
                    partner_intent_reference =
                        Some(d.read_string(&Self::M_PARTNER_INTENT_REFERENCE)?);
                }
                Some(11) => {
                    partner_authorization_reference =
                        Some(d.read_string(&Self::M_PARTNER_AUTHORIZATION_REFERENCE)?);
                }
                Some(12) => {
                    let mut read = Vec::new();
                    d.read_list(&Self::M_CAPTURES, &mut |element| {
                        read.push(Capture::deserialize(element)?);
                        Ok(())
                    })?;
                    captures = Some(read);
                }
                Some(13) => created_at = Some(d.read_timestamp(&Self::M_CREATED_AT)?),
                Some(14) => updated_at = Some(d.read_timestamp(&Self::M_UPDATED_AT)?),
                _ => {}
            }
            Ok(())
        })?;
        Ok(Self {
            payment_intent_id: payment_intent_id
                .ok_or_else(|| missing_member("paymentIntentId"))?,
            payment_manager_arn: payment_manager_arn
                .ok_or_else(|| missing_member("paymentManagerArn"))?,
            version: version.ok_or_else(|| missing_member("version"))?,
            buyer_approval_status: buyer_approval_status
                .ok_or_else(|| missing_member("buyerApprovalStatus"))?,
            payment_connector_id: payment_connector_id
                .ok_or_else(|| missing_member("paymentConnectorId"))?,
            checkout_details: checkout_details
                .ok_or_else(|| missing_member("checkoutDetails"))?,
            status: status.ok_or_else(|| missing_member("status"))?,
            capture_strategy,
            authorized_amount,
            captured_amount,
            partner_intent_reference,
            partner_authorization_reference,
            captures,
            created_at: created_at.ok_or_else(|| missing_member("createdAt"))?,
            updated_at: updated_at.ok_or_else(|| missing_member("updatedAt"))?,
        })
    }
}

impl CreateBuyerApprovalUrlOutput {
    pub const M_PAYMENT_INTENT_ID: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#CreateBuyerApprovalUrlResponse$paymentIntentId",
            NS,
            "paymentIntentId",
        ),
        ShapeType::String,
        "paymentIntentId",
        0,
    );

    pub const M_PAYMENT_INTENT_VERSION: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#CreateBuyerApprovalUrlResponse$paymentIntentVersion",
            NS,
            "paymentIntentVersion",
        ),
        ShapeType::Integer,
        "paymentIntentVersion",
        1,
    );

    pub const M_BUYER_APPROVAL_URL: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#CreateBuyerApprovalUrlResponse$buyerApprovalUrl",
            NS,
            "buyerApprovalUrl",
        ),
        ShapeType::String,
        "buyerApprovalUrl",
        2,
    );

    /// Targets `DateTimestamp`, hence the format the derive cannot attach.
    pub const M_EXPIRES_AT: Schema = Schema::new_member(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#CreateBuyerApprovalUrlResponse$expiresAt",
            NS,
            "expiresAt",
        ),
        ShapeType::Timestamp,
        "expiresAt",
        3,
    )
    .with_timestamp_format(TimestampFormat::DateTime);

    pub const SCHEMA: Schema = Schema::new_struct(
        ShapeId::from_static(
            "com.amazonaws.bedrockagentcore#CreateBuyerApprovalUrlResponse",
            NS,
            "CreateBuyerApprovalUrlResponse",
        ),
        ShapeType::Structure,
        &[
            &Self::M_PAYMENT_INTENT_ID,
            &Self::M_PAYMENT_INTENT_VERSION,
            &Self::M_BUYER_APPROVAL_URL,
            &Self::M_EXPIRES_AT,
        ],
    );
}

pub static CREATE_BUYER_APPROVAL_URL_OUTPUT_SCHEMA: &Schema = &CreateBuyerApprovalUrlOutput::SCHEMA;

impl SerializableStruct for CreateBuyerApprovalUrlOutput {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        s.write_string(&Self::M_PAYMENT_INTENT_ID, self.payment_intent_id.as_str())?;
        s.write_integer(
            &Self::M_PAYMENT_INTENT_VERSION,
            self.payment_intent_version,
        )?;
        s.write_string(
            &Self::M_BUYER_APPROVAL_URL,
            self.buyer_approval_url.as_str(),
        )?;
        s.write_timestamp(&Self::M_EXPIRES_AT, &self.expires_at)?;
        Ok(())
    }
}
