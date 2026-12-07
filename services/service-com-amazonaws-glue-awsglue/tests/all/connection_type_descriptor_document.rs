// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the DESCRIPTOR DOCUMENT a connection-type read answers: every
//! member the document carries, for a connector the service ships and for a type this
//! account registered.
//!
//! The rule under test: a read of a connection type answers the WHOLE descriptor recorded
//! for that type — each property as a descriptor carrying its name, its label, what it is,
//! whether it is required, how it is supplied, the type of its value, the validations of
//! that value and the shape tag; the capabilities as the supported lists plus exactly the
//! capability flags a read of ONE type reports, which follow from those lists and from what
//! this service can do with such a connection; and the type's publication (display name,
//! vendor, categories and the address of the logo asset published for it) beside them — and
//! never a subset of those members, nor a flag the catalog does not publish. A read of a
//! REGISTERED type additionally answers the declaration it was registered with: the
//! connector's own authentication configuration and its REST configuration.
//!
//! The suites are tables whose rows differ along what the rule generalises over: the family
//! the type is reached by (a SaaS source read over REST, a relational engine, an Amazon Web
//! Services service, a record stream, a VPC path, a view validation), the credentials it
//! takes (an OAuth2 authorization server, an account's own user name and password, a vendor
//! token, the caller's IAM identity, none), which map of the document the property lives in,
//! and how a property's name is spelled (an upper-case name, a camel-cased one, one carrying
//! an abbreviation). The property members read are those of the modelled `Property`
//! structure beside the ones the document carries with them
//! (`smithy_query shape=Property,Capabilities,ConnectionTypeBrief`).

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{emulator, ok, string_list};

/// The maps of a read whose entries are property DESCRIPTORS: the properties a connection of
/// the type is created with, the options a script passes its source, and the placement the
/// connection may state.
const DESCRIPTOR_MAPS: &[&str] = &[
    "ConnectionProperties",
    "ConnectionOptions",
    "PhysicalConnectionRequirements",
];

/// The maps of a read whose entries are supplied when the CONNECTION is created, which is
/// what those descriptors report a phase for.
const CREATION_PHASE_MAPS: &[&str] = &["ConnectionProperties"];

/// The phase a property of the connection's own configuration is supplied at.
const CONNECTION_CREATION: &str = "CONNECTION_CREATION";

/// The data types a descriptor's value may carry, which are values of the modelled
/// `FieldDataType` enum (`smithy_query shape=FieldDataType`).
const DATA_TYPES: &[&str] = &["STRING", "BOOLEAN"];

/// One row of the catalog table: a connection type and what the document must report about
/// the capabilities of a connection of it.
struct Row {
    /// What the row is about, named in every assertion it makes.
    case: &'static str,
    /// The type read.
    connection_type: &'static str,
    /// The display name the catalog publishes for it.
    display_name: &'static str,
    /// The one category token the way it is reached puts it in.
    category: &'static str,
    /// The logo asset the catalog publishes for it: the type's own where it has one, the
    /// shared default asset where it has none.
    logo_asset: &'static str,
    /// Whether a source of it can be queried through a federated catalog.
    catalog_federation: bool,
    /// Whether the service itself authorizes a connection of it.
    service_managed_authorization: bool,
    /// Whether the credentials of such a connection may be held in a secret, which is the
    /// one property of the configuration that carries a validation.
    stores_credentials: bool,
}

/// The capability flags the catalog publishes for a connector the service SHIPS, and the only
/// ones either read of one carries.
///
/// Source: the `Capabilities` members the recorded catalog carries
/// (`smithy_query shape=Capabilities` declares the three supported-* lists; the flags are
/// recorded behaviour), which this crate declares in its overlay model
/// (`smithy-model/local-additions.json`). These three are what a LISTING's brief carries too;
/// the resource-retrieval flag belongs to a connector an account registered, whose own
/// registration states how its entities are retrieved.
const PUBLISHED_CAPABILITY_FLAGS: [&str; 3] = [
    "SupportsCatalogFederation",
    "SupportsCustomHttpProxy",
    "SupportsServiceManagedAuthorization",
];

