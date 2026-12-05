// SPDX-License-Identifier: CC0-1.0

//! WHEN a request addresses, or merely names, a connector profile the account does not hold,
//! end to end over HTTP.
//!
//! RULE: the message of a refusal is the sentence the operation that RAISES it words, so
//! AppFlow's three wordings of one absent connector profile stay apart — a
//! `DeleteConnectorProfile`, which is ADDRESSED to the profile, states the resource kind, a
//! colon, the name the request carried verbatim and no terminating period; an
//! `UpdateConnectorProfile` states one generic sentence that interpolates nothing at all; and a
//! flow definition that only REFERENCES a profile (`CreateFlow`, `UpdateFlow`) states the
//! resource kind, the name without a colon, and a terminating period. The status (404) and the
//! modelled shape (`ResourceNotFoundException`) are the same for all three.
//!
//! The rows below span what the delete sentence generalises over: the FORM and the LENGTH of
//! the name the request carries — every character class `ConnectorProfileName` admits
//! (`smithy_query(query="shape", shape="ConnectorProfileName")`: `@length` 0..256, `@pattern`
//! `^[\w/!@#+=.-]+$`), its shortest and its longest admissible value — how the account came to
//! hold nothing under that name (never created, created and then deleted, another profile
//! stored under another name), and whether the request asks for the delete to be forced.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use crate::connector_profiles::{appflow_with_iam, CREATE, UPDATE};
use crate::flow_lifecycle::{call, map_task, on_demand_trigger, s3_destination, Answer};

/// The URIs the operations under test are bound to, as this service's model binds them.
const DELETE: &str = "/delete-connector-profile";
const CREATE_FLOW: &str = "/create-flow";

/// A host of the form the ServiceNow connector documents, so a profile configured with it is
/// one AppFlow stores — the suite needs a profile it can delete.
const SERVICENOW_HOST: &str = "https://dev12345.service-now.com";

/// How the account came to hold no profile under the name a request names.
#[derive(Clone, Copy, Debug)]
enum Absence {
    /// Nothing was ever created under the name.
    NeverCreated,
    /// A profile was created under the name and then deleted.
    Deleted,
    /// The account holds a profile, under another name.
    AnotherProfileStored,
}

/// The name of the profile an [`Absence::AnotherProfileStored`] account does hold.
const OTHER_PROFILE: &str = "another-profile";

/// The names a delete is addressed with: one row per form and length the model admits.
///
/// Every value satisfies `ConnectorProfileName`'s `@pattern` and `@length`
/// (`smithy_query(query="shape", shape="ConnectorProfileName")`), and the punctuation row
/// carries each character the pattern lists beyond `\w`.
fn addressed_names() -> Vec<(&'static str, String)> {
    vec![
        ("a plain hyphenated name", "absent-profile".to_string()),
        (
            "mixed case with underscores and digits",
            "Absent_Profile_42".to_string(),
        ),
        (
            "every punctuation character the pattern admits",
            "profile/one!@#+=.-".to_string(),
        ),
        ("the shortest name the pattern admits", "p".to_string()),
        (
            "the longest name the length allows",
            "n".repeat(256),
        ),
    ]
}

/// The delete sentence AppFlow words for `connector_profile_name`, written out here rather than
/// read from the crate's own formatter so this suite pins the text.
fn addressed_absence(connector_profile_name: &str) -> String {
    format!("Connector Profile with name: {connector_profile_name} does not exist")
}

/// The sentence a flow definition that only REFERENCES an absent profile is refused with.
fn definition_absence(connector_profile_name: &str) -> String {
    format!("Connector Profile with name {connector_profile_name} does not exist.")
}

/// The entirely fixed sentence an `UpdateConnectorProfile` of an absent profile is refused with.
const DESIRED_RESOURCE_ABSENT: &str = "The desired resource does not exist.";

