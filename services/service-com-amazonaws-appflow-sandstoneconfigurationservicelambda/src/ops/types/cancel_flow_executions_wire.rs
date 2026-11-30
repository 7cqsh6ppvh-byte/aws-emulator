// SPDX-License-Identifier: CC0-1.0

//! The `CancelFlowExecutionsResponse` AppFlow answers a cancellation with, as the WIRE
//! carries it.
//!
//! WHY THIS MODULE EXISTS. `#[smithy_macros::smithy(shape = ...)]` derives a structure's
//! `Schema`, its serializer and its deserializer from the on-disk model's member list, and
//! it admits EXACTLY that list: a Rust field with no member behind it is a compile error, so
//! a member the service really reports but the published model omits cannot be declared
//! through the derive at all. The published model declares one member on this response —
//! `invalidExecutions` (`smithy_query(query="operation", operation="CancelFlowExecutions")`)
//! — while AppFlow answers a cancellation that NAMES runs with the whole classification of
//! those runs: `validExecutions` beside it, and `invalidExecutionsWithContext`, which pairs
//! each run it could not cancel with the reason. So this module emits for
//! `CancelFlowExecutionsResponse` the same items the derive emits: one member schema per
//! member (index = its position in the member list), the struct `SCHEMA` naming them in that
//! order, the `CANCEL_FLOW_EXECUTIONS_OUTPUT_SCHEMA` static and the `SerializableStruct` /
//! `DeserializableStruct` pair. The run record and the connector configuration need the same
//! treatment for the same reason (see [`super::execution_record_wire`] and
//! [`super::connector_configuration_wire`]).
//!
//! The model's own member keeps the index and the position the model gives it; the members it
//! does not declare are appended LAST, with their shape ids in a namespace of their own
//! ([`RECORDED_NAMESPACE`]), so neither can claim to be modelled nor collide with a member
//! the model may declare later — a model refresh only has to move them into place and put the
//! derive back. The ids never leave the process: the JSON codec writes a member's NAME as the
//! object key.
//!
//! WHAT IS DELIBERATELY ABSENT, for the same reason the derive's own output would be inert
//! here: the constraint traits (the validating walk runs on operation INPUTS only, and this
//! structure is output-only), the `@http` chain (baked on only for an operation's input) and
//! `@jsonName` (no member here declares one: each one's wire name IS its member name).
//!
//! Nothing here decides a VALUE: every member is written from what the store holds for the
//! runs the request named (`crate::state::Flow::begin_cancelling_execution` classifies each
//! one and `crate::state::NamedRunCancellation::to_invalid_execution` reports the reason).

use ::aws_smithy_schema::serde::{
    SerdeError, SerializableStruct, ShapeDeserializer, ShapeSerializer,
};
use ::aws_smithy_schema::{Schema, ShapeId, ShapeType};
use ::aws_smithy_schema_server::DeserializableStruct;

/// The namespace the model's own shapes sit in.
const MODEL_NAMESPACE: &str = "com.amazonaws.appflow";

/// The namespace a member the published model does not declare sits in: NOT this service's
/// own, so a hand-written member can never be mistaken for a modelled one.
const RECORDED_NAMESPACE: &str = "com.amazonaws.appflow.recorded";

/// What a cancellation did with the runs it addressed.
///
/// The first member is `com.amazonaws.appflow#CancelFlowExecutionsResponse`'s own. The other
/// two are the ones AppFlow reports beyond the published model:
///
/// * `validExecutions` — the runs the request named that this flow started cancelling;
/// * `invalidExecutionsWithContext` — one entry per run reported in `invalidExecutions`,
///   carrying that run's id, the error code naming why the flow could not cancel it and
///   that reason in one sentence.
///
/// Every member is optional, and a cancellation that names no run at all reports none of
/// them: there is no classification of named runs to report, so the answer is the empty
/// document.
#[derive(Debug, Clone, Default)]
pub struct CancelFlowExecutionsOutput {
    pub invalid_executions: Option<Vec<String>>,
    pub valid_executions: Option<Vec<String>>,
    pub invalid_executions_with_context: Option<Vec<InvalidExecutionWithContext>>,
}

