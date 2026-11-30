// SPDX-License-Identifier: CC0-1.0

//! The URL properties of a connector profile's configuration, end to end over HTTP.
//!
//! RULE: a connector profile's connector-specific properties carry the ADDRESS of the application
//! instance the profile is for — the `instanceUrl` of a ServiceNow, Zendesk, Salesforce or Pardot
//! instance, the `applicationHostUrl` of a SAPOData one, the `tokenUrl`/`authCodeUrl` an OAuth
//! flow is run against, the `databaseUrl` of an Amazon Redshift cluster. AppFlow reaches that
//! address itself while it defines the profile, so a value that names no host it could reach is
//! refused as a defect in the request: 400 `ValidationException`, "Invalid inputs: <value> has an
//! invalid character for <member>", with nothing stored — the create leaves no profile for
//! `DescribeConnectorProfiles` to report, and the update leaves the configuration in force.
//!
//! A host AppFlow could not reach is decided without asking the network anything, which is the
//! only way this emulator can decide it: a value carrying no host at all, a name under one of the
//! top-level domains the root zone never delegates (RFC 6761 §6 — `invalid`, `test`, `example`),
//! and a name that stands for the resolving machine's own loopback interface. Every other host is
//! accepted: nothing here can establish anything about somebody's own zone.
//!
//! The rows below span what the rule generalises over: the member, the connector type that
//! declares it, the reserved domain, the spelling of the host (case, trailing dot, userinfo, port,
//! path and query), the URL form (an http URL and a JDBC one) and the place the member sits in
//! (the connector's own properties and the OAuth properties nested inside them).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::connector_profiles::{appflow_with_iam, described_one, CREATE, UPDATE};
use crate::flow_lifecycle::{call, REGION};

/// The URI `DescribeConnectorProfiles` is bound to, as this service's model binds it.
const DESCRIBE: &str = "/describe-connector-profiles";

/// A host of the form the ServiceNow connector documents, which is a host nothing here
/// establishes anything about — so a profile naming it is accepted.
const SERVICENOW_HOST: &str = "https://dev12345.service-now.com";

/// One case: the connector type, the connector-specific properties, and the refusal the request
/// is answered with — `None` for a configuration AppFlow accepts.
struct Case {
    /// What the row is about, named in every assertion it makes.
    case: &'static str,
    /// The `connectorType` the properties belong to.
    connector_type: &'static str,
    /// The `connectorProfileProperties` of the request.
    properties: Value,
    /// The member whose value is refused and the value itself, or `None` when the configuration
    /// is accepted.
    refused: Option<(&'static str, &'static str)>,
}

/// The SAPOData properties around `application_host_url`, with the OAuth properties `o_auth`
/// nested inside them when the case states any: `portNumber`, `clientNumber` and
/// `applicationServicePath` are required members of the shape and are what any SAPOData profile
/// carries.
fn sapo_data(application_host_url: &str, o_auth: Option<Value>) -> Value {
    let mut properties = json!({
        "applicationHostUrl": application_host_url,
        "applicationServicePath": "/sap/opu/odata/iwfnd/catalogservice;v=2",
        "portNumber": 443,
        "clientNumber": "100",
    });
    if let Some(o_auth) = o_auth {
        properties["oAuthProperties"] = o_auth;
    }
    json!({ "SAPOData": properties })
}

/// The OAuth properties of a SAPOData profile: the two endpoints and the scopes the shape
/// requires.
fn o_auth_properties(token_url: &str, auth_code_url: &str) -> Value {
    json!({
        "tokenUrl": token_url,
        "authCodeUrl": auth_code_url,
        "oAuthScopes": ["read"],
    })
}

