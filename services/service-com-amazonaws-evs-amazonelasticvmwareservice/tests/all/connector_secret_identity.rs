// SPDX-License-Identifier: CC0-1.0

//! Which SECRET a `secretIdentifier` names, end to end over awsJson1_0.
//!
//! The rule under test: a `secretIdentifier` is "The ARN or name of the Amazon Web
//! Services Secrets Manager secret"
//! (`smithy_query(query="doc",shape="CreateEnvironmentConnectorRequest",member="secretIdentifier")`),
//! so ONE secret answers to several identifiers — its name, the full ARN Secrets Manager
//! minted for it (that name followed by a hyphen and six random characters) and that ARN
//! without the suffix, the partial-ARN form that service accepts too. Every site that asks
//! whether a request names the secret a connector already carries therefore answers yes
//! for every one of those forms, because the question is about the secret the value NAMES
//! and not about the spelling the request arrived in:
//!
//! * `UpdateEnvironmentConnector` is `@idempotent`
//!   (`smithy_query(query="operation",operation="UpdateEnvironmentConnector")`): a request
//!   naming the secret the connector already carries reconfigures nothing, so the stored
//!   record — its `state`, its `status`, its `checks`, its `secretArn` and its
//!   `modifiedAt` — and the environment's own `modifiedAt` all hold.
//! * `CreateEnvironmentConnector` is `@idempotent` too: a repeat naming the appliance and
//!   the secret the stored connector of that type carries reports that stored record rather
//!   than being refused as the second connector of its type.
//! * A request naming ANOTHER secret is a reconfiguration (the update) or a conflict (the
//!   create), so those rows sit in the same tables — what separates them is the secret
//!   named, not the shape of the request.
//!
//! What the rule generalises over, and so what the tables span: the FORM the stored
//! connector was created with and the form the call under test names (a bare name, a
//! minted full ARN, a partial ARN), the connector type, and whether the two forms name one
//! secret or two — two secrets of ONE name in two Regions among them, a secret being
//! identified within a Region.
//!
//! The spellings here are the ones a secret really has: the suite registers the secrets in
//! Secrets Manager's own store with the ARN that service mints, and
//! `tests/all/connector_secret_arn.rs` owns which ARN a connector REPORTS for each form.
//! Every record is read back through `ListEnvironmentConnectors` and `GetEnvironment`,
//! because what must hold is what was STORED.

use serde_json::{json, Value};

use crate::environment_lifecycle::{
    call, create_settled, emulator, error_type, poll_connector_active, register_credential_secret,
    secret_arn_of, Emulator,
};

/// The appliance every connector here connects to: this suite varies the SECRET, so the
/// FQDN is held fixed (`tests/all/connector_appliance_fqdn_case.rs` owns the appliance
/// class).
const APPLIANCE_FQDN: &str = "vcenter.evs.example.com";

/// The full ARN Secrets Manager minted for the secret under test: its name followed by the
/// hyphen and six random characters that service appends when it creates a secret.
const MINTED_ARN: &str = "arn:aws:secretsmanager:us-west-2:000000000000:secret:evs/identity-AbCd12";

/// The NAME of that same secret, the other alternative the modelled `SecretIdentifier`
/// pattern spells.
const MINTED_NAME: &str = "evs/identity";

/// The PARTIAL-ARN form of that same secret: its ARN without the suffix, which Secrets
/// Manager accepts as a `SecretId` as well.
const MINTED_PARTIAL_ARN: &str =
    "arn:aws:secretsmanager:us-west-2:000000000000:secret:evs/identity";

/// ANOTHER secret of the same account and Region, by the full ARN minted for it.
const OTHER_MINTED_ARN: &str =
    "arn:aws:secretsmanager:us-west-2:000000000000:secret:evs/other-appliance-WxYz34";

/// That other secret's name.
const OTHER_NAME: &str = "evs/other-appliance";

/// A secret of the SAME name in another Region, which is another secret: the secret
/// namespace is per Region.
const ELSEWHERE_MINTED_ARN: &str =
    "arn:aws:secretsmanager:eu-central-1:000000000000:secret:evs/identity-EfGh56";

/// One row: the case, the connector type, the identifier the connector is created with,
/// the identifier the call under test names, and whether the two name the same secret.
struct Row {
    case: &'static str,
    connector_type: &'static str,
    stored: &'static str,
    requested: &'static str,
    same_secret: bool,
}

