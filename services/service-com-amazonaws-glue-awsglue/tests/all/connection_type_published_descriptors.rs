// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the descriptor text a connection-type read PUBLISHES: the prose, the
//! label, the keys and the value forms a `DescribeConnectionType` answers for each property,
//! for a connector the service ships and for a type `RegisterConnectionType` wrote.
//!
//! The rule under test: a read of a connection type answers, for every property, the
//! descriptor the catalog publishes for the KEY that property is addressed by — its own
//! prose, its label, the form its value has to take and the data operations it applies to —
//! so one key is described the same way wherever it is reported, and a registration states
//! only what the connector does with the property (whether it is required, how it is
//! supplied, the key it is sent under and where in a request it sits). The capability flags
//! and the categories follow the same split: a read of a type an account REGISTERED reports
//! whether the connector retrieves its source's resources, which the catalog publishes for no
//! connector the service ships, and a registered type is categorised by the protocol its
//! registration declared where a connector the service ships is categorised by the catalog.
//!
//! The rows of each suite differ along what the rule generalises over: which map of the
//! document the property lives in (the create's properties, the script's options, the
//! placement, the credentials), the kind of type it belongs to (a registered REST connector,
//! a SaaS source the service ships, a relational engine, an Amazon Web Services service, a
//! VPC path), whether the registration declared the property itself, and — for the value
//! forms — the partition, the account field and the suffix of a secret ARN and the scheme of
//! a base URL, each matched against the pattern the read itself published.
//!
//! The members read are those of the modelled `Property` and `Capabilities` shapes beside the
//! ones the document carries with them (`smithy_query shape=Property,Capabilities`), and the
//! prose of a placement property is the documentation of the member of
//! `PhysicalConnectionRequirements` it is keyed by
//! (`smithy_query shape=PhysicalConnectionRequirements`).

use std::collections::BTreeSet;

use regex::Regex;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{emulator, ok, string_list};

/// The prefix a custom connection type's name must carry
/// (`RegisterConnectionTypeRequest$ConnectionType`).
const CUSTOM_PREFIX: &str = "REST-";

/// The one protocol a custom connector may be registered with: the single value of the
/// modelled `IntegrationType` enum (`smithy_query shape=IntegrationType`).
const INTEGRATION_TYPE: &str = "REST";

/// A registered type whose registration declares nothing about its credentials beyond the
/// kind it accepts, so every credential descriptor it is read back with is the published one.
const PUBLISHED_TYPE: &str = "REST-published-descriptors";

/// A registered type whose registration declares the credential properties itself, so the
/// declaration is what the read reports.
const DECLARED_TYPE: &str = "REST-declared-descriptors";

/// The phase a property of the connection's own configuration is supplied at.
const CONNECTION_CREATION: &str = "CONNECTION_CREATION";

/// The capability member a read of a REGISTERED connector reports and no other read does.
const READ_ONLY_CAPABILITY: &str = "SupportsResourceRetrieval";

/// Read one connection type's options, which must be answered.
async fn describe(router: &MultiServiceRouter, connection_type: &str) -> Value {
    ok(
        router,
        "DescribeConnectionType",
        &json!({ "ConnectionType": connection_type }),
    )
    .await
}

