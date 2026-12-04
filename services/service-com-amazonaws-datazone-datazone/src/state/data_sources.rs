// SPDX-License-Identifier: CC0-1.0

//! Data sources: the stored record of one import of technical metadata into a project's
//! inventory, the statuses the clock owes it, and the views every operation reports one
//! with.
//!
//! A data source belongs to a PROJECT of a domain ("The identifier of the project in
//! which to list data sources", smithy_query operation="ListDataSources"), while its own
//! `DataSourceId` is addressed with the domain alone (`/v2/domains/{domainIdentifier}
//! /data-sources/{identifier}`, smithy_query operation="GetDataSource"). So the records
//! are kept in one per-domain map keyed by that id, each carrying the project it belongs
//! to, and a per-project view is that map filtered by it.
//!
//! Creation is ASYNCHRONOUS: `DataSourceStatus` has a `CREATING` member and a `READY`
//! one (smithy_query shape="DataSourceStatus"), so the create answers the non-terminal
//! status and the record carries the instant the next one is due;
//! [`settle_data_sources`] is what moves it on once that instant has passed, and no
//! handler ever sleeps for it.

use super::{date_time, form_output, Domain, StoredForm};

/// The `DataSourceStatus` members this emulator uses (model enum
/// `com.amazonaws.datazone#DataSourceStatus`: CREATING | FAILED_CREATION | READY |
/// UPDATING | FAILED_UPDATE | RUNNING | DELETING | FAILED_DELETION).
///
/// `CREATING` is the status a data source is accepted in and `READY` the one it settles
/// in. The other members report an update, a run or a deletion of a data source, or one
/// of those going wrong; nothing in this emulator puts a stored data source in any of
/// them, so none is named here — a RUN of a data source is reported on the run itself
/// (`crate::state::DataSourceRun`) and in the last-run members of the data source's own
/// views, not by moving the data source's status.
pub const DATA_SOURCE_STATUS_CREATING: &str = "CREATING";
pub const DATA_SOURCE_STATUS_READY: &str = "READY";

/// The span this emulator takes to finish creating a data source: how long after the call
/// that creates one its `READY` status is due.
///
/// AWS does not document how long the creation takes, so this is a CHOSEN span. It is
/// deliberately non-zero: a caller that lists or reads the data source immediately after
/// creating it must still observe the in-progress status the real service reports.
pub const DATA_SOURCE_SETTLE_MS: i64 = 3_000;

/// How many data sources this emulator stores in ONE domain.
///
/// A CHOSEN ceiling, not a published quota: `CreateDataSource` is a caller-driven growth
/// site, so the per-domain map has to be bounded or a create loop grows the emulator's
/// heap without limit. The refusal past it is the `ServiceQuotaExceededException` the
/// operation already models.
pub const MAX_DATA_SOURCES_PER_DOMAIN: usize = 500;

