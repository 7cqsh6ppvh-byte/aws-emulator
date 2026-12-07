// SPDX-License-Identifier: CC0-1.0

//! The CONNECTION TYPES this service serves, and what each one is configured with.
//!
//! `DescribeConnectionType` answers "full details of the supported options for a given
//! connection type in Glue", so the types it serves are the types a connection can be
//! created with: the values of the model's `ConnectionType` enum
//! ([`crate::ops::types::CONNECTION_TYPE_VALUES`]), which is the key space of
//! `ConnectionInput$ConnectionType`. A name outside that set names no connection type at
//! all, and a read of it is refused rather than answered.
//!
//! What a type is configured with is the CATALOG ENTRY recorded for that type
//! ([`ConnectionTypeEntry`], in [`entries`]): the entry carries the type's own data — the
//! data source it reaches and the authentication types a connection of it may be created
//! with — so two types reached the same way still answer differently where the service
//! publishes different things about them, and a name with no entry is no connection type at
//! all.
//!
//! The DESCRIPTORS of an entry's properties follow the connectivity FAMILY the entry names
//! ([`ConnectionFamily`]), because the model's own key spaces state those per way of
//! reaching a source rather than per product: a connection's properties are keyed by
//! `ConnectionPropertyKey` (the key of the `ConnectionProperties` map `CreateConnection`
//! takes), its physical requirements by the members of `PhysicalConnectionRequirements`,
//! and its authentication by the members of `AuthenticationConfigurationInput` and the
//! structures beneath it. The per-compute-environment configuration is derived from the
//! same family, one entry per environment that family supports.
//!
//! None of this is per-account state: these are the connectors the service itself ships, so
//! every caller is served the same description of them. A CUSTOM connection type is the
//! other kind — an account-level record written by `RegisterConnectionType`, carrying its
//! own REST configuration — and is described from that record, not from here.

use std::collections::HashMap;

use super::{AUTHENTICATION_TYPE_BASIC, AUTHENTICATION_TYPE_CUSTOM, AUTHENTICATION_TYPE_OAUTH2};
use crate::ops::types::{
    AllowedValue, AuthConfiguration, Capabilities, ComputeEnvironmentConfiguration,
    ConnectorAuthenticationConfiguration, Property, RestConfiguration, Validation,
};

mod entries;
mod publication;

pub use entries::*;
pub use publication::*;

/// The `AuthenticationType` whose credentials are the caller's own IAM identity, so the
/// connection carries none: the fourth of the modelled `AuthenticationType` values, beside
/// the three the connection tests already name ([`AUTHENTICATION_TYPE_BASIC`]).
pub const AUTHENTICATION_TYPE_IAM: &str = "IAM";

/// The `__type` tag the connection-type catalog writes onto a nested `Property`, i.e. that
/// structure's own Smithy shape name, unqualified — the same rule the Data Catalog's own
/// tags follow ([`crate::state::PRINCIPAL_PERMISSIONS_TYPE_TAG`]), so a client that
/// dispatches on the tag can identify each entry of the document.
pub const PROPERTY_TYPE_TAG: &str = "Property";

/// The `__type` tag the connection-type catalog writes onto a nested `AuthConfiguration`.
/// See [`PROPERTY_TYPE_TAG`].
const AUTH_CONFIGURATION_TYPE_TAG: &str = "AuthConfiguration";

/// The `__type` tag the connection-type catalog writes onto a nested `Capabilities`. See
/// [`PROPERTY_TYPE_TAG`].
const CAPABILITIES_TYPE_TAG: &str = "Capabilities";

/// The `__type` tag the connection-type catalog writes onto a nested `RestConfiguration`,
/// the one structure of the document only a REGISTERED type carries. See
/// [`PROPERTY_TYPE_TAG`].
pub const REST_CONFIGURATION_TYPE_TAG: &str = "RestConfiguration";

/// The `__type` tag it writes onto the nested `ConnectorAuthenticationConfiguration` a read
/// of a REGISTERED type reports the registration's own declaration as. See
/// [`PROPERTY_TYPE_TAG`].
pub const CONNECTOR_AUTHENTICATION_CONFIGURATION_TYPE_TAG: &str =
    "ConnectorAuthenticationConfiguration";

/// The phase of a connection's life at which a property's value is supplied: when the
/// connection is CREATED, which is when every property the connection ITSELF carries is
/// stated — the properties of its own configuration and the credentials it is reached with.
/// The options a Spark script passes the source and the placement a VPC states are not
/// properties of the connection's creation, so neither reports a phase.
pub const PHASE_CONNECTION_CREATION: &str = "CONNECTION_CREATION";

/// The type of a property's VALUE where that value is text, named by the modelled
/// `FieldDataType` values ([`crate::ops::types::FIELD_DATA_TYPE_VALUES`]) — the one
/// vocabulary this service names data types in. Every property of this catalog takes text
/// unless the values it admits are the two boolean literals ([`DATA_TYPE_BOOLEAN`]).
pub const DATA_TYPE_STRING: &str = "STRING";

/// The type of a property's value where the property admits the two boolean literals alone.
/// See [`DATA_TYPE_STRING`].
pub const DATA_TYPE_BOOLEAN: &str = "BOOLEAN";

/// The two values a BOOLEAN property admits, which is what makes it one.
const BOOLEAN_VALUES: [&str; 2] = ["true", "false"];

/// A validation that matches a property's value against patterns: the kind of check the
/// catalog declares for a value that has to be written in one form.
pub const VALIDATION_TYPE_REGEX: &str = "REGEX";

/// The capabilities of a connection type as the catalog REPORTS them: the three supported-*
/// lists, the three capability flags that follow from them and from what this service can do
/// with a connection of the type, and the shape tag ([`CAPABILITIES_TYPE_TAG`]).
///
/// The one place the lists are turned into a reported document, so
/// `DescribeConnectionType` and `ListConnectionTypes` cannot report the same capabilities
/// differently.
///
/// * catalog federation is what an ATHENA compute environment IS — a source queried through
///   a federated catalog — so a type usable from that environment supports it;
/// * a custom HTTP proxy is a route this service holds no configuration of anywhere, so
///   nothing is reported as supporting one;
/// * authorization is managed by the service where the connection carries no credentials of
///   its own, i.e. where it is reached with the caller's own IAM identity.
///
/// These THREE are the flags the catalog publishes for a connector the service SHIPS, and no
/// other is filled in here: the document is reference data a client branches on, so a flag the
/// service does not publish is not written under a value of this emulator's own. A connector an
/// account REGISTERED carries one flag more, which its registration is what states
/// ([`registered_connector_capabilities`]).
#[must_use]
pub fn reported_capabilities(
    supported_authentication_types: Vec<String>,
    supported_data_operations: Vec<String>,
    supported_compute_environments: Vec<String>,
) -> Capabilities {
    let federated = supported_compute_environments
        .iter()
        .any(|environment| environment == COMPUTE_ENVIRONMENT_ATHENA);
    let service_managed = supported_authentication_types
        .iter()
        .any(|kind| kind == AUTHENTICATION_TYPE_IAM);
    Capabilities {
        supported_authentication_types,
        supported_data_operations,
        supported_compute_environments,
        supports_catalog_federation: Some(federated),
        supports_custom_http_proxy: Some(false),
        supports_service_managed_authorization: Some(service_managed),
        supports_resource_retrieval: None,
        __type: Some(CAPABILITIES_TYPE_TAG.to_string()),
    }
}