/// Register the two custom types every suite here reads back: one declaring only the kind of
/// credential its connector accepts, one declaring the credential properties itself.
async fn given_registrations(router: &MultiServiceRouter) {
    ok(
        router,
        "RegisterConnectionType",
        &json!({
            "ConnectionType": PUBLISHED_TYPE,
            "IntegrationType": INTEGRATION_TYPE,
            "Description": "A REST connector that declares only the credentials it accepts.",
            "ConnectionProperties": {
                "Url": { "Name": "InstanceUrl", "Required": true, "PropertyType": "USER_INPUT" }
            },
            "ConnectorAuthenticationConfiguration": { "AuthenticationTypes": ["BASIC"] },
            "RestConfiguration": {
                "GlobalSourceConfiguration": { "RequestMethod": "GET", "RequestPath": "/v1" }
            }
        }),
    )
    .await;
    ok(
        router,
        "RegisterConnectionType",
        &json!({
            "ConnectionType": DECLARED_TYPE,
            "IntegrationType": INTEGRATION_TYPE,
            "ConnectionProperties": {
                "Url": { "Name": "BaseUrl", "Required": false, "PropertyType": "USER_INPUT" }
            },
            "ConnectorAuthenticationConfiguration": {
                "AuthenticationTypes": ["BASIC"],
                "BasicAuthenticationProperties": {
                    "Username": {
                        "Name": "ACCOUNT_USER",
                        "Required": true,
                        "PropertyType": "USER_INPUT",
                        "KeyOverride": "account-user",
                        "PropertyLocation": "QUERY_PARAM"
                    },
                    "Password": {
                        "Name": "ACCOUNT_TOKEN",
                        "Required": true,
                        "PropertyType": "SECRET",
                        "KeyOverride": "account-token",
                        "PropertyLocation": "HEADER"
                    }
                }
            },
            "RestConfiguration": {
                "GlobalSourceConfiguration": { "RequestMethod": "GET", "RequestPath": "/v2" }
            }
        }),
    )
    .await;
}

/// One row of the published-text table: where a property lives, the key it is addressed by,
/// and the prose and label a read must report for that key.
struct TextRow {
    /// What the row is about, named in every assertion it makes.
    case: &'static str,
    /// The type read.
    connection_type: &'static str,
    /// The member of the document the property lives in.
    member: &'static str,
    /// The key it is addressed by.
    key: &'static str,
    /// The prose the catalog publishes for that key.
    description: &'static str,
    /// The label the read reports: the catalog's own for a key it publishes, and the name the
    /// registration gave the declaration for a property a registration declared.
    display_name: &'static str,
}

/// The prose of the placement properties, which is the `PhysicalConnectionRequirements`
/// member each is keyed by: the catalog describes a placement by naming it.
const SUBNET_DESCRIPTION: &str = "SubnetId";
/// See [`SUBNET_DESCRIPTION`].
const SECURITY_GROUPS_DESCRIPTION: &str = "SecurityGroupIdList";
/// See [`SUBNET_DESCRIPTION`].
const AVAILABILITY_ZONE_DESCRIPTION: &str = "AvailabilityZone";

/// The prose the catalog publishes for the role a connection reaches its source as.
const ROLE_ARN_DESCRIPTION: &str = "Specify an IAM role from your account that will be used \
                                    to access AWS Secret Manager and assign IP if VPC is \
                                    specified.";

/// The prose it publishes for the secret the credentials may be held in.
const SECRET_ARN_DESCRIPTION: &str = "Choose a secret from AWS Secrets Manager. AWS secrets \
                                      eliminate hardcoding sensitive information.";

/// The prose it publishes for the base URL of a REST-reached type, which is the key a create
/// of such a connection states the base address under.
const BASE_URL_DESCRIPTION: &str = "baseUrl to be used for connecting to the REST Connection \
                                    type.";