/// Every case the rule covers.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a ServiceNow instance host the connector documents",
            connector_type: "Servicenow",
            properties: json!({ "ServiceNow": { "instanceUrl": SERVICENOW_HOST } }),
            refused: None,
        },
        Case {
            case: "a host under the reserved invalid domain",
            connector_type: "Servicenow",
            properties: json!({ "ServiceNow": { "instanceUrl": "https://probe-instance.invalid" } }),
            refused: Some(("instanceUrl", "https://probe-instance.invalid")),
        },
        Case {
            // The second entry of the reserved catalog, which the citing issue did not name.
            case: "a host under the reserved test domain",
            connector_type: "Servicenow",
            properties: json!({ "ServiceNow": { "instanceUrl": "https://probe-instance.test" } }),
            refused: Some(("instanceUrl", "https://probe-instance.test")),
        },
        Case {
            // The third entry of the same catalog.
            case: "a host under the reserved example domain",
            connector_type: "Servicenow",
            properties: json!({ "ServiceNow": { "instanceUrl": "https://probe-instance.example" } }),
            refused: Some(("instanceUrl", "https://probe-instance.example")),
        },
        Case {
            case: "the same reserved host spelled in upper case",
            connector_type: "Servicenow",
            properties: json!({ "ServiceNow": { "instanceUrl": "https://PROBE-INSTANCE.INVALID" } }),
            refused: Some(("instanceUrl", "https://PROBE-INSTANCE.INVALID")),
        },
        Case {
            case: "the same reserved host fully qualified",
            connector_type: "Servicenow",
            properties: json!({ "ServiceNow": { "instanceUrl": "https://probe-instance.invalid." } }),
            refused: Some(("instanceUrl", "https://probe-instance.invalid.")),
        },
        Case {
            case: "a reserved host behind userinfo and a port with a path and query",
            connector_type: "Servicenow",
            properties: json!({
                "ServiceNow": { "instanceUrl": "https://user@probe-instance.invalid:8443/api?v=2" },
            }),
            refused: Some((
                "instanceUrl",
                "https://user@probe-instance.invalid:8443/api?v=2",
            )),
        },
        Case {
            case: "a host that names the loopback interface by name",
            connector_type: "Servicenow",
            properties: json!({ "ServiceNow": { "instanceUrl": "https://localhost:8080" } }),
            refused: Some(("instanceUrl", "https://localhost:8080")),
        },
        Case {
            case: "a host that names the loopback interface by address",
            connector_type: "Servicenow",
            properties: json!({ "ServiceNow": { "instanceUrl": "https://127.0.0.1" } }),
            refused: Some(("instanceUrl", "https://127.0.0.1")),
        },
        Case {
            case: "a value that carries no host at all",
            connector_type: "Servicenow",
            properties: json!({ "ServiceNow": { "instanceUrl": "https://" } }),
            refused: Some(("instanceUrl", "https://")),
        },
        Case {
            // The reserved name is a LABEL here, under a domain the root zone does delegate, so
            // the host is one nothing establishes anything about.
            case: "a delegated host carrying a reserved name as a label",
            connector_type: "Servicenow",
            properties: json!({ "ServiceNow": { "instanceUrl": "https://invalid.example.com" } }),
            refused: None,
        },
        Case {
            case: "the same member of another connector, accepted",
            connector_type: "Zendesk",
            properties: json!({ "Zendesk": { "instanceUrl": "https://support.zendesk.com" } }),
            refused: None,
        },
        Case {
            case: "the same member of another connector, refused",
            connector_type: "Zendesk",
            properties: json!({ "Zendesk": { "instanceUrl": "https://support.invalid" } }),
            refused: Some(("instanceUrl", "https://support.invalid")),
        },
        Case {
            case: "an optional instance URL the request does state",
            connector_type: "Pardot",
            properties: json!({ "Pardot": { "instanceUrl": "https://pi.invalid" } }),
            refused: Some(("instanceUrl", "https://pi.invalid")),
        },
        Case {
            case: "an optional instance URL the request omits",
            connector_type: "Pardot",
            properties: json!({ "Pardot": { "isSandboxEnvironment": true } }),
            refused: None,
        },
        Case {
            case: "a SAPOData application host",
            connector_type: "SAPOData",
            properties: sapo_data("https://sap.invalid", None),
            refused: Some(("applicationHostUrl", "https://sap.invalid")),
        },
        Case {
            case: "an OAuth token endpoint nested in the connector's properties",
            connector_type: "SAPOData",
            properties: sapo_data(
                "https://sap.example.com",
                Some(o_auth_properties(
                    "https://auth.invalid/token",
                    "https://auth.example.com/code",
                )),
            ),
            refused: Some(("tokenUrl", "https://auth.invalid/token")),
        },
        Case {
            case: "an OAuth authorization-code endpoint nested in the same properties",
            connector_type: "SAPOData",
            properties: sapo_data(
                "https://sap.example.com",
                Some(o_auth_properties(
                    "https://auth.example.com/token",
                    "https://auth.invalid/code",
                )),
            ),
            refused: Some(("authCodeUrl", "https://auth.invalid/code")),
        },
        Case {
            case: "a SAPOData configuration whose three URLs are all delegated hosts",
            connector_type: "SAPOData",
            properties: sapo_data(
                "https://sap.example.com",
                Some(o_auth_properties(
                    "https://auth.example.com/token",
                    "https://auth.example.com/code",
                )),
            ),
            refused: None,
        },
        Case {
            case: "the OAuth 2.0 token endpoint of a custom connector",
            connector_type: "CustomConnector",
            properties: json!({
                "CustomConnector": {
                    "profileProperties": { "region": "eu-west-1" },
                    "oAuth2Properties": {
                        "tokenUrl": "https://tokens.invalid/oauth2",
                        "oAuth2GrantType": "CLIENT_CREDENTIALS",
                    },
                },
            }),
            refused: Some(("tokenUrl", "https://tokens.invalid/oauth2")),
        },
        Case {
            case: "a JDBC database URL",
            connector_type: "Redshift",
            properties: json!({
                "Redshift": {
                    "bucketName": "redshift-staging",
                    "roleArn": format!("arn:aws:iam::000000000000:role/redshift-s3-{REGION}"),
                    "databaseUrl": "jdbc:redshift://warehouse.invalid:5439/dev",
                    "databaseName": "dev",
                },
            }),
            refused: Some(("databaseUrl", "jdbc:redshift://warehouse.invalid:5439/dev")),
        },
        Case {
            case: "the same JDBC URL against a delegated host",
            connector_type: "Redshift",
            properties: json!({
                "Redshift": {
                    "bucketName": "redshift-staging",
                    "roleArn": format!("arn:aws:iam::000000000000:role/redshift-s3-{REGION}"),
                    "databaseUrl": "jdbc:redshift://warehouse.example.com:5439/dev",
                    "databaseName": "dev",
                },
            }),
            refused: None,
        },
    ]
}