/// The asset every type the catalog publishes no logo of its own for resolves to.
const DEFAULT_LOGO_ASSET: &str = "DEFAULTLOGO.svg";

/// One row per kind of connection type the service ships: the families it is reached by and
/// the credentials it takes, spanning the types the recorded call asked about and types it
/// did not.
const ROWS: &[Row] = &[
    Row {
        case: "a SaaS source read over the vendor's REST API",
        connection_type: "ADOBEANALYTICS",
        display_name: "Adobe Analytics",
        category: "SAAS",
        logo_asset: DEFAULT_LOGO_ASSET,
        catalog_federation: false,
        service_managed_authorization: false,
        stores_credentials: true,
    },
    Row {
        case: "a SaaS source the catalog publishes a logo of its own for",
        connection_type: "BIGQUERY",
        display_name: "Google BigQuery",
        category: "SAAS",
        logo_asset: "BIGQUERY.svg",
        catalog_federation: false,
        service_managed_authorization: false,
        stores_credentials: true,
    },
    Row {
        case: "a SaaS source reached with a vendor token",
        connection_type: "DATADOG",
        display_name: "Datadog",
        category: "SAAS",
        logo_asset: DEFAULT_LOGO_ASSET,
        catalog_federation: false,
        service_managed_authorization: false,
        stores_credentials: true,
    },
    Row {
        case: "a relational engine reached over JDBC",
        connection_type: "MYSQL",
        display_name: "MySQL",
        category: "DATABASE",
        logo_asset: DEFAULT_LOGO_ASSET,
        catalog_federation: true,
        service_managed_authorization: false,
        stores_credentials: true,
    },
    Row {
        case: "an Amazon Web Services service whose entities this emulator serves",
        connection_type: "DYNAMODB",
        display_name: "Amazon DynamoDB",
        category: "AWS",
        logo_asset: DEFAULT_LOGO_ASSET,
        catalog_federation: true,
        service_managed_authorization: true,
        stores_credentials: false,
    },
    Row {
        case: "a record stream reached by its bootstrap servers",
        connection_type: "KAFKA",
        display_name: "Apache Kafka",
        category: "STREAM",
        logo_asset: DEFAULT_LOGO_ASSET,
        catalog_federation: false,
        service_managed_authorization: true,
        stores_credentials: true,
    },
    Row {
        case: "a VPC path that reaches no data source and takes no credentials",
        connection_type: "NETWORK",
        display_name: "Network",
        category: "NETWORK",
        logo_asset: DEFAULT_LOGO_ASSET,
        catalog_federation: false,
        service_managed_authorization: false,
        stores_credentials: false,
    },
    Row {
        case: "the engine a view's Athena dialect is validated against",
        connection_type: "VIEW_VALIDATION_ATHENA",
        display_name: "Amazon Athena",
        category: "VIEW_VALIDATION",
        logo_asset: DEFAULT_LOGO_ASSET,
        catalog_federation: true,
        service_managed_authorization: true,
        stores_credentials: false,
    },
];

/// Read one connection type's options, which must be answered.
async fn describe(router: &MultiServiceRouter, connection_type: &str) -> Value {
    ok(
        router,
        "DescribeConnectionType",
        &json!({ "ConnectionType": connection_type }),
    )
    .await
}