/// One row per map of the document and per kind of type the key is reported for, so the same
/// key is read on a registered connector and on a connector the service ships.
const TEXT_ROWS: &[TextRow] = &[
    TextRow {
        case: "the role a registered connector is reached as",
        connection_type: PUBLISHED_TYPE,
        member: "ConnectionProperties",
        key: "ROLE_ARN",
        description: ROLE_ARN_DESCRIPTION,
        display_name: "IAM service role",
    },
    TextRow {
        case: "the role a shipped connector is reached as",
        connection_type: "DYNAMODB",
        member: "ConnectionProperties",
        key: "ROLE_ARN",
        description: ROLE_ARN_DESCRIPTION,
        display_name: "IAM service role",
    },
    TextRow {
        case: "the base URL a registration declared",
        connection_type: PUBLISHED_TYPE,
        member: "ConnectionProperties",
        key: "URL",
        description: BASE_URL_DESCRIPTION,
        display_name: "InstanceUrl",
    },
    TextRow {
        case: "the base URL another registration declared under a name of its own",
        connection_type: DECLARED_TYPE,
        member: "ConnectionProperties",
        key: "URL",
        description: BASE_URL_DESCRIPTION,
        display_name: "BaseUrl",
    },
    TextRow {
        case: "the entity a script of a registered connector reads",
        connection_type: PUBLISHED_TYPE,
        member: "ConnectionOptions",
        key: "ENTITY_NAME",
        description: "Select your datastore entity",
        display_name: "Entity Name",
    },
    TextRow {
        case: "the entity a script of a shipped SaaS connector reads",
        connection_type: "ADOBEANALYTICS",
        member: "ConnectionOptions",
        key: "ENTITY_NAME",
        description: "Select your datastore entity",
        display_name: "Entity Name",
    },
    TextRow {
        case: "the subnet a registered connector is placed in",
        connection_type: PUBLISHED_TYPE,
        member: "PhysicalConnectionRequirements",
        key: "SubnetId",
        description: SUBNET_DESCRIPTION,
        display_name: "SubnetId",
    },
    TextRow {
        case: "the subnet a VPC path is nothing but",
        connection_type: "NETWORK",
        member: "PhysicalConnectionRequirements",
        key: "SubnetId",
        description: SUBNET_DESCRIPTION,
        display_name: "SubnetId",
    },
    TextRow {
        case: "the security groups a relational engine is reached through",
        connection_type: "MYSQL",
        member: "PhysicalConnectionRequirements",
        key: "SecurityGroupIdList",
        description: SECURITY_GROUPS_DESCRIPTION,
        display_name: "SecurityGroupIdList",
    },
    TextRow {
        case: "the Availability Zone a registered connector sits in",
        connection_type: PUBLISHED_TYPE,
        member: "PhysicalConnectionRequirements",
        key: "AvailabilityZone",
        description: AVAILABILITY_ZONE_DESCRIPTION,
        display_name: "AvailabilityZone",
    },
    TextRow {
        case: "the secret a registered connector's credentials may be held in",
        connection_type: PUBLISHED_TYPE,
        member: "AuthenticationConfiguration",
        key: "SecretArn",
        description: SECRET_ARN_DESCRIPTION,
        display_name: "AWS Secret",
    },
    TextRow {
        case: "the secret a shipped connector's credentials may be held in",
        connection_type: "MYSQL",
        member: "AuthenticationConfiguration",
        key: "SecretArn",
        description: SECRET_ARN_DESCRIPTION,
        display_name: "AWS Secret",
    },
];

/// One key is described with the catalog's own prose wherever that key is reported — on a
/// type an account registered and on a connector the service ships alike — and labelled with
/// the label the catalog publishes for it, which for a property a registration DECLARED is
/// the name that registration gave its declaration.
#[tokio::test]
async fn one_key_carries_one_published_description_and_label() {
    let router = emulator();
    given_registrations(&router).await;

    for row in TEXT_ROWS {
        let case = row.case;
        let read = describe(&router, row.connection_type).await;
        let descriptor = &read[row.member][row.key];
        assert_eq!(
            descriptor.get("Name").and_then(Value::as_str),
            Some(row.key),
            "case {case}: the descriptor is named by the key it is addressed under, got \
             {descriptor}"
        );
        assert_eq!(
            descriptor.get("Description").and_then(Value::as_str),
            Some(row.description),
            "case {case}: {}.{} must carry the published prose, got {descriptor}",
            row.member,
            row.key
        );
        assert_eq!(
            descriptor.get("DisplayName").and_then(Value::as_str),
            Some(row.display_name),
            "case {case}: {}.{} must carry the published label, got {descriptor}",
            row.member,
            row.key
        );
    }
}

