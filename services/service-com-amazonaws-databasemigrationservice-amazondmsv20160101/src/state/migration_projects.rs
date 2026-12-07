// SPDX-License-Identifier: CC0-1.0

//! The migration projects the account holds: the record `CreateMigrationProject` persists
//! and `DescribeMigrationProjects` reports, plus the readings every operation that names
//! one shares.
//!
//! A migration project ties ONE instance profile to the data providers a schema-conversion
//! workload reads from and writes to — "You can run this action only after you create an
//! instance profile and data providers using CreateInstanceProfile and CreateDataProvider"
//! (`CreateMigrationProject`) — so the record holds only the ARNs of those resources and
//! every reading of a project resolves their user-friendly names out of the stores that OWN
//! them ([`ComAmazonawsDatabasemigrationserviceAmazondmsv20160101State::migration_project_shape`]).
//! Nothing about a project is reported for a profile or a provider the account does not
//! hold.
//!
//! The modelled `MigrationProject` shape declares no status member, so a project provisions
//! nothing of its own: it is complete from the call that created it and no reading of one is
//! owed a transition.
//!
//! A later operation names a project by its `MigrationProjectIdentifier`, which is "the
//! migration project name or ARN" (`DescribeMigrationProjects$Filters`), so both handles are
//! resolved in ONE place ([`MigrationProjectRecord::named_by`]) and a name can name at most
//! one project of the account.

use std::time::SystemTime;

use crate::ops::types::{
    DataProviderDescriptor, DataProviderDescriptorDefinition, MigrationProject,
    SCApplicationAttributes, Tag,
};

use super::{tstamp, ComAmazonawsDatabasemigrationserviceAmazondmsv20160101State};

/// The resource-type field a DMS migration project's ARN carries, which is the one the IAM
/// resource type for it publishes:
/// `arn:aws:dms:<region>:<account>:migration-project:<id>`.
pub const MIGRATION_PROJECT_RESOURCE_TYPE: &str = "migration-project";

/// How many migration projects this emulator holds at once.
///
/// The emulator keeps every project in memory for the life of the process and
/// `CreateMigrationProject` is the only operation that adds one, so the store keeps a
/// ceiling on itself and reports reaching it as the quota the operation models
/// (`ResourceQuotaExceededFault`). DMS publishes no number for this resource, so the
/// ceiling is this emulator's own.
pub const MAX_MIGRATION_PROJECTS: usize = 100;

/// One data provider a migration project migrates from or to, as the project holds it.
///
/// The project holds the provider's ARN rather than the handle the request named it by: the
/// `DataProviderIdentifier` a `DataProviderDescriptorDefinition` carries is "the name or
/// Amazon Resource Name (ARN) of the data provider", so a project created by name and one
/// created by ARN hold — and report — the same provider.
#[derive(Debug, Clone)]
pub struct DataProviderDescriptorRecord {
    /// The ARN of the data provider the descriptor resolved to.
    pub data_provider_arn: String,
    /// "The identifier of the Amazon Web Services Secrets Manager Secret used to store
    /// access credentials for the data provider", as the request supplied it.
    pub secrets_manager_secret_id: Option<String>,
    /// "The ARN of the role used to access Amazon Web Services Secrets Manager", as the
    /// request supplied it.
    pub secrets_manager_access_role_arn: Option<String>,
}

impl DataProviderDescriptorRecord {
    /// The descriptor a request carried, once the data provider it names has been resolved
    /// to `data_provider_arn`.
    pub fn resolved(
        definition: &DataProviderDescriptorDefinition,
        data_provider_arn: String,
    ) -> Self {
        Self {
            data_provider_arn,
            secrets_manager_secret_id: definition.secrets_manager_secret_id.clone(),
            secrets_manager_access_role_arn: definition.secrets_manager_access_role_arn.clone(),
        }
    }
}