/// Create a ServiceNow profile under `name` with a configuration AppFlow accepts.
async fn create_service_now(router: &MultiServiceRouter, name: &str) -> Answer {
    let created = call(
        router,
        CREATE,
        &json!({
            "connectorProfileName": name,
            "connectorType": "Servicenow",
            "connectionMode": "Public",
            "connectorProfileConfig": {
                "connectorProfileProperties": {
                    "ServiceNow": { "instanceUrl": SERVICENOW_HOST },
                },
                "connectorProfileCredentials": {
                    "ServiceNow": { "username": "probe", "password": "not-a-real-password" },
                },
            },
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

/// Stand an account up in the state `absence` names, holding nothing under `name`.
async fn account_without(router: &MultiServiceRouter, absence: Absence, name: &str) {
    match absence {
        Absence::NeverCreated => {}
        Absence::Deleted => {
            create_service_now(router, name).await;
            let deleted = call(router, DELETE, &json!({ "connectorProfileName": name })).await;
            assert!(
                deleted.is_ok(),
                "setup {name:?} {absence:?}: expected the delete to succeed, got {} {:?}",
                deleted.status,
                deleted.body
            );
        }
        Absence::AnotherProfileStored => {
            create_service_now(router, OTHER_PROFILE).await;
        }
    }
}

/// RULE, the addressed half: a `DeleteConnectorProfile` naming a profile the account does not
/// hold is the modelled 404 `ResourceNotFoundException`, worded with a colon after the resource
/// kind, the name carried through verbatim and no terminating period — whatever the form or
/// length of that name, however the account came to hold nothing under it, and whether or not
/// the delete is forced.
#[tokio::test]
async fn a_delete_addressed_to_an_absent_profile_states_the_name_after_a_colon() {
    for absence in [
        Absence::NeverCreated,
        Absence::Deleted,
        Absence::AnotherProfileStored,
    ] {
        for force_delete in [None, Some(false), Some(true)] {
            for (case, name) in addressed_names() {
                let (router, _engine) = appflow_with_iam();
                account_without(&router, absence, &name).await;

                let mut body = json!({ "connectorProfileName": name });
                if let Some(force_delete) = force_delete {
                    body["forceDelete"] = json!(force_delete);
                }
                let answer = call(&router, DELETE, &body).await;
                assert_eq!(
                    (answer.status, answer.error.as_str()),
                    (404, "ResourceNotFoundException"),
                    "case {case:?} {absence:?} forceDelete={force_delete:?}: expected the \
                     modelled 404, got {} {:?}",
                    answer.status,
                    answer.body
                );
                assert_eq!(
                    answer.string("message"),
                    addressed_absence(&name),
                    "case {case:?} {absence:?} forceDelete={force_delete:?}: expected the \
                     addressed-absence sentence, got {:?}",
                    answer.body
                );
                let message = answer.string("message");
                assert!(
                    !message.ends_with('.'),
                    "case {case:?} {absence:?} forceDelete={force_delete:?}: expected no \
                     terminating period, got {message:?}"
                );

                // A refused delete takes nothing away: a profile the account does hold under
                // another name is still there afterwards.
                if matches!(absence, Absence::AnotherProfileStored) {
                    let other = call(
                        &router,
                        DELETE,
                        &json!({ "connectorProfileName": OTHER_PROFILE }),
                    )
                    .await;
                    assert!(
                        other.is_ok(),
                        "case {case:?} {absence:?} forceDelete={force_delete:?}: expected the \
                         stored profile to be untouched, got {} {:?}",
                        other.status,
                        other.body
                    );
                }
            }
        }
    }
}

/// RULE, all three wordings at once: one absent profile, named by the operation ADDRESSED to it,
/// by the operation AppFlow answers generically, and by a flow definition that only references
/// it — three different sentences under the same status and the same modelled shape.
#[tokio::test]
async fn the_three_wordings_of_one_absent_profile_stay_apart() {
    for (case, name) in addressed_names() {
        let (router, _engine) = appflow_with_iam();

        let deleted = call(&router, DELETE, &json!({ "connectorProfileName": name })).await;
        let updated = call(
            &router,
            UPDATE,
            &json!({
                "connectorProfileName": name,
                "connectionMode": "Public",
                "connectorProfileConfig": {
                    "connectorProfileProperties": {
                        "ServiceNow": { "instanceUrl": SERVICENOW_HOST },
                    },
                },
            }),
        )
        .await;
        // The profile a definition names is resolved before any location it names, so the
        // buckets this definition mentions need not exist for the absence to be the answer.
        let referenced = call(
            &router,
            CREATE_FLOW,
            &json!({
                "flowName": "pin-the-sentences",
                "triggerConfig": on_demand_trigger(),
                "sourceFlowConfig": {
                    "connectorType": "Salesforce",
                    "apiVersion": "57.0",
                    "connectorProfileName": name,
                    "sourceConnectorProperties": { "Salesforce": { "object": "Account" } },
                },
                "destinationFlowConfigList": [s3_destination("sf-archive")],
                "tasks": [map_task("Id", "Id")],
            }),
        )
        .await;

        for (operation, answer, expected) in [
            ("DeleteConnectorProfile", &deleted, addressed_absence(&name)),
            (
                "UpdateConnectorProfile",
                &updated,
                DESIRED_RESOURCE_ABSENT.to_string(),
            ),
            ("CreateFlow", &referenced, definition_absence(&name)),
        ] {
            assert_eq!(
                (answer.status, answer.error.as_str()),
                (404, "ResourceNotFoundException"),
                "case {case:?} {operation}: expected the modelled 404, got {} {:?}",
                answer.status,
                answer.body
            );
            assert_eq!(
                answer.string("message"),
                expected,
                "case {case:?} {operation}: expected {expected:?}, got {:?}",
                answer.body
            );
        }
        // The generic sentence is the only one of the three that echoes nothing of the request.
        assert!(
            !updated.string("message").contains(name.as_str()),
            "case {case:?}: expected the update's sentence to name nothing, got {:?}",
            updated.body
        );
    }
}