/// The entity option applies to the data operations a source of that kind supports, which is
/// what a client reads to know whether picking an entity is part of a read, a write or both.
///
/// The rows are the two kinds of type that name an entity: one read through the vendor's own
/// API, which is read-only, and an Amazon Web Services service, which is read and written.
#[tokio::test]
async fn the_entity_option_is_scoped_to_the_operations_the_source_supports() {
    let router = emulator();
    given_registrations(&router).await;

    for (case, connection_type) in [
        ("a registered REST connector", PUBLISHED_TYPE),
        ("a shipped SaaS connector", "ADOBEANALYTICS"),
        ("an Amazon Web Services service", "DYNAMODB"),
    ] {
        let read = describe(&router, connection_type).await;
        let descriptor = &read["ConnectionOptions"]["ENTITY_NAME"];
        assert_eq!(
            string_list(descriptor, "DataOperationScopes"),
            string_list(&read["Capabilities"], "SupportedDataOperations"),
            "case {case}: the entity option applies to the operations the type supports, got \
             {descriptor}"
        );
    }
}

/// One row of the credential table: the type read, and the key, label, kind, request key and
/// request location each of its two basic credentials must be reported with.
struct CredentialRow {
    /// What the row is about.
    case: &'static str,
    /// The type read.
    connection_type: &'static str,
    /// The key the user name is addressed by, its label, the kind of value it is, the key it
    /// is sent under and where it is sent.
    username: Credential,
    /// The same for the password.
    password: Credential,
}

/// What a read must report for ONE basic credential.
struct Credential {
    /// The key it is addressed by, which is also its `Name`.
    key: &'static str,
    /// Its label.
    display_name: &'static str,
    /// The primary kind of value it is (`PropertyType`).
    property_type: &'static str,
    /// The key the connector sends it under, or `None` where the type's source is reached by
    /// no request of the connector's own.
    key_override: Option<&'static str>,
    /// Where in such a request it sits, or `None` for the same reason.
    property_location: Option<&'static str>,
}

/// One row per way the credentials are stated: a registration that declared only the KIND of
/// credential (so the published descriptors answer), a registration that declared the
/// properties itself (so its own declaration answers), and a store reached by a driver of
/// this service's own, which writes no request for a credential to sit in.
const CREDENTIAL_ROWS: &[CredentialRow] = &[
    CredentialRow {
        case: "a registered connector that declared only the kind of credential",
        connection_type: PUBLISHED_TYPE,
        username: Credential {
            key: "USERNAME",
            display_name: "Username",
            property_type: "SECRET",
            key_override: Some("username"),
            property_location: Some("HEADER"),
        },
        password: Credential {
            key: "PASSWORD",
            display_name: "Password",
            property_type: "SECRET",
            key_override: Some("password"),
            property_location: Some("HEADER"),
        },
    },
    CredentialRow {
        case: "a registered connector that declared its credential properties",
        connection_type: DECLARED_TYPE,
        username: Credential {
            key: "ACCOUNT_USER",
            display_name: "Account User",
            property_type: "USER_INPUT",
            key_override: Some("account-user"),
            property_location: Some("QUERY_PARAM"),
        },
        password: Credential {
            key: "ACCOUNT_TOKEN",
            display_name: "Account Token",
            property_type: "SECRET",
            key_override: Some("account-token"),
            property_location: Some("HEADER"),
        },
    },
    CredentialRow {
        case: "a relational engine reached over JDBC",
        connection_type: "MYSQL",
        username: Credential {
            key: "USERNAME",
            display_name: "Username",
            property_type: "SECRET",
            key_override: None,
            property_location: None,
        },
        password: Credential {
            key: "PASSWORD",
            display_name: "Password",
            property_type: "SECRET",
            key_override: None,
            property_location: None,
        },
    },
];