/// The capabilities of a connector an account REGISTERED: the flags every connection type
/// carries ([`reported_capabilities`]) and, beside them, whether the connector RETRIEVES the
/// resources of its source — enumerates the entities reachable through it, rather than
/// reading the one entity a job names.
///
/// The flag belongs to a REGISTERED connector alone, because a registration is what declares
/// how the connector's entities are retrieved (`RegisterConnectionTypeRequest$RestConfiguration`,
/// "HTTP request and response configuration, validation endpoint, and ENTITY configurations
/// for REST based data source"): the catalog of connectors the service ships publishes no such
/// flag, so neither read of one reports it. This service holds a route to no connector's
/// resources, so a registered connector is reported as retrieving none, for the same reason
/// nothing is reported as supporting a proxy of the caller's.
#[must_use]
pub fn registered_connector_capabilities(capabilities: Capabilities) -> Capabilities {
    Capabilities {
        supports_resource_retrieval: Some(false),
        ..capabilities
    }
}

/// The Glue Spark runtime, one of the modelled `ComputeEnvironment` values
/// ([`crate::ops::types::COMPUTE_ENVIRONMENT_VALUES`]).
const COMPUTE_ENVIRONMENT_SPARK: &str = "SPARK";
/// The Glue Python shell runtime; see [`COMPUTE_ENVIRONMENT_SPARK`].
const COMPUTE_ENVIRONMENT_PYTHON: &str = "PYTHON";
/// The Athena runtime; see [`COMPUTE_ENVIRONMENT_SPARK`].
const COMPUTE_ENVIRONMENT_ATHENA: &str = "ATHENA";

/// A read of the data source, one of the modelled `DataOperation` values
/// ([`crate::ops::types::DATA_OPERATION_VALUES`]).
const DATA_OPERATION_READ: &str = "READ";
/// A write to the data source; see [`DATA_OPERATION_READ`].
const DATA_OPERATION_WRITE: &str = "WRITE";

/// A property the caller supplies, one of the modelled `PropertyType` values
/// ([`crate::ops::types::PROPERTY_TYPE_VALUES`]).
const PROPERTY_TYPE_USER_INPUT: &str = "USER_INPUT";
/// A property whose value is a credential; see [`PROPERTY_TYPE_USER_INPUT`].
const PROPERTY_TYPE_SECRET: &str = "SECRET";
/// A property that is either a credential or a plain value; see
/// [`PROPERTY_TYPE_USER_INPUT`].
const PROPERTY_TYPE_SECRET_OR_USER_INPUT: &str = "SECRET_OR_USER_INPUT";
/// A property the service itself supplies, which the caller reads rather than sets; see
/// [`PROPERTY_TYPE_USER_INPUT`].
const PROPERTY_TYPE_READ_ONLY: &str = "READ_ONLY";

/// How a connection of some type REACHES its data source. Every connection type the
/// service serves belongs to exactly one family, and the family decides the property,
/// option and physical-placement descriptors the type is described with, together with the
/// compute environments that can use it — two engines reached over JDBC are configured with
/// the same keys. What the family does NOT decide is the type's own catalog data: the
/// source it reaches and the credentials it takes come from the type's
/// [`ConnectionTypeEntry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionFamily {
    /// A data store reached over JDBC by a JDBC URL the caller writes out: the legacy
    /// `JDBC` kind the Data Catalog has always carried.
    GenericJdbc,
    /// A relational engine reached over JDBC by host, port and database name.
    Relational,
    /// A document store reached by one connection URL.
    DocumentStore,
    /// A record stream reached by its bootstrap servers.
    Stream,
    /// A file transfer endpoint reached by host and port.
    FileTransfer,
    /// An Amazon Web Services service reached with the caller's own IAM identity, which
    /// carries no credentials of its own.
    AwsService,
    /// A path into a VPC that carries no data source of its own, so what it is configured
    /// with is its physical placement alone.
    Network,
    /// A connector the customer supplies or subscribes to in Amazon Web Services
    /// Marketplace, which brings its own driver.
    Connector,
    /// A REST data source — a SaaS application or an HTTPS-reached store — read through its
    /// own API.
    RestSource,
    /// The engine a catalog view's Amazon Redshift dialect is validated against.
    ViewValidationRedshift,
    /// The engine a catalog view's Athena dialect is validated against.
    ViewValidationAthena,
}

/// The family `connection_type` is reached by, or `None` when it is no connection type this
/// service serves — read off that type's catalog entry
/// ([`connection_type_entry`]), which is the only place a type is recorded.
pub fn connection_type_family(connection_type: &str) -> Option<ConnectionFamily> {
    connection_type_entry(connection_type).map(|entry| entry.family)
}

/// Everything `DescribeConnectionType` reports about one connection type — a connector the
/// service itself ships ([`describe_connection_type`]) or one this account registered
/// ([`RegisteredConnectionTypeEntry::details`]).
#[derive(Debug, Clone)]
pub struct ConnectionTypeDetails {
    /// The type described, as the request named it.
    pub connection_type: String,
    /// What a connection of this type connects to, or `None` where nothing states it — a
    /// custom type whose registration carried no `Description`.
    pub description: Option<String>,
    /// The authentication types, data operations and compute environments it supports.
    pub capabilities: Capabilities,
    /// The properties a create of this type sets in `ConnectionInput$ConnectionProperties`.
    pub connection_properties: HashMap<String, Property>,
    /// The options a Spark ETL script passes this connection's data source.
    pub connection_options: HashMap<String, Property>,
    /// How credentials are supplied, or `None` for a type that takes none.
    pub authentication_configuration: Option<AuthConfiguration>,
    /// One entry per compute environment the type supports.
    pub compute_environment_configurations: HashMap<String, ComputeEnvironmentConfiguration>,
    /// Where in a VPC the connection sits: the placement every connection may state.
    pub physical_connection_requirements: HashMap<String, Property>,
    /// How the connector's requests and responses are interpreted, which a type carries
    /// only where it was REGISTERED with one (`RegisterConnectionType`): `None` for every
    /// connector the service itself ships.
    pub rest_configuration: Option<RestConfiguration>,
    /// The authentication the connector itself declares, which a type carries only where a
    /// registration declared it: the declaration the descriptors of
    /// [`Self::authentication_configuration`] are composed from, reported beside them.
    pub connector_authentication_configuration: Option<ConnectorAuthenticationConfiguration>,
    /// The human-readable name of the type, as the catalog publishes it.
    pub display_name: Option<String>,
    /// The vendor id of the connector, or `None` where nothing states one — a type an
    /// account registered, whose registration names no vendor.
    pub vendor: Option<String>,
    /// The categories the type belongs to, which a caller filters the types by.
    pub categories: Vec<String>,
}

/// What a LISTING of the service's connection types reports about ONE of them: the type's
/// own identity, what a connection of it connects to and what it supports.
///
/// These are the three things the service states about a connection type whichever kind it
/// is, so a listing and a read of one type are composed from the SAME summary
/// ([`ConnectionTypeEntry::summary`] for a connector the service ships,
/// [`RegisteredConnectionTypeEntry::summary`] for one this account registered) and cannot
/// disagree about them. What a read adds beyond the summary is the per-property descriptors
/// of the create, which a listing does not report ([`ConnectionTypeDetails`]).
#[derive(Debug, Clone)]
pub struct ConnectionTypeSummary {
    /// The type summarised, as the service records its name.
    pub connection_type: String,
    /// What a connection of this type connects to, or `None` where nothing states it — a
    /// custom type whose registration carried no `Description`.
    pub description: Option<String>,
    /// The authentication types, data operations and compute environments it supports.
    pub capabilities: Capabilities,
    /// The human-readable name of the type, as the catalog publishes it.
    pub display_name: Option<String>,
    /// The vendor id of the connector, or `None` where nothing states one.
    pub vendor: Option<String>,
    /// The categories the type belongs to, as the catalog's own category tokens.
    pub categories: Vec<String>,
}

