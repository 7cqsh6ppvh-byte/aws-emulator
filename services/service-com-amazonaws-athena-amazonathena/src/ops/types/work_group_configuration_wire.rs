// SPDX-License-Identifier: CC0-1.0

//! The `WorkGroupConfiguration` shape as the WIRE carries it.
//!
//! A read of a workgroup reports how the workgroup SCHEDULES its queries
//! (`QuerySchedulingType`) beside the modelled settings — but the on-disk model declares no
//! such member on `WorkGroupConfiguration`, so the shape cannot be declared through
//! `#[smithy_macros::smithy(shape = ...)]` at all (see `types::recorded_member_wire` for why,
//! and for what the macros below emit in the derive's place).
//!
//! The shape lives HERE, in a file no model refresh writes, rather than beside the other shapes
//! several operations reach (`types::shared_types`, which is rendered from the model and
//! rewritten whenever the model is refreshed): a declaration that has to carry a member the
//! model does not have cannot survive in a generated file. `types/mod.rs` re-exports this
//! module like every other, so `WorkGroupConfiguration` resolves unchanged wherever it is
//! named.
//!
//! This shape IS an operation input (a workgroup's create and its update both carry one), so
//! every member whose target shape declares a bound names its own trait map below: that is what
//! the framework's validating walk measures a request's value against, and a hand-written
//! member that dropped it would accept a value the model refuses. The recorded member is
//! declared `out` — the service derives it
//! ([`crate::state::effective_work_group_configuration`]) and only ever REPORTS it, so nothing
//! a request carries can set it.
#![allow(unused_imports)]

use super::*;

/// `BytesScannedCutoffValue`'s constraint traits: the `@range` its target shape declares
/// (`smithy_query(query="shape", shape="com.amazonaws.athena#WorkGroupConfiguration")`).
#[allow(non_upper_case_globals)]
static M_BYTES_SCANNED_CUTOFF_PER_QUERY_TRAITS: ::std::sync::LazyLock<
    ::aws_smithy_schema::TraitMap,
> = ::std::sync::LazyLock::new(|| {
    let mut m = ::aws_smithy_schema::TraitMap::new();
    m.insert(::std::boxed::Box::new(
        ::aws_smithy_schema_server::constraints::RangeTrait::new(Some(10_000_000.0), None),
    ));
    m
});

/// `NameString`'s constraint traits, for `AdditionalConfiguration`: the `@length` it declares.
#[allow(non_upper_case_globals)]
static M_ADDITIONAL_CONFIGURATION_TRAITS: ::std::sync::LazyLock<::aws_smithy_schema::TraitMap> =
    ::std::sync::LazyLock::new(|| {
        let mut m = ::aws_smithy_schema::TraitMap::new();
        m.insert(::std::boxed::Box::new(
            ::aws_smithy_schema_server::constraints::LengthTrait::new(Some(1), Some(128)),
        ));
        m
    });

/// `RoleArn`'s constraint traits, for `ExecutionRole`: the `@length` and the `@pattern` it
/// declares.
#[allow(non_upper_case_globals)]
static M_EXECUTION_ROLE_TRAITS: ::std::sync::LazyLock<::aws_smithy_schema::TraitMap> =
    ::std::sync::LazyLock::new(|| {
        let mut m = ::aws_smithy_schema::TraitMap::new();
        m.insert(::std::boxed::Box::new(
            ::aws_smithy_schema_server::constraints::LengthTrait::new(Some(20), Some(2048)),
        ));
        m.insert(::std::boxed::Box::new(
            ::aws_smithy_schema_server::constraints::PatternTrait::new(
                r"^arn:aws[a-z\-]*:iam::\d{12}:role/?[a-zA-Z_0-9+=,.@\-_/]+$",
            ),
        ));
        m
    });

/// `SystemTableStatusList`'s constraint traits: the `@length` bounding how many entries the
/// list may carry.
#[allow(non_upper_case_globals)]
static M_SYSTEM_TABLE_STATUSES_TRAITS: ::std::sync::LazyLock<::aws_smithy_schema::TraitMap> =
    ::std::sync::LazyLock::new(|| {
        let mut m = ::aws_smithy_schema::TraitMap::new();
        m.insert(::std::boxed::Box::new(
            ::aws_smithy_schema_server::constraints::LengthTrait::new(Some(0), Some(50)),
        ));
        m
    });