/// The basic credentials are keyed by the keys a create states them under, both halves of the
/// credential are reported as secrets, and where the source is reached by requests the
/// connector writes each credential also reports the key it is sent under and the place it
/// sits in.
#[tokio::test]
async fn the_basic_credentials_are_keyed_as_a_create_states_them() {
    let router = emulator();
    given_registrations(&router).await;

    for row in CREDENTIAL_ROWS {
        let case = row.case;
        let read = describe(&router, row.connection_type).await;
        let credentials = &read["AuthenticationConfiguration"]["BasicAuthenticationProperties"];
        assert_eq!(
            credentials
                .as_object()
                .map(|members| members.keys().map(String::as_str).collect::<BTreeSet<&str>>())
                .unwrap_or_default(),
            [row.username.key, row.password.key]
                .into_iter()
                .collect::<BTreeSet<&str>>(),
            "case {case}: the credentials must be keyed as a create states them, got \
             {credentials}"
        );
        for credential in [&row.username, &row.password] {
            let key = credential.key;
            let descriptor = &credentials[key];
            assert_eq!(
                descriptor.get("Name").and_then(Value::as_str),
                Some(key),
                "case {case}: credential {key} is named by the key it is addressed under, got \
                 {descriptor}"
            );
            assert_eq!(
                descriptor.get("DisplayName").and_then(Value::as_str),
                Some(credential.display_name),
                "case {case}: credential {key} must be labelled from its name, got {descriptor}"
            );
            assert_eq!(
                descriptor.get("PropertyType").and_then(Value::as_str),
                Some(credential.property_type),
                "case {case}: credential {key} must report what kind of value it is, got \
                 {descriptor}"
            );
            assert_eq!(
                string_list(descriptor, "PropertyTypes"),
                vec![credential.property_type.to_string()],
                "case {case}: credential {key} is supplied as that one kind and no other, got \
                 {descriptor}"
            );
            assert_eq!(
                descriptor.get("KeyOverride").and_then(Value::as_str),
                credential.key_override,
                "case {case}: credential {key} must report the key it is sent under, got \
                 {descriptor}"
            );
            assert_eq!(
                descriptor.get("PropertyLocation").and_then(Value::as_str),
                credential.property_location,
                "case {case}: credential {key} must report where it is sent, got {descriptor}"
            );
            assert_eq!(
                descriptor.get("Required").and_then(Value::as_bool),
                Some(true),
                "case {case}: credential {key} must be required, got {descriptor}"
            );
            assert_eq!(
                descriptor.get("Phase").and_then(Value::as_str),
                Some(CONNECTION_CREATION),
                "case {case}: credential {key} is stated when the connection is created, got \
                 {descriptor}"
            );
        }
    }
}

/// One value of a validated property, and whether the published pattern must admit it.
struct FormRow {
    /// What the row is about.
    case: &'static str,
    /// The value matched.
    value: &'static str,
    /// Whether the pattern the read published admits it.
    admitted: bool,
}

/// One row per partition the catalog names, per shape of the account field, per suffix a
/// stored secret's ARN carries — and values no secret ARN is written as.
const SECRET_FORMS: &[FormRow] = &[
    FormRow {
        case: "the commercial partition",
        value: "arn:aws:secretsmanager:us-east-1:000000000000:secret:warehouse-AbCdEf",
        admitted: true,
    },
    FormRow {
        case: "the China partition",
        value: "arn:aws-cn:secretsmanager:cn-north-1:000000000000:secret:warehouse",
        admitted: true,
    },
    FormRow {
        case: "the GovCloud partition",
        value: "arn:aws-us-gov:secretsmanager:us-gov-west-1:000000000000:secret:warehouse",
        admitted: true,
    },
    FormRow {
        case: "a sovereign partition",
        value: "arn:aws-eusc:secretsmanager:eusc-de-east-1:000000000000:secret:warehouse",
        admitted: true,
    },
    FormRow {
        case: "an isolated partition",
        value: "arn:aws-iso-e:secretsmanager:eu-isoe-west-1:000000000000:secret:warehouse",
        admitted: true,
    },
    FormRow {
        case: "an ARN naming no account",
        value: "arn:aws:secretsmanager:us-east-1::secret:warehouse",
        admitted: true,
    },
    FormRow {
        case: "an ARN carrying the stage of the secret",
        value: "arn:aws:secretsmanager:us-east-1:000000000000:secret:warehouse/AWSCURRENT",
        admitted: true,
    },
    FormRow {
        case: "the ARN of another service's resource",
        value: "arn:aws:s3:::warehouse",
        admitted: false,
    },
    FormRow {
        case: "an ARN in no partition the catalog names",
        value: "arn:aws-nowhere:secretsmanager:us-east-1:000000000000:secret:warehouse",
        admitted: false,
    },
    FormRow {
        case: "the bare name of a secret",
        value: "warehouse",
        admitted: false,
    },
];

