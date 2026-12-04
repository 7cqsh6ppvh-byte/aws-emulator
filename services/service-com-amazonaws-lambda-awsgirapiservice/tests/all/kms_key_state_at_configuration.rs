// SPDX-License-Identifier: CC0-1.0

//! What the STATE of a customer managed key does to a request that CONFIGURES that key on a
//! function.
//!
//! THE RULE: a key a write names is resolved in the key service before anything is stored, and
//! the write is refused `InvalidParameterValueException` (HTTP 400) — naming the key, with
//! nothing written — when the key's own key state admits none of the work Lambda has to do
//! under that key to apply the configuration. Which work that is differs per member, and the
//! key states that admit it differ with it:
//!
//! * `KMSKeyArn` is the key a function's environment variables are encrypted with, and
//!   configuring it makes Lambda take a GRANT on the key — a KEY MANAGEMENT operation, which a
//!   DISABLED key still admits (only its cryptographic use is refused, which is why such a
//!   function stays configurable and has its invocations refused instead,
//!   `tests/all/environment_variable_key_state.rs`). A key awaiting deletion admits neither, so
//!   the write is refused.
//! * `DurableConfig$KMSKeyArn` is the key a durable execution's payload data is encrypted
//!   under, and stating that configuration WRAPS a data key with the key — a cryptographic
//!   operation, which no state but an enabled one admits. So a disabled key is refused there,
//!   and so is a key awaiting deletion.
//!
//! Both refusals reverse by themselves: the identical write is served once the key's owner puts
//! the key back into a state that admits the work, and nothing of the refusal is kept.
//!
//! The keys really are in the state each row says they are: every one is created and moved
//! between states with the key service's own operations (`CreateKey`, `DisableKey`,
//! `EnableKey`, `ScheduleKeyDeletion`, `CancelKeyDeletion`) over the same engine.
//!
//! The rows differ along what the rule generalises over: the state the key is in, which MEMBER
//! names the key, and which operation states the configuration (`CreateFunction` and
//! `UpdateFunctionConfiguration`, the two that accept both members).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::durable_execution_completion::{created_key, kms_call, message_of};
use crate::environment_variable_key_state::router_with_kms;
use crate::function_lifecycle::{
    create_function, json_call, make_update_due, package_bytes, zip_file, Answer, ROLE,
};

/// The modelled 400 a configuration naming a key in a state it cannot be used from is refused
/// with (`smithy_query(query="operation",operation="CreateFunction,UpdateFunctionConfiguration")`
/// binds `InvalidParameterValueException`, `@httpError(400)`).
const INVALID_PARAMETER: &str = "InvalidParameterValueException";

/// The `DurableConfig$ExecutionTimeout` every durable function here runs under, in seconds.
const EXECUTION_TIMEOUT: u64 = 300;

/// The floor of `ScheduleKeyDeletionRequest$PendingWindowInDays` (`@range(min: 7, max: 30)`).
const PENDING_WINDOW_DAYS: i64 = 7;

/// One key state a row puts the key into, and what each member's configuration must then do.
struct State {
    /// What makes this row its own case.
    case: &'static str,
    /// The key-service calls that put the key into this state, in order, with the pending
    /// window `ScheduleKeyDeletion` takes where that call takes one.
    moves: &'static [(&'static str, Option<i64>)],
    /// The `KeyState` the key service then reports the key in, which a refusal names.
    key_state: &'static str,
    /// Whether a configuration naming the key as the function's ENVIRONMENT key is served.
    environment_served: bool,
    /// Whether a configuration naming it as the DURABLE key is served.
    durable_served: bool,
}

