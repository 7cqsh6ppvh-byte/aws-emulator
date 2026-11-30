// SPDX-License-Identifier: CC0-1.0

//! The shapes reached by more than one operation that carry a
//! `@timestampFormat("date-time")` member.
//!
//! HAND-WRITTEN, not generated — which is the whole point of the module. Every timestamp
//! of this service targets `com.amazonaws.emrcontainers#Date`
//! (`@timestampFormat("date-time")`), and the vendored codegen drops that trait from the
//! member schemas it emits, so a shape declared with `#[smithy_macros::smithy(shape =
//! ...)]` puts its instants onto the wire as bare epoch NUMBERS instead of the modelled
//! RFC 3339 strings. `types/date_time_wire.rs` carries the macros that emit the schema and
//! the codec with the format attached; the five shapes below are the shared ones that need
//! them, so they are declared here rather than in `shared_types`, which is rendered from
//! the model and rewritten — hand edits and all — by the next model update.
//!
//! Member set, order, wire names and requiredness of each shape come from
//! `smithy_query(query="shape", shape="com.amazonaws.emrcontainers#<Shape>",
//! model_path="services/service-com-amazonaws-emrcontainers-awschicagowebservice/smithy-model/com-amazonaws-emrcontainers-awschicagowebservice.json")`,
//! so this module has to be checked against the model whenever the model changes:
//! `tests/all/created_metadata_wire_form.rs` pins the wire form these macros produce, and
//! `tests/all/dated_shape_members.rs` pins the member set against the model itself.
#![allow(unused_imports)]

use super::*;

/// `createdAt` and `finishedAt` target `Date` (`@timestampFormat("date-time")`), so this
/// shape's schema comes from `emrc_schema_and_codec!` — see `types/date_time_wire.rs`.
#[derive(Debug, Clone, Default)]
pub struct JobRun {
    pub id: Option<String>,
    pub name: Option<String>,
    pub virtual_cluster_id: Option<String>,
    pub arn: Option<String>,
    pub state: Option<String>,
    pub client_token: Option<String>,
    pub execution_role_arn: Option<String>,
    pub release_label: Option<String>,
    pub configuration_overrides: Option<ConfigurationOverrides>,
    pub job_driver: Option<JobDriver>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub created_by: Option<String>,
    pub finished_at: Option<::aws_smithy_types::DateTime>,
    pub state_details: Option<String>,
    pub failure_reason: Option<String>,
    pub tags: Option<std::collections::HashMap<String, String>>,
    pub retry_policy_configuration: Option<RetryPolicyConfiguration>,
    pub retry_policy_execution: Option<RetryPolicyExecution>,
}

emrc_schema_and_codec!(
    JobRun,
    JOB_RUN_SCHEMA,
    "com.amazonaws.emrcontainers#JobRun",
    "com.amazonaws.emrcontainers",
    "JobRun",
    (M_ID, id, "id", 0, opt, string),
    (M_NAME, name, "name", 1, opt, string),
    (
        M_VIRTUAL_CLUSTER_ID,
        virtual_cluster_id,
        "virtualClusterId",
        2,
        opt,
        string
    ),
    (M_ARN, arn, "arn", 3, opt, string),
    (M_STATE, state, "state", 4, opt, string),
    (M_CLIENT_TOKEN, client_token, "clientToken", 5, opt, string),
    (
        M_EXECUTION_ROLE_ARN,
        execution_role_arn,
        "executionRoleArn",
        6,
        opt,
        string
    ),
    (
        M_RELEASE_LABEL,
        release_label,
        "releaseLabel",
        7,
        opt,
        string
    ),
    (
        M_CONFIGURATION_OVERRIDES,
        configuration_overrides,
        "configurationOverrides",
        8,
        opt,
        struct_of(ConfigurationOverrides)
    ),
    (
        M_JOB_DRIVER,
        job_driver,
        "jobDriver",
        9,
        opt,
        struct_of(JobDriver)
    ),
    (M_CREATED_AT, created_at, "createdAt", 10, opt, date_time),
    (M_CREATED_BY, created_by, "createdBy", 11, opt, string),
    (M_FINISHED_AT, finished_at, "finishedAt", 12, opt, date_time),
    (
        M_STATE_DETAILS,
        state_details,
        "stateDetails",
        13,
        opt,
        string
    ),
    (
        M_FAILURE_REASON,
        failure_reason,
        "failureReason",
        14,
        opt,
        string
    ),
    (M_TAGS, tags, "tags", 15, opt, map_of_string),
    (
        M_RETRY_POLICY_CONFIGURATION,
        retry_policy_configuration,
        "retryPolicyConfiguration",
        16,
        opt,
        struct_of(RetryPolicyConfiguration)
    ),
    (
        M_RETRY_POLICY_EXECUTION,
        retry_policy_execution,
        "retryPolicyExecution",
        17,
        opt,
        struct_of(RetryPolicyExecution)
    ),
);

