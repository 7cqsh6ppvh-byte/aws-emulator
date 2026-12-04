// SPDX-License-Identifier: CC0-1.0

//! WHEN `UpdateConnectorProfile` resolves the profile it is addressed to, end to end over HTTP.
//!
//! RULE: an update is addressed to a STORED connector profile, so the profile is resolved before
//! the configuration the request carries is judged against anything beyond the model's own
//! constraints — a `connectorProfileName` the account holds nothing under is answered with the
//! modelled `ResourceNotFoundException` (404) whatever that configuration states, and AppFlow
//! words that absence with one entirely fixed sentence that interpolates nothing from the
//! request. The configuration checks themselves are unchanged by the order: a profile that DOES
//! exist is still refused the configuration AppFlow would not accept, with the same error class
//! `CreateConnectorProfile` answers it with.
//!
//! The rows below span what the rule generalises over: the connector type, the member the
//! configuration would have been refused on (`instanceUrl`, `applicationHostUrl`), the reason it
//! would have been refused (a host under a domain the root zone never delegates, the resolving
//! machine's own loopback interface, a value carrying no host at all, an IAM role this account's
//! IAM shows AppFlow cannot assume), a configuration with nothing wrong with it at all, whether
//! the request restates credentials, whether it carries an `@idempotencyToken`, and how the
//! profile came to be absent (never created, or deleted after it was).

use serde_json::{json, Value};
use service_com_amazonaws_iam_awsidentitymanagementv20100508::state::{role_arn, DEFAULT_PATH};
use smithy_server_runtime::MultiServiceRouter;

use crate::connector_profiles::{
    appflow_with_iam, described_one, redshift_config, seed_role, trust, APPFLOW_PRINCIPAL, CREATE,
    UPDATE,
};
use crate::flow_lifecycle::{call, Answer};

/// The URI `DeleteConnectorProfile` is bound to, as this service's model binds it.
const DELETE: &str = "/delete-connector-profile";

/// The sentence AppFlow refuses an update addressed to a profile the account does not hold with:
/// fixed from end to end, with no variable part at all.
///
/// Written out here rather than read from the crate's own constant so this suite pins the text.
const DESIRED_RESOURCE_ABSENT: &str = "The desired resource does not exist.";

/// A host of the form the ServiceNow connector documents — one nothing here establishes anything
/// about, so a configuration naming it is one AppFlow accepts.
const SERVICENOW_HOST: &str = "https://dev12345.service-now.com";

/// How the account came to hold no profile under the name the update addresses.
#[derive(Clone, Copy, Debug)]
enum Absence {
    /// Nothing was ever created under the name.
    NeverCreated,
    /// A profile was created under the name and then deleted.
    Deleted,
}

/// One row: the `connectorProfileConfig` an update of an absent profile carries.
struct Row {
    /// What the row is about, named in every assertion it makes.
    case: &'static str,
    /// The `connectorProfileConfig` of the request.
    config: Value,
    /// The `clientToken` the request carries, or `None` for one that carries none.
    client_token: Option<&'static str>,
}

/// The ServiceNow `connectorProfileConfig` around `instance_url`, with credentials restated when
/// `credentials` says so — the member an update may leave out, keeping the ones in force.
fn service_now_config(instance_url: &str, credentials: bool) -> Value {
    let mut config = json!({
        "connectorProfileProperties": { "ServiceNow": { "instanceUrl": instance_url } },
    });
    if credentials {
        config["connectorProfileCredentials"] = json!({
            "ServiceNow": { "username": "probe", "password": "not-a-real-password" },
        });
    }
    config
}

/// The SAPOData `connectorProfileConfig` around `application_host_url`: `portNumber`,
/// `clientNumber` and `applicationServicePath` are required members of the shape and are what any
/// SAPOData profile carries.
fn sapo_data_config(application_host_url: &str) -> Value {
    json!({
        "connectorProfileProperties": {
            "SAPOData": {
                "applicationHostUrl": application_host_url,
                "applicationServicePath": "/sap/opu/odata/iwfnd/catalogservice;v=2",
                "portNumber": 443,
                "clientNumber": "100",
            },
        },
    })
}

