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
/// provider of the account, and DMS refuses the second create as a PARAMETER VALUE it will
/// not accept rather than as a resource conflict: the recorded answer is HTTP 400
/// `InvalidParameterValueException` carrying this sentence. The fixed text is AWS's; the one
/// variable part is the identifier the request carried, and nothing about the provider that
/// already holds it — neither its ARN nor when it was created — appears in it.
pub fn data_provider_identifier_in_use_message(identifier: &str) -> String {
    format!(
        "A data provider with the identifier {identifier} already exists. Enter a different \
         identifier."
    )
}

/// `settings` with every member the model publishes a DEFAULT for resolved to it, which is
/// the configuration the provider actually runs with and therefore what it is stored and
/// reported as.
///
/// `SslMode` is such a member on every variant of the `DataProviderSettings` union that
/// declares it — the model documents the same default on each: "The SSL mode used to
/// connect to the PostgreSQL data provider. The default value is `none`"
/// (`PostgreSqlDataProviderSettings$SslMode`, and the same sentence on the member in every
/// other engine's data-provider settings). That is the default this service already answers
/// for the same member on an endpoint ([`super::DEFAULT_SSL_MODE`]), so one value serves
/// both. A create that omits the member is therefore stored with the mode the provider
/// uses rather than with nothing, and a later read reports the same value.
/// `RedshiftDataProviderSettings` declares no `SslMode` member at all, so there is nothing
/// to resolve for a Redshift provider.
pub fn data_provider_settings_with_defaults(settings: DataProviderSettings) -> DataProviderSettings {
    /// The SSL mode a settings member reports: the one the request supplied, else the
    /// documented default.
    fn ssl_mode(supplied: Option<String>) -> Option<String> {
        Some(supplied.unwrap_or_else(|| super::DEFAULT_SSL_MODE.to_string()))
    }

    match settings {
        // The one variant whose shape declares no `SslMode`.
        DataProviderSettings::RedshiftSettings(settings) => {
            DataProviderSettings::RedshiftSettings(settings)
        }
        DataProviderSettings::PostgreSqlSettings(mut settings) => {
            settings.ssl_mode = ssl_mode(settings.ssl_mode);
            DataProviderSettings::PostgreSqlSettings(settings)
        }
        DataProviderSettings::MySqlSettings(mut settings) => {
            settings.ssl_mode = ssl_mode(settings.ssl_mode);
            DataProviderSettings::MySqlSettings(settings)
        }
        DataProviderSettings::OracleSettings(mut settings) => {
            settings.ssl_mode = ssl_mode(settings.ssl_mode);
            DataProviderSettings::OracleSettings(settings)
        }
        DataProviderSettings::SybaseAseSettings(mut settings) => {
            settings.ssl_mode = ssl_mode(settings.ssl_mode);
            DataProviderSettings::SybaseAseSettings(settings)
        }
        DataProviderSettings::MicrosoftSqlServerSettings(mut settings) => {
            settings.ssl_mode = ssl_mode(settings.ssl_mode);
            DataProviderSettings::MicrosoftSqlServerSettings(settings)
        }
        DataProviderSettings::DocDbSettings(mut settings) => {
            settings.ssl_mode = ssl_mode(settings.ssl_mode);
            DataProviderSettings::DocDbSettings(settings)
        }
        DataProviderSettings::MariaDbSettings(mut settings) => {
            settings.ssl_mode = ssl_mode(settings.ssl_mode);
            DataProviderSettings::MariaDbSettings(settings)
        }
        DataProviderSettings::IbmDb2LuwSettings(mut settings) => {
            settings.ssl_mode = ssl_mode(settings.ssl_mode);
            DataProviderSettings::IbmDb2LuwSettings(settings)
        }
        DataProviderSettings::IbmDb2zOsSettings(mut settings) => {
            settings.ssl_mode = ssl_mode(settings.ssl_mode);
            DataProviderSettings::IbmDb2zOsSettings(settings)
        }
        DataProviderSettings::MongoDbSettings(mut settings) => {
            settings.ssl_mode = ssl_mode(settings.ssl_mode);
            DataProviderSettings::MongoDbSettings(settings)
        }
    }
}

