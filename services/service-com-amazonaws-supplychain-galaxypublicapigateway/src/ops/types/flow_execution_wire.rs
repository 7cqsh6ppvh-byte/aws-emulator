// SPDX-License-Identifier: CC0-1.0

//! The `DataIntegrationFlowExecution` shape as the flow-execution reads answer it, with the
//! member the WIRE carries and the on-disk model does not declare.
//!
//! WHY THIS MODULE EXISTS. `#[smithy_macros::smithy(shape = ...)]` derives a structure's
//! `Schema`, its serializer and its deserializer from the model's member list, and it admits
//! EXACTLY that list: a Rust field with no member behind it is a compile error, so a member
//! the service really reports but the on-disk model omits cannot be declared through the
//! derive at all. A recorded flow-execution response carries one such member — `arguments`,
//! the arguments the run was carried out with — so the schema and the codec for the reported
//! shape are written out here, exactly as the derive would emit them, from a member list
//! that is longer than the model's. The same module as `types/flow_wire.rs`,
//! `types/instance_wire.rs` and `types/event_load_wire.rs` are for their shapes.
//!
//! The model's own members keep the indices and the order the model gives them (the order
//! `smithy_query(query="shape", shape="com.amazonaws.supplychain#DataIntegrationFlowExecution")`
//! lists them in), and the member the model does not declare is appended LAST with its shape
//! id in a namespace of its own, so it can neither claim to be modelled nor collide with a
//! member the model may declare later — a later model refresh only has to move it into place
//! and put the derive back.
//!
//! WHY THE MODELLED SHAPE IS STILL DECLARED in `types/shared_types.rs`: that one carries the
//! model's constraint traits, which is what the boundary reads a reported member's modelled
//! `@length` and `@pattern` off (`crate::service::instance_authorization`). The type below is
//! the REPORTED form, used by the two operations that answer a run; its `SCHEMA` names the
//! modelled shape it is the wire form of, so the bytes on the wire are that shape's and not a
//! new one's.
//!
//! WHAT IS DELIBERATELY ABSENT, for the same reason the derive's own output would be inert
//! here: the constraint traits (the validating walk runs on operation INPUTS only, and the
//! structures below are reported, never accepted), the `@http` chain (baked on only for an
//! operation's input), and `@jsonName`/`@xmlName` (no member below declares either, and this
//! service's sole protocol is restJson1, where a member's wire name IS its Smithy member
//! name).

use super::shared_types::{
    DataIntegrationFlowExecutionOutputMetadata, DataIntegrationFlowExecutionSourceInfo,
};

/// The service's own namespace: where the members the model DOES declare sit.
const NAMESPACE: &str = "com.amazonaws.supplychain";

/// The namespace a member the model does not declare sits in, so it cannot be mistaken for a
/// member of the shape as the model has it.
const RECORDED_NAMESPACE: &str = "com.amazonaws.supplychain.recorded";

/// The arguments one run of a flow was carried out with, as the flow-execution reads report
/// them.
///
/// RECORDED, not modelled — the whole structure, hence its shape id in
/// [`RECORDED_NAMESPACE`]. The recorded response of a run reports the S3 locations the run
/// read beside a null set of partition values and null connection-source details; those two
/// have no value this service holds and no form a recording has fixed, so only the locations
/// are reported here, and a recording of a run that has them is what fixes the other two.
///
/// A location is one S3 object, spelled as the `s3://<bucket>/<key>` URI this service's own
/// modelled members use for an S3 location (`DataIntegrationFlowExecutionOutputMetadata`'s
/// `diagnosticReportsRootS3URI` is patterned `^s3://[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]/.{1,1024}$`),
/// and the list holds the objects the run's own source names: a run whose source is a
/// data-lake dataset read no S3 object at all, which is why the recorded dataset run reports
/// the empty list.
#[derive(Debug, Clone, Default)]
pub struct DataIntegrationFlowExecutionArguments {
    pub s3_source_locations: Vec<String>,
}