/// What the catalog states a value whose form is an ARN must be: one requirement for every
/// ARN-valued property of the document.
const ARN_VALIDATION_DESCRIPTION: &str = "Entry must be in IAM ARN format";

/// One row per partition the catalog names and per shape of the account field of a role's
/// ARN, and values no role ARN is written as.
const ROLE_FORMS: &[FormRow] = &[
    FormRow {
        case: "a role of the commercial partition",
        value: "arn:aws:iam::000000000000:role/GlueConnectorRole",
        admitted: true,
    },
    FormRow {
        case: "a role of the China partition",
        value: "arn:aws-cn:iam::000000000000:role/GlueConnectorRole",
        admitted: true,
    },
    FormRow {
        case: "a role carrying a path",
        value: "arn:aws:iam::000000000000:role/service-role/GlueConnectorRole",
        admitted: true,
    },
    FormRow {
        case: "a role ARN naming no account",
        value: "arn:aws:iam:::role/GlueConnectorRole",
        admitted: true,
    },
    FormRow {
        // The published form is the form of an IAM ARN, not of a role ARN alone: the
        // resource type is a field of the form like the region and the account are.
        case: "the ARN of another IAM resource of the account",
        value: "arn:aws:iam::000000000000:user/analyst",
        admitted: true,
    },
    FormRow {
        case: "an IAM ARN carrying a stated region field",
        value: "arn:aws:iam:us-east-1:000000000000:role/GlueConnectorRole",
        admitted: true,
    },
    FormRow {
        case: "an ARN in no partition the catalog names",
        value: "arn:aws-nowhere:iam::000000000000:role/GlueConnectorRole",
        admitted: false,
    },
    FormRow {
        case: "the ARN of another service's resource",
        value: "arn:aws:s3:::warehouse",
        admitted: false,
    },
    FormRow {
        case: "the bare name of a role",
        value: "GlueConnectorRole",
        admitted: false,
    },
];

/// One row per scheme and form a base URL is written in, and values no endpoint address is
/// written as.
const BASE_URL_FORMS: &[FormRow] = &[
    FormRow {
        case: "an endpoint reached over HTTPS",
        value: "https://orders.example.invalid",
        admitted: true,
    },
    FormRow {
        case: "an endpoint with a port and a path",
        value: "https://orders.example.invalid:8443/api/v2",
        admitted: true,
    },
    FormRow {
        case: "an endpoint whose host carries a connector's own placeholder",
        value: "https://{tenant}.orders.example.invalid/api",
        admitted: true,
    },
    FormRow {
        case: "an endpoint on a port no HTTPS endpoint is served on",
        value: "https://orders.example.invalid:8080",
        admitted: false,
    },
    FormRow {
        case: "an address carrying credentials of its own",
        value: "https://analyst:secret@orders.example.invalid",
        admitted: false,
    },
    FormRow {
        case: "an address carrying a line break",
        value: "https://orders.example.invalid/api\r\nHost: elsewhere.invalid",
        admitted: false,
    },
    FormRow {
        case: "an endpoint reached in the clear",
        value: "http://orders.example.invalid",
        admitted: false,
    },
    FormRow {
        case: "a bare host name",
        value: "orders.example.invalid",
        admitted: false,
    },
    FormRow {
        case: "an address carrying a space",
        value: "https://orders example.invalid",
        admitted: false,
    },
];