fn rows() -> Vec<Row> {
    vec![
        // One secret, named in its other forms.
        Row {
            case: "a secret stored by its minted ARN, asked for by its name",
            connector_type: "VCENTER",
            stored: MINTED_ARN,
            requested: MINTED_NAME,
            same_secret: true,
        },
        Row {
            case: "a secret stored by its minted ARN, asked for by its partial ARN",
            connector_type: "SDDC_MANAGER",
            stored: MINTED_ARN,
            requested: MINTED_PARTIAL_ARN,
            same_secret: true,
        },
        Row {
            case: "a secret stored by its name, asked for by its minted ARN",
            connector_type: "OPERATIONS_MANAGER",
            stored: MINTED_NAME,
            requested: MINTED_ARN,
            same_secret: true,
        },
        Row {
            case: "a secret stored by its partial ARN, asked for by its minted ARN",
            connector_type: "VCENTER",
            stored: MINTED_PARTIAL_ARN,
            requested: MINTED_ARN,
            same_secret: true,
        },
        Row {
            case: "a secret stored by its name, asked for by the ARN of that name",
            connector_type: "SDDC_MANAGER",
            stored: MINTED_NAME,
            requested: MINTED_PARTIAL_ARN,
            same_secret: true,
        },
        // ANOTHER secret: the contrast rows.
        Row {
            case: "a secret stored by its minted ARN, asked for by another secret's name",
            connector_type: "VCENTER",
            stored: MINTED_ARN,
            requested: OTHER_NAME,
            same_secret: false,
        },
        Row {
            case: "a secret stored by its name, asked for by another secret's minted ARN",
            connector_type: "OPERATIONS_MANAGER",
            stored: MINTED_NAME,
            requested: OTHER_MINTED_ARN,
            same_secret: false,
        },
        Row {
            case: "a secret of another Region, asked for by the name of this Region's secret \
                   of that name",
            connector_type: "SDDC_MANAGER",
            stored: ELSEWHERE_MINTED_ARN,
            requested: MINTED_NAME,
            same_secret: false,
        },
    ]
}

/// Register, in Secrets Manager's own store, every secret the rows name — each with the
/// ARN that service minted for it, so one secret really does have the several identifiers
/// the rows spell it by.
///
/// A connector is created and reconfigured only against credentials that are there
/// (`tests/all/connector_credential_secret.rs` owns that rule), and the partial-ARN and
/// name spellings of a minted secret are registered through the minted ARN rather than on
/// their own: registering them separately would replace the secret at that name and leave
/// it without the ARN Secrets Manager minted.
fn register_secrets(router: &Emulator) {
    for minted in [MINTED_ARN, OTHER_MINTED_ARN, ELSEWHERE_MINTED_ARN] {
        register_credential_secret(&router.engine, minted);
    }
}

/// A `CreateEnvironmentConnector` request.
fn create_request(environment_id: &str, connector_type: &str, secret_identifier: &str) -> Value {
    json!({
        "environmentId": environment_id,
        "type": connector_type,
        "applianceFqdn": APPLIANCE_FQDN,
        "secretIdentifier": secret_identifier,
    })
}

/// Create a settled environment holding one connector created against `secret_identifier`,
/// and return the environment id and the connector id.
async fn environment_with_connector(
    router: &Emulator,
    case: &str,
    connector_type: &str,
    secret_identifier: &str,
) -> (String, String) {
    let environment = create_settled(router, None).await;
    let (status, body) = call(
        router,
        "CreateEnvironmentConnector",
        &create_request(&environment, connector_type, secret_identifier),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: create expected 200, got {status} ({}) {body}",
        error_type(&body)
    );
    let connector_id = body["connector"]["connectorId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no connectorId in {body}"))
        .to_string();
    (environment, connector_id)
}