#[allow(non_upper_case_globals)]
impl DataIntegrationFlowExecutionArguments {
    pub const M_S3_SOURCE_LOCATIONS: ::aws_smithy_schema::Schema =
        ::aws_smithy_schema::Schema::new_member(
            ::aws_smithy_schema::ShapeId::from_static(
                "com.amazonaws.supplychain.recorded#DataIntegrationFlowExecutionArguments$s3SourceLocations",
                RECORDED_NAMESPACE,
                "s3SourceLocations",
            ),
            ::aws_smithy_schema::ShapeType::List,
            "s3SourceLocations",
            0,
        );

    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static(
            "com.amazonaws.supplychain.recorded#DataIntegrationFlowExecutionArguments",
            RECORDED_NAMESPACE,
            "DataIntegrationFlowExecutionArguments",
        ),
        ::aws_smithy_schema::ShapeType::Structure,
        &[&Self::M_S3_SOURCE_LOCATIONS],
    );
}

impl ::aws_smithy_schema::serde::SerializableStruct for DataIntegrationFlowExecutionArguments {
    fn serialize_members(
        &self,
        s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        // A list member is written whatever its length, as the derive writes one: the empty
        // list is the value a run that read no S3 object has, not a missing member.
        s.write_list(&Self::M_S3_SOURCE_LOCATIONS, &|elements| {
            for location in &self.s3_source_locations {
                elements.write_string(&Self::M_S3_SOURCE_LOCATIONS, location.as_str())?;
            }
            Ok(())
        })
    }
}

impl ::aws_smithy_schema_server::DeserializableStruct for DataIntegrationFlowExecutionArguments {
    /// Element COUNTS here are bounded by the request body the server reads with a cap, and
    /// nesting DEPTH by the codec itself, which refuses a document nesting deeper than its
    /// own maximum — the same bounds the derive's own output relies on. This structure is
    /// REPORTED, never accepted: no operation of this service takes it as an input, so
    /// nothing a caller sends reaches this path at all.
    fn deserialize(
        d: &mut dyn ::aws_smithy_schema::serde::ShapeDeserializer,
    ) -> ::std::result::Result<Self, ::aws_smithy_schema::serde::SerdeError> {
        let mut s3_source_locations: ::std::vec::Vec<String> = ::std::vec::Vec::new();
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            if member.member_index() == ::std::option::Option::Some(0) {
                d.read_list(&Self::M_S3_SOURCE_LOCATIONS, &mut |element| {
                    s3_source_locations.push(element.read_string(&Self::M_S3_SOURCE_LOCATIONS)?);
                    Ok(())
                })?;
            }
            Ok(())
        })?;
        Ok(Self {
            s3_source_locations,
        })
    }
}

/// One run of a data-integration flow as the flow-execution reads answer it: the members
/// `smithy_query(query="shape", shape="com.amazonaws.supplychain#DataIntegrationFlowExecution")`
/// lists, in the model's own member order, plus `arguments` appended last.
///
/// `arguments` is RECORDED BEHAVIOUR, not modelled: the on-disk shape declares only
/// `instanceId`, `name`/`flowName`, `executionId`, `status`, `sourceInfo`, `message`,
/// `startTime`, `endTime` and `outputMetadata`, while the recorded response of a run also
/// reports what the run was carried out with. The model evidently predates it, so it is
/// appended LAST and a later model refresh only has to move it into place; this is also why
/// the schema and the codec are written out in this module rather than derived (see the
/// module note).
#[derive(Debug, Clone, Default)]
pub struct DataIntegrationFlowExecutionWire {
    pub instance_id: String,
    pub flow_name: String,
    pub execution_id: String,
    pub status: Option<String>,
    pub source_info: Option<DataIntegrationFlowExecutionSourceInfo>,
    pub message: Option<String>,
    pub start_time: Option<::aws_smithy_types::DateTime>,
    pub end_time: Option<::aws_smithy_types::DateTime>,
    pub output_metadata: Option<DataIntegrationFlowExecutionOutputMetadata>,
    pub arguments: Option<DataIntegrationFlowExecutionArguments>,
}