/// Everything the service knows about `connection_type`, or `None` when it serves no such
/// connection type: the catalog entry recorded for that type, with the descriptors the way
/// it reaches its source carries.
pub fn describe_connection_type(connection_type: &str) -> Option<ConnectionTypeDetails> {
    let entry = connection_type_entry(connection_type)?;
    let family = entry.family;
    let summary = entry.summary();
    let capabilities = summary.capabilities;
    let connection_options = family.connection_options();
    let compute_environment_configurations =
        family.compute_environment_configurations(&capabilities, &connection_options);
    let authentication_configuration =
        authentication_configuration(entry.authentication_types, family);
    Some(ConnectionTypeDetails {
        connection_type: summary.connection_type,
        description: summary.description,
        // A connector the service ships is published with the flags the catalog publishes for
        // it and no other, which are the ones its brief carries too
        // ([`reported_capabilities`]).
        capabilities,
        connection_properties: at_connection_creation(
            family.connection_properties(takes_stored_credentials(entry.authentication_types)),
        ),
        connection_options,
        authentication_configuration,
        compute_environment_configurations,
        physical_connection_requirements: family.physical_connection_requirements(),
        // A connector the service ships is reached by the driver it ships with, not by a
        // REST configuration an account registered for it, and the authentication it takes
        // is the one the service publishes rather than one a registration declared.
        rest_configuration: None,
        connector_authentication_configuration: None,
        display_name: summary.display_name,
        vendor: summary.vendor,
        categories: summary.categories,
    })
}

impl ConnectionTypeEntry {
    /// The capabilities of a connection of this type, as `DescribeConnectionType` and
    /// `ListConnectionTypes` both report them: the credentials this type takes come from its
    /// own entry, and what a job may do with it and which runtimes can use it from the way it
    /// reaches its source.
    pub fn capabilities(&self) -> Capabilities {
        reported_capabilities(
            self.authentication_types
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            self.family.supported_data_operations(),
            self.family.supported_compute_environments(),
        )
    }

    /// What the service states about this type wherever it states it: its name, what a
    /// connection of it connects to, and what it supports — the summary a LISTING reports
    /// and a read of this one type is composed from.
    ///
    /// The DISPLAY NAME is the product as its vendor writes it, which the catalog records per
    /// type ([`connection_type_display_name`]). The VENDOR is the vendor id of the connector
    /// rather than prose naming an organisation, and for a connector the service itself ships
    /// that id is the connection type's own name — the one the connector is published and
    /// addressed under — so it is read off the type rather than recorded a second time.
    pub fn summary(&self) -> ConnectionTypeSummary {
        ConnectionTypeSummary {
            connection_type: self.connection_type.to_string(),
            description: Some(self.published_description()),
            capabilities: self.capabilities(),
            display_name: Some(connection_type_display_name(self.connection_type).to_string()),
            vendor: Some(self.connection_type.to_string()),
            categories: self.family.categories(),
        }
    }

    /// What the catalog publishes about the product a connection of this type reaches: the
    /// published text recorded for the type ([`connection_type_description`]), and otherwise
    /// what the catalog does state about it — the product its entry names, reached the way
    /// its family reaches a source.
    fn published_description(&self) -> String {
        connection_type_description(self.connection_type).map_or_else(
            || self.family.describe(self.source),
            ToString::to_string,
        )
    }
}

impl ConnectionFamily {
    /// What a connection of this family connects to, naming the data source the catalog
    /// entry records: the family states the shape of the source and the entry states which
    /// source it is.
    pub fn describe(self, source: &str) -> String {
        match self {
            Self::GenericJdbc => format!(
                "A connection to a data store reached over {source}, configured with the \
                 {source} connection URL of that store."
            ),
            Self::Relational => format!(
                "A connection to {source}, a database reached over JDBC by host, port and \
                 database name."
            ),
            Self::DocumentStore => {
                format!("A connection to {source}, a document store reached by its connection URL.")
            }
            Self::Stream => format!(
                "A connection to {source}, a record stream reached by its bootstrap servers."
            ),
            Self::FileTransfer => format!(
                "A connection to {source}, a file transfer endpoint reached by host and port."
            ),
            Self::AwsService => format!(
                "A connection to {source}, reached with the identity the caller's credentials \
                 speak for."
            ),
            Self::Network => format!(
                "A connection to {source}, carrying no data source of its own: what it \
                 configures is the subnet and the security groups a job reaches them through."
            ),
            Self::Connector => format!(
                "A connection to a data store served by {source}, which brings the driver the \
                 store is read and written through."
            ),
            Self::RestSource => {
                format!("A connection to the {source} data source, read through its own REST API.")
            }
            Self::ViewValidationRedshift => format!(
                "A connection used to validate the {source} dialect of a catalog view's SQL \
                 against the cluster or workgroup that runs it."
            ),
            Self::ViewValidationAthena => format!(
                "A connection used to validate the {source} dialect of a catalog view's SQL \
                 against the workgroup that runs it."
            ),
        }
    }

    /// The data operations a job may run against a source of this family. A REST source is
    /// read; a store Glue has a driver for is read and written; a VPC path carries no data
    /// of its own, so neither.
    pub fn supported_data_operations(self) -> Vec<String> {
        let operations: &[&str] = match self {
            Self::GenericJdbc
            | Self::Relational
            | Self::DocumentStore
            | Self::Stream
            | Self::FileTransfer
            | Self::AwsService
            | Self::Connector => &[DATA_OPERATION_READ, DATA_OPERATION_WRITE],
            Self::RestSource | Self::ViewValidationRedshift | Self::ViewValidationAthena => {
                &[DATA_OPERATION_READ]
            }
            Self::Network => &[],
        };
        operations.iter().map(|value| value.to_string()).collect()
    }

    /// The compute environments that can use a connection of this family: the Spark runtime
    /// wherever Glue has a driver for the source, the Python shell where the source is
    /// reached by a JDBC engine, and Athena where the source is queryable through a
    /// federated catalog.
    ///
    /// A source read through the VENDOR'S OWN REST API is reached by the connector Glue
    /// ships for it, and that connector is a Spark one: the Spark runtime is the only
    /// environment such a type is usable from, so neither a connector the service ships for
    /// a SaaS source nor a REST integration an account registered reports any other. An
    /// environment a type is not usable from is an environment a caller would configure a
    /// job it cannot run in, so the set reported is the one the type supports and nothing
    /// wider.
    pub fn supported_compute_environments(self) -> Vec<String> {
        let environments: &[&str] = match self {
            Self::Relational | Self::AwsService | Self::Connector => &[
                COMPUTE_ENVIRONMENT_SPARK,
                COMPUTE_ENVIRONMENT_PYTHON,
                COMPUTE_ENVIRONMENT_ATHENA,
            ],
            Self::GenericJdbc | Self::Network => {
                &[COMPUTE_ENVIRONMENT_SPARK, COMPUTE_ENVIRONMENT_PYTHON]
            }
            Self::DocumentStore | Self::Stream | Self::FileTransfer | Self::RestSource => {
                &[COMPUTE_ENVIRONMENT_SPARK]
            }
            Self::ViewValidationAthena => &[COMPUTE_ENVIRONMENT_ATHENA],
            // A Redshift view validation is run by Redshift itself, which is no Glue
            // compute environment.
            Self::ViewValidationRedshift => &[],
        };
        environments.iter().map(|value| value.to_string()).collect()
    }