/// Take each setting `stored` holds that `supplied` does not name.
///
/// Every member listed is one the model makes optional, so "the request did not name it" is
/// exactly `None`: a member the request named keeps the value it carried. Mirrors the fold
/// `ModifyEndpoint` resolves its engine settings through
/// ([`super::endpoint_settings`]), because `ModifyDataProvider$ExactSettings` publishes the
/// same two readings.
macro_rules! fill_unnamed {
    ($supplied:expr, $stored:expr, $($member:ident),+ $(,)?) => {{
        let mut merged = $supplied;
        let stored = $stored;
        $(
            if merged.$member.is_none() {
                merged.$member = stored.$member.clone();
            }
        )+
        merged
    }};
}

/// The settings a `ModifyDataProvider` request carried, folded onto the ones the provider
/// holds, with `exact` asking for the request's document to stand on its own.
///
/// `ModifyDataProvider$ExactSettings` publishes both readings: "If this attribute is Y, the
/// current call to ModifyDataProvider replaces all existing data provider settings with the
/// exact settings that you specify in this call. If this attribute is N, the current call to
/// ModifyDataProvider does two things: It replaces any data provider settings that already
/// exist with new values, for settings with the same names. It creates new data provider
/// settings that you specify in the call, for settings with different names." So a setting
/// the request names takes the request's value and a setting it does not name keeps the
/// provider's, unless the request asked for exact settings.
///
/// `Settings` is a UNION — one engine's settings document at a time — so a request naming
/// ANOTHER engine's document shares no setting name with the stored one and therefore
/// replaces it whole, which is the same rule read on a document that has no setting in
/// common. The documented defaults are resolved onto the result either way
/// ([`data_provider_settings_with_defaults`]), so a modify leaves the provider stored as the
/// configuration it runs with.
pub fn data_provider_settings_folded(
    supplied: DataProviderSettings,
    stored: &DataProviderSettings,
    exact: bool,
) -> DataProviderSettings {
    use DataProviderSettings as Settings;

    if exact {
        return data_provider_settings_with_defaults(supplied);
    }
    let folded = match (supplied, stored) {
        (Settings::RedshiftSettings(supplied), Settings::RedshiftSettings(stored)) => {
            Settings::RedshiftSettings(fill_unnamed!(
                supplied,
                stored,
                server_name,
                port,
                database_name,
                s3_path,
                s3_access_role_arn,
            ))
        }
        (Settings::PostgreSqlSettings(supplied), Settings::PostgreSqlSettings(stored)) => {
            Settings::PostgreSqlSettings(fill_unnamed!(
                supplied,
                stored,
                server_name,
                port,
                database_name,
                ssl_mode,
                certificate_arn,
                s3_path,
                s3_access_role_arn,
            ))
        }
        (Settings::MySqlSettings(supplied), Settings::MySqlSettings(stored)) => {
            Settings::MySqlSettings(fill_unnamed!(
                supplied,
                stored,
                server_name,
                port,
                ssl_mode,
                certificate_arn,
                s3_path,
                s3_access_role_arn,
            ))
        }
        (Settings::OracleSettings(supplied), Settings::OracleSettings(stored)) => {
            Settings::OracleSettings(fill_unnamed!(
                supplied,
                stored,
                server_name,
                port,
                database_name,
                ssl_mode,
                certificate_arn,
                asm_server,
                secrets_manager_oracle_asm_secret_id,
                secrets_manager_oracle_asm_access_role_arn,
                secrets_manager_security_db_encryption_secret_id,
                secrets_manager_security_db_encryption_access_role_arn,
                s3_path,
                s3_access_role_arn,
            ))
        }
        (Settings::SybaseAseSettings(supplied), Settings::SybaseAseSettings(stored)) => {
            Settings::SybaseAseSettings(fill_unnamed!(
                supplied,
                stored,
                server_name,
                port,
                database_name,
                ssl_mode,
                encrypt_password,
                certificate_arn,
            ))
        }
        (
            Settings::MicrosoftSqlServerSettings(supplied),
            Settings::MicrosoftSqlServerSettings(stored),
        ) => Settings::MicrosoftSqlServerSettings(fill_unnamed!(
            supplied,
            stored,
            server_name,
            port,
            database_name,
            ssl_mode,
            certificate_arn,
            s3_path,
            s3_access_role_arn,
        )),
        (Settings::DocDbSettings(supplied), Settings::DocDbSettings(stored)) => {
            Settings::DocDbSettings(fill_unnamed!(
                supplied,
                stored,
                server_name,
                port,
                database_name,
                ssl_mode,
                certificate_arn,
            ))
        }
        (Settings::MariaDbSettings(supplied), Settings::MariaDbSettings(stored)) => {
            Settings::MariaDbSettings(fill_unnamed!(
                supplied,
                stored,
                server_name,
                port,
                ssl_mode,
                certificate_arn,
                s3_path,
                s3_access_role_arn,
            ))
        }
        (Settings::IbmDb2LuwSettings(supplied), Settings::IbmDb2LuwSettings(stored)) => {
            Settings::IbmDb2LuwSettings(fill_unnamed!(
                supplied,
                stored,
                server_name,
                port,
                database_name,
                ssl_mode,
                certificate_arn,
                encryption_algorithm,
                security_mechanism,
                s3_path,
                s3_access_role_arn,
            ))
        }
        (Settings::IbmDb2zOsSettings(supplied), Settings::IbmDb2zOsSettings(stored)) => {
            Settings::IbmDb2zOsSettings(fill_unnamed!(
                supplied,
                stored,
                server_name,
                port,
                database_name,
                ssl_mode,
                certificate_arn,
                s3_path,
                s3_access_role_arn,
            ))
        }
        (Settings::MongoDbSettings(supplied), Settings::MongoDbSettings(stored)) => {
            Settings::MongoDbSettings(fill_unnamed!(
                supplied,
                stored,
                server_name,
                port,
                database_name,
                ssl_mode,
                certificate_arn,
                auth_type,
                auth_source,
                auth_mechanism,
            ))
        }
        // Another engine's document names no setting the stored one holds.
        (supplied, _) => supplied,
    };
    data_provider_settings_with_defaults(folded)
}