/// `createdAt` targets `Date` (`@timestampFormat("date-time")`), so this shape's schema
/// comes from `emrc_schema_and_codec!` — see `types/date_time_wire.rs`.
#[derive(Debug, Clone, Default)]
pub struct JobTemplate {
    pub name: Option<String>,
    pub id: Option<String>,
    pub arn: Option<String>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub created_by: Option<String>,
    pub tags: Option<std::collections::HashMap<String, String>>,
    pub job_template_data: JobTemplateData,
    pub kms_key_arn: Option<String>,
    pub decryption_error: Option<String>,
}

emrc_schema_and_codec!(
    JobTemplate,
    JOB_TEMPLATE_SCHEMA,
    "com.amazonaws.emrcontainers#JobTemplate",
    "com.amazonaws.emrcontainers",
    "JobTemplate",
    (M_NAME, name, "name", 0, opt, string),
    (M_ID, id, "id", 1, opt, string),
    (M_ARN, arn, "arn", 2, opt, string),
    (M_CREATED_AT, created_at, "createdAt", 3, opt, date_time),
    (M_CREATED_BY, created_by, "createdBy", 4, opt, string),
    (M_TAGS, tags, "tags", 5, opt, map_of_string),
    (
        M_JOB_TEMPLATE_DATA,
        job_template_data,
        "jobTemplateData",
        6,
        req,
        struct_of(JobTemplateData)
    ),
    (M_KMS_KEY_ARN, kms_key_arn, "kmsKeyArn", 7, opt, string),
    (
        M_DECRYPTION_ERROR,
        decryption_error,
        "decryptionError",
        8,
        opt,
        string
    ),
);

/// `createdAt` targets `Date` (`@timestampFormat("date-time")`), so this shape's schema
/// comes from `emrc_schema_and_codec!` — see `types/date_time_wire.rs`.
///
/// `certificateArn` is `@deprecated` in the model; the codec reads no deprecation trait,
/// so the member still goes onto the wire under its own name.
#[derive(Debug, Clone, Default)]
pub struct Endpoint {
    pub id: Option<String>,
    pub name: Option<String>,
    pub arn: Option<String>,
    pub virtual_cluster_id: Option<String>,
    pub r#type: Option<String>,
    pub state: Option<String>,
    pub release_label: Option<String>,
    pub execution_role_arn: Option<String>,
    pub certificate_arn: Option<String>,
    pub certificate_authority: Option<Certificate>,
    pub configuration_overrides: Option<ConfigurationOverrides>,
    pub server_url: Option<String>,
    pub auth_proxy_url: Option<String>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub security_group: Option<String>,
    pub subnet_ids: Option<Vec<String>>,
    pub state_details: Option<String>,
    pub failure_reason: Option<String>,
    pub tags: Option<std::collections::HashMap<String, String>>,
}