    /// The properties a create of a connection of this family sets, keyed as the create
    /// keys them: by a value of the modelled `ConnectionPropertyKey` enum, which is the key
    /// of `ConnectionInput$ConnectionProperties`.
    ///
    /// `takes_stored_credentials` says whether the credentials the TYPE takes may be held
    /// in a Secrets Manager secret instead of on the connection, which is one more property
    /// of the create wherever that is so.
    pub fn connection_properties(self, takes_stored_credentials: bool) -> HashMap<String, Property> {
        let mut properties = match self {
            Self::GenericJdbc => vec![
                required_input(
                    "JDBC_CONNECTION_URL",
                    "The JDBC URL of the data store this connection reaches.",
                ),
                optional_input(
                    "JDBC_DRIVER_JAR_URI",
                    "The Amazon S3 location of the JDBC driver this connection loads.",
                ),
                optional_input(
                    "JDBC_DRIVER_CLASS_NAME",
                    "The class name of the JDBC driver this connection loads.",
                ),
                enforce_ssl_property(),
                optional_input(
                    "CUSTOM_JDBC_CERT",
                    "The Amazon S3 location of the certificate the data store presents.",
                ),
            ],
            Self::Relational => vec![
                required_input("HOST", "The host name of the database server."),
                required_input("PORT", "The port the database server listens on."),
                optional_input("DATABASE", "The name of the database to connect to."),
                enforce_ssl_property(),
            ],
            Self::DocumentStore => vec![
                required_input(
                    "CONNECTION_URL",
                    "The URL of the document store this connection reaches.",
                ),
                optional_input("DATABASE", "The name of the database to connect to."),
            ],
            Self::Stream => vec![
                required_input(
                    "KAFKA_BOOTSTRAP_SERVERS",
                    "The comma-separated host and port pairs of the stream's bootstrap servers.",
                ),
                allowing(
                    defaulting(
                        optional_input(
                            "KAFKA_SSL_ENABLED",
                            "Whether the connection to the bootstrap servers is encrypted.",
                        ),
                        "true",
                    ),
                    &["true", "false"],
                ),
                optional_input(
                    "KAFKA_CUSTOM_CERT",
                    "The Amazon S3 location of the certificate the bootstrap servers present.",
                ),
                optional_input(
                    "KAFKA_SASL_MECHANISM",
                    "The SASL mechanism the client authenticates to the stream with.",
                ),
            ],
            Self::FileTransfer => vec![
                required_input("HOST", "The host name of the file transfer endpoint."),
                defaulting(
                    optional_input("PORT", "The port the file transfer endpoint listens on."),
                    "22",
                ),
            ],
            Self::AwsService => vec![
                optional_input(
                    "REGION",
                    "The Region the service is reached in, when it is not the Region the job \
                     runs in.",
                ),
                role_arn_property(),
            ],
            Self::Network => Vec::new(),
            Self::Connector => vec![
                required_input(
                    "CONNECTOR_URL",
                    "The location of the connector this connection loads.",
                ),
                allowing(
                    required_input(
                        "CONNECTOR_TYPE",
                        "The interface the connector implements.",
                    ),
                    &["JDBC", "SPARK", "MARKETPLACE_ATHENA", "CUSTOM_ATHENA"],
                ),
                required_input(
                    "CONNECTOR_CLASS_NAME",
                    "The entry-point class of the connector this connection loads.",
                ),
            ],
            Self::RestSource => vec![
                required_input(
                    "ENDPOINT",
                    "The base URL of the data source's API.",
                ),
                optional_input(
                    "ENDPOINT_TYPE",
                    "The kind of endpoint the base URL addresses.",
                ),
                optional_input(
                    "INSTANCE_ID",
                    "The tenant of the data source this connection reaches, where the source \
                     serves more than one.",
                ),
                // A connection reached by REST requests reaches the source, and the secret
                // holding its credentials, as a ROLE rather than as the caller — which is a
                // property of the create for every such type, a connector the service ships
                // included, exactly as it is for one an account registered
                // ([`RegisteredConnectionTypeEntry::connection_property_descriptors`]).
                role_arn_property(),
            ],
            Self::ViewValidationRedshift => vec![
                optional_input(
                    "CLUSTER_IDENTIFIER",
                    "The provisioned cluster that runs the view's SQL.",
                ),
                optional_input(
                    "WORKGROUP_NAME",
                    "The serverless workgroup that runs the view's SQL.",
                ),
                optional_input("DATABASE", "The database the view's SQL is run against."),
            ],
            Self::ViewValidationAthena => vec![
                optional_input(
                    "WORKGROUP_NAME",
                    "The workgroup that runs the view's SQL.",
                ),
                optional_input(
                    "REGION",
                    "The Region the workgroup is reached in, when it is not the Region the \
                     validation runs in.",
                ),
            ],
        };
        if takes_stored_credentials {
            properties.push(optional_input(
                "SECRET_ID",
                "The name or ARN of the Secrets Manager secret holding this connection's \
                 credentials.",
            ));
        }
        property_map(properties)
    }

    /// The options a Spark ETL script passes a data source of this family in the connection
    /// options map, which is what `ConnectionOptions` reports. These are the script's own
    /// keys, not the create's: the model keys them with no enum.
    pub fn connection_options(self) -> HashMap<String, Property> {
        let options = match self {
            Self::GenericJdbc | Self::Relational => vec![
                scoped(
                    optional_input("dbtable", "The table in the database to read or write."),
                    &[DATA_OPERATION_READ, DATA_OPERATION_WRITE],
                ),
                scoped(
                    optional_input("query", "The query whose result set is read."),
                    &[DATA_OPERATION_READ],
                ),
            ],
            Self::DocumentStore => vec![
                required_input("database", "The database to read or write."),
                required_input("collection", "The collection to read or write."),
            ],
            Self::Stream => vec![
                required_input("topicName", "The topic to read or write."),
                allowing(
                    defaulting(
                        optional_input(
                            "startingOffsets",
                            "Where in the topic a read starts.",
                        ),
                        "latest",
                    ),
                    &["earliest", "latest"],
                ),
            ],
            Self::FileTransfer => vec![required_input(
                "path",
                "The path on the endpoint that is read or written.",
            )],
            Self::AwsService | Self::RestSource => vec![
                scoped(
                    required_input(ENTITY_NAME_OPTION, ENTITY_NAME_DESCRIPTION),
                    &self
                        .supported_data_operations()
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<&str>>(),
                ),
                optional_input(
                    "API_VERSION",
                    "The version of the data source's API the entity is read through.",
                ),
                scoped(
                    optional_input(
                        "SELECTED_FIELDS",
                        "The fields of the entity that are read.",
                    ),
                    &[DATA_OPERATION_READ],
                ),
                scoped(
                    optional_input(
                        "FILTER_PREDICATE",
                        "The predicate rows are filtered by before they are read.",
                    ),
                    &[DATA_OPERATION_READ],
                ),
            ],
            Self::Connector => vec![required_input(
                "className",
                "The class of the connector the source is read and written through.",
            )],
            Self::Network | Self::ViewValidationRedshift | Self::ViewValidationAthena => {
                Vec::new()
            }
        };
        property_map(options)
    }

    /// One configuration per compute environment the family supports, each carrying that
    /// environment's own options. The families here override no property or option name per
    /// environment, so the override maps are empty rather than absent: an empty override is
    /// what "nothing is renamed in this environment" says.
    pub fn compute_environment_configurations(
        self,
        capabilities: &Capabilities,
        connection_options: &HashMap<String, Property>,
    ) -> HashMap<String, ComputeEnvironmentConfiguration> {
        capabilities
            .supported_compute_environments
            .iter()
            .map(|environment| {
                (
                    environment.clone(),
                    ComputeEnvironmentConfiguration {
                        name: environment.clone(),
                        description: compute_environment_description(environment).to_string(),
                        compute_environment: environment.clone(),
                        supported_authentication_types: capabilities
                            .supported_authentication_types
                            .clone(),
                        connection_options: connection_options.clone(),
                        connection_property_name_overrides: HashMap::new(),
                        connection_option_name_overrides: HashMap::new(),
                        connection_properties_required_overrides: Vec::new(),
                        physical_connection_properties_required: Some(
                            self.physical_placement_required(),
                        ),
                    },
                )
            })
            .collect()
    }