/// A property whose value has a FORM publishes the pattern that form is, and that pattern
/// admits exactly the values written in it: the secret a connection's credentials may be held
/// in, the role it is reached as, and the base URL a REST-reached connector is created with.
///
/// The pattern is read off the answer and the rows are matched against it, so what is
/// asserted is the published form rather than a copy of it kept here.
#[tokio::test]
async fn a_validated_propertys_pattern_admits_the_values_written_in_that_form() {
    let router = emulator();
    given_registrations(&router).await;
    let read = describe(&router, PUBLISHED_TYPE).await;

    for (case, descriptor, description, rows) in [
        (
            "the secret the credentials may be held in",
            &read["AuthenticationConfiguration"]["SecretArn"],
            Some(ARN_VALIDATION_DESCRIPTION),
            SECRET_FORMS,
        ),
        (
            "the role the source is reached as",
            &read["ConnectionProperties"]["ROLE_ARN"],
            Some(ARN_VALIDATION_DESCRIPTION),
            ROLE_FORMS,
        ),
        (
            "the base URL the connector is reached at",
            &read["ConnectionProperties"]["URL"],
            Some("Entry must be in valid url format"),
            BASE_URL_FORMS,
        ),
    ] {
        let validations = descriptor
            .get("Validations")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            validations.len(),
            1,
            "case {case}: the value has one form to satisfy, got {descriptor}"
        );
        let validation = &validations[0];
        assert_eq!(
            validation.get("ValidationType").and_then(Value::as_str),
            Some("REGEX"),
            "case {case}: the value is matched against a pattern, got {validation}"
        );
        assert_eq!(
            validation.get("Description").and_then(Value::as_str),
            description,
            "case {case}: the validation must state what it requires of the value, got \
             {validation}"
        );
        let patterns = string_list(validation, "Patterns");
        assert_eq!(
            patterns.len(),
            1,
            "case {case}: the form is one pattern, got {validation}"
        );
        let pattern = Regex::new(&patterns[0]).unwrap_or_else(|error| {
            panic!("case {case}: the published pattern must be a pattern, got {patterns:?} ({error})")
        });
        for row in rows {
            let value = row.value;
            assert_eq!(
                pattern.is_match(value),
                row.admitted,
                "case {case}/{}: the published pattern {:?} must {} {value:?}",
                row.case,
                patterns[0],
                if row.admitted { "admit" } else { "reject" }
            );
        }
    }
}

/// Every brief the listing reports, keyed by the connection type it is about: the listing
/// pages, so the pages are walked to exhaustion rather than asked for one page and trusted.
async fn briefs_of(router: &MultiServiceRouter) -> std::collections::BTreeMap<String, Value> {
    let mut briefs = std::collections::BTreeMap::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = json!({});
        if let Some(token) = &token {
            request["NextToken"] = json!(token);
        }
        let page = ok(router, "ListConnectionTypes", &request).await;
        for brief in page["ConnectionTypes"].as_array().cloned().unwrap_or_default() {
            let Some(connection_type) = brief["ConnectionType"].as_str() else {
                continue;
            };
            briefs.insert(connection_type.to_string(), brief.clone());
        }
        token = page["NextToken"].as_str().map(str::to_string);
        if token.is_none() {
            return briefs;
        }
    }
}

/// A read of a connection type an account REGISTERED reports one flag the catalog publishes
/// for no type of its own: whether the connector retrieves the resources of its source, which
/// the registration's own REST configuration is what states. A connector the service SHIPS is
/// published with the catalog's flags alone, so its read and its brief carry the same
/// capability document. Every other capability member the brief and the read report is the
/// same member with the same value.
///
/// The rows are the registered connectors of this suite and the kinds of connector the service
/// ships, which is what the rule divides.
#[tokio::test]
async fn only_a_registered_connector_reports_the_resource_retrieval_flag() {
    let router = emulator();
    given_registrations(&router).await;
    let briefs = briefs_of(&router).await;

    let rows = [PUBLISHED_TYPE, DECLARED_TYPE, "ADOBEANALYTICS", "MYSQL", "NETWORK"];
    for connection_type in rows {
        let case = connection_type;
        let registered = connection_type.starts_with(CUSTOM_PREFIX);
        let read = describe(&router, connection_type).await;
        let capabilities = read
            .get("Capabilities")
            .unwrap_or_else(|| panic!("case {case}: a read must report capabilities, got {read}"));
        assert_eq!(
            capabilities.get(READ_ONLY_CAPABILITY).and_then(Value::as_bool),
            registered.then_some(false),
            "case {case}: {READ_ONLY_CAPABILITY} is reported for a registered connector and \
             for no other, got {capabilities}"
        );
        // Every row is a type the listing reports, so each comparison below really happens:
        // the listing reports one brief per type the service serves.
        let brief = briefs.get(connection_type).unwrap_or_else(|| {
            panic!(
                "case {case}: the listing must report a brief for every type it serves, got \
                 {:?}",
                briefs.keys().collect::<Vec<&String>>()
            )
        });
        let listed_capabilities = &brief["Capabilities"];
        assert!(
            listed_capabilities.get(READ_ONLY_CAPABILITY).is_none(),
            "case {case}: a brief must not report {READ_ONLY_CAPABILITY}, got \
             {listed_capabilities}"
        );
        let mut without = capabilities.clone();
        if let Some(members) = without.as_object_mut() {
            members.remove(READ_ONLY_CAPABILITY);
        }
        assert_eq!(
            listed_capabilities, &without,
            "case {case}: every other capability member must agree with the read, got \
             {listed_capabilities}"
        );
    }
}

