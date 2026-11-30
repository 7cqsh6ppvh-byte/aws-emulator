// SPDX-License-Identifier: CC0-1.0

//! Dashboards: what `CreateDashboard` persists and every later dashboard read reports.
//!
//! A dashboard is identified by `(AwsAccountId, DashboardId)` — the two path labels every
//! dashboard call addresses it with — and it IS its version history: the numbering starts
//! at 1 and each later write appends, so a read for a particular `VersionNumber` and the
//! read that names none both answer from this one record.
//!
//! What a version holds is what the write submitted: either the `Definition` the dashboard
//! was built from or the `SourceEntity` it was copied from, whichever the request carried.
//! Everything a read reports beside those — the data sets and topics the version uses, the
//! sheets it presents, the source entity it came from — is DERIVED from them here rather
//! than stored a second time, so one stored definition cannot disagree with the members a
//! read computes off it.

use super::*;
use crate::ops::types::{
    Dashboard, DashboardPublishOptions, DashboardSourceEntity, DashboardVersion,
    DashboardVersionDefinition, Parameters, Sheet,
};

impl ComAmazonawsQuicksightQuicksight20180401State {
    /// The dashboard a call addressing `(aws_account_id, dashboard_id)` reaches, if the
    /// account holds one under that id.
    pub fn dashboard(&self, aws_account_id: &str, dashboard_id: &str) -> Option<&DashboardRecord> {
        self.dashboards
            .get(&(aws_account_id.to_string(), dashboard_id.to_string()))
    }

    /// How many dashboards `aws_account_id` holds — what [`MAX_DASHBOARDS_PER_ACCOUNT`] is
    /// checked against.
    pub fn dashboard_count(&self, aws_account_id: &str) -> usize {
        self.dashboards
            .keys()
            .filter(|(account, _)| account == aws_account_id)
            .count()
    }
}

/// The `VersionNumber` of the version a create mints: a dashboard's versions are numbered
/// from 1, and every `UpdateDashboard` adds the next one.
pub const DASHBOARD_INITIAL_VERSION_NUMBER: i64 = 1;

/// How long a new dashboard version stays in `CREATION_IN_PROGRESS` before the clock owes
/// it its terminal status. Chosen (QuickSight publishes no duration): long enough that a
/// caller reading the dashboard straight after the create still observes the non-terminal
/// status the create reported, short enough to be over by the time anything polls.
pub const DASHBOARD_CREATION_SPAN: Duration = Duration::from_secs(3);

/// How many dashboards one account may hold before `CreateDashboard` refuses with the
/// modelled `LimitExceededException`. Same standing as [`MAX_THEMES_PER_ACCOUNT`]: a
/// fidelity limit, not the process bound.
pub const MAX_DASHBOARDS_PER_ACCOUNT: usize = 1_000;

/// The TOTAL number of dashboards this emulator holds, across every account — the process
/// bound, for the same reason as [`MAX_THEMES`].
pub const MAX_DASHBOARDS: usize = 10_000;

/// A stored dashboard: what `CreateDashboard` persisted, which is what every later
/// dashboard read reports.
#[derive(Debug, Clone)]
pub struct DashboardRecord {
    pub arn: String,
    pub dashboard_id: String,
    pub name: String,
    pub created_time: DateTime,
    pub last_updated_time: DateTime,
    /// When the dashboard last had a version published. A create publishes the version it
    /// mints, so a dashboard always has one.
    pub last_published_time: DateTime,
    /// The dashboard's versions, in version-number order (so the last is the latest).
    pub versions: Vec<DashboardVersionRecord>,
    /// The version a read that names neither a version number nor an alias reports: the
    /// model documents that read as describing the latest PUBLISHED version.
    pub published_version_number: i64,
    pub permissions: Vec<ResourcePermission>,
    /// The grants on the dashboard's shareable link, which are a list of their own: the
    /// request carries them under `LinkSharingConfiguration` rather than among
    /// `Permissions`, and the link-sharing read reports them apart from it.
    pub link_sharing_permissions: Vec<ResourcePermission>,
    /// The analyses linked to the dashboard, as the ARNs the write submitted.
    pub link_entities: Vec<String>,
    pub tags: Vec<Tag>,
    /// The folders the dashboard was asked to reside in, if any — stored so a folder read
    /// reports the membership.
    pub folder_arns: Vec<String>,
}

impl DashboardRecord {
    /// The dashboard's latest version — the one an explicit `$LATEST` names. A dashboard
    /// always has at least the version its create minted.
    pub fn latest_version(&self) -> Option<&DashboardVersionRecord> {
        self.versions.last()
    }

    /// The dashboard's published version: the one a read that selects no version reports.
    pub fn published_version(&self) -> Option<&DashboardVersionRecord> {
        self.version(self.published_version_number)
    }

    /// The dashboard's version numbered `version_number`, if it has one.
    pub fn version(&self, version_number: i64) -> Option<&DashboardVersionRecord> {
        self.versions
            .iter()
            .find(|version| version.version_number == version_number)
    }

    /// The modelled `Dashboard` structure this record describes, reporting `version` as
    /// the version member and that version's status as of `now`.
    pub fn to_dashboard(&self, version: &DashboardVersionRecord, now: SystemTime) -> Dashboard {
        Dashboard {
            dashboard_id: Some(self.dashboard_id.clone()),
            arn: Some(self.arn.clone()),
            name: Some(self.name.clone()),
            version: Some(version.to_dashboard_version(now)),
            created_time: Some(self.created_time),
            last_published_time: Some(self.last_published_time),
            last_updated_time: Some(self.last_updated_time),
            // A dashboard linked to no analysis reports no list rather than an empty one:
            // the member says which analyses are linked, and none were.
            link_entities: (!self.link_entities.is_empty()).then(|| self.link_entities.clone()),
        }
    }
}