impl CancelFlowExecutionsOutput {
    /// One member the model declares, as the codegen emits a member schema: its shape id,
    /// its shape type, its wire name and its index in the member list.
    const fn member(
        id: &'static str,
        name: &'static str,
        shape_type: ShapeType,
        index: usize,
    ) -> Schema {
        Schema::new_member(
            ShapeId::from_static(id, MODEL_NAMESPACE, name),
            shape_type,
            name,
            index,
        )
    }

    /// One member the published model does not declare: the same schema, with its shape id
    /// in [`RECORDED_NAMESPACE`].
    const fn recorded_member(
        id: &'static str,
        name: &'static str,
        shape_type: ShapeType,
        index: usize,
    ) -> Schema {
        Schema::new_member(
            ShapeId::from_static(id, RECORDED_NAMESPACE, name),
            shape_type,
            name,
            index,
        )
    }

    pub const M_INVALID_EXECUTIONS: Schema = Self::member(
        "com.amazonaws.appflow#CancelFlowExecutionsResponse$invalidExecutions",
        "invalidExecutions",
        ShapeType::List,
        0,
    );
    pub const M_VALID_EXECUTIONS: Schema = Self::recorded_member(
        "com.amazonaws.appflow.recorded#CancelFlowExecutionsResponse$validExecutions",
        "validExecutions",
        ShapeType::List,
        1,
    );
    pub const M_INVALID_EXECUTIONS_WITH_CONTEXT: Schema = Self::recorded_member(
        "com.amazonaws.appflow.recorded#CancelFlowExecutionsResponse$invalidExecutionsWithContext",
        "invalidExecutionsWithContext",
        ShapeType::List,
        2,
    );

    pub const SCHEMA: Schema = Schema::new_struct(
        ShapeId::from_static(
            "com.amazonaws.appflow#CancelFlowExecutionsResponse",
            MODEL_NAMESPACE,
            "CancelFlowExecutionsResponse",
        ),
        ShapeType::Structure,
        &[
            &Self::M_INVALID_EXECUTIONS,
            &Self::M_VALID_EXECUTIONS,
            &Self::M_INVALID_EXECUTIONS_WITH_CONTEXT,
        ],
    );
}

pub static CANCEL_FLOW_EXECUTIONS_OUTPUT_SCHEMA: &Schema = &CancelFlowExecutionsOutput::SCHEMA;

/// Write one list of run ids, the way the codegen writes a `list<string>` member: every
/// element against the member's own schema.
fn write_execution_ids(
    s: &mut dyn ShapeSerializer,
    member: &Schema,
    values: &[String],
) -> Result<(), SerdeError> {
    s.write_list(member, &|element| {
        for value in values.iter() {
            element.write_string(member, value.as_str())?;
        }
        Ok(())
    })
}

/// Read one list of run ids, the way the codegen reads a `list<string>` member.
fn read_execution_ids(
    d: &mut dyn ShapeDeserializer,
    member: &Schema,
) -> Result<Vec<String>, SerdeError> {
    let mut values: Vec<String> = Vec::new();
    d.read_list(member, &mut |element| {
        values.push(element.read_string(member)?);
        Ok(())
    })?;
    Ok(values)
}

