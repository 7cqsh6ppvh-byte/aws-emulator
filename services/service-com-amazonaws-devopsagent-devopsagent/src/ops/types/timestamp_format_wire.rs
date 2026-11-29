// SPDX-License-Identifier: CC0-1.0

//! Which members of this model declare the `date-time` wire form, and where that form is
//! supplied.
//!
//! A `Timestamp` member of this model either declares `@timestampFormat("date-time")` — on
//! the member itself (`AgentSpace$createdAt`, `IamAuthConfiguration$createdAt`) or on the
//! shape it targets (`BackLogTimestamp` and `DateTime`, which the backlog plane's and the
//! usage report's instants target) — or declares nothing. On the JSON wire that difference
//! IS the member's type: a declared `date-time` is an RFC 3339 / ISO 8601 STRING, and a
//! member that declares no format keeps the protocol's default, epoch seconds as a NUMBER
//! (at the resolution `types/date_time_wire.rs` gives it).
//!
//! The correction that supplies the declared format — which the generated member schemas
//! drop, because the vendored codegen emits no `with_timestamp_format` — is the
//! workspace's one implementation of this rule,
//! [`::service_common::date_time_json::DateTimeRestJson`], taken at the protocol seam in
//! `crate::service`. Because this model declares BOTH forms, that seam is given the
//! members to correct: the catalog below, which is a transcription of the model and is
//! re-derived from the model file by `tests/all/date_time_wire_form.rs`, so a member added
//! to the model and missing here fails that suite.

/// Every member of this model that declares `@timestampFormat("date-time")`, by the
/// absolute member id its generated schema carries (`"ns#Shape$member"`).
///
/// Source: the model itself — a member carries the trait, or the timestamp shape it targets
/// does (`smithy_query(query="shape", shape="BackLogTimestamp,DateTime")` reports it on
/// both). Every OTHER timestamp member of this model declares no format — the asset plane's
/// instants, a Trigger's, a chat execution's — and each of those keeps the form the
/// protocol gives it, which is why the correction is named per member here instead of being
/// applied to every format-less timestamp. A member of a REQUEST shape is named too
/// (`TaskFilter`'s bounds): a member's declared format decides how a value is READ as well
/// as how one is written.
pub const DATE_TIME_MEMBERS: &[&str] = &[
    "com.amazonaws.devopsagent#AgentSpace$createdAt",
    "com.amazonaws.devopsagent#AgentSpace$updatedAt",
    "com.amazonaws.devopsagent#Association$createdAt",
    "com.amazonaws.devopsagent#Association$updatedAt",
    "com.amazonaws.devopsagent#CreatePrivateConnectionOutput$certificateExpiryTime",
    "com.amazonaws.devopsagent#DescribePrivateConnectionOutput$certificateExpiryTime",
    "com.amazonaws.devopsagent#GetAccountUsageOutput$usagePeriodEndTime",
    "com.amazonaws.devopsagent#GetAccountUsageOutput$usagePeriodStartTime",
    "com.amazonaws.devopsagent#Goal$createdAt",
    "com.amazonaws.devopsagent#Goal$lastEvaluatedAt",
    "com.amazonaws.devopsagent#Goal$updatedAt",
    "com.amazonaws.devopsagent#IamAuthConfiguration$createdAt",
    "com.amazonaws.devopsagent#IamAuthConfiguration$updatedAt",
    "com.amazonaws.devopsagent#IdcAuthConfiguration$createdAt",
    "com.amazonaws.devopsagent#IdcAuthConfiguration$updatedAt",
    "com.amazonaws.devopsagent#IdpAuthConfiguration$createdAt",
    "com.amazonaws.devopsagent#IdpAuthConfiguration$updatedAt",
    "com.amazonaws.devopsagent#OrgSourceDeploymentState$lastEvaluatedAt",
    "com.amazonaws.devopsagent#PrivateConnectionSummary$certificateExpiryTime",
    "com.amazonaws.devopsagent#Recommendation$createdAt",
    "com.amazonaws.devopsagent#Recommendation$rankedAt",
    "com.amazonaws.devopsagent#Recommendation$updatedAt",
    "com.amazonaws.devopsagent#RegisteredService$createdAt",
    "com.amazonaws.devopsagent#RegisteredService$updatedAt",
    "com.amazonaws.devopsagent#Task$createdAt",
    "com.amazonaws.devopsagent#Task$updatedAt",
    "com.amazonaws.devopsagent#TaskFilter$createdAfter",
    "com.amazonaws.devopsagent#TaskFilter$createdBefore",
    "com.amazonaws.devopsagent#UpdatePrivateConnectionCertificateOutput$certificateExpiryTime",
];
