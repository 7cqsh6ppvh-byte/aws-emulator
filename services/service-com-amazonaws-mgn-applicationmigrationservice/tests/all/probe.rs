// SPDX-License-Identifier: CC0-1.0

//! A probe of `InitializeService` — the call a client makes to onboard an account — against
//! the account this emulator serves, driven end to end over HTTP.
//!
//! THE RULE UNDER TEST: `InitializeService` is idempotent and carries no output
//! (`smithy_query(query="operation",operation="InitializeService")`: no input or output
//! members, `http` code 204), so every call of it on the account this emulator serves answers
//! the documented empty 204 and leaves everything that account already holds exactly as it
//! was — the first call included, that account being onboarded for as long as the emulator is
//! up.
//!
//! The rows differ along what the rule generalises over: how many times the call has been made
//! (the first, a repeat, a third) and whether the account already holds records when it is
//! made.
//!
//! The harness (`Mgn`, the region and account constants) is the one `application_lifecycle.rs`
//! defines.

use serde_json::json;

use crate::application_lifecycle::Mgn;

/// The status the model states for this operation's success, and the body it carries: none.
const ONBOARDED: u16 = 204;

/// Repeated `InitializeService` calls answer the modelled empty 204 and disturb nothing the
/// account holds.
#[tokio::test]
async fn initialize_service_is_idempotent_and_disturbs_nothing() {
    let mgn = Mgn::new();

    // Before anything is held: the first call is already a repeat of a state the account is
    // in, so it answers the same 204 as every later one.
    let (status, _, body) = mgn
        .call_http("POST", "/InitializeService", Some(&json!({})))
        .await;
    assert_eq!(
        status, ONBOARDED,
        "the first InitializeService expected {ONBOARDED}, got {status} with {body:?}"
    );

    let (status, created) = mgn.call("CreateWave", &json!({"name": "held-wave"})).await;
    assert_eq!(
        status, 201,
        "CreateWave expected 201, got {status} with {created:?}"
    );
    let wave_id = created["waveID"].as_str().unwrap_or_default().to_string();

    for round in 1..=3 {
        let (status, _, body) = mgn
            .call_http("POST", "/InitializeService", Some(&json!({})))
            .await;
        assert_eq!(
            status, ONBOARDED,
            "round {round}: InitializeService expected {ONBOARDED}, got {status} with {body:?}"
        );
        assert!(
            body.is_null(),
            "round {round}: the modelled 204 answer carries no body, got {body:?}"
        );

        let (status, waves) = mgn.call("ListWaves", &json!({})).await;
        let listed: Vec<&str> = waves["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["waveID"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            (status, listed.as_slice()),
            (200, [wave_id.as_str()].as_slice()),
            "round {round}: InitializeService must leave the stored waves as they were, got \
             {status} with {waves:?}"
        );
    }
}