/// RULE: the key state decides whether a configuration naming the key is applied, per member —
/// and the key moving between states moves both, in both directions.
#[tokio::test]
async fn a_configuration_follows_the_state_its_key_is_in() {
    let rows = [
        State {
            case: "a key the key service reports as usable",
            moves: &[],
            key_state: "Enabled",
            environment_served: true,
            durable_served: true,
        },
        State {
            case: "a disabled key",
            moves: &[("DisableKey", None)],
            key_state: "Disabled",
            // A grant is key management, which a disabled key still admits.
            environment_served: true,
            // Wrapping a data key is cryptographic, which it does not.
            durable_served: false,
        },
        State {
            case: "a key scheduled for deletion",
            moves: &[("ScheduleKeyDeletion", Some(PENDING_WINDOW_DAYS))],
            key_state: "PendingDeletion",
            environment_served: false,
            durable_served: false,
        },
        State {
            // Cancelling a scheduled deletion leaves the key DISABLED, so the environment key
            // is configurable again while the durable key is still refused.
            case: "the scheduled deletion cancelled",
            moves: &[("CancelKeyDeletion", None)],
            key_state: "Disabled",
            environment_served: true,
            durable_served: false,
        },
        State {
            case: "the key enabled again",
            moves: &[("EnableKey", None)],
            key_state: "Enabled",
            environment_served: true,
            durable_served: true,
        },
    ];

    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_with_kms(&engine);
    let key_arn = created_key(&router).await;
    // The function every UPDATE row states its configuration on, created while the key is
    // still usable so each row's refusal is the state's and nothing else.
    let updated = "key-state-updates";
    create_plain_function(&router, updated).await;

    for (index, row) in rows.iter().enumerate() {
        for (operation, window) in row.moves {
            let mut body = json!({ "KeyId": key_arn });
            if let Some(days) = window {
                body["PendingWindowInDays"] = json!(days);
            }
            let answered = kms_call(&router, operation, &body).await;
            assert_eq!(
                answered.status,
                200,
                "case {:?}: expected 200 from {operation}, got {} {}",
                row.case,
                answered.status,
                String::from_utf8_lossy(&answered.body)
            );
        }

        // The ENVIRONMENT key, through both operations that accept it.
        let environment_message = grant_refusal_message(&key_arn, row.key_state);
        make_update_due(&engine);
        let put = json_call(
            &router,
            "PUT",
            &format!("/2015-03-31/functions/{updated}/configuration"),
            &json!({ "KMSKeyArn": key_arn }),
        )
        .await;
        assert_configured(
            &format!("{} on KMSKeyArn through UpdateFunctionConfiguration", row.case),
            &put,
            200,
            row.environment_served,
            &environment_message,
        );
        let created_name = format!("key-state-env-{index}");
        let mut body = create_body(&created_name);
        body["KMSKeyArn"] = json!(key_arn);
        let created = create_function(&router, &body).await;
        assert_configured(
            &format!("{} on KMSKeyArn through CreateFunction", row.case),
            &created,
            201,
            row.environment_served,
            &environment_message,
        );
        assert_stored(
            &router,
            &format!("{} on KMSKeyArn through CreateFunction", row.case),
            &created_name,
            row.environment_served,
        )
        .await;

        // The DURABLE key, through the same two operations.
        let durable_message = durable_refusal_message(&key_arn, row.key_state);
        make_update_due(&engine);
        let durable_put = json_call(
            &router,
            "PUT",
            &format!("/2015-03-31/functions/{updated}/configuration"),
            &json!({
                "DurableConfig": {
                    "ExecutionTimeout": EXECUTION_TIMEOUT,
                    "KMSKeyArn": key_arn,
                },
            }),
        )
        .await;
        assert_configured(
            &format!(
                "{} on DurableConfig.KMSKeyArn through UpdateFunctionConfiguration",
                row.case
            ),
            &durable_put,
            200,
            row.durable_served,
            &durable_message,
        );
        let durable_name = format!("key-state-durable-{index}");
        let mut body = create_body(&durable_name);
        body["DurableConfig"] = json!({
            "ExecutionTimeout": EXECUTION_TIMEOUT,
            "KMSKeyArn": key_arn,
        });
        let durable_created = create_function(&router, &body).await;
        assert_configured(
            &format!("{} on DurableConfig.KMSKeyArn through CreateFunction", row.case),
            &durable_created,
            201,
            row.durable_served,
            &durable_message,
        );
        assert_stored(
            &router,
            &format!("{} on DurableConfig.KMSKeyArn through CreateFunction", row.case),
            &durable_name,
            row.durable_served,
        )
        .await;
    }
}