/// One stored data source: what the call that created it asked for, and where that
/// creation has got to.
#[derive(Debug, Clone)]
pub struct DataSource {
    /// The data source's own `DataSourceId`, minted by
    /// [`super::ComAmazonawsDatazoneDatazoneState::mint_id`].
    pub id: String,
    pub domain_id: String,
    /// The project this data source imports into: "The ID of the Amazon DataZone project
    /// to which the data source publishes assets" (smithy_query
    /// operation="CreateDataSource" member="projectIdentifier").
    pub project_id: String,
    /// The environment and the connection the request named, kept as given.
    ///
    /// Neither resource exists in this store yet — `CreateEnvironment` and
    /// `CreateConnection` are still scaffolds with issues of their own — so a stored
    /// identifier is the reference the request carried and NOT a claim that the resource
    /// behind it exists; nothing here reports either as created. The data source's own
    /// members are reported from this record.
    pub environment_id: Option<String>,
    pub connection_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    /// The `DataSourceType` the request named — a free string of 1..256 characters
    /// (smithy_query shape="DataSourceType"), so it is stored as sent.
    pub type_name: String,
    /// The `configuration` as it is REPORTED: the request's
    /// `DataSourceConfigurationInput` resolved into the `DataSourceConfigurationOutput`
    /// the responses carry ([`data_source_configuration_output`]), so the create and
    /// every later read describe one configuration.
    pub configuration: Option<crate::ops::types::DataSourceConfigurationOutput>,
    pub recommendation: Option<crate::ops::types::RecommendationConfiguration>,
    /// Whether the data source is enabled (`EnableSetting`: ENABLED | DISABLED), as the
    /// request set it. The model declares no default, so a request naming none leaves it
    /// unset and no response invents one.
    pub enable_setting: Option<String>,
    pub schedule: Option<crate::ops::types::ScheduleConfiguration>,
    pub publish_on_import: Option<bool>,
    /// The metadata forms every asset this data source imports carries
    /// (`assetFormsInput`), stored the way an asset's own forms are so one rule renders
    /// them ([`form_output`]).
    pub asset_forms: Vec<StoredForm>,
    /// One of the [`DATA_SOURCE_STATUS_CREATING`] / [`DATA_SOURCE_STATUS_READY`]
    /// constants.
    pub status: String,
    /// When the status of a data source still being created is due to change. `None`
    /// once it has settled.
    pub status_due_ms: Option<i64>,
    pub created_at_ms: i64,
    pub last_updated_at_ms: i64,
    /// The `@idempotencyToken` the request that created this data source carried, so a
    /// replay of that request answers with this record instead of creating a second one.
    pub client_token: Option<String>,
}

impl DataSource {
    /// When this data source was created, as the modelled `createdAt` timestamp.
    #[must_use]
    pub fn created_at(&self) -> ::aws_smithy_types::DateTime {
        date_time(self.created_at_ms)
    }

    /// When it last changed, as the modelled `updatedAt` timestamp.
    #[must_use]
    pub fn updated_at(&self) -> ::aws_smithy_types::DateTime {
        date_time(self.last_updated_at_ms)
    }

    /// The metadata forms this data source applies to what it imports, as the modelled
    /// `assetFormsOutput` list.
    #[must_use]
    pub fn asset_forms_output(&self) -> Vec<crate::ops::types::FormOutput> {
        self.asset_forms.iter().map(form_output).collect()
    }

    /// This data source as the modelled `DataSourceSummary` a listing reports it with.
    ///
    /// Every member is read off the stored record, so a listing cannot describe a data
    /// source differently from the call that created it.
    ///
    /// The last-run members (`lastRunStatus`, `lastRunAt`, `lastRunErrorMessage`,
    /// `lastRunAssetCount`) report a RUN of the data source, so they are read off
    /// `last_run` — the newest run this domain holds for this data source
    /// ([`super::latest_data_source_run`]) — and a data source nothing has run has no last
    /// run to describe. A run of this emulator never fails
    /// (`crate::state::data_source_runs`), so no error message is reported for one.
    #[must_use]
    pub fn summary(
        &self,
        last_run: Option<&super::DataSourceRun>,
    ) -> crate::ops::types::DataSourceSummary {
        crate::ops::types::DataSourceSummary {
            domain_id: self.domain_id.clone(),
            environment_id: self.environment_id.clone(),
            connection_id: self.connection_id.clone(),
            data_source_id: self.id.clone(),
            name: self.name.clone(),
            r#type: self.type_name.clone(),
            status: self.status.clone(),
            enable_setting: self.enable_setting.clone(),
            schedule: self.schedule.clone(),
            last_run_status: last_run.map(|run| run.status.clone()),
            last_run_at: last_run.map(super::DataSourceRun::last_run_at),
            last_run_error_message: None,
            last_run_asset_count: last_run.and_then(super::DataSourceRun::asset_count),
            created_at: Some(self.created_at()),
            updated_at: Some(self.updated_at()),
            description: self.description.clone(),
        }
    }
}

