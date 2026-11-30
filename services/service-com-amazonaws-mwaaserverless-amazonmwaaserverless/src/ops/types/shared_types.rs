// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached by more than one operation.
//!
//! HAND-WRITTEN at a generated path, for the reason `create_workflow_types` states. The
//! `skip_validation` lists here are on the NESTED shapes a request carries inside its
//! input — the constraint walk descends into them, so a value inside one is refused at
//! the boundary unless the shape that holds it hands its constraints over too, and each
//! of these is checked by the handlers instead (`crate::state::constrained_code` and its
//! siblings).
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-mwaaserverless-amazonmwaaserverless.json");

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#AccessDeniedException")]
#[derive(Debug, Clone, Default)]
pub struct AccessDeniedException {
    pub message: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#ConflictException")]
#[derive(Debug, Clone, Default)]
pub struct ConflictException {
    pub message: String,
    pub resource_id: String,
    pub resource_type: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#InternalServerException")]
#[derive(Debug, Clone, Default)]
pub struct InternalServerException {
    pub message: String,
    pub retry_after_seconds: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#OperationTimeoutException")]
#[derive(Debug, Clone, Default)]
pub struct OperationTimeoutException {
    pub message: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#ThrottlingException")]
#[derive(Debug, Clone, Default)]
pub struct ThrottlingException {
    pub message: String,
    pub service_code: String,
    pub quota_code: String,
    pub retry_after_seconds: Option<i32>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#ValidationException")]
#[derive(Debug, Clone, Default)]
pub struct ValidationException {
    pub message: String,
    pub reason: String,
    pub field_list: Option<Vec<ValidationExceptionField>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#ValidationExceptionField")]
#[derive(Debug, Clone, Default)]
pub struct ValidationExceptionField {
    pub name: String,
    pub message: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#ResourceNotFoundException")]
#[derive(Debug, Clone, Default)]
pub struct ResourceNotFoundException {
    pub message: String,
    pub resource_id: String,
    pub resource_type: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#DefinitionS3Location")]
#[derive(Debug, Clone, Default)]
pub struct DefinitionS3Location {
    pub bucket: String,
    pub object_key: String,
    pub version_id: Option<String>,
}

#[smithy_macros::smithy(union_for = "com.amazonaws.mwaaserverless#Code")]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Code {
    S3Location(S3Location),
}

// `S3Location`'s three members each carry `@length`
// (`smithy_query(query="shape", shape="S3Location")`), handed over to the handler of
// every operation that carries a `Code`.
#[smithy_macros::smithy(
    shape = "com.amazonaws.mwaaserverless#S3Location",
    skip_validation = ["Bucket", "ObjectKey", "VersionId"]
)]
#[derive(Debug, Clone, Default)]
pub struct S3Location {
    pub bucket: String,
    pub object_key: String,
    pub version_id: Option<String>,
}

// `EncryptionConfiguration$Type` carries the `EncryptionType` value set
// (`smithy_query(query="shape", shape="EncryptionConfiguration")`), handed over to the
// handler that freezes the configuration.
#[smithy_macros::smithy(
    shape = "com.amazonaws.mwaaserverless#EncryptionConfiguration",
    skip_validation = ["Type"]
)]
#[derive(Debug, Clone, Default)]
pub struct EncryptionConfiguration {
    pub r#type: String,
    pub kms_key_id: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#LoggingConfiguration")]
#[derive(Debug, Clone, Default)]
pub struct LoggingConfiguration {
    pub log_group_name: String,
}

// Both id lists carry their element shapes' `@length` and `@pattern`
// (`smithy_query(query="shape", shape="NetworkConfiguration")`), handed over to the
// handlers that freeze the configuration.
#[smithy_macros::smithy(
    shape = "com.amazonaws.mwaaserverless#NetworkConfiguration",
    skip_validation = ["SecurityGroupIds", "SubnetIds"]
)]
#[derive(Debug, Clone, Default)]
pub struct NetworkConfiguration {
    pub security_group_ids: Option<Vec<String>>,
    pub subnet_ids: Option<Vec<String>>,
}

// `Environment$Variables` carries an entry-count bound beside its key and value shapes'
// own constraints (`smithy_query(query="shape", shape="Environment")`), handed over to
// the handlers that freeze the configuration.
#[smithy_macros::smithy(
    shape = "com.amazonaws.mwaaserverless#Environment",
    skip_validation = ["Variables"]
)]
#[derive(Debug, Clone, Default)]
pub struct Environment {
    pub variables: Option<std::collections::HashMap<String, String>>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#ServiceQuotaExceededException")]
#[derive(Debug, Clone, Default)]
pub struct ServiceQuotaExceededException {
    pub message: String,
    pub resource_id: String,
    pub resource_type: String,
    pub service_code: String,
    pub quota_code: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#ScheduleConfiguration")]
#[derive(Debug, Clone, Default)]
pub struct ScheduleConfiguration {
    pub cron_expression: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.mwaaserverless#OnBehalfOfDetails")]
#[derive(Debug, Clone, Default)]
pub struct OnBehalfOfDetails {
    pub subject: Option<String>,
}

/// The values `EncryptionType` accepts on the wire.
pub const ENCRYPTION_TYPE_VALUES: &[&str] = &["AWS_MANAGED_KEY", "CUSTOMER_MANAGED_KEY"];


/// The values `IdentityContextStatusValue` accepts on the wire.
pub const IDENTITY_CONTEXT_STATUS_VALUE_VALUES: &[&str] = &["ACTIVE", "EXPIRED"];


/// The values `OnBehalfOfIdentity` accepts on the wire.
pub const ON_BEHALF_OF_IDENTITY_VALUES: &[&str] = &["EXECUTION_ROLE", "ORIGIN_IDENTITY"];


/// The values `RunType` accepts on the wire.
pub const RUN_TYPE_VALUES: &[&str] = &["ON_DEMAND", "SCHEDULED"];


/// The values `TaskInstanceStatus` accepts on the wire.
pub const TASK_INSTANCE_STATUS_VALUES: &[&str] = &["CANCELLED", "DEFERRED", "FAILED", "NONE", "QUEUED", "REMOVED", "RESTARTING", "RUNNING", "SCHEDULED", "SUCCESS", "TIMEOUT", "UPSTREAM_FAILED", "UP_FOR_RESCHEDULE", "UP_FOR_RETRY"];


/// The values `ValidationExceptionReason` accepts on the wire.
pub const VALIDATION_EXCEPTION_REASON_VALUES: &[&str] = &["cannotParse", "fieldValidationFailed", "other", "unknownOperation"];


/// The values `WorkflowRunStatus` accepts on the wire.
pub const WORKFLOW_RUN_STATUS_VALUES: &[&str] = &["FAILED", "QUEUED", "RUNNING", "STARTING", "STOPPED", "STOPPING", "SUCCESS", "TIMEOUT"];


/// The values `WorkflowStatus` accepts on the wire.
pub const WORKFLOW_STATUS_VALUES: &[&str] = &["DELETING", "READY"];