/// One migration project.
#[derive(Debug, Clone)]
pub struct MigrationProjectRecord {
    /// The project's ARN,
    /// `arn:aws:dms:<region>:<account>:migration-project:<resource id>` — "the ARN string
    /// that uniquely identifies the migration project".
    pub arn: String,
    /// The user-friendly name the caller gave the project, if any. A later operation can
    /// name the project by it, so at most one project of the account carries a given name.
    pub name: Option<String>,
    /// The description the caller gave the project, if any.
    pub description: Option<String>,
    /// The ARN of the instance profile the project's workload runs in.
    pub instance_profile_arn: String,
    /// The data providers the project migrates FROM, in the order the request listed them.
    pub source_data_providers: Vec<DataProviderDescriptorRecord>,
    /// The data providers the project migrates TO, in the order the request listed them.
    pub target_data_providers: Vec<DataProviderDescriptorRecord>,
    /// "A JSON string that specifies the transformation rules for the migration project", as
    /// the request supplied it.
    pub transformation_rules: Option<String>,
    /// "The schema conversion application attributes, including the Amazon S3 bucket name
    /// and Amazon S3 role ARN", as the request supplied them.
    pub schema_conversion_application_attributes: Option<SCApplicationAttributes>,
    /// When `CreateMigrationProject` minted it, which is what
    /// `MigrationProjectCreationTime` reports.
    pub create_time: SystemTime,
    /// The project's tags, as the create supplied them.
    pub tags: Vec<Tag>,
    /// Bumped once per created resource, so a describe can scan in creation order.
    pub sequence: u64,
}

impl MigrationProjectRecord {
    /// Whether `identifier` names THIS project: "the migration project name or ARN"
    /// (`DescribeMigrationProjects$Filters`), which is the handle every operation that takes
    /// a `MigrationProjectIdentifier` resolves.
    pub fn named_by(&self, identifier: &str) -> bool {
        self.arn == identifier || self.name.as_deref() == Some(identifier)
    }

    /// The ARNs of the data providers the project migrates FROM.
    pub fn source_data_provider_arns(&self) -> impl Iterator<Item = &str> {
        self.source_data_providers
            .iter()
            .map(|descriptor| descriptor.data_provider_arn.as_str())
    }

    /// The ARNs of the data providers the project migrates TO.
    pub fn target_data_provider_arns(&self) -> impl Iterator<Item = &str> {
        self.target_data_providers
            .iter()
            .map(|descriptor| descriptor.data_provider_arn.as_str())
    }
}

/// What DMS answers a `MigrationProjectName` another migration project of the account
/// already holds.
///
/// A name is one of the two handles a `MigrationProjectIdentifier` resolves, so it names ONE
/// project of the account: the refusal reports the name the caller sent and the project that
/// holds it. DMS words this verdict per resource KIND and publishes no template to derive
/// one sentence from another — the data provider's quotes the identifier
/// ([`super::data_provider_identifier_in_use_message`]) where the instance profile's quotes
/// nothing ([`super::INSTANCE_PROFILE_NAME_IN_USE_MESSAGE`]) — so this one stays as this
/// emulator words it until a recorded answer says what DMS answers for a project.
pub fn migration_project_name_in_use_message(name: &str, existing_arn: &str) -> String {
    format!("migration project {name} already exists as {existing_arn}")
}

/// What DMS answers a `DescribeMigrationProjects` whose `Filters` select no migration
/// project of the account.
///
/// Fixed text, with no variable part: the filters the request carried are not quoted back,
/// and neither is the identifier one of them named. The same verdict about the other
/// resources this service reports is worded per resource — a data provider's is
/// [`super::NO_DATA_PROVIDER_MATCHES_MESSAGE`] — so this one belongs beside the resource it
/// is about.
pub const NO_MIGRATION_PROJECT_MATCHES_MESSAGE: &str =
    "DMS can't find migration project that match the provided filters. Change the filter \
     values, and try again.";

/// DMS's sentence for an `InstanceProfileIdentifier` that names no instance profile the
/// account holds, naming the value as the CALLER sent it.
///
/// One wording for the one fact, the way this service already reports a named resource that
/// does not exist ([`super::subnet_group_absent_message`]), so every operation that resolves
/// an instance profile identifier reports it identically.
pub fn instance_profile_absent_message(identifier: &str) -> String {
    format!("Instance Profile '{identifier}' does not exist.")
}