    /// Whether a connection of this family reaches its source by REST requests the connector
    /// itself writes, which is what makes WHERE a property sits in such a request, and the
    /// key it is sent under there, something the catalog states about it at all (the modelled
    /// `PropertyLocation`: "where this property should be included in REST requests").
    pub fn reached_by_rest_requests(self) -> bool {
        matches!(self, Self::RestSource)
    }

    /// Whether a create of this family MUST state where in a VPC the connection sits. A VPC
    /// path is nothing BUT its placement, where a source that can also be reached over the
    /// public API of its own endpoint leaves it optional.
    fn physical_placement_required(self) -> bool {
        matches!(self, Self::Network)
    }

    /// Where in a VPC a connection of this family sits, keyed by the members of the modelled
    /// `PhysicalConnectionRequirements` structure — the placement every connection may state,
    /// required only where the connection is nothing but that placement
    /// ([`Self::physical_placement_required`]).
    pub fn physical_connection_requirements(self) -> HashMap<String, Property> {
        let required = self.physical_placement_required();
        let describe = |name: &str| {
            let placement = if required {
                required_input(name, name)
            } else {
                optional_input(name, name)
            };
            // The catalog publishes no label of its own for a placement: what the value is,
            // is the member of the modelled `PhysicalConnectionRequirements` structure it is
            // keyed by, so the label is that member's own name.
            labelled(placement, name)
        };
        // What each placement IS, as the catalog publishes it: the member of
        // `PhysicalConnectionRequirements` the placement is keyed by, which is the whole of
        // what the catalog states about it — the placements are the one part of the document
        // the catalog describes by naming, so the description is that name and not a sentence
        // composed about it.
        property_map(vec![
            describe("SubnetId"),
            describe("SecurityGroupIdList"),
            describe("AvailabilityZone"),
        ])
    }

    /// The categories a connection type of this family belongs to, which "help users filter
    /// and find appropriate connection types based on their use cases"
    /// (`ConnectionTypeBrief$Categories`): what a source of this family IS, which is the one
    /// thing every type reached that way has in common.
    ///
    /// A category is a TOKEN of the catalog's own filtering vocabulary — the form a client
    /// filters and groups the listing by, not a label it renders — so each is one word of
    /// upper-case text ([`CATEGORY_SAAS`] and the constants beside it).
    pub fn categories(self) -> Vec<String> {
        let category = match self {
            Self::GenericJdbc | Self::Relational | Self::DocumentStore => CATEGORY_DATABASE,
            Self::Stream => CATEGORY_STREAM,
            Self::FileTransfer => CATEGORY_FILE_TRANSFER,
            Self::AwsService => CATEGORY_AWS,
            Self::Network => CATEGORY_NETWORK,
            Self::Connector => CATEGORY_CONNECTOR,
            Self::RestSource => CATEGORY_SAAS,
            Self::ViewValidationRedshift | Self::ViewValidationAthena => {
                CATEGORY_VIEW_VALIDATION
            }
        };
        vec![category.to_string()]
    }
}

/// A data store a job reads and writes through a driver of this service's own.
const CATEGORY_DATABASE: &str = "DATABASE";
/// A record stream.
const CATEGORY_STREAM: &str = "STREAM";
/// An endpoint files are transferred from and to.
const CATEGORY_FILE_TRANSFER: &str = "FILE_TRANSFER";
/// A service of this cloud.
const CATEGORY_AWS: &str = "AWS";
/// A path into a VPC, which carries no data source of its own.
const CATEGORY_NETWORK: &str = "NETWORK";
/// A connector the customer supplies or subscribes to.
const CATEGORY_CONNECTOR: &str = "CUSTOM";
/// An application read through the vendor's own API: the one category token a recorded
/// listing shows, which is why every other is written in that same token form.
const CATEGORY_SAAS: &str = "SAAS";
/// An engine a catalog view's SQL is validated against.
const CATEGORY_VIEW_VALIDATION: &str = "VIEW_VALIDATION";

/// The published logo ASSET of `connection_type`: the asset named after the type where the
/// catalog publishes one of its own for it, and the shared default asset where it does not
/// ([`has_own_logo_asset`]).
///
/// Which of the two a type resolves to is catalog data, so a client that keys on the shared
/// default asset to detect "this type has no logo of its own" can tell the two cases apart.
#[must_use]
pub fn connection_type_logo_asset(connection_type: &str) -> String {
    if has_own_logo_asset(connection_type) {
        format!("{connection_type}{CONNECTION_TYPE_LOGO_SUFFIX}")
    } else {
        format!("{DEFAULT_LOGO_ASSET}{CONNECTION_TYPE_LOGO_SUFFIX}")
    }
}

/// Where the logo of `connection_type` is published, as both reads of a connection type
/// report it (`ConnectionTypeBrief$LogoUrl`, "the URL of the logo associated with a
/// connection type"): the address of that type's published asset
/// ([`connection_type_logo_asset`]) on the endpoint this emulator serves, so a client that
/// renders a connection-type tile is led back here and never to a host outside it.
///
/// `endpoint` is the base address of this emulator (`ctx.endpoint()`); the rest of the
/// address is the published asset, so the logo of a type is at the same address on every read
/// and every type with no logo of its own resolves to the one shared asset.
#[must_use]
pub fn connection_type_logo_url(endpoint: &str, connection_type: &str) -> String {
    format!(
        "{}/{CONNECTION_TYPE_LOGO_PREFIX}/{}",
        endpoint.trim_end_matches('/'),
        connection_type_logo_asset(connection_type)
    )
}

/// The segment of a published logo address that says what the address is OF.
const CONNECTION_TYPE_LOGO_PREFIX: &str = "connection-types";

/// The asset every connection type the catalog publishes no logo of its own for resolves to:
/// the catalog's ONE shared default logo, named for what it is.
const DEFAULT_LOGO_ASSET: &str = "DEFAULTLOGO";

/// What a published logo asset is named with: the image format the catalog publishes its
/// logos in.
const CONNECTION_TYPE_LOGO_SUFFIX: &str = ".svg";

/// Whether credentials of one of these authentication types may be held in a Secrets
/// Manager secret: the two credential kinds the model documents a `SecretArn` as an
/// alternative to ("for supplying basic auth credentials when NOT providing a `SecretArn`
/// value" — `BasicAuthenticationCredentials`), and the OAuth2 credentials stored the same
/// way. A connection type authenticated by IAM alone holds no credential to store.
pub fn takes_stored_credentials(authentication_types: &[&str]) -> bool {
    authentication_types.iter().any(|kind| {
        [
            AUTHENTICATION_TYPE_BASIC,
            AUTHENTICATION_TYPE_OAUTH2,
            AUTHENTICATION_TYPE_CUSTOM,
        ]
        .contains(kind)
    })
}

