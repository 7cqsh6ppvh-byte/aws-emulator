// SPDX-License-Identifier: CC0-1.0

//! Which COMPUTE ENVIRONMENTS a connection type is reported usable from.
//!
//! RULE under test: a data source read through its VENDOR'S OWN REST API is reached by the
//! Spark connector Glue ships for it, so the Spark runtime is the only compute environment
//! such a type supports — wherever the service states a type's environments, which is
//! `DescribeConnectionType`'s `Capabilities$SupportedComputeEnvironments` and the one
//! configuration per environment it answers in `ComputeEnvironmentConfigurations`, and the
//! same `Capabilities` document inside a `ListConnectionTypes` brief. It holds for a
//! connector the service ships for a SaaS source and for a REST integration this account
//! registered alike — a registration declares no compute environment, so a read of it may
//! report no environment beyond the one its integration is run in. A type reached any other
//! way is unaffected: a JDBC engine is still usable from the Python shell, and one queryable
//! through a federated catalog from Athena.
//!
//! The members this suite reads are the modelled ones
//! (`smithy_query(query="shape",shape="Capabilities,ComputeEnvironmentConfiguration")`:
//! `SupportedComputeEnvironments` targets `ComputeEnvironments`, and each
//! `ComputeEnvironmentConfiguration` carries its own `ComputeEnvironment`), and the
//! environment names are the values of the modelled `ComputeEnvironment` enum (`SPARK`,
//! `PYTHON`, `ATHENA`).
//!
//! The rows differ along what the rule generalises over: the way the type reaches its source
//! (a REST source, a JDBC engine, a relational engine, a document store, a record stream, a
//! VPC path, a view validation), which credentials the type takes (OAuth2, basic, a vendor
//! API token), whether the type is one the service ships or one this account registered, and
//! — for the registered rows — how many authentication types and request parameters the
//! registration declares. None of the shipped rows is the type the issue cited.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, ok};

/// The largest page `ListConnectionTypes` serves (`MaxResults`, range 1..100).
const MAX_PAGE_SIZE: i64 = 100;

/// The environments a REST-reached type supports: the Spark runtime alone.
const SPARK_ONLY: &[&str] = &["SPARK"];

/// Read one connection type's options.
async fn describe(router: &MultiServiceRouter, connection_type: &str) -> Value {
    let (status, body) = call(
        router,
        "DescribeConnectionType",
        &json!({ "ConnectionType": connection_type }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {connection_type}: the read must answer 200, got {status} with {body}"
    );
    body
}

/// The brief the whole listing reports for `connection_type`, which must be there exactly
/// once.
async fn brief_of(router: &MultiServiceRouter, connection_type: &str) -> Value {
    let mut found: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = json!({ "MaxResults": MAX_PAGE_SIZE });
        if let Some(cursor) = &token {
            request["NextToken"] = json!(cursor);
        }
        let page = ok(router, "ListConnectionTypes", &request).await;
        let briefs: Vec<Value> = page
            .get("ConnectionTypes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        found.extend(briefs.into_iter().filter(|brief| {
            brief.get("ConnectionType").and_then(Value::as_str) == Some(connection_type)
        }));
        token = page
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        found.len(),
        1,
        "case {connection_type}: the listing must report this type exactly once, got {found:?}"
    );
    found.remove(0)
}