/// What DMS answers a `DeleteDataProvider` whose `DataProviderIdentifier` names no data
/// provider the account holds.
///
/// Recorded behaviour for the wording: the fixed text is AWS's and the one variable part is
/// the identifier, reported as the caller sent it. `ModifyDataProvider` answers the same
/// verdict with the resource KIND alone and no identifier
/// ([`DATA_PROVIDER_NOT_FOUND_MESSAGE`]), which is how this service words a verdict per
/// OPERATION rather than once for the whole model (a replication task's and an endpoint's
/// each have their own sentence); the sentence a descriptor member naming an absent provider
/// is answered with ([`super::data_provider_absent_message`]) is likewise left to the
/// operation that answers it.
pub fn data_provider_not_found_message(identifier: &str) -> String {
    format!(
        "DMS can't find the {identifier} data provider. Check that it exists in your AWS \
         Region or choose another data provider."
    )
}

/// What DMS answers a `ModifyDataProvider` whose `DataProviderIdentifier` names no data
/// provider the account holds.
///
/// Recorded behaviour for the wording: all fixed text, with no variable part — the modify
/// names the resource kind and not the identifier the request carried, where the delete names
/// it ([`data_provider_not_found_message`]).
pub const DATA_PROVIDER_NOT_FOUND_MESSAGE: &str =
    "DMS can't find the data provider. Check that it exists in your AWS Region or choose \
     another data provider.";

/// What DMS answers a `DescribeDataProviders` whose `Filters` select no data provider of the
/// account.
///
/// Fixed text, with no variable part: the filters the request carried are not quoted back.
/// The same verdict about the other resources this service reports is worded per resource —
/// a replication task's is `DescribeReplicationTasks`' own sentence — so this one belongs
/// beside the resource it is about.
pub const NO_DATA_PROVIDER_MATCHES_MESSAGE: &str =
    "DMS can't find Data Providers that match the provided filters. Change the filter values, \
     and try again.";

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
    /// this provider stands for, as the create RESOLVED it — every member the request
    /// supplied, plus the documented default of every member it left out
    /// ([`data_provider_settings_with_defaults`]), so a reading reports the configuration
    /// the provider runs with.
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