/// How a connection that supports these authentication types supplies its credentials,
/// keyed by the members of the modelled `AuthenticationConfigurationInput` and the
/// structures beneath it, or `None` for a type that takes no credentials at all.
///
/// The descriptors reported are exactly the ones the supported types call for: the
/// authentication type itself admits those types and nothing else, and each kind's own
/// properties are reported only where that kind is one of them.
pub fn authentication_configuration(
    authentication_types: &[&str],
    family: ConnectionFamily,
) -> Option<AuthConfiguration> {
    if authentication_types.is_empty() {
        return None;
    }
    let supports = |kind: &str| authentication_types.contains(&kind);

    // The authentication type's own descriptor is the one the service publishes for every
    // connection type, and each type it admits describes itself under the modelled
    // `AllowedValue$Description`.
    let mut authentication_type =
        required_input("AuthenticationType", AUTHENTICATION_TYPE_DESCRIPTION);
    authentication_type.allowed_values = Some(
        authentication_types
            .iter()
            .map(|kind| allowed_value(kind, Some(authentication_type_description(kind))))
            .collect(),
    );

    Some(AuthConfiguration {
        authentication_type: created_with(authentication_type),
        secret_arn: takes_stored_credentials(authentication_types).then(secret_arn_property),
        o_auth2_properties: supports(AUTHENTICATION_TYPE_OAUTH2)
            .then(|| at_connection_creation(oauth2_properties())),
        basic_authentication_properties: supports(AUTHENTICATION_TYPE_BASIC)
            .then(|| at_connection_creation(basic_authentication_properties(family))),
        custom_authentication_properties: supports(AUTHENTICATION_TYPE_CUSTOM)
            .then(|| at_connection_creation(custom_authentication_properties())),
        __type: Some(AUTH_CONFIGURATION_TYPE_TAG.to_string()),
    })
}

/// The descriptor of the Secrets Manager secret a connection's credentials may be held in
/// instead of on the connection itself: the one property of the configuration whose value
/// has a FORM, so it is the one that carries a validation.
fn secret_arn_property() -> Property {
    let mut property = created_with(labelled(
        optional_input("SecretArn", SECRET_ARN_DESCRIPTION),
        SECRET_ARN_DISPLAY_NAME,
    ));
    property.validations = Some(vec![Validation {
        validation_type: Some(VALIDATION_TYPE_REGEX.to_string()),
        patterns: Some(vec![SECRET_ARN_PATTERN.to_string()]),
        description: Some(ARN_VALIDATION_DESCRIPTION.to_string()),
    }]);
    property
}

/// What the `SecretArn` property IS, as the catalog publishes the descriptor: the secret of
/// this cloud the credentials are chosen from, and why a caller would rather name one than
/// write the credentials onto the connection.
const SECRET_ARN_DESCRIPTION: &str = "Choose a secret from AWS Secrets Manager. AWS secrets \
                                      eliminate hardcoding sensitive information.";

/// The label of the `SecretArn` property: what the value IS rather than the words of its
/// own name — the secret of this cloud the connection's credentials are held in.
const SECRET_ARN_DISPLAY_NAME: &str = "AWS Secret";

/// What the `SecretArn` validation requires of the value: an ARN, which is the form every
/// ARN-valued property of this surface is written in — one requirement for every such
/// property, the role a connection is reached as included ([`role_arn_property`]).
const ARN_VALIDATION_DESCRIPTION: &str = "Entry must be in IAM ARN format";

/// The pattern the catalog publishes for a `SecretArn`: the ARN of a Secrets Manager secret
/// in any partition the catalog admits, whose account field may be empty or an account id,
/// and whose resource field is the secret's name followed by the suffix Secrets Manager
/// appends to it and by whatever stage or version the caller addressed.
const SECRET_ARN_PATTERN: &str = r"^(arn:(?:aws|aws-cn|aws-us-gov|aws-eusc|aws-iso-e):secretsmanager:[\w\d-]*:\d{0,12}:secret:[\w\d-]*\/?[\w\d-]*)(\/.*)?.*$";

/// What the `AuthenticationType` property of a connection type IS, as the service publishes
/// the descriptor: one sentence, the same for every connection type, because the property is
/// the same property — which type of authentication a connection of it is created with.
const AUTHENTICATION_TYPE_DESCRIPTION: &str = "Authentication type to connect to data source.";

/// How one admitted authentication type describes itself in the `AllowedValues` of the
/// `AuthenticationType` property: the value, followed by what it is — authentication. The
/// description is composed from the VALUE, so a value the model adds later describes itself
/// the same way the four it declares today do.
fn authentication_type_description(kind: &str) -> String {
    format!("{kind} Authentication")
}

/// What the compute environment named here is, as its configuration describes it.
fn compute_environment_description(environment: &str) -> &'static str {
    match environment {
        COMPUTE_ENVIRONMENT_SPARK => {
            "The Glue Spark runtime, which reads and writes this connection's data source from a \
             Spark ETL job."
        }
        COMPUTE_ENVIRONMENT_PYTHON => {
            "The Glue Python shell runtime, which reads and writes this connection's data source \
             from a Python script."
        }
        COMPUTE_ENVIRONMENT_ATHENA => {
            "The Athena runtime, which queries this connection's data source through a federated \
             catalog."
        }
        // Every value here comes from a family's own list, so no other environment can
        // reach this; a value the model adds later is described as nothing in particular
        // rather than as one of the three above.
        _ => "A compute environment that reads and writes this connection's data source.",
    }
}

/// The OAuth2 configuration of a connection type that authenticates that way, keyed by the
/// members of the modelled `OAuth2PropertiesInput`, `OAuth2ClientApplication`,
/// `AuthorizationCodeProperties` and `OAuth2Credentials` — the properties a create of an
/// OAuth2 connection sets — beside the two the service itself supplies for the
/// authorization-code leg: the URL the user is sent to, and the scope the access token is
/// asked for.
///
/// A property only the AUTHORIZATION_CODE grant calls for is reported as one the caller may
/// supply, naming the grant it belongs to, because requiredness here is conditional on the
/// grant rather than on the type.
fn oauth2_properties() -> HashMap<String, Property> {
    property_map(vec![
        allowing(
            required_input(
                "OAuth2GrantType",
                "The OAuth2 grant the access token is obtained by.",
            ),
            // The modelled `OAuth2GrantType` values.
            &[
                "AUTHORIZATION_CODE",
                "CLIENT_CREDENTIALS",
                "JWT_BEARER",
                "REFRESH_TOKEN",
            ],
        ),
        required_input(
            "TokenUrl",
            "The URL of the provider's authentication server, where a token is obtained.",
        ),
        read_only_property(
            "AuthorizationCodeUrl",
            "The URL of the provider's authorization server the user is sent to, to issue an \
             authorization code for the AUTHORIZATION_CODE grant.",
        ),
        optional_secret(
            "AuthorizationCode",
            "The single-use authorization code the authorization server issued, exchanged for \
             an access token by the AUTHORIZATION_CODE grant.",
        ),
        optional_input(
            "RedirectUri",
            "The URI the authorization server returns the user to with the authorization code, \
             used again when that code is exchanged for an access token.",
        ),
        optional_input(
            "Scope",
            "The scopes the access token is requested with, as the provider names them.",
        ),
        optional_input(
            "UserManagedClientApplicationClientId",
            "The client id of the client application, when the caller manages it.",
        ),
        optional_secret(
            "UserManagedClientApplicationClientSecret",
            "The client secret of the client application, when the caller manages it.",
        ),
        read_only_property(
            "AWSManagedClientApplicationReference",
            "The reference to the client application registered with the provider on this \
             service's side, used when the caller manages none of its own.",
        ),
    ])
}