/// DMS's sentence for a `DataProviderIdentifier` that names no data provider the account
/// holds, naming the value as the CALLER sent it.
///
/// The sentence says nothing about WHICH descriptor carried the identifier: a source and a
/// target that name nothing are reported with the same sentence, the way the two endpoint
/// ARNs a replication task names are.
pub fn data_provider_absent_message(identifier: &str) -> String {
    format!("Data Provider '{identifier}' does not exist.")
}

/// What DMS answers a `ModifyDataProvider` or a `DeleteDataProvider` for a provider a
/// migration project of the account still names.
///
/// Both operations publish the requirement — "You must remove the data provider from all
/// migration projects before you can modify it" (`ModifyDataProvider`) and "All migration
/// projects associated with the data provider must be deleted or modified before you can
/// delete the data provider" (`DeleteDataProvider`) — so ONE sentence states it for both. It
/// names the provider as the caller addressed it and the project that holds it, so the caller
/// knows which project to modify or delete first.
pub fn data_provider_in_use_message(identifier: &str, migration_project: &str) -> String {
    format!(
        "Data Provider '{identifier}' is used by the migration project \
         '{migration_project}'. Remove the data provider from every migration project before \
         you modify or delete it."
    )
}

/// What DMS answers a `ModifyInstanceProfile` for a profile a migration project of the
/// account still runs in.
///
/// The requirement is the one the operation's own doc publishes — "All migration projects
/// associated with the instance profile must be deleted or modified before you can modify the
/// instance profile" — so the refusal states it in those words. Fixed text, with no variable
/// part: it names neither the profile the request addressed nor the project that holds it,
/// which is what the documented sentence does. `DeleteInstanceProfile` publishes the same
/// sentence about deleting it ([`INSTANCE_PROFILE_HELD_FOR_DELETE_MESSAGE`]), so the two
/// operations each state their own verb.
pub const INSTANCE_PROFILE_HELD_FOR_MODIFY_MESSAGE: &str =
    "All migration projects associated with the instance profile must be deleted or modified \
     before you can modify the instance profile.";

/// What DMS answers a `DeleteInstanceProfile` for a profile a migration project of the
/// account still runs in: the sentence that operation's own doc publishes for the
/// requirement, beside the modify's ([`INSTANCE_PROFILE_HELD_FOR_MODIFY_MESSAGE`]).
pub const INSTANCE_PROFILE_HELD_FOR_DELETE_MESSAGE: &str =
    "All migration projects associated with the instance profile must be deleted or modified \
     before you can delete the instance profile.";

impl ComAmazonawsDatabasemigrationserviceAmazondmsv20160101State {
    /// The migration projects this emulator holds, oldest first.
    ///
    /// A migration project carries a creation sequence for the same reason a data provider
    /// does: two readings of an unchanged account have to list the same projects in the same
    /// order, which is what a paged describe resumes against.
    pub fn ordered_migration_projects(&self) -> Vec<&MigrationProjectRecord> {
        let mut records: Vec<&MigrationProjectRecord> = self.migration_projects.values().collect();
        records.sort_by_key(|record| record.sequence);
        records
    }

    /// The instance profile an `InstanceProfileIdentifier` names, which is "the instance
    /// profile name or ARN", or `None` when the account holds none by either handle.
    pub fn instance_profile_named(&self, identifier: &str) -> Option<&super::InstanceProfileRecord> {
        self.instance_profiles
            .values()
            .find(|record| record.named_by(identifier))
    }

    /// The data provider a `DataProviderIdentifier` names, which is "the name or Amazon
    /// Resource Name (ARN) of the data provider", or `None` when the account holds none by
    /// either handle.
    pub fn data_provider_named(&self, identifier: &str) -> Option<&super::DataProviderRecord> {
        self.data_providers
            .values()
            .find(|record| record.named_by(identifier))
    }

    /// The migration project a `MigrationProjectIdentifier` names, or `None` when the
    /// account holds none by either handle.
    pub fn migration_project_named(&self, identifier: &str) -> Option<&MigrationProjectRecord> {
        self.migration_projects
            .values()
            .find(|record| record.named_by(identifier))
    }