/// A type an account registered is categorised by the protocol its registration declared,
/// where a connector the service ships is categorised by the catalog's own record of what
/// kind of source it reaches.
///
/// The rows are the registered types of this suite and the kinds of shipped connector, so the
/// two sources of a category are read side by side.
#[tokio::test]
async fn a_registered_types_category_is_the_protocol_it_declared() {
    let router = emulator();
    given_registrations(&router).await;

    for (case, connection_type, category) in [
        ("a registered REST connector", PUBLISHED_TYPE, INTEGRATION_TYPE),
        ("another registered REST connector", DECLARED_TYPE, INTEGRATION_TYPE),
        ("a shipped SaaS connector", "ADOBEANALYTICS", "SAAS"),
        ("a shipped relational engine", "MYSQL", "DATABASE"),
        ("a shipped VPC path", "NETWORK", "NETWORK"),
    ] {
        let read = describe(&router, connection_type).await;
        assert!(
            connection_type.starts_with(CUSTOM_PREFIX) == (category == INTEGRATION_TYPE),
            "case {case}: the row must read a registered type exactly when it expects the \
             registered category"
        );
        assert_eq!(
            string_list(&read, "Categories"),
            vec![category.to_string()],
            "case {case}: the categories must be the ones published for the type, got {read}"
        );
    }
}

/// Every nested structure of the document a read answers carries its own Smithy shape name as
/// the awsJson1.1 type discriminator, so a client that dispatches on the tag can identify
/// every entry of it — the declaration a registration stated included.
///
/// The rows are the structures of the document: the capabilities, the credential
/// configuration, the REST configuration only a registered type carries, the declaration it
/// was registered with, and a property of each descriptor map.
#[tokio::test]
async fn every_structure_of_the_document_carries_its_shape_tag() {
    let router = emulator();
    given_registrations(&router).await;
    let read = describe(&router, PUBLISHED_TYPE).await;

    for (member, tag) in [
        ("Capabilities", "Capabilities"),
        ("AuthenticationConfiguration", "AuthConfiguration"),
        ("RestConfiguration", "RestConfiguration"),
        (
            "ConnectorAuthenticationConfiguration",
            "ConnectorAuthenticationConfiguration",
        ),
    ] {
        assert_eq!(
            read[member].get("__type").and_then(Value::as_str),
            Some(tag),
            "case {member}: the structure must carry its own shape name, got {}",
            read[member]
        );
    }
    for (member, key) in [
        ("ConnectionProperties", "URL"),
        ("ConnectionOptions", "ENTITY_NAME"),
        ("PhysicalConnectionRequirements", "SubnetId"),
    ] {
        let descriptor = &read[member][key];
        assert_eq!(
            descriptor.get("__type").and_then(Value::as_str),
            Some("Property"),
            "case {member}.{key}: a descriptor must carry its own shape name, got {descriptor}"
        );
    }
}