/// The descriptors of one map of a read, keyed by the name each is reported under.
fn descriptors(body: &Value, member: &str) -> Vec<(String, Value)> {
    body.get(member)
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// Every descriptor of a document carries the whole descriptor envelope: the name it is
/// addressed by, its label, what it is, whether it is required, how it is supplied, the type
/// of its value, the validations of that value and the shape tag.
fn assert_descriptor(case: &str, key: &str, descriptor: &Value) {
    for member in ["Name", "Description", "DisplayName", "PropertyType", "DataType"] {
        let value = descriptor.get(member).and_then(Value::as_str);
        assert!(
            value.is_some(),
            "case {case}: descriptor {key} must carry {member}, got {descriptor}"
        );
    }
    assert_eq!(
        descriptor.get("Name").and_then(Value::as_str),
        Some(key),
        "case {case}: a descriptor is named by the key it is addressed under, got {descriptor}"
    );
    assert!(
        descriptor.get("Required").and_then(Value::as_bool).is_some(),
        "case {case}: descriptor {key} must say whether it is required, got {descriptor}"
    );
    assert!(
        !string_list(descriptor, "PropertyTypes").is_empty(),
        "case {case}: descriptor {key} must carry the types it is supplied as, got {descriptor}"
    );
    let data_type = descriptor
        .get("DataType")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        DATA_TYPES.contains(&data_type),
        "case {case}: descriptor {key} must carry a modelled data type, got {data_type}"
    );
    assert!(
        descriptor.get("Validations").and_then(Value::as_array).is_some(),
        "case {case}: descriptor {key} must carry its validations, got {descriptor}"
    );
    assert_eq!(
        descriptor.get("__type").and_then(Value::as_str),
        Some("Property"),
        "case {case}: descriptor {key} must carry its shape tag, got {descriptor}"
    );
    for value in descriptor
        .get("AllowedValues")
        .and_then(Value::as_array)
        .unwrap_or(&Vec::new())
    {
        assert_eq!(
            value.get("DisplayName").and_then(Value::as_str),
            value.get("Value").and_then(Value::as_str),
            "case {case}: a value descriptor {key} admits is labelled by the value itself, \
             got {value}"
        );
    }
}

/// Every property of every map of a described type is a full descriptor, and the phase a
/// value is supplied at is reported for the properties of the connection's own
/// configuration.
#[tokio::test]
async fn every_described_property_is_a_full_descriptor() {
    let router = emulator();
    for row in ROWS {
        let case = row.case;
        let read = describe(&router, row.connection_type).await;
        let mut seen = 0_usize;
        for member in DESCRIPTOR_MAPS {
            for (key, descriptor) in descriptors(&read, member) {
                assert_descriptor(case, &key, &descriptor);
                seen += 1;
                let phase = descriptor.get("Phase").and_then(Value::as_str);
                if CREATION_PHASE_MAPS.contains(member) {
                    assert_eq!(
                        phase,
                        Some(CONNECTION_CREATION),
                        "case {case}: {member}.{key} is supplied when the connection is \
                         created, got {descriptor}"
                    );
                } else {
                    assert_eq!(
                        phase, None,
                        "case {case}: {member}.{key} is no property of the connection's \
                         creation, so it reports no phase, got {descriptor}"
                    );
                }
            }
        }
        assert!(
            seen > 0,
            "case {case}: a described type must carry property descriptors, got {read}"
        );
    }
}