/// The configurations an update of an absent profile is driven with.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a configuration with nothing wrong with it",
            config: service_now_config(SERVICENOW_HOST, false),
            client_token: None,
        },
        Row {
            case: "an instanceUrl under a domain the root zone never delegates",
            config: service_now_config("https://probe-instance.invalid", false),
            client_token: None,
        },
        Row {
            // The second entry of the same reserved catalog, which the citing issue did not name.
            case: "an instanceUrl under the reserved test domain",
            config: service_now_config("https://probe-instance.test", false),
            client_token: None,
        },
        Row {
            case: "an instanceUrl naming the loopback interface",
            config: service_now_config("https://localhost:8080", false),
            client_token: None,
        },
        Row {
            case: "an instanceUrl carrying no host at all",
            config: service_now_config("https://", false),
            client_token: None,
        },
        Row {
            case: "a reserved instanceUrl with credentials restated beside it",
            config: service_now_config("https://probe-instance.invalid", true),
            client_token: None,
        },
        Row {
            case: "a reserved instanceUrl under an idempotency token",
            config: service_now_config("https://probe-instance.invalid", true),
            client_token: Some("update-token-one"),
        },
        Row {
            case: "the same member of another connector type",
            config: json!({
                "connectorProfileProperties": {
                    "Zendesk": { "instanceUrl": "https://support.invalid" },
                },
            }),
            client_token: None,
        },
        Row {
            case: "another URL member, on a nested connector shape",
            config: sapo_data_config("https://sap.invalid"),
            client_token: None,
        },
    ]
}

/// The request body of an update of `name` carrying `config`.
fn update_body(name: &str, config: &Value, client_token: Option<&str>) -> Value {
    let mut body = json!({
        "connectorProfileName": name,
        "connectionMode": "Public",
        "connectorProfileConfig": config,
    });
    if let Some(client_token) = client_token {
        body["clientToken"] = json!(client_token);
    }
    body
}

/// Create a ServiceNow profile under `name` with a configuration AppFlow accepts, so the suite
/// has a stored profile to address — or to delete.
async fn create_service_now(router: &MultiServiceRouter, name: &str) -> Answer {
    let created = call(
        router,
        CREATE,
        &json!({
            "connectorProfileName": name,
            "connectorType": "Servicenow",
            "connectionMode": "Public",
            "connectorProfileConfig": service_now_config(SERVICENOW_HOST, true),
        }),
    )
    .await;
    assert!(
        created.is_ok(),
        "setup {name:?}: expected the profile to be stored, got {} {:?}",
        created.status,
        created.body
    );
    created
}

/// The `instanceUrl` the account's ServiceNow profile `name` holds, as a read reports it.
async fn stored_instance_url(router: &MultiServiceRouter, name: &str) -> Option<String> {
    described_one(router, name).await.and_then(|profile| {
        profile
            .pointer("/connectorProfileProperties/ServiceNow/instanceUrl")
            .and_then(Value::as_str)
            .map(str::to_string)
    })
}

/// RULE: whatever configuration it carries, an update addressed to a profile the account does not
/// hold is the modelled 404 `ResourceNotFoundException` with AppFlow's fixed generic sentence —
/// and it stores nothing.
#[tokio::test]
async fn an_update_of_an_absent_profile_is_the_modelled_not_found() {
    for absence in [Absence::NeverCreated, Absence::Deleted] {
        for (index, Row {
            case,
            config,
            client_token,
        }) in rows().into_iter().enumerate()
        {
            let (router, _engine) = appflow_with_iam();
            // One name per row, so the row's own answer is what the read afterwards reports.
            let name = format!("absent-profile-{index}");
            if matches!(absence, Absence::Deleted) {
                create_service_now(&router, &name).await;
                let deleted =
                    call(&router, DELETE, &json!({ "connectorProfileName": name })).await;
                assert!(
                    deleted.is_ok(),
                    "case {case:?} {absence:?}: expected the delete to succeed, got {} {:?}",
                    deleted.status,
                    deleted.body
                );
            }

            let answer = call(&router, UPDATE, &update_body(&name, &config, client_token)).await;
            assert_eq!(
                answer.status, 404,
                "case {case:?} {absence:?}: expected status 404, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error, "ResourceNotFoundException",
                "case {case:?} {absence:?}: expected the error type ResourceNotFoundException, \
                 got {:?}",
                answer.error
            );
            assert_eq!(
                answer.string("message"),
                DESIRED_RESOURCE_ABSENT,
                "case {case:?} {absence:?}: expected the fixed generic sentence, got {:?}",
                answer.body
            );
            // The sentence has no variable part: neither the name the request addressed nor
            // anything out of the configuration it carried is echoed back.
            let message = answer.string("message").to_string();
            assert!(
                !message.contains(&name) && !message.contains("http"),
                "case {case:?} {absence:?}: expected nothing from the request in the sentence, \
                 got {message:?}"
            );
            let stored = described_one(&router, &name).await;
            assert!(
                stored.is_none(),
                "case {case:?} {absence:?}: expected the refused update to store nothing, got \
                 {stored:?}"
            );
        }
    }
}

