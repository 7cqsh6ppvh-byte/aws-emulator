// SPDX-License-Identifier: CC0-1.0

//! What a repeat `CreateStateMachine` under a name already in use is refused with when
//! the only thing it differs in is the VERSION it asks for, driven over this service's
//! own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! The rules under test:
//!
//! 1. `StateMachineAlreadyExists` (HTTP 400) states WHICH collision it is when the
//!    repeat differs from the stored record only in the version it asks for: the name is
//!    already held WITH a published version, or WITHOUT one — in which case the refusal
//!    names `PublishStateMachineVersion` as the operation that publishes one — or with a
//!    published version described differently. Each sentence is fixed text carrying no
//!    value of the request or of the stored record, where a repeat differing in the
//!    state machine's own configuration states the ARN of the record holding the name
//!    (`tests/all/state_machine_name_conflict_message.rs` owns that rule);
//! 2. the refusal is a refusal: no version is published for it, so the versions the
//!    state machine holds are the ones it held before the repeat;
//! 3. a repeat that asks for the SAME version is the same request, which
//!    "CreateStateMachine is an idempotent API" serves with the first response — the
//!    same `stateMachineArn` and the same `stateMachineVersionArn`.
//!
//! The rows differ along what rule 1 generalises over: which publish state the name is
//! held under, which one the repeat asks for, whether the repeat spells `publish` out or
//! leaves it to its default, and whether the two descriptions differ by one being
//! absent or by both being written differently.
//!
//! The harness (`Emulator`, `string`, `error_code`) is the one `state_machine_lifecycle`
//! builds; `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{
    error_code, string, Emulator, HELLO_DEFINITION, ROLE_ARN,
};

/// A definition different from [`HELLO_DEFINITION`], for the control row whose repeat
/// differs in the state machine's own configuration.
const OTHER_DEFINITION: &str =
    r#"{"StartAt":"Bye","States":{"Bye":{"Type":"Pass","Result":{"msg":"bye"},"End":true}}}"#;

/// The condition every refusal about a state machine whose name is in use states.
const ALREADY_EXISTS: &str = "State Machine Already Exists";

/// `CreateStateMachine` for `name` with the members `asks` carries beside the name, the
/// definition and the role.
async fn create(emulator: &Emulator, name: &str, asks: &Value) -> (u16, Value) {
    let mut request = json!({
        "name": name,
        "definition": HELLO_DEFINITION,
        "roleArn": ROLE_ARN,
    });
    for (member, value) in asks.as_object().expect("the row's members") {
        request[member] = value.clone();
    }
    emulator.call("CreateStateMachine", &request).await
}

/// The version ARNs `ListStateMachineVersions` reports for `machine`, newest first.
async fn versions(emulator: &Emulator, machine: &str) -> Vec<String> {
    let listed = emulator
        .ok(
            "ListStateMachineVersions",
            &json!({ "stateMachineArn": machine }),
        )
        .await;
    listed
        .get("stateMachineVersions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|version| {
            version
                .get("stateMachineVersionArn")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect()
}

/// A repeat differing only in the version it asks for is told which publish state the
/// name is already held under, and leaves the versions the state machine holds alone.
#[tokio::test]
async fn a_repeat_asking_for_another_version_states_the_publish_state() {
    let emulator = Emulator::new();

    // (case, what the first create asked for, what the repeat asks for, the reason the
    // refusal must state). The rows span both directions of the publish state, both ways
    // of asking for no version, and both ways two descriptions differ.
    let rows: Vec<(&str, Value, Value, String)> = vec![
        (
            "held with a version, repeated with publish left to its default",
            json!({ "publish": true, "versionDescription": "v1" }),
            json!({}),
            "This state machine was already created with a published version.".to_string(),
        ),
        (
            "held with a version, repeated with publish spelled out as false",
            json!({ "publish": true, "versionDescription": "v1" }),
            json!({ "publish": false }),
            "This state machine was already created with a published version.".to_string(),
        ),
        (
            "held with a version it was given no description for, repeated without one",
            json!({ "publish": true }),
            json!({ "publish": false }),
            "This state machine was already created with a published version.".to_string(),
        ),
        (
            "held without a version, repeated asking for one it describes",
            json!({}),
            json!({ "publish": true, "versionDescription": "v1" }),
            "This state machine was already created without a published version. Please use \
             PublishStateMachineVersion to publish a version."
                .to_string(),
        ),
        (
            "held without a version, repeated asking for one it describes with nothing",
            json!({ "publish": false }),
            json!({ "publish": true }),
            "This state machine was already created without a published version. Please use \
             PublishStateMachineVersion to publish a version."
                .to_string(),
        ),
        (
            "held with a described version, repeated with another description",
            json!({ "publish": true, "versionDescription": "v1" }),
            json!({ "publish": true, "versionDescription": "v2-different" }),
            "This state machine was already created with a published version using a different \
             description."
                .to_string(),
        ),
        (
            "held with an undescribed version, repeated with a description",
            json!({ "publish": true }),
            json!({ "publish": true, "versionDescription": "described now" }),
            "This state machine was already created with a published version using a different \
             description."
                .to_string(),
        ),
        (
            "held with a described version, repeated with none",
            json!({ "publish": true, "versionDescription": "v1" }),
            json!({ "publish": true }),
            "This state machine was already created with a published version using a different \
             description."
                .to_string(),
        ),
    ];

    for (index, (case, held, repeat, reason)) in rows.into_iter().enumerate() {
        let name = format!("publish-state-{index}");
        let (status, created) = create(&emulator, &name, &held).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the first create to be served, got {status} with {created:?}"
        );
        let machine = string(&created, "stateMachineArn");
        let held_versions = versions(&emulator, &machine).await;

        let (status, body) = create(&emulator, &name, &repeat).await;
        let code = error_code(&body);
        assert_eq!(
            (status, code.as_str()),
            (400, "StateMachineAlreadyExists"),
            "case {case:?}: expected 400 StateMachineAlreadyExists, got {status} {code} with \
             {body:?}"
        );
        let expected = format!("{ALREADY_EXISTS}: {reason}");
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: expected the message {expected:?}, got {body:?}"
        );

        // The refusal published nothing: the versions the state machine holds are the
        // ones it held before the repeat.
        let after = versions(&emulator, &machine).await;
        assert_eq!(
            after, held_versions,
            "case {case:?}: the refused repeat must publish no version, expected \
             {held_versions:?}, got {after:?}"
        );
    }
}