/// The credential descriptors are full descriptors too, each supplied when the connection is
/// created, and the secret the credentials may be held in carries the form its value takes.
#[tokio::test]
async fn the_credential_descriptors_carry_their_envelope_and_the_secrets_form() {
    let router = emulator();
    for row in ROWS {
        let case = row.case;
        let read = describe(&router, row.connection_type).await;
        let configuration = &read["AuthenticationConfiguration"];
        if configuration.is_null() {
            assert!(
                !row.stores_credentials,
                "case {case}: a type whose credentials may be stored must report a \
                 configuration, got {read}"
            );
            continue;
        }
        assert_eq!(
            configuration.get("__type").and_then(Value::as_str),
            Some("AuthConfiguration"),
            "case {case}: the credential configuration must carry its shape tag, got \
             {configuration}"
        );
        assert_descriptor(case, "AuthenticationType", &configuration["AuthenticationType"]);
        assert_eq!(
            configuration["AuthenticationType"]
                .get("DisplayName")
                .and_then(Value::as_str),
            Some("Authentication Type"),
            "case {case}: a property's label is its name's own words, got {configuration}"
        );
        assert_eq!(
            configuration["AuthenticationType"]
                .get("Phase")
                .and_then(Value::as_str),
            Some(CONNECTION_CREATION),
            "case {case}: the credentials are stated when the connection is created, got \
             {configuration}"
        );
        for member in [
            "OAuth2Properties",
            "BasicAuthenticationProperties",
            "CustomAuthenticationProperties",
        ] {
            for (key, descriptor) in descriptors(configuration, member) {
                assert_descriptor(case, &key, &descriptor);
                assert_eq!(
                    descriptor.get("Phase").and_then(Value::as_str),
                    Some(CONNECTION_CREATION),
                    "case {case}: {member}.{key} is stated when the connection is created, \
                     got {descriptor}"
                );
            }
        }
        let secret = configuration.get("SecretArn");
        if !row.stores_credentials {
            assert!(
                secret.is_none(),
                "case {case}: a type holding no credential of its own names no secret, got \
                 {configuration}"
            );
            continue;
        }
        let secret = secret.unwrap_or_else(|| {
            panic!("case {case}: credentials that may be stored name a secret, got {configuration}")
        });
        assert_descriptor(case, "SecretArn", secret);
        let validations = secret
            .get("Validations")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            validations.len(),
            1,
            "case {case}: the secret's value has one form to satisfy, got {secret}"
        );
        let validation = &validations[0];
        assert_eq!(
            validation.get("ValidationType").and_then(Value::as_str),
            Some("REGEX"),
            "case {case}: the secret is validated against a pattern, got {validation}"
        );
        assert!(
            validation
                .get("Patterns")
                .and_then(Value::as_array)
                .is_some_and(|patterns| !patterns.is_empty()),
            "case {case}: the pattern the secret is matched against must be reported, got \
             {validation}"
        );
        assert!(
            validation
                .get("Description")
                .and_then(Value::as_str)
                .is_some_and(|stated| !stated.is_empty()),
            "case {case}: what the validation requires must be reported, got {validation}"
        );
    }
}

