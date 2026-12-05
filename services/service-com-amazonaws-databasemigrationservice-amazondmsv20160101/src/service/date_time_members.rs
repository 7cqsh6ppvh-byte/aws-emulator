// SPDX-License-Identifier: CC0-1.0

//! Which timestamp members of this service's model go onto the JSON wire as the `date-time`
//! STRING the model declares, and why the list lives here.
//!
//! # The rule
//!
//! A timestamp member goes onto the wire in the form its model declares: a member whose
//! target timestamp shape carries `@timestampFormat("date-time")` is an RFC 3339 / ISO 8601
//! date-time STRING, and a member that declares no format keeps the protocol's own form,
//! which for `awsJson1_1` is the epoch-seconds NUMBER.
//!
//! This model declares BOTH, through two timestamp shapes: `TStamp`, which carries no format
//! and which every replication instance, endpoint, task, serverless replication,
//! certificate, event and maintenance-action date targets, and `Iso8601DateTime`, which
//! carries `@timestampFormat("date-time")` and which the schema-conversion and
//! data-migration family targets
//! (`smithy_query(query="shape",shape="TStamp,Iso8601DateTime",
//! model_path="services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json")`).
//! So the form is a property of the MEMBER, and correcting the whole protocol would put the
//! `TStamp` members onto the wire in a form the model does not declare for them.
//!
//! # Why the service has to supply it
//!
//! The JSON codec resolves a timestamp's wire form from the MEMBER schema alone, and the
//! schemas built from a model carry no member-level format, so a declared `date-time` member
//! went onto the wire as a bare number — a value no client generated from this model can
//! read as the instant it is told the member holds. The correction is the workspace's one
//! reading of that rule, [`service_common::date_time_json`], taken at the protocol seam
//! `service.rs` owns rather than in the generated type modules, which a model refresh
//! rewrites.
//!
//! # The list
//!
//! [`DATE_TIME_MEMBERS`] is a transcription of the model: every member of it resolves to
//! `Iso8601DateTime`, named by the absolute member id its generated member schema carries
//! (`"namespace#Shape$member"`). `tests/all/data_provider_wire_form.rs` re-derives the set
//! from the model file and fails if this list and the model ever disagree, so a refreshed
//! model that adds, drops or reformats a timestamp member is caught there rather than on a
//! client.

/// Every timestamp member of this model that resolves to a timestamp shape declaring
/// `@timestampFormat("date-time")`, by absolute member id.
///
/// Source: the model file in `smithy-model/`, where each of these members targets
/// `com.amazonaws.databasemigrationservice#Iso8601DateTime`;
/// `tests/all/data_provider_wire_form.rs` re-derives the set and compares it with this list.
pub const DATE_TIME_MEMBERS: &[&str] = &[
    "com.amazonaws.databasemigrationservice#DataMigration$DataMigrationCreateTime",
    "com.amazonaws.databasemigrationservice#DataMigration$DataMigrationEndTime",
    "com.amazonaws.databasemigrationservice#DataMigration$DataMigrationStartTime",
    "com.amazonaws.databasemigrationservice#DataMigrationStatistics$StartTime",
    "com.amazonaws.databasemigrationservice#DataMigrationStatistics$StopTime",
    "com.amazonaws.databasemigrationservice#DataProvider$DataProviderCreationTime",
    "com.amazonaws.databasemigrationservice#InstanceProfile$InstanceProfileCreationTime",
    "com.amazonaws.databasemigrationservice#MigrationProject$MigrationProjectCreationTime",
    "com.amazonaws.databasemigrationservice#SourceDataSetting$CDCStartTime",
    "com.amazonaws.databasemigrationservice#SourceDataSetting$CDCStopTime",
];
