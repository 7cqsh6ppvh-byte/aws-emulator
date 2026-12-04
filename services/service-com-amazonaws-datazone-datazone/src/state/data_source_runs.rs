// SPDX-License-Identifier: CC0-1.0

//! Data source runs: the stored record of one run of a data source, the statuses the
//! clock owes it, and the views the operations that report one render it with.
//!
//! A run belongs to a DATA SOURCE of a domain (`StartDataSourceRun` is addressed by
//! `/v2/domains/{domainIdentifier}/data-sources/{dataSourceIdentifier}/runs`), while its
//! own `DataSourceRunId` is addressed with the domain alone
//! (`/v2/domains/{domainIdentifier}/data-source-runs/{identifier}`, smithy_query
//! operation="GetDataSourceRun"). So the records are kept in one per-domain map keyed by
//! that id, each carrying the data source it ran and the project that data source
//! publishes into, and the runs OF one data source are that map filtered by it.
//!
//! A run is ASYNCHRONOUS: `DataSourceRunStatus` carries the non-terminal members
//! `REQUESTED` and `RUNNING` beside the terminal `SUCCESS` (smithy_query
//! shape="DataSourceRunStatus"), so the call that starts one answers the status the
//! service accepts a run in and the record carries the instant its next status is due;
//! [`settle_data_source_runs`] is what moves it on once that instant has passed, and no
//! handler ever sleeps for it.
//!
//! # What a run of this emulator's data source imports
//!
//! A run reads the source the data source's configuration names — a Glue catalog, a
//! Redshift cluster or workgroup, a SageMaker domain — and imports the technical metadata
//! it finds there into the project's inventory. A data source stored here names that
//! source by the environment and connection identifiers the create carried, and this
//! store holds no resource behind either ([`super::DataSource::environment_id`]), so
//! there is no source catalog for a run to read: a run of this emulator adds no asset to
//! the domain's inventory, which is what its asset statistics COUNT — every one of them is
//! zero, and the domain's own asset reads agree. Nothing here makes a run fail either, so
//! no stored run carries an `errorMessage`. What IS real is the run itself: it is
//! persisted, it is reported by `GetDataSourceRun`, and the data source it ran reports it
//! as its last run.

use super::{date_time, Domain};

/// The `DataSourceRunStatus` members this emulator uses (model enum
/// `com.amazonaws.datazone#DataSourceRunStatus`: REQUESTED | RUNNING | FAILED |
/// PARTIALLY_SUCCEEDED | SUCCESS).
///
/// `REQUESTED` is the status a run is accepted in, `RUNNING` the one it imports in, and
/// `SUCCESS` the one it lands in. `FAILED` and `PARTIALLY_SUCCEEDED` report an import that
/// went wrong for some or all of what the run read; nothing in this emulator makes a run
/// fail, so no stored run is ever in either and neither is named here.
pub const DATA_SOURCE_RUN_STATUS_REQUESTED: &str = "REQUESTED";
pub const DATA_SOURCE_RUN_STATUS_RUNNING: &str = "RUNNING";
pub const DATA_SOURCE_RUN_STATUS_SUCCESS: &str = "SUCCESS";

/// The `DataSourceRunType` of a run a CALLER asked for (model enum
/// `com.amazonaws.datazone#DataSourceRunType`: PRIORITIZED | SCHEDULED).
///
/// `StartDataSourceRun` is the on-demand call — "Start the run of the specified data
/// source" (smithy_query operation="StartDataSourceRun") — so the run it records is the
/// prioritized one; `SCHEDULED` belongs to a run the data source's own
/// `ScheduleConfiguration` starts, and nothing in this emulator starts one, so that member
/// is not named here.
pub const DATA_SOURCE_RUN_TYPE_PRIORITIZED: &str = "PRIORITIZED";

/// The span this emulator gives one step of a data source run: how long after the call
/// that starts a run its next status is due (`REQUESTED` -> `RUNNING`, then `RUNNING` ->
/// `SUCCESS`).
///
/// AWS does not document how long a run takes, so this is a CHOSEN span. It is
/// deliberately non-zero: a caller that reads the run immediately after starting it must
/// still observe the non-terminal status the real service reports.
pub const DATA_SOURCE_RUN_SETTLE_MS: i64 = 3_000;

/// How many data source runs this emulator stores in ONE domain.
///
/// A CHOSEN ceiling, not a published quota: `StartDataSourceRun` is a caller-driven growth
/// site, so the per-domain map has to be bounded or a start loop grows the emulator's heap
/// without limit. The refusal past it is the `ServiceQuotaExceededException` the operation
/// already models.
pub const MAX_DATA_SOURCE_RUNS_PER_DOMAIN: usize = 500;