/// A workgroup's configuration as the wire carries it: the modelled members, plus
/// `QuerySchedulingType`.
///
/// Member set, order and requiredness from
/// `smithy_query(query="shape", shape="com.amazonaws.athena#WorkGroupConfiguration")`, plus
/// `QuerySchedulingType`, which is RECORDED BEHAVIOUR rather than modelled.
#[derive(Debug, Clone, Default)]
pub struct WorkGroupConfiguration {
    pub result_configuration: Option<ResultConfiguration>,
    pub managed_query_results_configuration: Option<ManagedQueryResultsConfiguration>,
    pub enforce_work_group_configuration: Option<bool>,
    pub publish_cloud_watch_metrics_enabled: Option<bool>,
    pub bytes_scanned_cutoff_per_query: Option<i64>,
    pub requester_pays_enabled: Option<bool>,
    pub engine_version: Option<EngineVersion>,
    pub additional_configuration: Option<String>,
    pub execution_role: Option<String>,
    pub monitoring_configuration: Option<MonitoringConfiguration>,
    pub engine_configuration: Option<EngineConfiguration>,
    pub customer_content_encryption_configuration: Option<CustomerContentEncryptionConfiguration>,
    pub enable_minimum_encryption_configuration: Option<bool>,
    pub identity_center_configuration: Option<IdentityCenterConfiguration>,
    pub query_results_s3_access_grants_configuration:
        Option<QueryResultsS3AccessGrantsConfiguration>,
    pub system_table_statuses: Option<Vec<SystemTableStatus>>,
    pub query_scheduling_type: Option<String>,
}

ath_schema_and_codec!(
    WorkGroupConfiguration,
    WORK_GROUP_CONFIGURATION_SCHEMA,
    "com.amazonaws.athena#WorkGroupConfiguration",
    "com.amazonaws.athena",
    "WorkGroupConfiguration",
    (
        M_RESULT_CONFIGURATION,
        result_configuration,
        "ResultConfiguration",
        0,
        opt,
        struct_of(ResultConfiguration)
    ),
    (
        M_MANAGED_QUERY_RESULTS_CONFIGURATION,
        managed_query_results_configuration,
        "ManagedQueryResultsConfiguration",
        1,
        opt,
        struct_of(ManagedQueryResultsConfiguration)
    ),
    (
        M_ENFORCE_WORK_GROUP_CONFIGURATION,
        enforce_work_group_configuration,
        "EnforceWorkGroupConfiguration",
        2,
        opt,
        boolean
    ),
    (
        M_PUBLISH_CLOUD_WATCH_METRICS_ENABLED,
        publish_cloud_watch_metrics_enabled,
        "PublishCloudWatchMetricsEnabled",
        3,
        opt,
        boolean
    ),
    (
        M_BYTES_SCANNED_CUTOFF_PER_QUERY,
        bytes_scanned_cutoff_per_query,
        "BytesScannedCutoffPerQuery",
        4,
        opt,
        traits(M_BYTES_SCANNED_CUTOFF_PER_QUERY_TRAITS),
        long
    ),
    (
        M_REQUESTER_PAYS_ENABLED,
        requester_pays_enabled,
        "RequesterPaysEnabled",
        5,
        opt,
        boolean
    ),
    (
        M_ENGINE_VERSION,
        engine_version,
        "EngineVersion",
        6,
        opt,
        struct_of(EngineVersion)
    ),
    (
        M_ADDITIONAL_CONFIGURATION,
        additional_configuration,
        "AdditionalConfiguration",
        7,
        opt,
        traits(M_ADDITIONAL_CONFIGURATION_TRAITS),
        string
    ),
    (
        M_EXECUTION_ROLE,
        execution_role,
        "ExecutionRole",
        8,
        opt,
        traits(M_EXECUTION_ROLE_TRAITS),
        string
    ),
    (
        M_MONITORING_CONFIGURATION,
        monitoring_configuration,
        "MonitoringConfiguration",
        9,
        opt,
        struct_of(MonitoringConfiguration)
    ),
    (
        M_ENGINE_CONFIGURATION,
        engine_configuration,
        "EngineConfiguration",
        10,
        opt,
        struct_of(EngineConfiguration)
    ),
    (
        M_CUSTOMER_CONTENT_ENCRYPTION_CONFIGURATION,
        customer_content_encryption_configuration,
        "CustomerContentEncryptionConfiguration",
        11,
        opt,
        struct_of(CustomerContentEncryptionConfiguration)
    ),
    (
        M_ENABLE_MINIMUM_ENCRYPTION_CONFIGURATION,
        enable_minimum_encryption_configuration,
        "EnableMinimumEncryptionConfiguration",
        12,
        opt,
        boolean
    ),
    (
        M_IDENTITY_CENTER_CONFIGURATION,
        identity_center_configuration,
        "IdentityCenterConfiguration",
        13,
        opt,
        struct_of(IdentityCenterConfiguration)
    ),
    (
        M_QUERY_RESULTS_S3_ACCESS_GRANTS_CONFIGURATION,
        query_results_s3_access_grants_configuration,
        "QueryResultsS3AccessGrantsConfiguration",
        14,
        opt,
        struct_of(QueryResultsS3AccessGrantsConfiguration)
    ),
    (
        M_SYSTEM_TABLE_STATUSES,
        system_table_statuses,
        "SystemTableStatuses",
        15,
        opt,
        traits(M_SYSTEM_TABLE_STATUSES_TRAITS),
        list_of_struct(SystemTableStatus)
    ),
    (
        M_QUERY_SCHEDULING_TYPE,
        query_scheduling_type,
        "QuerySchedulingType",
        16,
        out,
        recorded(string)
    ),
);