emrc_schema_and_codec!(
    Endpoint,
    ENDPOINT_SCHEMA,
    "com.amazonaws.emrcontainers#Endpoint",
    "com.amazonaws.emrcontainers",
    "Endpoint",
    (M_ID, id, "id", 0, opt, string),
    (M_NAME, name, "name", 1, opt, string),
    (M_ARN, arn, "arn", 2, opt, string),
    (
        M_VIRTUAL_CLUSTER_ID,
        virtual_cluster_id,
        "virtualClusterId",
        3,
        opt,
        string
    ),
    (M_TYPE, r#type, "type", 4, opt, string),
    (M_STATE, state, "state", 5, opt, string),
    (
        M_RELEASE_LABEL,
        release_label,
        "releaseLabel",
        6,
        opt,
        string
    ),
    (
        M_EXECUTION_ROLE_ARN,
        execution_role_arn,
        "executionRoleArn",
        7,
        opt,
        string
    ),
    (
        M_CERTIFICATE_ARN,
        certificate_arn,
        "certificateArn",
        8,
        opt,
        string
    ),
    (
        M_CERTIFICATE_AUTHORITY,
        certificate_authority,
        "certificateAuthority",
        9,
        opt,
        struct_of(Certificate)
    ),
    (
        M_CONFIGURATION_OVERRIDES,
        configuration_overrides,
        "configurationOverrides",
        10,
        opt,
        struct_of(ConfigurationOverrides)
    ),
    (M_SERVER_URL, server_url, "serverUrl", 11, opt, string),
    (
        M_AUTH_PROXY_URL,
        auth_proxy_url,
        "authProxyUrl",
        12,
        opt,
        string
    ),
    (M_CREATED_AT, created_at, "createdAt", 13, opt, date_time),
    (
        M_SECURITY_GROUP,
        security_group,
        "securityGroup",
        14,
        opt,
        string
    ),
    (
        M_SUBNET_IDS,
        subnet_ids,
        "subnetIds",
        15,
        opt,
        list_of_string
    ),
    (
        M_STATE_DETAILS,
        state_details,
        "stateDetails",
        16,
        opt,
        string
    ),
    (
        M_FAILURE_REASON,
        failure_reason,
        "failureReason",
        17,
        opt,
        string
    ),
    (M_TAGS, tags, "tags", 18, opt, map_of_string),
);

/// `createdAt` targets `Date` (`@timestampFormat("date-time")`), so this shape's schema
/// comes from `emrc_schema_and_codec!` — see `types/date_time_wire.rs`.
///
/// `containerProvider` is the one member here the on-disk model does not declare: the
/// create's input accepts one, and a recorded `DescribeSecurityConfiguration` response
/// echoes back the provider the create carried, so the model's silence is a stale model
/// rather than an absent member. It is declared last, after every member the model does
/// declare, so a member the model adds later keeps its own index.
#[derive(Debug, Clone, Default)]
pub struct SecurityConfiguration {
    pub id: Option<String>,
    pub name: Option<String>,
    pub arn: Option<String>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub created_by: Option<String>,
    pub security_configuration_data: Option<SecurityConfigurationData>,
    pub tags: Option<std::collections::HashMap<String, String>>,
    pub container_provider: Option<ContainerProvider>,
}

emrc_schema_and_codec!(
    SecurityConfiguration,
    SECURITY_CONFIGURATION_SCHEMA,
    "com.amazonaws.emrcontainers#SecurityConfiguration",
    "com.amazonaws.emrcontainers",
    "SecurityConfiguration",
    (M_ID, id, "id", 0, opt, string),
    (M_NAME, name, "name", 1, opt, string),
    (M_ARN, arn, "arn", 2, opt, string),
    (M_CREATED_AT, created_at, "createdAt", 3, opt, date_time),
    (M_CREATED_BY, created_by, "createdBy", 4, opt, string),
    (
        M_SECURITY_CONFIGURATION_DATA,
        security_configuration_data,
        "securityConfigurationData",
        5,
        opt,
        struct_of(SecurityConfigurationData)
    ),
    (M_TAGS, tags, "tags", 6, opt, map_of_string),
    (
        M_CONTAINER_PROVIDER,
        container_provider,
        "containerProvider",
        7,
        opt,
        struct_of(ContainerProvider)
    ),
);

/// `createdAt` targets `Date` (`@timestampFormat("date-time")`), so this shape's schema
/// comes from `emrc_schema_and_codec!` — see `types/date_time_wire.rs`.
#[derive(Debug, Clone, Default)]
pub struct VirtualCluster {
    pub id: Option<String>,
    pub name: Option<String>,
    pub arn: Option<String>,
    pub state: Option<String>,
    pub container_provider: Option<ContainerProvider>,
    pub created_at: Option<::aws_smithy_types::DateTime>,
    pub tags: Option<std::collections::HashMap<String, String>>,
    pub security_configuration_id: Option<String>,
    pub session_enabled: Option<bool>,
    pub scheduler_configuration: Option<SchedulerConfiguration>,
    pub scheduler_status: Option<SchedulerStatus>,
    pub state_details: Option<String>,
    pub failure_reason: Option<String>,
}

emrc_schema_and_codec!(
    VirtualCluster,
    VIRTUAL_CLUSTER_SCHEMA,
    "com.amazonaws.emrcontainers#VirtualCluster",
    "com.amazonaws.emrcontainers",
    "VirtualCluster",
    (M_ID, id, "id", 0, opt, string),
    (M_NAME, name, "name", 1, opt, string),
    (M_ARN, arn, "arn", 2, opt, string),
    (M_STATE, state, "state", 3, opt, string),
    (
        M_CONTAINER_PROVIDER,
        container_provider,
        "containerProvider",
        4,
        opt,
        struct_of(ContainerProvider)
    ),
    (M_CREATED_AT, created_at, "createdAt", 5, opt, date_time),
    (M_TAGS, tags, "tags", 6, opt, map_of_string),
    (
        M_SECURITY_CONFIGURATION_ID,
        security_configuration_id,
        "securityConfigurationId",
        7,
        opt,
        string
    ),
    (
        M_SESSION_ENABLED,
        session_enabled,
        "sessionEnabled",
        8,
        opt,
        boolean
    ),
    (
        M_SCHEDULER_CONFIGURATION,
        scheduler_configuration,
        "schedulerConfiguration",
        9,
        opt,
        struct_of(SchedulerConfiguration)
    ),
    (
        M_SCHEDULER_STATUS,
        scheduler_status,
        "schedulerStatus",
        10,
        opt,
        struct_of(SchedulerStatus)
    ),
    (
        M_STATE_DETAILS,
        state_details,
        "stateDetails",
        11,
        opt,
        string
    ),
    (
        M_FAILURE_REASON,
        failure_reason,
        "failureReason",
        12,
        opt,
        string
    ),
);