/// One version of a stored dashboard: the contents the create or update was given, under
/// the version number that write minted.
#[derive(Debug, Clone)]
pub struct DashboardVersionRecord {
    pub version_number: i64,
    pub arn: String,
    pub created_time: DateTime,
    pub description: Option<String>,
    pub theme_arn: Option<String>,
    /// The `Definition` the write submitted, when it built the dashboard from one.
    ///
    /// Held whole: it is both what `DescribeDashboardDefinition` reports and what names
    /// the sheets and the data sets this version uses, so the members a read derives come
    /// from the one definition the write was given.
    pub definition: Option<DashboardVersionDefinition>,
    /// The `SourceEntity` the write named, when it copied the dashboard from a template
    /// instead of submitting a definition.
    pub source_entity: Option<DashboardSourceEntity>,
    /// The publishing options the write submitted, which belong to the version rather
    /// than to the dashboard.
    pub publish_options: Option<DashboardPublishOptions>,
    /// The parameter override values the write submitted, held as given so a later read
    /// or update of this version has what it was created with.
    pub parameters: Option<Parameters>,
    /// When the clock owes this version its move out of `CREATION_IN_PROGRESS`. Stored
    /// rather than waited on: a reader materialises the transition the clock has already
    /// made due.
    pub creation_settles_at: SystemTime,
}

impl DashboardVersionRecord {
    /// This version's `ResourceStatus` as of `now`: the non-terminal creation status until
    /// the transition the clock owes falls due, `CREATION_SUCCESSFUL` from then on.
    pub fn status_at(&self, now: SystemTime) -> &'static str {
        if now >= self.creation_settles_at {
            RESOURCE_STATUS_CREATION_SUCCESSFUL
        } else {
            RESOURCE_STATUS_CREATION_IN_PROGRESS
        }
    }

    /// The ARN of the entity this version was copied from, when it was copied from one.
    pub fn source_entity_arn(&self) -> Option<String> {
        self.source_entity
            .as_ref()
            .and_then(|entity| entity.source_template.as_ref())
            .map(|template| template.arn.clone())
    }

    /// The ARNs of the data sets this version reads, in the order the write declared them.
    ///
    /// A definition declares them as dataset identifier declarations; a source entity
    /// names them as the replacement datasets for the source template's placeholders. So
    /// the list is read off whichever of the two the version was created with, rather than
    /// stored beside it.
    pub fn data_set_arns(&self) -> Vec<String> {
        if let Some(definition) = &self.definition {
            return definition
                .data_set_identifier_declarations
                .iter()
                .map(|declaration| declaration.data_set_arn.clone())
                .collect();
        }
        self.source_entity
            .as_ref()
            .and_then(|entity| entity.source_template.as_ref())
            .map(|template| {
                template
                    .data_set_references
                    .iter()
                    .map(|reference| reference.data_set_arn.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The ARNs of the topics this version reads, read off the definition or the source
    /// template the same way [`Self::data_set_arns`] is.
    pub fn topic_arns(&self) -> Vec<String> {
        if let Some(definition) = &self.definition {
            return definition
                .topic_identifier_declarations
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|declaration| declaration.topic_arn.clone())
                .collect();
        }
        self.source_entity
            .as_ref()
            .and_then(|entity| entity.source_template.as_ref())
            .and_then(|template| template.topic_references.as_deref())
            .unwrap_or_default()
            .iter()
            .map(|reference| reference.topic_arn.clone())
            .collect()
    }

    /// The sheets this version presents: one per sheet the definition declares, named by
    /// the id and the name that declaration carries.
    ///
    /// A version created from a source entity reports none at all — its sheets are the
    /// template's, and the template is not this version's own contents — which is why this
    /// answers `None` rather than an empty list for it.
    pub fn sheets(&self) -> Option<Vec<Sheet>> {
        let definition = self.definition.as_ref()?;
        Some(
            definition
                .sheets
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|sheet| Sheet {
                    sheet_id: Some(sheet.sheet_id.clone()),
                    name: sheet.name.clone(),
                    images: sheet.images.clone(),
                })
                .collect(),
        )
    }

    /// The modelled `DashboardVersion` structure this record describes, as of `now`.
    pub fn to_dashboard_version(&self, now: SystemTime) -> DashboardVersion {
        let data_set_arns = self.data_set_arns();
        let topic_arns = self.topic_arns();
        DashboardVersion {
            version_number: Some(self.version_number),
            arn: Some(self.arn.clone()),
            created_time: Some(self.created_time),
            description: self.description.clone(),
            source_entity_arn: self.source_entity_arn(),
            data_set_arns: Some(data_set_arns),
            // A version reading no topic reports no list rather than an empty one.
            topic_arns: (!topic_arns.is_empty()).then_some(topic_arns),
            theme_arn: self.theme_arn.clone(),
            sheets: self.sheets(),
            // A version whose creation succeeded carries no error; nothing in this
            // emulator fails a dashboard creation.
            errors: None,
            status: Some(self.status_at(now).to_string()),
        }
    }
}
