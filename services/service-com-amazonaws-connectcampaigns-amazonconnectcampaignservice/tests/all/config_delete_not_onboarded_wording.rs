// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS the refusal of a request to delete the Campaigns configuration
//! of an Amazon Connect instance that has none, end to end over HTTP.
//!
//! RULE under test: `DeleteConnectInstanceConfig` (DELETE
//! `/connect-instance/{connectInstanceId}/config`,
//! `smithy_query(query="operation", operation="DeleteConnectInstanceConfig")`) refuses an
//! instance with no configuration with the modelled `ResourceNotFoundException` (HTTP 404)
//! whose message STATES THE CONDITION — the instance is not onboarded — in fixed words
//! that interpolate nothing from the request or from state, so every refusal of this class
//! reads the same whatever id was asked about and however the configuration came to be
//! absent. The operation that REPORTS a configuration (`GetConnectInstanceConfig`) keeps
//! its own sentence for the same missing resource, naming the configuration and the id the
//! request carried, because each operation answers an outcome in the words recorded for
//! THAT operation.
//!
//! Driven over a TABLE whose rows differ along what the rule generalises over — the form
//! of the `InstanceId` the request carries (len 0..256, pattern `^[a-zA-Z0-9_\-.]*$`, from
//! `smithy_query(query="shape", shape="InstanceId")`) and HOW the instance came to have no
//! configuration: never held by the account, held but never onboarded, onboarding still
//! unfinished, onboarded and then deleted, and onboarded, deleted, onboarded and deleted
//! again — rather than along one recorded request.

use serde_json::{json, Value};

use super::common::{
    call, hold_the_job_unfinished, reach_the_due_instant, router, Answer, Harness,
};

/// The region every case here signs for; nothing in an onboarding record is
/// region-dependent, so one is enough.
const REGION: &str = "us-east-1";

/// The sentence the DELETE of a configuration an instance has none of is refused with:
/// the condition itself, with no place for anything of the request. Written out here
/// rather than read back out of the implementation, so this suite pins the wording.
const NOT_ONBOARDED_WORDING: &str = "Instance is not onboarded";

/// The sentence the READ of that same missing configuration is refused with: fixed text
/// around the id the request carried, where `{id}` goes. Written out for the same reason.
const CONFIG_ABSENT_WORDING: &str = "ConnectInstanceConfig not found {id}.";

/// How the instance of a row came to have no Campaigns configuration.
#[derive(Debug, Clone, Copy)]
enum HowItIsAbsent {
    /// The account never held an instance under that id.
    NeverHeld,
    /// The account holds the instance and nothing ever onboarded it.
    HeldButNeverOnboarded,
    /// An onboarding job was started and has not finished, so there is no configuration
    /// yet.
    JobUnfinished,
    /// The instance was onboarded and its configuration then deleted.
    OnboardedThenDeleted,
    /// The instance went round the lifecycle twice: onboarded, deleted, onboarded again
    /// and deleted again.
    OnboardedAndDeletedTwice,
}

/// `StartInstanceOnboardingJob` for `instance`, with the service's own encryption key.
async fn start(harness: &Harness, instance: &str) -> Answer {
    call(
        harness,
        REGION,
        "PUT",
        &format!("/connect-instance/{instance}/onboarding"),
        &json!({"encryptionConfig": {"enabled": false}}),
    )
    .await
}

/// `GetConnectInstanceConfig` for `instance`.
async fn read_config(harness: &Harness, instance: &str) -> Answer {
    call(
        harness,
        REGION,
        "GET",
        &format!("/connect-instance/{instance}/config"),
        &Value::Null,
    )
    .await
}

/// `DeleteConnectInstanceConfig` for `instance`.
async fn delete_config(harness: &Harness, instance: &str) -> Answer {
    call(
        harness,
        REGION,
        "DELETE",
        &format!("/connect-instance/{instance}/config"),
        &Value::Null,
    )
    .await
}

/// Take `instance` through one finished onboarding and then delete the configuration it
/// got, asserting each step was served — the fixture for the rows whose configuration is
/// absent because it was deleted.
async fn onboard_then_delete(harness: &Harness, instance: &str, case: &str) {
    harness.register_connect_instance(REGION, instance);
    let started = start(harness, instance).await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: expected the onboarding of {instance:?} to be served, got {} {}",
        started.status, started.body
    );
    reach_the_due_instant(harness, instance);
    let deleted = delete_config(harness, instance).await;
    assert_eq!(
        deleted.status, 200,
        "case {case:?}: expected the config delete to be served, got {} {}",
        deleted.status, deleted.body
    );
}