/// The same rule's other half: resolving the profile FIRST does not stop the configuration from
/// being judged — an update of a profile that EXISTS is still refused the URL properties AppFlow
/// would not accept, with the 400 `ValidationException` naming the member, and the configuration
/// in force is left as it was.
#[tokio::test]
async fn an_update_of_a_stored_profile_still_judges_its_url_properties() {
    let (router, _engine) = appflow_with_iam();
    let name = "servicenow-stored";
    create_service_now(&router, name).await;

    for (case, instance_url) in [
        ("a reserved domain", "https://probe-instance.invalid"),
        ("the loopback interface", "https://127.0.0.1"),
        ("no host at all", "https://"),
    ] {
        let answer = call(
            &router,
            UPDATE,
            &update_body(name, &service_now_config(instance_url, false), None),
        )
        .await;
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
            format!("Invalid inputs: {instance_url} has an invalid character for instanceUrl"),
            "case {case:?}: expected the refusal naming instanceUrl, got {:?}",
            answer.body
        );
        assert_eq!(
            stored_instance_url(&router, name).await.as_deref(),
            Some(SERVICENOW_HOST),
            "case {case:?}: expected the configuration in force to be unchanged"
        );
    }

    // And a configuration AppFlow accepts is applied, read back through the account's own read.
    let other_host = "https://dev67890.service-now.com";
    let applied = call(
        &router,
        UPDATE,
        &update_body(name, &service_now_config(other_host, false), None),
    )
    .await;
    assert!(
        applied.is_ok(),
        "case accepted update: expected the configuration to be applied, got {} {:?}",
        applied.status,
        applied.body
    );
    assert_eq!(
        stored_instance_url(&router, name).await.as_deref(),
        Some(other_host),
        "case accepted update: expected the new instance URL to be in force"
    );
}

/// The same for the other check the update makes on a configuration: a Data API role this
/// account's IAM shows AppFlow cannot assume still fails the connection test on a profile that
/// exists — 400 `ConnectorServerException`, not a not-found — while the SAME role on a profile
/// the account does not hold is the 404, because the profile is resolved first.
#[tokio::test]
async fn an_update_of_a_stored_profile_still_runs_the_connection_test() {
    let (router, engine) = appflow_with_iam();
    let s3_role = seed_role(&engine, "redshift-s3-access", None);
    let good_role = seed_role(
        &engine,
        "appflow-data-api",
        Some(trust("Allow", &[APPFLOW_PRINCIPAL])),
    );
    // An ARN of this account naming a role its IAM holds nothing under: a role AppFlow cannot
    // assume, so the connector's test connection fails.
    let unassumable_role = role_arn(DEFAULT_PATH, "never-created-data-api");

    let name = "warehouse";
    let created = call(
        &router,
        CREATE,
        &json!({
            "connectorProfileName": name,
            "connectorType": "Redshift",
            "connectionMode": "Public",
            "connectorProfileConfig": redshift_config(&s3_role, Some(&good_role), "dev"),
        }),
    )
    .await;
    assert!(
        created.is_ok(),
        "setup: expected the Redshift profile to be stored, got {} {:?}",
        created.status,
        created.body
    );

    let refused = call(
        &router,
        UPDATE,
        &update_body(
            name,
            &redshift_config(&s3_role, Some(&unassumable_role), "dev"),
            None,
        ),
    )
    .await;
    assert_eq!(
        (refused.status, refused.error.as_str()),
        (400, "ConnectorServerException"),
        "case stored profile, unassumable role: expected the connector-test failure, got {} {:?}",
        refused.status,
        refused.body
    );

    // The same configuration addressed to a name the account holds nothing under is the absence,
    // not the connection test: the profile is resolved before the configuration is judged.
    let absent = call(
        &router,
        UPDATE,
        &update_body(
            "never-created",
            &redshift_config(&s3_role, Some(&unassumable_role), "dev"),
            None,
        ),
    )
    .await;
    assert_eq!(
        (absent.status, absent.error.as_str()),
        (404, "ResourceNotFoundException"),
        "case absent profile, unassumable role: expected the modelled 404, got {} {:?}",
        absent.status,
        absent.body
    );
    assert_eq!(
        absent.string("message"),
        DESIRED_RESOURCE_ABSENT,
        "case absent profile, unassumable role: expected the fixed generic sentence, got {:?}",
        absent.body
    );
}