/// RULE: a refused configuration leaves the function exactly as it was — the key it already
/// held, and no key where it held none — and the identical write is served once the key is
/// usable again.
#[tokio::test]
async fn a_refused_configuration_changes_nothing_and_reverses() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_with_kms(&engine);
    let held = created_key(&router).await;
    let replacement = created_key(&router).await;
    let name = "key-state-unchanged";
    create_plain_function(&router, name).await;

    // The configuration the function starts from: a durable key it really holds.
    make_update_due(&engine);
    let configured = json_call(
        &router,
        "PUT",
        &format!("/2015-03-31/functions/{name}/configuration"),
        &json!({
            "DurableConfig": { "ExecutionTimeout": EXECUTION_TIMEOUT, "KMSKeyArn": held },
        }),
    )
    .await;
    assert_eq!(
        configured.status,
        200,
        "setup: the first durable key must be configurable, got {} {}",
        configured.status,
        String::from_utf8_lossy(&configured.body)
    );

    // The replacement is disabled, so the update naming it is refused.
    let disabled = kms_call(&router, "DisableKey", &json!({ "KeyId": replacement })).await;
    assert_eq!(
        disabled.status,
        200,
        "setup: DisableKey must be served, got {} {}",
        disabled.status,
        String::from_utf8_lossy(&disabled.body)
    );
    make_update_due(&engine);
    let refused = json_call(
        &router,
        "PUT",
        &format!("/2015-03-31/functions/{name}/configuration"),
        &json!({
            "DurableConfig": { "ExecutionTimeout": EXECUTION_TIMEOUT, "KMSKeyArn": replacement },
        }),
    )
    .await;
    assert_eq!(
        refused.error_code(),
        INVALID_PARAMETER,
        "case \"an update naming a disabled key\": expected {INVALID_PARAMETER}, got {} {}",
        refused.status,
        String::from_utf8_lossy(&refused.body)
    );
    assert_eq!(
        configured_durable_key(&router, name).await.as_deref(),
        Some(held.as_str()),
        "case \"an update naming a disabled key\": expected the function to keep the key it \
         already held"
    );

    // Enabled again, the identical update is served — nothing of the refusal was kept.
    let enabled = kms_call(&router, "EnableKey", &json!({ "KeyId": replacement })).await;
    assert_eq!(
        enabled.status,
        200,
        "setup: EnableKey must be served, got {} {}",
        enabled.status,
        String::from_utf8_lossy(&enabled.body)
    );
    make_update_due(&engine);
    let served = json_call(
        &router,
        "PUT",
        &format!("/2015-03-31/functions/{name}/configuration"),
        &json!({
            "DurableConfig": { "ExecutionTimeout": EXECUTION_TIMEOUT, "KMSKeyArn": replacement },
        }),
    )
    .await;
    assert_eq!(
        served.status,
        200,
        "case \"the identical update once the key is enabled\": expected 200, got {} {}",
        served.status,
        String::from_utf8_lossy(&served.body)
    );
    assert_eq!(
        configured_durable_key(&router, name).await.as_deref(),
        Some(replacement.as_str()),
        "case \"the identical update once the key is enabled\": expected the function to hold \
         the key the update named"
    );
}

/// Assert that `answered` either applied the configuration (`served`, answering `success`) or
/// refused it with the modelled 400 and `message`.
fn assert_configured(case: &str, answered: &Answer, success: u16, served: bool, message: &str) {
    if served {
        assert_eq!(
            answered.status,
            success,
            "case {case:?}: expected the configuration to be applied with {success}, got {} {}",
            answered.status,
            String::from_utf8_lossy(&answered.body)
        );
        return;
    }
    assert_eq!(
        answered.status,
        400,
        "case {case:?}: expected HTTP 400, got {} {}",
        answered.status,
        String::from_utf8_lossy(&answered.body)
    );
    assert_eq!(
        answered.error_code(),
        INVALID_PARAMETER,
        "case {case:?}: expected {INVALID_PARAMETER}, got {}",
        answered.error_code()
    );
    assert_eq!(
        message_of(answered),
        message,
        "case {case:?}: expected {message:?}, got {:?}",
        message_of(answered)
    );
}