/// The basic-authentication configuration of a family that authenticates that way: the user
/// name and the password a connection of it is created with, keyed by the values of the
/// modelled `ConnectionPropertyKey` enum a create states them under ([`USERNAME_PROPERTY`]
/// and [`PASSWORD_PROPERTY`]) rather than by the member names of the credential structure
/// that carries them.
///
/// Both are halves of ONE credential (`BasicAuthenticationCredentials`), so each is reported
/// as a secret and as NOTHING else: these are the keys a create states the credential itself
/// under, where the alternative of naming a secret that holds it is its own property of the
/// configuration ([`secret_arn_property`]) rather than a second type on these two — so
/// neither carries [`PROPERTY_TYPE_SECRET_OR_USER_INPUT`], which is the type of a property
/// that is EITHER a credential or a plain value.
///
/// Where the source is reached by REST requests the connector writes, each is reported with
/// the place in such a request it is sent in and the key it is sent under there
/// ([`ConnectionFamily::reached_by_rest_requests`]); a store reached by a driver of this
/// service's own writes no request for a property to sit in, so for one of those neither is
/// reported.
fn basic_authentication_properties(family: ConnectionFamily) -> HashMap<String, Property> {
    property_map(
        [
            (USERNAME_PROPERTY, "The username to connect to the data source."),
            (PASSWORD_PROPERTY, "The password to connect to the data source."),
        ]
        .into_iter()
        .map(|(name, description)| {
            let mut credential = property(name, description, true, PROPERTY_TYPE_SECRET);
            if family.reached_by_rest_requests() {
                credential.key_override = Some(name.to_lowercase());
                credential.property_location = Some(PROPERTY_LOCATION_HEADER.to_string());
            }
            credential
        })
        .collect(),
    )
}

/// The key a create states the user name of a basic credential under: the value of the
/// modelled `ConnectionPropertyKey` enum for it, which is the key the credential descriptor
/// is reported under too, so the key a create sends the value under and the key the
/// descriptor is addressed by cannot disagree.
pub const USERNAME_PROPERTY: &str = "USERNAME";

/// The key a create states the password of a basic credential under; see
/// [`USERNAME_PROPERTY`].
pub const PASSWORD_PROPERTY: &str = "PASSWORD";

/// Where a property of a REST-reached connector travels in the request it writes: the
/// request HEADER, one of the modelled `PropertyLocation` values
/// ([`crate::ops::types::PROPERTY_LOCATION_VALUES`]), which is where HTTP credentials are
/// carried.
const PROPERTY_LOCATION_HEADER: &str = "HEADER";

/// The custom-authentication configuration of a family that authenticates that way: the
/// credential map the connector itself defines the keys of
/// (`AuthenticationConfigurationInput$CustomAuthenticationCredentials`), so the one
/// property reported is that map.
fn custom_authentication_properties() -> HashMap<String, Property> {
    property_map(vec![secret_property(
        "CustomAuthenticationCredentials",
        "The credentials the connector itself defines the keys of.",
    )])
}

/// A property the caller must supply.
fn required_input(name: &str, description: &str) -> Property {
    property(name, description, true, PROPERTY_TYPE_USER_INPUT)
}

/// A property the caller may supply.
fn optional_input(name: &str, description: &str) -> Property {
    property(name, description, false, PROPERTY_TYPE_USER_INPUT)
}

/// A credential: required, and either held on the connection or in the secret the
/// connection names, which is the pair of places the model documents for one.
fn secret_property(name: &str, description: &str) -> Property {
    let mut property = property(name, description, true, PROPERTY_TYPE_SECRET);
    property
        .property_types
        .push(PROPERTY_TYPE_SECRET_OR_USER_INPUT.to_string());
    property
}

/// The same credential, where supplying it is conditional rather than required: the caller
/// supplies it only for the grant or the client application it belongs to.
fn optional_secret(name: &str, description: &str) -> Property {
    let mut property = secret_property(name, description);
    property.required = false;
    property
}

/// A property the SERVICE supplies and the caller only reads
/// ([`PROPERTY_TYPE_READ_ONLY`]).
fn read_only_property(name: &str, description: &str) -> Property {
    property(name, description, false, PROPERTY_TYPE_READ_ONLY)
}

/// The same property under the label the catalog PUBLISHES for it, where that label names
/// what the value is rather than the words of the property's own name ([`display_label`],
/// which is the label of every property the catalog publishes no other for).
fn labelled(mut property: Property, label: &str) -> Property {
    property.display_name = Some(label.to_string());
    property
}

/// The key a create names the role a connection reaches its source as under: the value of
/// the modelled `ConnectionPropertyKey` enum for a role, which is the key every connection
/// of this surface names one under.
pub const ROLE_ARN_PROPERTY: &str = "ROLE_ARN";

/// The descriptor of that role, as the catalog publishes it: a property the caller may
/// supply, since a connection naming none is reached as the role of the job that uses it.
/// One descriptor for the one key, so a connector the service ships and a type an account
/// registered describe the role the same way.
#[must_use]
pub fn role_arn_property() -> Property {
    let mut role = labelled(
        optional_input(ROLE_ARN_PROPERTY, ROLE_ARN_DESCRIPTION),
        ROLE_ARN_DISPLAY_NAME,
    );
    // The value is an ARN, which is a FORM, so the descriptor states it the way the secret's
    // own descriptor states the form of a secret ARN ([`secret_arn_property`]).
    role.validations = Some(vec![Validation {
        validation_type: Some(VALIDATION_TYPE_REGEX.to_string()),
        patterns: Some(vec![ROLE_ARN_PATTERN.to_string()]),
        description: Some(ARN_VALIDATION_DESCRIPTION.to_string()),
    }]);
    role
}

/// The pattern the catalog publishes for a role: the ARN of an IAM resource of the account,
/// in any partition the catalog admits, whose region and account fields may be empty or
/// stated, followed by the resource type and the path and name the resource was created under
/// — the same form the catalog states every ARN-valued property of this document in
/// ([`SECRET_ARN_PATTERN`]), so a role carrying a path or a stated region field is admitted
/// rather than refused.
const ROLE_ARN_PATTERN: &str =
    r"^(arn:(?:aws|aws-cn|aws-us-gov|aws-eusc|aws-iso-e):iam:[\w\d-]*:\d{0,12}:[\w\d-]*\/?[\w\d-]*)(\/.*)?.*$";

/// What the role property IS, as the catalog publishes the descriptor: the role of the
/// caller's own account the service reaches the source, the secret holding its credentials
/// and the placement of the connection as.
const ROLE_ARN_DESCRIPTION: &str = "Specify an IAM role from your account that will be used \
                                    to access AWS Secret Manager and assign IP if VPC is \
                                    specified.";

/// The label of the role property: the kind of role it names.
const ROLE_ARN_DISPLAY_NAME: &str = "IAM service role";

/// The key a Spark script names the entity it reads or writes under, and the descriptor's
/// own name.
const ENTITY_NAME_OPTION: &str = "ENTITY_NAME";

/// What the entity option IS, as the catalog publishes the descriptor: the entity of the
/// source a job works on, which the caller picks from the ones the source holds.
const ENTITY_NAME_DESCRIPTION: &str = "Select your datastore entity";

/// The key a create of a connection of a REST-reached type states its BASE URL under: one
/// key for every such type, whatever the registration called its declaration, because the
/// declaration is the member `ConnectionPropertiesConfiguration$Url`.
pub const BASE_URL_PROPERTY: &str = "URL";

/// What the base URL property IS, as the catalog publishes the descriptor: the base address a
/// connection of a REST-reached type is created with. A declaration states no prose of its own
/// (`ConnectorProperty` has no such member), so the prose is the catalog's published text for
/// the key and not a sentence composed about the declaration.
const BASE_URL_DESCRIPTION: &str = "baseUrl to be used for connecting to the REST Connection \
                                    type.";