/// The capability document carries exactly the flags the catalog publishes for a connector the
/// service ships, each following from what the service records about the type: catalog
/// federation from the compute environments it is usable from, service-managed authorization
/// from the credentials it takes, and a custom HTTP proxy from nothing, which is why no type
/// supports one. No other flag is reported, because the catalog publishes no other — the
/// resource-retrieval flag belongs to a connector an account registered.
#[tokio::test]
async fn the_capability_flags_follow_the_types_own_capabilities() {
    let router = emulator();
    for row in ROWS {
        let case = row.case;
        let read = describe(&router, row.connection_type).await;
        let capabilities = &read["Capabilities"];
        assert_eq!(
            capabilities.get("__type").and_then(Value::as_str),
            Some("Capabilities"),
            "case {case}: the capabilities must carry their shape tag, got {capabilities}"
        );
        for (member, expected) in [
            ("SupportsCatalogFederation", row.catalog_federation),
            (
                "SupportsServiceManagedAuthorization",
                row.service_managed_authorization,
            ),
            ("SupportsCustomHttpProxy", false),
        ] {
            assert_eq!(
                capabilities.get(member).and_then(Value::as_bool),
                Some(expected),
                "case {case}: {member} must be reported as {expected}, got {capabilities}"
            );
        }
        // The published flag set, and nothing beside it: a client branching on a capability
        // must see the flags the catalog publishes and no flag it does not.
        let reported: BTreeSet<&str> = capabilities
            .as_object()
            .map(|members| {
                members
                    .keys()
                    .map(String::as_str)
                    .filter(|member| member.starts_with("Supports"))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            reported,
            PUBLISHED_CAPABILITY_FLAGS.iter().copied().collect(),
            "case {case}: the capabilities must carry exactly the published flags, got \
             {capabilities}"
        );
        assert_eq!(
            capabilities
                .get("SupportsCatalogFederation")
                .and_then(Value::as_bool),
            Some(string_list(capabilities, "SupportedComputeEnvironments").contains(&"ATHENA".to_string())),
            "case {case}: catalog federation is what the Athena environment is, got \
             {capabilities}"
        );
    }
}

/// Both reads of a connection type report the same publication: the display name the catalog
/// records for it, the vendor id of its connector, the categories the way it is reached puts
/// it in, and the address of the logo ASSET published for it — the type's own asset where the
/// catalog holds one, the shared default asset where it does not — on this emulator's own
/// endpoint.
#[tokio::test]
async fn a_connection_types_publication_is_reported_by_both_reads() {
    let router = emulator();
    let listed = ok(&router, "ListConnectionTypes", &json!({})).await;
    let briefs: Vec<Value> = listed["ConnectionTypes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for row in ROWS {
        let case = row.case;
        let read = describe(&router, row.connection_type).await;
        assert_eq!(
            read.get("DisplayName").and_then(Value::as_str),
            Some(row.display_name),
            "case {case}: the read must publish the type's display name, got {read}"
        );
        assert_eq!(
            read.get("Vendor").and_then(Value::as_str),
            Some(row.connection_type),
            "case {case}: the read must publish the vendor id of the connector, which for a \
             connector the service ships is the type's own name, got {read}"
        );
        assert_eq!(
            string_list(&read, "Categories"),
            vec![row.category.to_string()],
            "case {case}: the read must publish the type's category tokens, got {read}"
        );
        let logo = read.get("LogoUrl").and_then(Value::as_str).unwrap_or_default();
        let expected_path = format!("/connection-types/{}", row.logo_asset);
        assert!(
            logo.ends_with(&expected_path),
            "case {case}: the logo of the type is published at {expected_path}, got {logo}"
        );
        assert!(
            logo.starts_with("https://"),
            "case {case}: the logo address must lead back to this emulator, got {logo}"
        );
        let brief = briefs
            .iter()
            .find(|brief| brief["ConnectionType"].as_str() == Some(row.connection_type))
            .unwrap_or_else(|| panic!("case {case}: the type must be listed, got {listed}"));
        for member in ["DisplayName", "Vendor", "LogoUrl"] {
            assert_eq!(
                brief.get(member).and_then(Value::as_str),
                read.get(member).and_then(Value::as_str),
                "case {case}: the listing and the read must publish one {member}, got {brief}"
            );
        }
        assert_eq!(
            string_list(brief, "Categories"),
            string_list(&read, "Categories"),
            "case {case}: the listing and the read must publish one set of categories, got \
             {brief}"
        );
    }
}

/// One row of the label table: where a property lives, how its name is spelled, and the
/// label and data type the document must report for it.
struct LabelRow {
    /// What the row is about.
    case: &'static str,
    /// The type read.
    connection_type: &'static str,
    /// The map of the document the property lives in.
    member: &'static str,
    /// The key the property is addressed under.
    key: &'static str,
    /// The label its name composes.
    display_name: &'static str,
    /// The type of its value.
    data_type: &'static str,
}

/// One row per way a property's name is spelled: an upper-case word, an upper-case name
/// carrying an abbreviation, a camel-cased name, and a property whose values are the two
/// boolean literals, which is what makes its value a boolean rather than text.
const LABEL_ROWS: &[LabelRow] = &[
    LabelRow {
        case: "an upper-case word",
        connection_type: "MYSQL",
        member: "ConnectionProperties",
        key: "HOST",
        display_name: "Host",
        data_type: "STRING",
    },
    LabelRow {
        case: "an upper-case name of two words",
        connection_type: "ADOBEANALYTICS",
        member: "ConnectionOptions",
        key: "ENTITY_NAME",
        display_name: "Entity Name",
        data_type: "STRING",
    },
    LabelRow {
        case: "an upper-case name carrying an abbreviation",
        connection_type: "ADOBEANALYTICS",
        member: "ConnectionProperties",
        key: "SECRET_ID",
        display_name: "Secret ID",
        data_type: "STRING",
    },
    LabelRow {
        case: "a camel-cased name",
        connection_type: "MYSQL",
        member: "AuthenticationConfiguration",
        key: "AuthenticationType",
        display_name: "Authentication Type",
        data_type: "STRING",
    },
    LabelRow {
        case: "a property whose values are the boolean literals",
        connection_type: "MYSQL",
        member: "ConnectionProperties",
        key: "JDBC_ENFORCE_SSL",
        display_name: "Jdbc Enforce SSL",
        data_type: "BOOLEAN",
    },
    LabelRow {
        case: "a stream property whose values are the boolean literals",
        connection_type: "KAFKA",
        member: "ConnectionProperties",
        key: "KAFKA_SSL_ENABLED",
        display_name: "Kafka SSL Enabled",
        data_type: "BOOLEAN",
    },
];

/// A property's label is composed from its own name and the type of its value from the
/// values it admits, so the key a request sends a value under and the label a console
/// renders can never name different properties.
#[tokio::test]
async fn a_propertys_label_and_data_type_are_composed_from_its_name_and_values() {
    let router = emulator();
    for row in LABEL_ROWS {
        let case = row.case;
        let read = describe(&router, row.connection_type).await;
        let descriptor = &read[row.member][row.key];
        assert_eq!(
            descriptor.get("DisplayName").and_then(Value::as_str),
            Some(row.display_name),
            "case {case}: {}.{} must be labelled from its name, got {descriptor}",
            row.member,
            row.key
        );
        assert_eq!(
            descriptor.get("DataType").and_then(Value::as_str),
            Some(row.data_type),
            "case {case}: {}.{} must report the type of its value, got {descriptor}",
            row.member,
            row.key
        );
    }
}

/// The name a REST type is registered under in this suite.
const REGISTERED_TYPE: &str = "REST-descriptor-document";

/// The registration this suite reads back: a REST connector reached as a role, with basic
/// credentials the connector sends under keys of its own.
fn registration() -> Value {
    json!({
        "ConnectionType": REGISTERED_TYPE,
        "IntegrationType": "REST",
        "Description": "A REST connector registered by this account.",
        "ConnectionProperties": {
            "Url": { "Name": "BaseUrl", "Required": true, "PropertyType": "USER_INPUT" },
            "AdditionalRequestParameters": [
                { "Name": "TENANT_ID", "Required": false, "PropertyType": "USER_INPUT" }
            ]
        },
        "ConnectorAuthenticationConfiguration": {
            "AuthenticationTypes": ["BASIC"],
            "BasicAuthenticationProperties": {
                "Username": {
                    "Name": "USERNAME",
                    "Required": true,
                    "PropertyType": "USER_INPUT",
                    "KeyOverride": "username",
                    "PropertyLocation": "HEADER"
                },
                "Password": {
                    "Name": "PASSWORD",
                    "Required": true,
                    "PropertyType": "SECRET",
                    "KeyOverride": "password",
                    "PropertyLocation": "HEADER"
                }
            }
        },
        "RestConfiguration": {
            "GlobalSourceConfiguration": { "RequestMethod": "GET", "RequestPath": "/v2" },
            "EntityConfigurations": {
                "orders": {
                    "SourceConfiguration": { "RequestMethod": "GET", "RequestPath": "/v2/orders" }
                }
            }
        }
    })
}

/// A registered type is described with the declaration it was registered with: the
/// connector's own authentication configuration and REST configuration beside the
/// descriptors composed from them, each property a full descriptor carrying the keys and the
/// locations the registration declared.
#[tokio::test]
async fn a_registered_connection_type_is_described_with_its_own_declaration() {
    let router = emulator();
    let request = registration();
    ok(&router, "RegisterConnectionType", &request).await;
    let read = describe(&router, REGISTERED_TYPE).await;
    let case = "a registered REST connector";

    for member in DESCRIPTOR_MAPS {
        for (key, descriptor) in descriptors(&read, member) {
            assert_descriptor(case, &key, &descriptor);
        }
    }
    assert_eq!(
        descriptors(&read, "ConnectionProperties")
            .into_iter()
            .map(|(key, _)| key)
            .collect::<BTreeSet<String>>(),
        ["URL", "TENANT_ID", "ROLE_ARN"]
            .into_iter()
            .map(str::to_string)
            .collect::<BTreeSet<String>>(),
        "case {case}: the create's properties are the declared ones and the role the source \
         is reached as, got {read}"
    );
    let configuration = &read["AuthenticationConfiguration"];
    for (key, label, location) in [
        ("USERNAME", "Username", "username"),
        ("PASSWORD", "Password", "password"),
    ] {
        let descriptor = &configuration["BasicAuthenticationProperties"][key];
        assert_descriptor(case, key, descriptor);
        assert_eq!(
            descriptor.get("DisplayName").and_then(Value::as_str),
            Some(label),
            "case {case}: {key} must be labelled from its name, got {descriptor}"
        );
        assert_eq!(
            descriptor.get("KeyOverride").and_then(Value::as_str),
            Some(location),
            "case {case}: the key {key} is sent under must be the declared one, got \
             {descriptor}"
        );
        assert_eq!(
            descriptor.get("PropertyLocation").and_then(Value::as_str),
            Some("HEADER"),
            "case {case}: where {key} is sent must be the declared place, got {descriptor}"
        );
    }
    assert_eq!(
        read["ConnectorAuthenticationConfiguration"]["AuthenticationTypes"],
        request["ConnectorAuthenticationConfiguration"]["AuthenticationTypes"],
        "case {case}: the read must report the authentication the connector declared, got {read}"
    );
    assert_eq!(
        read["ConnectorAuthenticationConfiguration"]["BasicAuthenticationProperties"]["Username"]
            ["KeyOverride"],
        request["ConnectorAuthenticationConfiguration"]["BasicAuthenticationProperties"]
            ["Username"]["KeyOverride"],
        "case {case}: the declaration is reported as it was registered, got {read}"
    );
    assert_eq!(
        read["RestConfiguration"]["__type"].as_str(),
        Some("RestConfiguration"),
        "case {case}: the REST configuration must carry its shape tag, got {read}"
    );
    assert_eq!(
        read["RestConfiguration"]["GlobalSourceConfiguration"]["RequestPath"].as_str(),
        Some("/v2"),
        "case {case}: the REST configuration is reported as it was registered, got {read}"
    );
    // Every flag the catalog publishes is reported for a registered type too, and beside them
    // the one flag a REGISTRATION states: whether the connector retrieves its source's
    // resources, which its own REST configuration is what declares.
    let flags: BTreeSet<&str> = read["Capabilities"]
        .as_object()
        .map(|members| {
            members
                .keys()
                .map(String::as_str)
                .filter(|member| member.starts_with("Supports"))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        flags,
        PUBLISHED_CAPABILITY_FLAGS
            .iter()
            .copied()
            .chain(["SupportsResourceRetrieval"])
            .collect(),
        "case {case}: a registered type publishes the catalog's own capability flags and the \
         one its registration states, got {read}"
    );
    assert_eq!(
        read.get("DisplayName").and_then(Value::as_str),
        Some(REGISTERED_TYPE),
        "case {case}: a registered type is displayed under the name it was registered with, \
         got {read}"
    );
    assert!(
        read.get("Vendor").is_none(),
        "case {case}: a registration states no vendor, so none is published, got {read}"
    );
    assert_eq!(
        string_list(&read, "Categories"),
        vec!["REST".to_string()],
        "case {case}: a registered connector is categorised by the protocol its registration \
         declared, got {read}"
    );
}