/// Put `instance` into the state `how` names, so the row that follows asks about an
/// instance that genuinely has no configuration.
async fn reach_the_absent_state(harness: &Harness, instance: &str, how: HowItIsAbsent, case: &str) {
    match how {
        HowItIsAbsent::NeverHeld => {}
        HowItIsAbsent::HeldButNeverOnboarded => harness.register_connect_instance(REGION, instance),
        HowItIsAbsent::JobUnfinished => {
            harness.register_connect_instance(REGION, instance);
            let started = start(harness, instance).await;
            assert_eq!(
                started.status, 200,
                "case {case:?}: expected the onboarding of {instance:?} to be served, got {} {}",
                started.status, started.body
            );
            // The job stays unfinished for as long as this case needs, decided by the
            // record's own due instant rather than by how fast the host runs.
            hold_the_job_unfinished(harness, instance);
        }
        HowItIsAbsent::OnboardedThenDeleted => onboard_then_delete(harness, instance, case).await,
        HowItIsAbsent::OnboardedAndDeletedTwice => {
            onboard_then_delete(harness, instance, case).await;
            onboard_then_delete(harness, instance, case).await;
        }
    }
}

/// The table every case below is driven over.
fn rows() -> Vec<(&'static str, String, HowItIsAbsent)> {
    vec![
        (
            "the uuid form, never held by the account",
            "6f2b81c4-39ad-4e52-8c70-1de4a9b35f27".to_string(),
            HowItIsAbsent::NeverHeld,
        ),
        (
            "one character, held but never onboarded",
            "k".to_string(),
            HowItIsAbsent::HeldButNeverOnboarded,
        ),
        (
            "every admitted punctuation, onboarding job unfinished",
            "p.q_r-S7".to_string(),
            HowItIsAbsent::JobUnfinished,
        ),
        (
            "the uuid form, onboarded and then deleted",
            "d41c7b06-5e92-4a38-b7f1-02ca6d85e913".to_string(),
            HowItIsAbsent::OnboardedThenDeleted,
        ),
        (
            "36 characters (the attribute ceiling), onboarded and deleted twice",
            "m".repeat(36),
            HowItIsAbsent::OnboardedAndDeletedTwice,
        ),
    ]
}

/// Every refusal of this class reads the same fixed sentence: it states the onboarding
/// condition and carries nothing of the request — not the id in the path label, and not
/// any value of what the store holds — whatever the id's form and however its
/// configuration came to be absent.
#[tokio::test]
async fn the_config_delete_states_the_onboarding_condition_in_fixed_words() {
    for (case, instance, how) in rows() {
        let harness = router();
        // One OTHER instance is onboarded in every case, so each miss below is a miss of
        // its own instance and not of an empty store.
        harness.register_connect_instance(REGION, "the-onboarded-sibling");
        let onboarding = start(&harness, "the-onboarded-sibling").await;
        assert_eq!(
            onboarding.status, 200,
            "case {case:?}: expected the sibling's onboarding to be served, got {} {}",
            onboarding.status, onboarding.body
        );
        reach_the_due_instant(&harness, "the-onboarded-sibling");

        reach_the_absent_state(&harness, &instance, how, case).await;

        let refused = delete_config(&harness, &instance).await;
        assert_eq!(
            (
                refused.status,
                refused.error_code.ends_with("ResourceNotFoundException"),
                refused.message().to_string(),
            ),
            (404, true, NOT_ONBOARDED_WORDING.to_string()),
            "case {case:?}: expected HTTP 404 ResourceNotFoundException with \
             {NOT_ONBOARDED_WORDING:?}, got {} {:?} {}",
            refused.status,
            refused.error_code,
            refused.body
        );
        // The sentence is FIXED: nothing of the request is interpolated into it, so the
        // id the path label carried appears nowhere in it.
        assert!(
            !refused.message().contains(instance.as_str()),
            "case {case:?}: expected the refusal to name nothing of the request, got {:?}",
            refused.message()
        );
        // A refusal is repeatable and wrote nothing: asking again reads the same.
        let again = delete_config(&harness, &instance).await;
        assert_eq!(
            (again.status, again.message().to_string()),
            (404, NOT_ONBOARDED_WORDING.to_string()),
            "case {case:?}: expected the repeated delete to read the same, got {} {}",
            again.status,
            again.body
        );
    }
}

/// The READ of the same missing configuration keeps its own sentence, which names the
/// configuration and the id the request carried: one outcome, two operations, each
/// answering in the words recorded for it — so the two sentences are never the same text
/// for the same instance.
#[tokio::test]
async fn the_config_read_keeps_its_own_sentence_for_the_same_missing_config() {
    for (case, instance, how) in rows() {
        let harness = router();
        reach_the_absent_state(&harness, &instance, how, case).await;

        let read = read_config(&harness, &instance).await;
        let expected = CONFIG_ABSENT_WORDING.replace("{id}", &instance);
        assert_eq!(
            (
                read.status,
                read.error_code.ends_with("ResourceNotFoundException"),
                read.message().to_string(),
            ),
            (404, true, expected.clone()),
            "case {case:?}: expected HTTP 404 ResourceNotFoundException with {expected:?}, \
             got {} {:?} {}",
            read.status,
            read.error_code,
            read.body
        );
        let refused = delete_config(&harness, &instance).await;
        assert_ne!(
            refused.message(),
            read.message(),
            "case {case:?}: expected the delete and the read to keep their own sentences, \
             both read {:?}",
            read.message()
        );
    }
}
