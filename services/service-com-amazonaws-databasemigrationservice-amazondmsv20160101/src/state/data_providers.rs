// SPDX-License-Identifier: CC0-1.0

//! The data providers the account holds: the record `CreateDataProvider` persists and
//! `DescribeDataProviders` reports, plus the readings every operation that names one
//! shares.
//!
//! A data provider "stores a data store type and location information about your database"
//! (`CreateDataProvider`), so it provisions nothing of its own: the modelled `DataProvider`
//! shape declares no status member, which means a provider is complete from the call that
//! created it and no reading of one is owed a transition.
//!
//! A later operation names a provider by its `DataProviderIdentifier`, which is "the data
//! provider name or ARN" (`DescribeDataProviders$Filters`), so both handles are resolved in
//! ONE place ([`DataProviderRecord::named_by`]) and a name can name at most one provider of
//! the account.

use std::time::SystemTime;

use crate::ops::types::{DataProvider, DataProviderSettings, Tag};

use super::tstamp;

/// The resource-type field a DMS data provider's ARN carries, which is the one the IAM
/// resource type for it publishes: `arn:aws:dms:<region>:<account>:data-provider:<id>`.
pub const DATA_PROVIDER_RESOURCE_TYPE: &str = "data-provider";

/// How many data providers this emulator holds at once.
///
/// The emulator keeps every provider in memory for the life of the process and
/// `CreateDataProvider` is the only operation that adds one, so the store keeps a ceiling
/// on itself and reports reaching it as the quota the operation models
/// (`ResourceQuotaExceededFault`). DMS publishes no number for this resource, so the
/// ceiling is this emulator's own.
pub const MAX_DATA_PROVIDERS: usize = 100;

/// Every database engine a data provider can be created for, in the order the member doc
/// publishes them: "Valid values: aurora, aurora-postgresql, db2, db2-zos, docdb, mariadb,
/// mongodb, mysql, oracle, postgres, redshift, sqlserver, and sybase"
/// (`CreateDataProvider$Engine`). The model targets the member at a plain `String`, so the
/// request boundary admits any text and reading the value against this catalog is the
/// service's job.
pub const DATA_PROVIDER_ENGINES: &[&str] = &[
    "aurora",
    "aurora-postgresql",
    "db2",
    "db2-zos",
    "docdb",
    "mariadb",
    "mongodb",
    "mysql",
    "oracle",
    "postgres",
    "redshift",
    "sqlserver",
    "sybase",
];

/// Why an `Engine` was refused, as the sentence DMS answers a member whose value it will
/// not accept, or `None` when the value is one of the engines
/// [`DATA_PROVIDER_ENGINES`] publishes.
///
/// The sentence is the one this service already answers a member value it cannot use with —
/// the fixed text "Invalid value " and " for " around the value the request carried and the
/// member that carried it ([`super::invalid_arn_value_message`]) — so the two refusals of
/// one kind read alike.
pub fn data_provider_engine_refusal(member: &str, value: &str) -> Option<String> {
    if DATA_PROVIDER_ENGINES.contains(&value) {
        return None;
    }
    Some(super::invalid_arn_value_message(member, value))
}

/// What DMS answers a `DataProviderName` another data provider of the account already
/// holds.
///
/// A name is one of the two handles a `DataProviderIdentifier` resolves, so it names ONE
/// provider of the account: the refusal reports the name the caller sent and the provider
/// that holds it, the way the same verdict about an instance profile is reported
/// ([`super::instance_profile_name_in_use_message`]).
pub fn data_provider_name_in_use_message(name: &str, existing_arn: &str) -> String {
    format!("data provider {name} already exists as {existing_arn}")
}

/// One data provider.
#[derive(Debug, Clone)]
pub struct DataProviderRecord {
    /// The provider's ARN,
    /// `arn:aws:dms:<region>:<account>:data-provider:<resource id>` — "the Amazon Resource
    /// Name (ARN) string that uniquely identifies the data provider".
    pub arn: String,
    /// The user-friendly name the caller gave the provider, if any. A later operation can
    /// name the provider by it, so at most one provider of the account carries a given
    /// name.
    pub name: Option<String>,
    /// The description the caller gave the provider, if any.
    pub description: Option<String>,
    /// "The type of database engine for the data provider", one of
    /// [`DATA_PROVIDER_ENGINES`].
    pub engine: String,
    /// Whether the caller asked for a virtual data provider. The member doc publishes no
    /// default, so a provider created without it carries none.
    pub is_virtual: Option<bool>,
    /// "The settings in JSON format for a data provider": the location of the data store
    /// this provider stands for, as the create supplied it.
    pub settings: DataProviderSettings,
    /// When `CreateDataProvider` minted it, which is what `DataProviderCreationTime`
    /// reports.
    pub create_time: SystemTime,
    /// The provider's tags, as the create supplied them.
    pub tags: Vec<Tag>,
    /// Bumped once per created resource, so a describe can scan in creation order.
    pub sequence: u64,
}

impl DataProviderRecord {
    /// Whether `identifier` names THIS provider: "the data provider name or ARN"
    /// (`DescribeDataProviders$Filters`), which is the handle every operation that takes a
    /// `DataProviderIdentifier` resolves.
    pub fn named_by(&self, identifier: &str) -> bool {
        self.arn == identifier || self.name.as_deref() == Some(identifier)
    }

    /// This record as the modelled `DataProvider` shape: every member that shape declares,
    /// and nothing else.
    ///
    /// A member the create resolved — the ARN, the engine, the settings and the creation
    /// time — is always reported; one the request left out and DMS publishes no default for
    /// is reported only when the provider carries it, so a reading says "the provider has
    /// none" rather than reporting a value nobody asked for.
    pub fn to_shape(&self) -> DataProvider {
        DataProvider {
            data_provider_arn: Some(self.arn.clone()),
            data_provider_name: self.name.clone(),
            data_provider_creation_time: Some(tstamp(self.create_time)),
            description: self.description.clone(),
            engine: Some(self.engine.clone()),
            r#virtual: self.is_virtual,
            settings: Some(self.settings.clone()),
        }
    }
}
