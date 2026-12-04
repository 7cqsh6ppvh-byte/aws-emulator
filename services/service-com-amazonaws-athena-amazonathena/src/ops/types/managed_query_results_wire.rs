// SPDX-License-Identifier: CC0-1.0

//! The `ManagedQueryResultsConfiguration` shape as the WIRE carries it, and the retention
//! shape one of its members points at.
//!
//! A read of a query execution whose workgroup keeps its results in Athena-owned storage
//! reports how long that storage keeps them, as a `TimeToLive` member of the managed-results
//! configuration — but the on-disk model declares no such member on
//! `ManagedQueryResultsConfiguration`, and no such retention shape at all, so neither can be
//! declared through `#[smithy_macros::smithy(shape = ...)]` (see `types::recorded_member_wire`
//! for why, and for what the macros below emit in the derive's place).
//!
//! Both shapes live HERE, in a file no model refresh writes, rather than beside the other
//! shapes several operations reach (`types::shared_types`, which is rendered from the model and
//! rewritten whenever the model is refreshed): a declaration that has to carry a member the
//! model does not have cannot survive in a generated file. `types/mod.rs` re-exports this
//! module like every other, so `ManagedQueryResultsConfiguration` resolves unchanged wherever
//! it is named.
//!
//! What the retention member CARRIES is not decided here: it is the service's own retention
//! ([`crate::state::managed_query_results_time_to_live`]), put on the configuration a read
//! reports and never taken off a request — which is why the member is declared `out`.
#![allow(unused_imports)]

use super::*;

/// The configuration a workgroup stores its query results in Athena-owned storage under, as
/// the wire carries it: the modelled members, plus `TimeToLive`.
///
/// Member set, order and requiredness from
/// `smithy_query(query="shape", shape="com.amazonaws.athena#ManagedQueryResultsConfiguration")`,
/// plus `TimeToLive`, which is RECORDED BEHAVIOUR rather than modelled.
#[derive(Debug, Clone, Default)]
pub struct ManagedQueryResultsConfiguration {
    pub enabled: bool,
    pub encryption_configuration: Option<ManagedQueryResultsEncryptionConfiguration>,
    pub time_to_live: Option<ManagedQueryResultsTimeToLive>,
}

ath_schema_and_codec!(
    ManagedQueryResultsConfiguration,
    MANAGED_QUERY_RESULTS_CONFIGURATION_SCHEMA,
    "com.amazonaws.athena#ManagedQueryResultsConfiguration",
    "com.amazonaws.athena",
    "ManagedQueryResultsConfiguration",
    (M_ENABLED, enabled, "Enabled", 0, req, boolean),
    (
        M_ENCRYPTION_CONFIGURATION,
        encryption_configuration,
        "EncryptionConfiguration",
        1,
        opt,
        struct_of(ManagedQueryResultsEncryptionConfiguration)
    ),
    (
        M_TIME_TO_LIVE,
        time_to_live,
        "TimeToLive",
        2,
        out,
        recorded(struct_of(ManagedQueryResultsTimeToLive))
    ),
);

/// How long Athena keeps the results it holds in its own storage, as a read of an execution
/// reports it: a count and the unit that count is in.
///
/// Wholly RECORDED behaviour — the on-disk model declares no such shape — so it and every
/// member of it sit in the recorded namespace; see `types::recorded_member_wire`.
#[derive(Debug, Clone, Default)]
pub struct ManagedQueryResultsTimeToLive {
    pub unit: String,
    pub value: i32,
}

ath_schema_and_codec!(
    ManagedQueryResultsTimeToLive,
    MANAGED_QUERY_RESULTS_TIME_TO_LIVE_SCHEMA,
    "com.amazonaws.athena.recorded#ManagedQueryResultsTimeToLive",
    "com.amazonaws.athena.recorded",
    "ManagedQueryResultsTimeToLive",
    (M_UNIT, unit, "Unit", 0, req, string),
    (M_VALUE, value, "Value", 1, req, integer),
);