/// One member's schema, as the vendored codegen emits it: the member's shape id, its shape
/// type, its wire name and its index in the member list.
macro_rules! member_schema {
    ($wire:literal, $ty:ident, $idx:literal) => {
        ::aws_smithy_schema::Schema::new_member(
            ::aws_smithy_schema::ShapeId::from_static(
                concat!(
                    "com.amazonaws.supplychain#DataIntegrationFlowExecution$",
                    $wire
                ),
                NAMESPACE,
                $wire,
            ),
            ::aws_smithy_schema::ShapeType::$ty,
            $wire,
            $idx,
        )
    };
}

#[allow(non_upper_case_globals)]
impl DataIntegrationFlowExecutionWire {
    pub const M_INSTANCE_ID: ::aws_smithy_schema::Schema =
        member_schema!("instanceId", String, 0);
    pub const M_FLOW_NAME: ::aws_smithy_schema::Schema = member_schema!("flowName", String, 1);
    pub const M_EXECUTION_ID: ::aws_smithy_schema::Schema =
        member_schema!("executionId", String, 2);
    // `DataIntegrationFlowExecutionStatus` is an `enum` shape, which is string-encoded on
    // the wire.
    pub const M_STATUS: ::aws_smithy_schema::Schema = member_schema!("status", String, 3);
    pub const M_SOURCE_INFO: ::aws_smithy_schema::Schema =
        member_schema!("sourceInfo", Structure, 4);
    pub const M_MESSAGE: ::aws_smithy_schema::Schema = member_schema!("message", String, 5);
    pub const M_START_TIME: ::aws_smithy_schema::Schema =
        member_schema!("startTime", Timestamp, 6);
    pub const M_END_TIME: ::aws_smithy_schema::Schema = member_schema!("endTime", Timestamp, 7);
    pub const M_OUTPUT_METADATA: ::aws_smithy_schema::Schema =
        member_schema!("outputMetadata", Structure, 8);

    /// The member the model does not declare, so its shape id sits in
    /// [`RECORDED_NAMESPACE`] rather than in the service's own.
    pub const M_ARGUMENTS: ::aws_smithy_schema::Schema =
        ::aws_smithy_schema::Schema::new_member(
            ::aws_smithy_schema::ShapeId::from_static(
                "com.amazonaws.supplychain.recorded#DataIntegrationFlowExecution$arguments",
                RECORDED_NAMESPACE,
                "arguments",
            ),
            ::aws_smithy_schema::ShapeType::Structure,
            "arguments",
            9,
        );

    pub const SCHEMA: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_struct(
        ::aws_smithy_schema::ShapeId::from_static(
            "com.amazonaws.supplychain#DataIntegrationFlowExecution",
            NAMESPACE,
            "DataIntegrationFlowExecution",
        ),
        ::aws_smithy_schema::ShapeType::Structure,
        &[
            &Self::M_INSTANCE_ID,
            &Self::M_FLOW_NAME,
            &Self::M_EXECUTION_ID,
            &Self::M_STATUS,
            &Self::M_SOURCE_INFO,
            &Self::M_MESSAGE,
            &Self::M_START_TIME,
            &Self::M_END_TIME,
            &Self::M_OUTPUT_METADATA,
            &Self::M_ARGUMENTS,
        ],
    );
}

/// This shape's schema under the name the derive would have given the reported form, so a
/// caller that names it reaches the same one the codec uses.
pub static DATA_INTEGRATION_FLOW_EXECUTION_WIRE_SCHEMA: &::aws_smithy_schema::Schema =
    &DataIntegrationFlowExecutionWire::SCHEMA;