/// One stored data source run: which data source the call ran, and where that run has got
/// to.
#[derive(Debug, Clone)]
pub struct DataSourceRun {
    /// The run's own `DataSourceRunId`, minted by
    /// [`super::ComAmazonawsDatazoneDatazoneState::mint_id`].
    pub id: String,
    pub domain_id: String,
    /// The data source this run ran.
    pub data_source_id: String,
    /// The project that data source publishes into, copied off the data source when the
    /// run was started so the run reports the project the run actually belonged to.
    pub project_id: String,
    /// One of the `DataSourceRunType` members — [`DATA_SOURCE_RUN_TYPE_PRIORITIZED`] for
    /// every run this emulator records.
    pub run_type: String,
    /// One of the [`DATA_SOURCE_RUN_STATUS_REQUESTED`] … constants.
    pub status: String,
    /// When the next status of a non-terminal run is due. `None` once the run has reached
    /// a terminal status.
    pub status_due_ms: Option<i64>,
    /// "The configuration snapshot of the data source that is being run" (smithy_query
    /// operation="StartDataSourceRun"): the data source's configuration as it stood when
    /// the run was started, rendered by [`data_source_configuration_snapshot`], so a
    /// later change to the data source does not rewrite what this run ran with. `None`
    /// for a data source that carries no configuration at all.
    pub configuration_snapshot: Option<String>,
    pub created_at_ms: i64,
    pub last_updated_at_ms: i64,
    /// When the run started importing — the instant it reached
    /// [`DATA_SOURCE_RUN_STATUS_RUNNING`]. `None` while it is still only requested.
    pub started_at_ms: Option<i64>,
    /// When the run stopped — the instant it reached a terminal status. `None` until then.
    pub stopped_at_ms: Option<i64>,
    /// The `@idempotencyToken` the request that started this run carried, so a replay of
    /// that request answers with this run instead of starting a second one.
    pub client_token: Option<String>,
}

impl DataSourceRun {
    /// When this run was started, as the modelled `createdAt` timestamp.
    #[must_use]
    pub fn created_at(&self) -> ::aws_smithy_types::DateTime {
        date_time(self.created_at_ms)
    }

    /// When it last changed, as the modelled `updatedAt` timestamp.
    #[must_use]
    pub fn updated_at(&self) -> ::aws_smithy_types::DateTime {
        date_time(self.last_updated_at_ms)
    }

    /// When it began importing, as the modelled `startedAt` timestamp, for a run that has.
    #[must_use]
    pub fn started_at(&self) -> Option<::aws_smithy_types::DateTime> {
        self.started_at_ms.map(date_time)
    }

    /// When it stopped, as the modelled `stoppedAt` timestamp, for a run that has.
    #[must_use]
    pub fn stopped_at(&self) -> Option<::aws_smithy_types::DateTime> {
        self.stopped_at_ms.map(date_time)
    }

    /// Whether this run has stopped: it owes the clock no further status.
    #[must_use]
    pub fn terminal(&self) -> bool {
        self.status_due_ms.is_none()
    }

    /// When the data source this run belongs to was last RUN, as the modelled `lastRunAt`
    /// timestamp the data source's own views report: "The timestamp that specifies when the
    /// data source was last run" (smithy_query operation="GetDataSource"
    /// member="lastRunAt"), which is the instant the run began running. A run that has only
    /// been requested has not begun yet, so it is dated by the instant it was asked for.
    #[must_use]
    pub fn last_run_at(&self) -> ::aws_smithy_types::DateTime {
        date_time(self.started_at_ms.unwrap_or(self.created_at_ms))
    }

    /// What this run imported, as the modelled `RunStatisticsForAssets`: "The asset
    /// statistics from the data source run" (smithy_query shape="RunStatisticsForAssets").
    ///
    /// Every count is the real number of assets this run put in that state in the domain's
    /// inventory, and a run of this emulator reads no source catalog (see this module's
    /// own documentation), so a run that has stopped added, updated, left unchanged,
    /// skipped and failed on nothing. Reported only for a run that HAS stopped: until then
    /// the counts are not final, so there is nothing settled to report.
    #[must_use]
    pub fn run_statistics_for_assets(&self) -> Option<crate::ops::types::RunStatisticsForAssets> {
        if !self.terminal() {
            return None;
        }
        Some(crate::ops::types::RunStatisticsForAssets {
            added: Some(0),
            updated: Some(0),
            unchanged: Some(0),
            skipped: Some(0),
            failed: Some(0),
        })
    }

    /// "The number of assets created by the data source during its last run" (smithy_query
    /// operation="GetDataSource" member="lastRunAssetCount"): the `added` count of
    /// [`Self::run_statistics_for_assets`], so the two cannot disagree.
    #[must_use]
    pub fn asset_count(&self) -> Option<i32> {
        self.run_statistics_for_assets()
            .and_then(|statistics| statistics.added)
    }
}