/// What the base URL validation requires of the value: a URL, stated the way the catalog
/// states the form of an ARN-valued property ([`ARN_VALIDATION_DESCRIPTION`]).
const BASE_URL_VALIDATION_DESCRIPTION: &str = "Entry must be in valid url format";

/// The pattern the base URL is matched against: the address of an endpoint reached over HTTPS
/// — which is what a REST source's API is reached over — whose authority carries no embedded
/// credentials, whose port, where it states one, is one of the ports an HTTPS endpoint is
/// served on, and whose host and path may carry the `{placeholder}` a connector's own template
/// fills in. No part of the address may carry white space, which a line break is, so a value
/// cannot smuggle a second request line into the address.
const BASE_URL_PATTERN: &str =
    r"^https:\/\/[\w\d\-\.\{\}]+(:(443|8443|9443))?(\/[^\s@]*)?$";

/// The base URL descriptor of a REST-reached type, carrying the published key, prose and
/// value form over `declared` — the declaration a registration stated, which says whether the
/// value is required, how it is supplied, the key it is sent under, the values it admits and,
/// as its own `Name`, the label the property is rendered under (`ConnectorProperty$KeyOverride`
/// is the key to send the property under "if different from the display name", so the name a
/// declaration gives a property IS its display name). The catalog publishes the key a create
/// states the value under, what the value is and the form it takes; the registration states
/// the rest.
#[must_use]
pub fn published_base_url(declared: Property) -> Property {
    let declared_name = declared.name.clone();
    Property {
        name: BASE_URL_PROPERTY.to_string(),
        description: BASE_URL_DESCRIPTION.to_string(),
        display_name: Some(declared_name),
        validations: Some(vec![Validation {
            validation_type: Some(VALIDATION_TYPE_REGEX.to_string()),
            patterns: Some(vec![BASE_URL_PATTERN.to_string()]),
            description: Some(BASE_URL_VALIDATION_DESCRIPTION.to_string()),
        }]),
        ..declared
    }
}

/// The `JDBC_ENFORCE_SSL` property, which both JDBC-reached families carry.
fn enforce_ssl_property() -> Property {
    allowing(
        defaulting(
            optional_input(
                "JDBC_ENFORCE_SSL",
                "Whether the JDBC connection to the data store is encrypted.",
            ),
            "false",
        ),
        &["true", "false"],
    )
}

/// One property of a connection type.
///
/// `PropertyType` and `PropertyTypes` are the same statement in two members: the list is
/// what the model binds, and the single-valued member names its PRIMARY entry — so the
/// primary is taken from the list here rather than stated twice. `DisplayName` is the label
/// of the property's own name ([`display_label`]), so the key a request sends the value
/// under and the label a console renders cannot name different properties. `DataType` is
/// the type of the VALUE, which is text unless the property admits the boolean literals
/// alone ([`allowing`]). `Validations` is the empty list for a property constrained by
/// nothing beyond its type and its allowed values, and `Phase` is reported only for a
/// property of the connection's own configuration ([`created_with`]).
fn property(name: &str, description: &str, required: bool, property_type: &str) -> Property {
    Property {
        name: name.to_string(),
        description: description.to_string(),
        required,
        default_value: None,
        property_types: vec![property_type.to_string()],
        allowed_values: None,
        data_operation_scopes: None,
        key_override: None,
        property_location: None,
        property_type: Some(property_type.to_string()),
        display_name: Some(display_label(name)),
        data_type: Some(DATA_TYPE_STRING.to_string()),
        phase: None,
        validations: Some(Vec::new()),
        __type: Some(PROPERTY_TYPE_TAG.to_string()),
    }
}

/// The human-readable LABEL of the property or value named `name`: the name's own words,
/// each rendered as a word, where a word is a run between the underscores an upper-case name
/// is written with and the capitals a camel-cased one is. A word already written as a word
/// is kept as written; one the name spells in CAPITALS is rendered as a word, unless it is
/// no longer than [`MAX_ABBREVIATION`], which makes it an abbreviation and keeps it.
///
/// Composed from the name, so no label has to be recorded beside it and a property the
/// catalog adds later is labelled the same way every one of them is.
#[must_use]
pub fn display_label(name: &str) -> String {
    let labelled: Vec<String> = name_words(name).iter().map(|word| label_of(word)).collect();
    labelled.join(" ")
}

/// The words of `name`: the underscore-, hyphen- and space-separated parts of it, each split
/// again where a capital follows a lower-case letter, which is where one word of a
/// camel-cased name ends and the next begins.
fn name_words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for part in name.split(['_', '-', ' ']).filter(|part| !part.is_empty()) {
        let mut word = String::new();
        for character in part.chars() {
            if character.is_uppercase() && word.chars().any(char::is_lowercase) {
                words.push(std::mem::take(&mut word));
            }
            word.push(character);
        }
        if !word.is_empty() {
            words.push(word);
        }
    }
    words
}

/// One word of a name, as a label renders it ([`display_label`]).
fn label_of(word: &str) -> String {
    // A word carrying a lower-case letter is already written as a word.
    if word.chars().any(char::is_lowercase) || word.chars().count() <= MAX_ABBREVIATION {
        return word.to_string();
    }
    let mut characters = word.chars();
    match characters.next() {
        Some(first) => first.to_string() + &characters.as_str().to_lowercase(),
        None => String::new(),
    }
}

/// The longest word a label keeps the capitals of ([`display_label`]): the width of the
/// abbreviations this surface's names are written with — `URL`, `ARN`, `SSL`, `ID`.
const MAX_ABBREVIATION: usize = 3;

/// The same property, stated when the CONNECTION is created: the phase a property of the
/// connection's own configuration is supplied at ([`PHASE_CONNECTION_CREATION`]).
#[must_use]
pub fn created_with(mut property: Property) -> Property {
    property.phase = Some(PHASE_CONNECTION_CREATION.to_string());
    property
}

/// The same properties, each stated when the connection is created ([`created_with`]).
#[must_use]
pub fn at_connection_creation(
    properties: HashMap<String, Property>,
) -> HashMap<String, Property> {
    properties
        .into_iter()
        .map(|(key, property)| (key, created_with(property)))
        .collect()
}

/// One value a property admits: the value, what it IS where the catalog states that, and
/// the label a console renders it under — the value AS WRITTEN, which is the only name an
/// admitted value has.
#[must_use]
pub fn allowed_value(value: &str, description: Option<String>) -> AllowedValue {
    AllowedValue {
        description,
        value: value.to_string(),
        display_name: Some(value.to_string()),
    }
}

/// The same property, with the values it admits. A property admitting the two boolean
/// literals and nothing else takes a BOOLEAN value, which is what its data type then says.
fn allowing(mut property: Property, values: &[&str]) -> Property {
    if values == BOOLEAN_VALUES {
        property.data_type = Some(DATA_TYPE_BOOLEAN.to_string());
    }
    property.allowed_values = Some(
        values
            .iter()
            .map(|value| allowed_value(value, None))
            .collect(),
    );
    property
}

/// The same property, with the value it takes when the caller sets none.
fn defaulting(mut property: Property, value: &str) -> Property {
    property.default_value = Some(value.to_string());
    property
}

/// The same property, narrowed to the data operations it applies to.
fn scoped(mut property: Property, operations: &[&str]) -> Property {
    property.data_operation_scopes =
        Some(operations.iter().map(|value| value.to_string()).collect());
    property
}

/// A properties map, keyed by each property's own name — which is how the create and the
/// script that read these maps address a property.
fn property_map(properties: Vec<Property>) -> HashMap<String, Property> {
    properties
        .into_iter()
        .map(|property| (property.name.clone(), property))
        .collect()
}