/// The message AppFlow refuses `value` stated under `member` with.
fn refusal(value: &str, member: &str) -> String {
    format!("Invalid inputs: {value} has an invalid character for {member}")
}

/// The profiles the account holds, as `DescribeConnectorProfiles` reports them with no filter at
/// all — the whole inventory a client reconciling its desired state reads.
async fn whole_inventory(router: &MultiServiceRouter) -> Vec<Value> {
    let answer = call(router, DESCRIBE, &json!({})).await;
    assert!(
        answer.is_ok(),
        "expected DescribeConnectorProfiles to succeed, got {} {:?}",
        answer.status,
        answer.body
    );
    answer
        .get("connectorProfileDetails")
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// RULE: a create whose configuration states a URL naming no host AppFlow could reach is answered
/// 400 `ValidationException` naming the member and the value, and stores nothing; every other
/// configuration is stored and read back.
#[tokio::test]
async fn a_create_is_refused_for_a_url_naming_no_reachable_host() {
    let (router, _engine) = appflow_with_iam();
    for (index, Case {
        case,
        connector_type,
        properties,
        refused,
    }) in cases().into_iter().enumerate()
    {
        // One name per row, so a row's own answer is what the read reports.
        let name = format!("profile-{index}");
        let answer = call(
            &router,
            CREATE,
            &json!({
                "connectorProfileName": name,
                "connectorType": connector_type,
                "connectionMode": "Public",
                "connectorProfileConfig": { "connectorProfileProperties": properties },
            }),
        )
        .await;
        match refused {
            Some((member, value)) => {
                assert_eq!(
                    answer.status, 400,
                    "case {case:?}: expected status 400, got {} {:?}",
                    answer.status, answer.body
                );
                assert_eq!(
                    answer.error, "ValidationException",
                    "case {case:?}: expected the error type ValidationException, got {:?}",
                    answer.error
                );
                assert_eq!(
                    answer.string("message"),
                    refusal(value, member),
                    "case {case:?}: expected the refusal naming {member:?}, got {:?}",
                    answer.body
                );
                let stored = described_one(&router, &name).await;
                assert!(
                    stored.is_none(),
                    "case {case:?}: expected no profile to be stored, got {stored:?}"
                );
            }
            None => {
                assert!(
                    answer.is_ok(),
                    "case {case:?}: expected the configuration to be accepted, got {} {:?}",
                    answer.status,
                    answer.body
                );
                let stored = described_one(&router, &name)
                    .await
                    .unwrap_or_else(|| panic!("case {case:?}: the created profile is reported"));
                assert_eq!(
                    stored.get("connectorProfileArn").and_then(Value::as_str),
                    Some(answer.string("connectorProfileArn")),
                    "case {case:?}: expected the ARN the create answered, got {stored:?}"
                );
                assert_eq!(
                    stored.get("connectorType").and_then(Value::as_str),
                    Some(connector_type),
                    "case {case:?}: expected the declared connector type, got {stored:?}"
                );
            }
        }
    }
}

/// RULE, the state half of it: the account's inventory holds exactly the profiles whose
/// configuration was accepted — a refused create leaves nothing behind for a later read to find.
#[tokio::test]
async fn a_refused_create_leaves_the_account_inventory_empty() {
    let (router, _engine) = appflow_with_iam();
    let answer = call(
        &router,
        CREATE,
        &json!({
            "connectorProfileName": "servicenow-probe",
            "connectorType": "Servicenow",
            "connectionMode": "Public",
            "connectorProfileConfig": {
                "connectorProfileProperties": {
                    "ServiceNow": { "instanceUrl": "https://probe-instance.invalid" },
                },
                "connectorProfileCredentials": {
                    "ServiceNow": { "username": "probe", "password": "not-a-real-password" },
                },
            },
        }),
    )
    .await;
    assert_eq!(
        answer.status, 400,
        "case refused create: expected status 400, got {} {:?}",
        answer.status, answer.body
    );
    let inventory = whole_inventory(&router).await;
    assert!(
        inventory.is_empty(),
        "case refused create: expected the account to hold no profile, got {inventory:?}"
    );

    // The same name is free afterwards, because the refused create reserved nothing.
    let accepted = call(
        &router,
        CREATE,
        &json!({
            "connectorProfileName": "servicenow-probe",
            "connectorType": "Servicenow",
            "connectionMode": "Public",
            "connectorProfileConfig": {
                "connectorProfileProperties": { "ServiceNow": { "instanceUrl": SERVICENOW_HOST } },
            },
        }),
    )
    .await;
    assert!(
        accepted.is_ok(),
        "case accepted create: expected the name to be free, got {} {:?}",
        accepted.status,
        accepted.body
    );
    let inventory = whole_inventory(&router).await;
    assert_eq!(
        inventory.len(),
        1,
        "case accepted create: expected the one accepted profile, got {inventory:?}"
    );
}

/// RULE, applied to the other operation that stores a configuration: an update stating a URL
/// naming no host AppFlow could reach is refused the same way, and the configuration in force is
/// left exactly as it was.
#[tokio::test]
async fn an_update_is_refused_for_a_url_naming_no_reachable_host() {
    let (router, _engine) = appflow_with_iam();
    let created = call(
        &router,
        CREATE,
        &json!({
            "connectorProfileName": "servicenow",
            "connectorType": "Servicenow",
            "connectionMode": "Public",
            "connectorProfileConfig": {
                "connectorProfileProperties": { "ServiceNow": { "instanceUrl": SERVICENOW_HOST } },
            },
        }),
    )
    .await;
    assert!(
        created.is_ok(),
        "case created: expected the profile to be stored, got {} {:?}",
        created.status,
        created.body
    );

    let refused_url = "https://probe-instance.invalid";
    let answer = call(
        &router,
        UPDATE,
        &json!({
            "connectorProfileName": "servicenow",
            "connectionMode": "Public",
            "connectorProfileConfig": {
                "connectorProfileProperties": { "ServiceNow": { "instanceUrl": refused_url } },
            },
        }),
    )
    .await;
    assert_eq!(
        answer.status, 400,
        "case refused update: expected status 400, got {} {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error, "ValidationException",
        "case refused update: expected the error type ValidationException, got {:?}",
        answer.error
    );
    assert_eq!(
        answer.string("message"),
        refusal(refused_url, "instanceUrl"),
        "case refused update: expected the refusal naming instanceUrl, got {:?}",
        answer.body
    );

    let stored = described_one(&router, "servicenow")
        .await
        .expect("the profile the create stored");
    assert_eq!(
        stored
            .pointer("/connectorProfileProperties/ServiceNow/instanceUrl")
            .and_then(Value::as_str),
        Some(SERVICENOW_HOST),
        "case refused update: expected the configuration in force to be unchanged, got {stored:?}"
    );
}