/// The strings of a list member, or an empty list where the member is absent.
fn list_of(body: &Value, member: &str) -> Vec<String> {
    body.get(member)
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .map(|value| value.as_str().unwrap_or("<not a string>").to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The environments a read of `connection_type` reports, and the environments it answers a
/// configuration for: the two must be the same set, since a configuration is "an object
/// containing configuration for a compute environment … returned by the
/// `DescribeConnectionType` API" and there is one per supported environment.
async fn environments_of(router: &MultiServiceRouter, connection_type: &str) -> (Vec<String>, Vec<String>) {
    let read = describe(router, connection_type).await;
    let supported = list_of(&read["Capabilities"], "SupportedComputeEnvironments");
    let mut configured: Vec<String> = read
        .get("ComputeEnvironmentConfigurations")
        .and_then(Value::as_object)
        .map(|configurations| {
            configurations
                .iter()
                .map(|(key, configuration)| {
                    // The configuration's own `ComputeEnvironment` must agree with the key it
                    // is answered under, so a read cannot announce an environment under one
                    // name and configure another.
                    assert_eq!(
                        configuration.get("ComputeEnvironment").and_then(Value::as_str),
                        Some(key.as_str()),
                        "case {connection_type}: the configuration under {key} must be that \
                         environment's own, got {configuration}"
                    );
                    key.clone()
                })
                .collect()
        })
        .unwrap_or_default();
    configured.sort();
    (supported, configured)
}

/// One row: a connection type, and the environments it is usable from.
struct Row {
    /// The type read, which also names the case.
    connection_type: &'static str,
    /// The environments the read must report, in the order the service states them.
    environments: &'static [&'static str],
}

/// One row per way of reaching a data source, with three REST-reached types — none of them
/// the one the issue cited — beside the types reached otherwise.
const ROWS: &[Row] = &[
    // REST-reached sources, differing in the credentials their vendors take: OAuth2 alone,
    // basic or OAuth2, and a vendor API token.
    Row {
        connection_type: "ZENDESK",
        environments: SPARK_ONLY,
    },
    Row {
        connection_type: "SLACK",
        environments: SPARK_ONLY,
    },
    Row {
        connection_type: "DATADOG",
        environments: SPARK_ONLY,
    },
    // Reached otherwise: a JDBC URL, a relational engine, a document store, a record stream,
    // a VPC path and a view validation.
    Row {
        connection_type: "JDBC",
        environments: &["SPARK", "PYTHON"],
    },
    Row {
        connection_type: "ORACLE",
        environments: &["SPARK", "PYTHON", "ATHENA"],
    },
    Row {
        connection_type: "MONGODB",
        environments: SPARK_ONLY,
    },
    Row {
        connection_type: "KAFKA",
        environments: SPARK_ONLY,
    },
    Row {
        connection_type: "NETWORK",
        environments: &["SPARK", "PYTHON"],
    },
    Row {
        connection_type: "VIEW_VALIDATION_ATHENA",
        environments: &["ATHENA"],
    },
];

/// A read of a connection type reports the environments the way it reaches its source is
/// usable from — the Spark runtime alone for a source read through its own REST API — and one
/// configuration per reported environment and no other.
#[tokio::test]
async fn a_read_reports_the_environments_the_type_is_usable_from() {
    let router = emulator();

    for row in ROWS {
        let case = row.connection_type;
        let (supported, configured) = environments_of(&router, case).await;
        assert_eq!(
            supported, row.environments,
            "case {case}: expected the compute environments {expected:?}, got {supported:?}",
            expected = row.environments,
        );
        let mut expected_configured: Vec<String> =
            row.environments.iter().map(|name| (*name).to_string()).collect();
        expected_configured.sort();
        assert_eq!(
            configured, expected_configured,
            "case {case}: expected a configuration for exactly {expected_configured:?}, got \
             {configured:?}"
        );
    }
}

/// A listing's brief reports the same environments as a read of that same type: the two are
/// composed from one summary, so neither can announce an environment the other does not.
#[tokio::test]
async fn a_brief_reports_the_environments_the_read_reports() {
    let router = emulator();

    for row in ROWS {
        let case = row.connection_type;
        let brief = brief_of(&router, case).await;
        let listed = list_of(&brief["Capabilities"], "SupportedComputeEnvironments");
        assert_eq!(
            listed, row.environments,
            "case {case}: the brief must report {expected:?}, got {listed:?}",
            expected = row.environments,
        );
    }
}

/// One registration row: the name the type is registered under and the authentication types
/// and request parameters its registration declares.
struct Registered {
    /// What the row is about, named in every assertion it makes.
    case: &'static str,
    /// The name the type is registered under ("must be prefixed with "REST-"" —
    /// `RegisterConnectionTypeRequest$ConnectionType`).
    connection_type: &'static str,
    /// The authentication types the connector accepts.
    authentication_types: &'static [&'static str],
    /// The additional request parameters a connection of it is created with, beside its base
    /// URL.
    parameters: &'static [&'static str],
}