impl ::aws_smithy_schema::serde::SerializableStruct for DataIntegrationFlowExecutionWire {
    fn serialize_members(
        &self,
        s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        // The three `@required` members are written always, as the derive writes them; every
        // other one only when the run has it, so a member a run left absent carries no key.
        s.write_string(&Self::M_INSTANCE_ID, self.instance_id.as_str())?;
        s.write_string(&Self::M_FLOW_NAME, self.flow_name.as_str())?;
        s.write_string(&Self::M_EXECUTION_ID, self.execution_id.as_str())?;
        if let Some(status) = self.status.as_ref() {
            s.write_string(&Self::M_STATUS, status.as_str())?;
        }
        if let Some(source_info) = self.source_info.as_ref() {
            s.write_struct(&Self::M_SOURCE_INFO, source_info)?;
        }
        if let Some(message) = self.message.as_ref() {
            s.write_string(&Self::M_MESSAGE, message.as_str())?;
        }
        if let Some(start_time) = self.start_time.as_ref() {
            s.write_timestamp(&Self::M_START_TIME, start_time)?;
        }
        if let Some(end_time) = self.end_time.as_ref() {
            s.write_timestamp(&Self::M_END_TIME, end_time)?;
        }
        if let Some(output_metadata) = self.output_metadata.as_ref() {
            s.write_struct(&Self::M_OUTPUT_METADATA, output_metadata)?;
        }
        if let Some(arguments) = self.arguments.as_ref() {
            s.write_struct(&Self::M_ARGUMENTS, arguments)?;
        }
        Ok(())
    }
}

impl ::aws_smithy_schema_server::DeserializableStruct for DataIntegrationFlowExecutionWire {
    fn deserialize(
        d: &mut dyn ::aws_smithy_schema::serde::ShapeDeserializer,
    ) -> ::std::result::Result<Self, ::aws_smithy_schema::serde::SerdeError> {
        let mut instance_id = ::std::option::Option::None;
        let mut flow_name = ::std::option::Option::None;
        let mut execution_id = ::std::option::Option::None;
        let mut status = ::std::option::Option::None;
        let mut source_info = ::std::option::Option::None;
        let mut message = ::std::option::Option::None;
        let mut start_time = ::std::option::Option::None;
        let mut end_time = ::std::option::Option::None;
        let mut output_metadata = ::std::option::Option::None;
        let mut arguments = ::std::option::Option::None;
        d.read_struct(&Self::SCHEMA, &mut |member, d| {
            match member.member_index() {
                ::std::option::Option::Some(0) => {
                    instance_id = Some(d.read_string(&Self::M_INSTANCE_ID)?);
                }
                ::std::option::Option::Some(1) => {
                    flow_name = Some(d.read_string(&Self::M_FLOW_NAME)?);
                }
                ::std::option::Option::Some(2) => {
                    execution_id = Some(d.read_string(&Self::M_EXECUTION_ID)?);
                }
                ::std::option::Option::Some(3) => {
                    status = Some(d.read_string(&Self::M_STATUS)?);
                }
                ::std::option::Option::Some(4) => {
                    source_info = Some(<DataIntegrationFlowExecutionSourceInfo as ::aws_smithy_schema_server::DeserializableStruct>::deserialize(d)?);
                }
                ::std::option::Option::Some(5) => {
                    message = Some(d.read_string(&Self::M_MESSAGE)?);
                }
                ::std::option::Option::Some(6) => {
                    start_time = Some(d.read_timestamp(&Self::M_START_TIME)?);
                }
                ::std::option::Option::Some(7) => {
                    end_time = Some(d.read_timestamp(&Self::M_END_TIME)?);
                }
                ::std::option::Option::Some(8) => {
                    output_metadata = Some(<DataIntegrationFlowExecutionOutputMetadata as ::aws_smithy_schema_server::DeserializableStruct>::deserialize(d)?);
                }
                ::std::option::Option::Some(9) => {
                    arguments = Some(<DataIntegrationFlowExecutionArguments as ::aws_smithy_schema_server::DeserializableStruct>::deserialize(d)?);
                }
                _ => {}
            }
            Ok(())
        })?;
        Ok(Self {
            // The three members the model requires are refused by name when the wire carries
            // none, as the derive refuses them.
            instance_id: instance_id
                .ok_or_else(|| ::aws_smithy_schema_server::missing_member("instanceId"))?,
            flow_name: flow_name
                .ok_or_else(|| ::aws_smithy_schema_server::missing_member("flowName"))?,
            execution_id: execution_id
                .ok_or_else(|| ::aws_smithy_schema_server::missing_member("executionId"))?,
            status,
            source_info,
            message,
            start_time,
            end_time,
            output_metadata,
            arguments,
        })
    }
}