/// The one connector of an environment, as `ListEnvironmentConnectors` reports it.
async fn only_connector(router: &Emulator, case: &str, environment_id: &str) -> Value {
    let (status, body) = call(
        router,
        "ListEnvironmentConnectors",
        &json!({ "environmentId": environment_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: list expected 200, got {status} ({}) {body}",
        error_type(&body)
    );
    let listed = body["connectors"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        listed.len(),
        1,
        "case {case:?}: expected exactly one stored connector, got {listed:?}"
    );
    listed[0].clone()
}

/// The `modifiedAt` `GetEnvironment` reports for one environment.
async fn environment_modified_at(router: &Emulator, case: &str, environment_id: &str) -> Value {
    let (status, body) = call(
        router,
        "GetEnvironment",
        &json!({ "environmentId": environment_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetEnvironment expected 200, got {status} ({}) {body}",
        error_type(&body)
    );
    body["environment"]["modifiedAt"].clone()
}

#[tokio::test]
async fn an_update_naming_the_secret_the_connector_already_carries_reconfigures_nothing() {
    let router = emulator();
    register_secrets(&router);

    for row in rows() {
        let case = row.case;
        let (environment, connector_id) =
            environment_with_connector(&router, case, row.connector_type, row.stored).await;
        // The record every comparison below is made against: the connector once the
        // connection the create started has been established. It waits for the connector
        // to BE ACTIVE — the condition, looked for again and again with the shared
        // helper's generous deadline — on the real clock rather than materialising the
        // transition ahead of it, because the stamps compared here are the ones a later
        // call writes against the record that transition left.
        let before = poll_connector_active(&router, case, &environment, &connector_id).await;
        assert_eq!(
            before["secretArn"],
            json!(secret_arn_of(row.stored)),
            "case {case:?}: the create must store the ARN of the secret it named, got {before}"
        );
        let environment_before = environment_modified_at(&router, case, &environment).await;

        let (status, body) = call(
            &router,
            "UpdateEnvironmentConnector",
            &json!({
                "environmentId": environment,
                "connectorId": connector_id,
                "secretIdentifier": row.requested,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: update expected 200, got {status} ({}) {body}",
            error_type(&body)
        );
        let updated = body["connector"].clone();
        let listed = only_connector(&router, case, &environment).await;
        assert_eq!(
            listed, updated,
            "case {case:?}: the list must report the record the update wrote, got {listed}"
        );
        let environment_after = environment_modified_at(&router, case, &environment).await;

        if row.same_secret {
            // The request named the secret the connector already carries, so NOTHING
            // moved: not the stored ARN, not the state, not the health the state decides,
            // and not either modifiedAt.
            assert_eq!(
                updated, before,
                "case {case:?}: an update naming the secret the connector already carries \
                 must leave the record at {before}, got {updated}"
            );
            assert_eq!(
                environment_after, environment_before,
                "case {case:?}: an update that changed nothing must leave the environment's \
                 modifiedAt at {environment_before}, got {environment_after}"
            );
        } else {
            // The contrast: another secret IS a reconfiguration, so the connector takes the
            // ARN of the secret it is now pointed at and the clock owes it ACTIVE again.
            assert_eq!(
                updated["secretArn"],
                json!(secret_arn_of(row.requested)),
                "case {case:?}: an update naming another secret must store its ARN, got \
                 {updated}"
            );
            assert_eq!(
                updated["state"],
                json!("UPDATING"),
                "case {case:?}: an update naming another secret must restart the connector, \
                 got {updated}"
            );
            assert!(
                updated["modifiedAt"].as_f64().unwrap_or_default()
                    > before["modifiedAt"].as_f64().unwrap_or_default(),
                "case {case:?}: the connector's modifiedAt must move past {}, got {}",
                before["modifiedAt"],
                updated["modifiedAt"]
            );
            assert!(
                environment_after.as_f64().unwrap_or_default()
                    > environment_before.as_f64().unwrap_or_default(),
                "case {case:?}: the environment's modifiedAt must move past \
                 {environment_before}, got {environment_after}"
            );
        }
    }
}

#[tokio::test]
async fn a_create_repeated_for_the_same_secret_in_another_form_reports_the_stored_connector() {
    let router = emulator();
    register_secrets(&router);

    for row in rows() {
        let case = row.case;
        let (environment, connector_id) =
            environment_with_connector(&router, case, row.connector_type, row.stored).await;
        let before = poll_connector_active(&router, case, &environment, &connector_id).await;
        let environment_before = environment_modified_at(&router, case, &environment).await;

        let (status, body) = call(
            &router,
            "CreateEnvironmentConnector",
            &create_request(&environment, row.connector_type, row.requested),
        )
        .await;

        if row.same_secret {
            assert_eq!(
                status, 200,
                "case {case:?}: a repeat naming the same secret expected 200, got {status} \
                 ({}) {body}",
                error_type(&body)
            );
            assert_eq!(
                body["connector"], before,
                "case {case:?}: the repeat must report the stored connector {before}, got {}",
                body["connector"]
            );
        } else {
            // Another secret is not this request again: the type is taken, and a second
            // connector of it cannot be created.
            assert_eq!(
                status, 400,
                "case {case:?}: a create naming another secret for a type the environment \
                 already has a connector of expected 400, got {status} {body}"
            );
            assert_eq!(
                error_type(&body),
                "ValidationException",
                "case {case:?}: expected a ValidationException, got {body}"
            );
        }

        // Either way the environment still holds exactly the one connector it did, with the
        // record it carried, and its own stamp is where it was: neither a repeat nor a
        // refusal changes anything.
        let listed = only_connector(&router, case, &environment).await;
        assert_eq!(
            listed, before,
            "case {case:?}: the stored connector must hold at {before}, got {listed}"
        );
        assert_eq!(
            listed["connectorId"],
            json!(connector_id),
            "case {case:?}: no second connector may be minted, got {listed}"
        );
        assert_eq!(
            environment_modified_at(&router, case, &environment).await,
            environment_before,
            "case {case:?}: neither the repeat nor the refusal may move the environment's \
             modifiedAt from {environment_before}"
        );
    }
}