/// The registration one row makes: the smallest request the model admits, with the members
/// the row varies.
fn registration(row: &Registered) -> Value {
    let mut connection_properties = json!({
        "Url": { "Name": "ENDPOINT", "Required": true, "PropertyType": "USER_INPUT" },
    });
    if !row.parameters.is_empty() {
        connection_properties["AdditionalRequestParameters"] = Value::Array(
            row.parameters
                .iter()
                .map(|name| {
                    json!({ "Name": name, "Required": false, "PropertyType": "USER_INPUT" })
                })
                .collect(),
        );
    }

    let mut authentication = json!({ "AuthenticationTypes": row.authentication_types });
    if row.authentication_types.contains(&"BASIC") {
        authentication["BasicAuthenticationProperties"] = json!({
            "Username": { "Name": "USERNAME", "Required": true, "PropertyType": "USER_INPUT" },
            "Password": { "Name": "PASSWORD", "Required": true, "PropertyType": "SECRET" },
        });
    }
    if row.authentication_types.contains(&"CUSTOM") {
        authentication["CustomAuthenticationProperties"] = json!({
            "AuthenticationParameters": [
                { "Name": "apiKey", "Required": true, "PropertyType": "SECRET" },
            ],
        });
    }

    json!({
        "ConnectionType": row.connection_type,
        "IntegrationType": "REST",
        "ConnectionProperties": connection_properties,
        "ConnectorAuthenticationConfiguration": authentication,
        "RestConfiguration": {
            "GlobalSourceConfiguration": {
                "RequestMethod": "GET",
                "RequestPath": "/v1",
                "ResponseConfiguration": { "ResultPath": "$.records" },
            },
        },
    })
}

/// The rows differ in how many authentication types a registration declares (one, two, none
/// at all) and how many request parameters it carries.
const REGISTERED_ROWS: &[Registered] = &[
    Registered {
        case: "basic authentication, no extra parameter",
        connection_type: "REST-ledger",
        authentication_types: &["BASIC"],
        parameters: &[],
    },
    Registered {
        case: "two authentication kinds and two parameters",
        connection_type: "REST-inventory",
        authentication_types: &["BASIC", "CUSTOM"],
        parameters: &["ENDPOINT_TYPE", "INSTANCE_ID"],
    },
    Registered {
        case: "no authentication type at all",
        connection_type: "REST-open-feed",
        authentication_types: &[],
        parameters: &["ENDPOINT_TYPE"],
    },
];

/// A read of a type this account REGISTERED reports the one environment its REST integration
/// is run in and no other: the registration declares none, so none may be invented for it.
#[tokio::test]
async fn a_registered_type_is_usable_from_the_one_environment_its_integration_runs_in() {
    let router = emulator();

    for row in REGISTERED_ROWS {
        let case = row.case;
        ok(&router, "RegisterConnectionType", &registration(row)).await;

        let (supported, configured) = environments_of(&router, row.connection_type).await;
        assert_eq!(
            supported, SPARK_ONLY,
            "case {case}: expected the compute environments {SPARK_ONLY:?}, got {supported:?}"
        );
        assert_eq!(
            configured, SPARK_ONLY,
            "case {case}: expected a configuration for exactly {SPARK_ONLY:?}, got {configured:?}"
        );

        // The same document inside the listing's brief, so the two surfaces cannot disagree
        // about a registered type either.
        let brief = brief_of(&router, row.connection_type).await;
        let listed = list_of(&brief["Capabilities"], "SupportedComputeEnvironments");
        assert_eq!(
            listed, SPARK_ONLY,
            "case {case}: the brief must report {SPARK_ONLY:?}, got {listed:?}"
        );
    }
}