    /// The migration project that still names the data provider `data_provider_arn` — as a
    /// source or as a target — reported by the handle a caller addresses that project by (its
    /// name, or its ARN when it carries no name), or `None` when no project of the account
    /// names it.
    ///
    /// A data provider a project holds cannot be modified or deleted: both operations publish
    /// the requirement ("You must remove the data provider from all migration projects before
    /// you can modify it"; "All migration projects associated with the data provider must be
    /// deleted or modified before you can delete the data provider"), so the one reading of
    /// "is this provider held?" lives here.
    pub fn migration_project_holding(&self, data_provider_arn: &str) -> Option<String> {
        self.migration_projects
            .values()
            .find(|project| {
                project
                    .source_data_provider_arns()
                    .chain(project.target_data_provider_arns())
                    .any(|named| named == data_provider_arn)
            })
            .map(|project| project.name.clone().unwrap_or_else(|| project.arn.clone()))
    }

    /// The migration project that still names the instance profile `instance_profile_arn`,
    /// reported by the handle a caller addresses that project by (its name, or its ARN when it
    /// carries no name), or `None` when no project of the account names it.
    ///
    /// An instance profile a project runs in can be neither modified nor deleted: "All
    /// migration projects associated with the instance profile must be deleted or modified
    /// before you can modify the instance profile" (`ModifyInstanceProfile`, and the same
    /// sentence on `DeleteInstanceProfile`), so the one reading of "is this profile held?"
    /// lives here beside the same reading for a data provider
    /// ([`Self::migration_project_holding`]).
    pub fn migration_project_in_instance_profile(
        &self,
        instance_profile_arn: &str,
    ) -> Option<String> {
        self.migration_projects
            .values()
            .find(|project| project.instance_profile_arn == instance_profile_arn)
            .map(|project| project.name.clone().unwrap_or_else(|| project.arn.clone()))
    }

    /// `record` as the modelled `MigrationProject` shape: every member that shape declares,
    /// and nothing else.
    ///
    /// The names a project reports for the resources it names — the instance profile's and
    /// each data provider's — are read HERE, out of the stores that own those resources,
    /// rather than copied at create time: a project reports the name the resource carries
    /// now, and none for one the account no longer holds. A member the request left out is
    /// reported only where the project carries it, since the shape publishes a default for
    /// none of them.
    pub fn migration_project_shape(&self, record: &MigrationProjectRecord) -> MigrationProject {
        MigrationProject {
            migration_project_name: record.name.clone(),
            migration_project_arn: Some(record.arn.clone()),
            migration_project_creation_time: Some(tstamp(record.create_time)),
            source_data_provider_descriptors: Some(
                record
                    .source_data_providers
                    .iter()
                    .map(|descriptor| self.descriptor_shape(descriptor))
                    .collect(),
            ),
            target_data_provider_descriptors: Some(
                record
                    .target_data_providers
                    .iter()
                    .map(|descriptor| self.descriptor_shape(descriptor))
                    .collect(),
            ),
            instance_profile_arn: Some(record.instance_profile_arn.clone()),
            instance_profile_name: self
                .instance_profiles
                .get(&record.instance_profile_arn)
                .and_then(|profile| profile.name.clone()),
            transformation_rules: record.transformation_rules.clone(),
            description: record.description.clone(),
            schema_conversion_application_attributes: record
                .schema_conversion_application_attributes
                .clone(),
        }
    }

    /// One held descriptor as the modelled `DataProviderDescriptor` shape: the provider's
    /// ARN, the name that provider carries now, and the Secrets Manager members the create
    /// supplied for it.
    fn descriptor_shape(&self, record: &DataProviderDescriptorRecord) -> DataProviderDescriptor {
        DataProviderDescriptor {
            secrets_manager_secret_id: record.secrets_manager_secret_id.clone(),
            secrets_manager_access_role_arn: record.secrets_manager_access_role_arn.clone(),
            data_provider_name: self
                .data_providers
                .get(&record.data_provider_arn)
                .and_then(|provider| provider.name.clone()),
            data_provider_arn: Some(record.data_provider_arn.clone()),
        }
    }
}