/// Move every data source of `domain` to the status the clock already owes it at `now`: a
/// data source that was still being created is ready.
///
/// Writes exactly what was already owed at this instant whether or not anybody called,
/// which is what lets a reporting operation reach it.
pub fn settle_data_sources(domain: &mut Domain, now: i64) {
    for data_source in domain.data_sources.values_mut() {
        let Some(due_at) = data_source.status_due_ms.filter(|due| *due <= now) else {
            continue;
        };
        if data_source.status == DATA_SOURCE_STATUS_CREATING {
            data_source.status = DATA_SOURCE_STATUS_READY.to_string();
            data_source.last_updated_at_ms = due_at;
        }
        data_source.status_due_ms = None;
    }
}

/// The `configuration` a stored data source is reported with, resolved from the
/// `DataSourceConfigurationInput` the request carried.
///
/// The output side of each arm carries the same members the input does plus the ACCOUNT
/// and REGION the source is read in (smithy_query
/// shape="GlueRunConfigurationOutput,RedshiftRunConfigurationOutput,SageMakerRunConfigurationOutput"),
/// which are not members of the input at all: the service fills them in from where the
/// request was made. So they are the emulator's own account and the region the caller
/// signed for, and every other member is carried over unchanged.
///
/// `Err` carries the message a configuration that cannot be reported is refused with:
/// `RedshiftRunConfigurationOutput` marks `redshiftStorage` REQUIRED while the input
/// leaves it optional, so a Redshift configuration that names no storage describes a data
/// source no response could report.
pub fn data_source_configuration_output(
    configuration: crate::ops::types::DataSourceConfigurationInput,
    account_id: &str,
    region: &str,
) -> Result<crate::ops::types::DataSourceConfigurationOutput, String> {
    use crate::ops::types::{
        DataSourceConfigurationInput as Input, DataSourceConfigurationOutput as Output,
        GlueRunConfigurationOutput, RedshiftRunConfigurationOutput, SageMakerRunConfigurationOutput,
    };
    Ok(match configuration {
        Input::glueRunConfiguration(glue) => {
            Output::glueRunConfiguration(GlueRunConfigurationOutput {
                account_id: Some(account_id.to_string()),
                region: Some(region.to_string()),
                data_access_role: glue.data_access_role,
                relational_filter_configurations: glue.relational_filter_configurations,
                auto_import_data_quality_result: glue.auto_import_data_quality_result,
                catalog_name: glue.catalog_name,
            })
        }
        Input::redshiftRunConfiguration(redshift) => {
            let storage = redshift.redshift_storage.ok_or_else(|| {
                REDSHIFT_STORAGE_REQUIRED_MESSAGE.to_string()
            })?;
            Output::redshiftRunConfiguration(RedshiftRunConfigurationOutput {
                account_id: Some(account_id.to_string()),
                region: Some(region.to_string()),
                data_access_role: redshift.data_access_role,
                relational_filter_configurations: redshift.relational_filter_configurations,
                redshift_credential_configuration: redshift.redshift_credential_configuration,
                redshift_storage: storage,
            })
        }
        Input::sageMakerRunConfiguration(sage_maker) => {
            Output::sageMakerRunConfiguration(SageMakerRunConfigurationOutput {
                account_id: Some(account_id.to_string()),
                region: Some(region.to_string()),
                tracking_assets: sage_maker.tracking_assets,
            })
        }
    })
}

/// The `ValidationException` message a Redshift configuration naming no storage is
/// refused with: fixed text naming the input member the caller has to send, and nothing
/// else the request carried.
pub const REDSHIFT_STORAGE_REQUIRED_MESSAGE: &str =
    "configuration.redshiftRunConfiguration.redshiftStorage must name the Redshift cluster or workgroup the data source reads";

/// The `ResourceNotFoundException` message answered for a DATA SOURCE the request
/// addresses that the domain holds no record of.
///
/// RECORDED behaviour, and fixed text apart from that ONE substitution: the identifier is
/// taken verbatim from the request's path, and nothing else about the request, the caller
/// or the store appears in it. Distinct from [`super::ResourceKind::not_found_message`],
/// which names the kind alone: this is the sentence the service words a missing data
/// source with, so every handler that addresses one answers this text and they cannot
/// drift.
#[must_use]
pub fn data_source_not_found_message(data_source_id: &str) -> String {
    format!("The DataSource doesn't exist with dataSourceId={data_source_id}.")
}