impl SerializableStruct for CancelFlowExecutionsOutput {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        if let Some(value) = self.invalid_executions.as_ref() {
            write_execution_ids(s, &Self::M_INVALID_EXECUTIONS, value)?;
        }
        if let Some(value) = self.valid_executions.as_ref() {
            write_execution_ids(s, &Self::M_VALID_EXECUTIONS, value)?;
        }
        if let Some(value) = self.invalid_executions_with_context.as_ref() {
            s.write_list(&Self::M_INVALID_EXECUTIONS_WITH_CONTEXT, &|element| {
                for entry in value.iter() {
                    element.write_struct(&InvalidExecutionWithContext::SCHEMA, entry)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

impl DeserializableStruct for CancelFlowExecutionsOutput {
    fn deserialize(d: &mut dyn ShapeDeserializer) -> Result<Self, SerdeError> {
        let mut output = Self::default();
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            match member.member_index() {
                Some(0) => {
                    output.invalid_executions =
                        Some(read_execution_ids(d, &Self::M_INVALID_EXECUTIONS)?)
                }
                Some(1) => {
                    output.valid_executions = Some(read_execution_ids(d, &Self::M_VALID_EXECUTIONS)?)
                }
                Some(2) => {
                    let mut entries: Vec<InvalidExecutionWithContext> = Vec::new();
                    d.read_list(&Self::M_INVALID_EXECUTIONS_WITH_CONTEXT, &mut |element| {
                        entries.push(InvalidExecutionWithContext::deserialize(element)?);
                        Ok(())
                    })?;
                    output.invalid_executions_with_context = Some(entries);
                }
                _ => {}
            }
            Ok(())
        })?;
        Ok(output)
    }
}

/// One run a cancellation could not cancel, with the context the answer reports for it.
///
/// A shape the published model does not declare at all, so the whole structure lives in
/// [`RECORDED_NAMESPACE`]. The entry carries exactly the three members AppFlow reports for
/// such a run: `executionId` is the run the request named — the same id the answer also
/// carries in `invalidExecutions` — and `errorCode` / `message` are why this flow could not
/// cancel it (`crate::state::NamedRunCancellation::to_invalid_execution`), which is the whole
/// of what this entry says that the bare id does not. `message` is named as AppFlow names
/// it, the same way every error sentence this service reports is carried in a `message`
/// member.
#[derive(Debug, Clone, Default)]
pub struct InvalidExecutionWithContext {
    pub execution_id: Option<String>,
    pub error_code: Option<String>,
    pub message: Option<String>,
}

impl InvalidExecutionWithContext {
    /// One member of this entry, as the codegen emits a member schema: its shape id, its
    /// shape type, its wire name and its index in the member list.
    const fn member(
        id: &'static str,
        name: &'static str,
        shape_type: ShapeType,
        index: usize,
    ) -> Schema {
        Schema::new_member(
            ShapeId::from_static(id, RECORDED_NAMESPACE, name),
            shape_type,
            name,
            index,
        )
    }

    pub const M_EXECUTION_ID: Schema = Self::member(
        "com.amazonaws.appflow.recorded#InvalidExecutionWithContext$executionId",
        "executionId",
        ShapeType::String,
        0,
    );
    pub const M_ERROR_CODE: Schema = Self::member(
        "com.amazonaws.appflow.recorded#InvalidExecutionWithContext$errorCode",
        "errorCode",
        ShapeType::String,
        1,
    );
    pub const M_MESSAGE: Schema = Self::member(
        "com.amazonaws.appflow.recorded#InvalidExecutionWithContext$message",
        "message",
        ShapeType::String,
        2,
    );

    pub const SCHEMA: Schema = Schema::new_struct(
        ShapeId::from_static(
            "com.amazonaws.appflow.recorded#InvalidExecutionWithContext",
            RECORDED_NAMESPACE,
            "InvalidExecutionWithContext",
        ),
        ShapeType::Structure,
        &[&Self::M_EXECUTION_ID, &Self::M_ERROR_CODE, &Self::M_MESSAGE],
    );
}

pub static INVALID_EXECUTION_WITH_CONTEXT_SCHEMA: &Schema = &InvalidExecutionWithContext::SCHEMA;

impl SerializableStruct for InvalidExecutionWithContext {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        if let Some(value) = self.execution_id.as_ref() {
            s.write_string(&Self::M_EXECUTION_ID, value.as_str())?;
        }
        if let Some(value) = self.error_code.as_ref() {
            s.write_string(&Self::M_ERROR_CODE, value.as_str())?;
        }
        if let Some(value) = self.message.as_ref() {
            s.write_string(&Self::M_MESSAGE, value.as_str())?;
        }
        Ok(())
    }
}

impl DeserializableStruct for InvalidExecutionWithContext {
    fn deserialize(d: &mut dyn ShapeDeserializer) -> Result<Self, SerdeError> {
        let mut entry = Self::default();
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            match member.member_index() {
                Some(0) => entry.execution_id = Some(d.read_string(&Self::M_EXECUTION_ID)?),
                Some(1) => entry.error_code = Some(d.read_string(&Self::M_ERROR_CODE)?),
                Some(2) => entry.message = Some(d.read_string(&Self::M_MESSAGE)?),
                _ => {}
            }
            Ok(())
        })?;
        Ok(entry)
    }
}