/// The run `StartDataSourceRun` records: accepted, and with its first status change
/// already due at `due_ms`.
///
/// The one place a run is created, so no later path can shape the record differently.
#[must_use]
pub fn accepted_data_source_run(
    id: String,
    data_source: &super::DataSource,
    client_token: Option<String>,
    now: i64,
    due_ms: i64,
) -> DataSourceRun {
    DataSourceRun {
        id,
        domain_id: data_source.domain_id.clone(),
        data_source_id: data_source.id.clone(),
        project_id: data_source.project_id.clone(),
        run_type: DATA_SOURCE_RUN_TYPE_PRIORITIZED.to_string(),
        status: DATA_SOURCE_RUN_STATUS_REQUESTED.to_string(),
        status_due_ms: Some(due_ms),
        configuration_snapshot: data_source_configuration_snapshot(
            data_source.configuration.as_ref(),
        ),
        created_at_ms: now,
        last_updated_at_ms: now,
        // A requested run has not begun importing and has not stopped.
        started_at_ms: None,
        stopped_at_ms: None,
        client_token,
    }
}

/// Move every data source run of `domain` to the status the clock already owes it at
/// `now`: a requested run starts importing, and an importing one succeeds.
///
/// Writes exactly what was already owed at this instant whether or not anybody called,
/// which is what lets a reporting operation reach it. A run several spans behind catches
/// up in one pass, one status at a time, so the run a late reader sees is the run a
/// punctual one would have seen.
pub fn settle_data_source_runs(domain: &mut Domain, now: i64) {
    for run in domain.data_source_runs.values_mut() {
        while let Some(due_at) = run.status_due_ms.filter(|due| *due <= now) {
            match run.status.as_str() {
                DATA_SOURCE_RUN_STATUS_REQUESTED => {
                    run.status = DATA_SOURCE_RUN_STATUS_RUNNING.to_string();
                    run.status_due_ms = Some(due_at + DATA_SOURCE_RUN_SETTLE_MS);
                    run.started_at_ms = Some(due_at);
                    run.last_updated_at_ms = due_at;
                }
                DATA_SOURCE_RUN_STATUS_RUNNING => {
                    run.status = DATA_SOURCE_RUN_STATUS_SUCCESS.to_string();
                    run.status_due_ms = None;
                    run.stopped_at_ms = Some(due_at);
                    run.last_updated_at_ms = due_at;
                }
                // No terminal status owes the clock anything.
                _ => run.status_due_ms = None,
            }
        }
    }
}

/// The NEWEST run of the data source `data_source_id` that `domain` holds, when it holds
/// one.
///
/// The runs are keyed by a minted id, and [`super::ComAmazonawsDatazoneDatazoneState::mint_id`]
/// mints in increasing order, so the last matching key of the map is the run started last.
/// A linear scan, deliberately: the map is bounded by [`MAX_DATA_SOURCE_RUNS_PER_DOMAIN`],
/// so one lookup rule shared by every handler is worth more than a second index to keep in
/// step.
#[must_use]
pub fn latest_data_source_run<'a>(
    domain: &'a Domain,
    data_source_id: &str,
) -> Option<&'a DataSourceRun> {
    domain
        .data_source_runs
        .values()
        .rfind(|run| run.data_source_id == data_source_id)
}

/// A data source's configuration as the run that ran it reports having run with: the
/// stored `DataSourceConfigurationOutput` rendered as the JSON document the wire would
/// carry it as.
///
/// Rendered by the very codec this service's `restJson1` responses are serialized with, so
/// a member's wire name, its nesting and its omission when absent are the protocol's
/// rather than this module's and cannot drift from what the data source's own reads
/// report. `None` for a data source that carries no configuration, and for one whose
/// configuration the codec could not render — a snapshot is reported only when there is
/// one to report.
#[must_use]
pub fn data_source_configuration_snapshot(
    configuration: Option<&crate::ops::types::DataSourceConfigurationOutput>,
) -> Option<String> {
    use ::aws_smithy_schema::codec::Codec;
    use ::aws_smithy_schema::serde::ShapeSerializer;

    let configuration = configuration?;
    let mut serializer =
        ::aws_smithy_schema_server::json::JsonCodec::rest_json().create_serializer();
    if let Err(error) = serializer.write_struct(
        &crate::ops::types::DataSourceConfigurationOutput::SCHEMA,
        configuration,
    ) {
        ::tracing::warn!(
            %error,
            "a data source's configuration could not be rendered, so its run carries no snapshot"
        );
        return None;
    }
    Some(serializer.into_string())
}