/// Assert that the account holds the function `name` exactly when the create that named it was
/// served: a refused create stores nothing at all.
async fn assert_stored(router: &MultiServiceRouter, case: &str, name: &str, created: bool) {
    let read = json_call(
        router,
        "GET",
        &format!("/2015-03-31/functions/{name}/configuration"),
        &Value::Null,
    )
    .await;
    let expected = if created { 200 } else { 404 };
    assert_eq!(
        read.status,
        expected,
        "case {case:?}: expected the configuration read to answer {expected}, got {} {}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
}

/// Lambda's own sentence for the key management it could not perform on a function's
/// ENVIRONMENT key, with the key service's answer relayed after it: the class that service
/// states a key-state refusal under and the sentence it states about the key.
///
/// Written out here rather than read from the implementation, so a wrong constant there cannot
/// make this pass.
fn grant_refusal_message(key_arn: &str, key_state: &str) -> String {
    format!(
        "Lambda was unable to configure your environment variables because the KMS key is \
         invalid for CreateGrant. Please check your KMS key settings. KMS Exception: \
         KMSInvalidStateExceptionKMS Message: {key_arn} is {state}.",
        state = key_state_prose(key_state)
    )
}

/// How Lambda words the refusal of a DURABLE configuration naming a key in a state it cannot
/// wrap a data key from: the member, the value the request carried and the key state the key
/// service reports. Written out here for the same reason as [`grant_refusal_message`].
fn durable_refusal_message(key_arn: &str, key_state: &str) -> String {
    format!(
        "The DurableConfig.KMSKeyArn value {key_arn} is not enabled (key state: {key_state}). \
         Durable Functions require an enabled KMS key."
    )
}

/// A `KeyState` as the key service words it in a sentence about the key: its camel-case words,
/// lowercased (source: the key service's `KeyState` enum,
/// `smithy_query(query="shape",shape="KeyState",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`).
fn key_state_prose(key_state: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    for letter in key_state.chars() {
        if letter.is_uppercase() && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        word.extend(letter.to_lowercase());
    }
    if !word.is_empty() {
        words.push(word);
    }
    words.join(" ")
}

/// The `CreateFunction` body of a function named `name`, carrying no key of its own. Nothing
/// here invokes the function, so its package needs no runnable handler.
fn create_body(name: &str) -> Value {
    json!({
        "FunctionName": name,
        "Role": ROLE,
        "Runtime": "python3.12",
        "Handler": "lambda_function.lambda_handler",
        "Timeout": 30,
        "Code": { "ZipFile": zip_file(&package_bytes(64)) },
    })
}

/// A function carrying no key at all, created and asserted to have been created.
async fn create_plain_function(router: &MultiServiceRouter, name: &str) {
    let created = create_function(router, &create_body(name)).await;
    assert_eq!(
        created.status,
        201,
        "setup {name:?}: expected 201 from CreateFunction, got {} {}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
}

/// The key the function's STORED durable configuration reports, read back through
/// `GetFunctionConfiguration`.
async fn configured_durable_key(router: &MultiServiceRouter, name: &str) -> Option<String> {
    let read = json_call(
        router,
        "GET",
        &format!("/2015-03-31/functions/{name}/configuration"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        read.status,
        200,
        "setup: the configuration read of {name:?} must be served, got {} {}",
        read.status,
        String::from_utf8_lossy(&read.body)
    );
    read.json()
        .pointer("/DurableConfig/KMSKeyArn")
        .and_then(Value::as_str)
        .map(str::to_string)
}