/// A repeat differing in the state machine's own CONFIGURATION keeps the ARN form, even
/// when the version it asks for is the stored record's: what the publish-state sentences
/// report is the version, so a conflict that is not about the version does not reach
/// them.
#[tokio::test]
async fn a_repeat_differing_in_the_configuration_still_states_the_arn() {
    let emulator = Emulator::new();

    // The rows differ along the publish state the two creates AGREE on, which is what
    // makes the collision the configuration's.
    for (index, (case, publish)) in [
        ("both creates publish a described version", true),
        ("neither create publishes a version", false),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("configuration-conflict-{index}");
        let mut held = json!({ "publish": publish });
        if publish {
            held["versionDescription"] = json!("same");
        }
        let (status, created) = create(&emulator, &name, &held).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the first create to be served, got {status} with {created:?}"
        );
        let machine = string(&created, "stateMachineArn");

        let mut repeat = held.clone();
        repeat["definition"] = json!(OTHER_DEFINITION);
        let (status, body) = create(&emulator, &name, &repeat).await;
        let code = error_code(&body);
        let expected = format!("{ALREADY_EXISTS}: '{machine}'");
        assert_eq!(
            (status, code.as_str(), body.get("message").and_then(Value::as_str)),
            (400, "StateMachineAlreadyExists", Some(expected.as_str())),
            "case {case:?}: expected {expected:?}, got {status} {code} with {body:?}"
        );
    }
}

/// A repeat asking for the SAME version is the same request: the first response again,
/// version ARN included, and no second version published.
#[tokio::test]
async fn a_repeat_asking_for_the_same_version_is_idempotent() {
    let emulator = Emulator::new();

    // The rows differ along the version the pair asks for: a described one, an
    // undescribed one, and none at all.
    for (index, (case, asks)) in [
        (
            "a published version with a description",
            json!({ "publish": true, "versionDescription": "v1" }),
        ),
        ("a published version with none", json!({ "publish": true })),
        ("no published version", json!({ "publish": false })),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("idempotent-publish-{index}");
        let (status, created) = create(&emulator, &name, &asks).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the first create to be served, got {status} with {created:?}"
        );
        let (status, again) = create(&emulator, &name, &asks).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the repeat to be served, got {status} with {again:?}"
        );
        assert_eq!(
            again, created,
            "case {case:?}: expected the first response again, got {again:?}"
        );

        let machine = string(&created, "stateMachineArn");
        let held = versions(&emulator, &machine).await;
        let expected = usize::from(asks.get("publish") == Some(&json!(true)));
        assert_eq!(
            held.len(),
            expected,
            "case {case:?}: expected {expected} version(s) after the idempotent repeat, got \
             {held:?}"
        );
    }
}
