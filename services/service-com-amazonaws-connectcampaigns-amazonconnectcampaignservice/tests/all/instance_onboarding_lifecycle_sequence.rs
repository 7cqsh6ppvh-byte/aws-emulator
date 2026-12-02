// SPDX-License-Identifier: CC0-1.0

//! One Amazon Connect instance taken through the WHOLE Campaigns onboarding lifecycle in
//! one sequence, end to end over HTTP: start the onboarding job, repeat the start while it
//! is still running, let the clock finish it, read the configuration it produced, delete
//! that configuration, and then ask for it and delete it again.
//!
//! RULE under test: deleting an instance's Campaigns configuration ENDS its onboarding, so
//! every later call about that configuration answers the absent resource — and each of
//! those operations answers in the words recorded for IT: the operation that DELETES a
//! configuration an instance has none of states the onboarding condition in fixed words
//! that interpolate nothing from the request or from state, while the operation that
//! REPORTS one names the configuration and the id the request carried. The delete is
//! `@idempotent` in the model
//! (`smithy_query(query="operation", operation="DeleteConnectInstanceConfig")`) but is NOT
//! a silent success once the configuration is gone: it is the modelled
//! `ResourceNotFoundException` (HTTP 404) every time.
//!
//! Driven over a TABLE whose rows differ along what the rule generalises over — the form
//! of the `InstanceId` the path label carries (len 0..256, pattern `^[a-zA-Z0-9_\-.]*$`,
//! from `smithy_query(query="shape", shape="InstanceId")`) and the `EncryptionConfig` the
//! onboarding persisted (`smithy_query(query="shape", shape="EncryptionConfig")`), plus
//! how many times the gone configuration is asked for again — rather than along one
//! recorded request. The clock-owed step of the job is reached through the record's own due
//! instant, so no case waits on the wall clock.

use serde_json::{json, Value};
use service_com_amazonaws_connectcampaigns_amazonconnectcampaignservice::state::{
    ONBOARDING_STATUS_IN_PROGRESS, ONBOARDING_STATUS_SUCCEEDED,
};

use super::common::{
    call, hold_the_job_unfinished, job_status, reach_the_due_instant, router, Answer, Harness,
    KEY_ARN,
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

/// `StartInstanceOnboardingJob` for `instance` with `encryption_config`.
async fn start(harness: &Harness, instance: &str, encryption_config: &Value) -> Answer {
    call(
        harness,
        REGION,
        "PUT",
        &format!("/connect-instance/{instance}/onboarding"),
        &json!({"encryptionConfig": encryption_config}),
    )
    .await
}

/// `GetInstanceOnboardingJobStatus` for `instance`.
async fn status(harness: &Harness, instance: &str) -> Answer {
    call(
        harness,
        REGION,
        "GET",
        &format!("/connect-instance/{instance}/onboarding"),
        &Value::Null,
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

/// The `enabled` / `keyArn` / `encryptionType` of an `EncryptionConfig` as JSON — the one
/// reader both a request body and a response body are read through, so a case compares
/// what it sent with what came back rather than with a literal written twice.
fn encryption_members(encryption_config: &Value) -> (bool, Option<String>, Option<String>) {
    (
        encryption_config
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        encryption_config
            .get("keyArn")
            .and_then(Value::as_str)
            .map(str::to_string),
        encryption_config
            .get("encryptionType")
            .and_then(Value::as_str)
            .map(str::to_string),
    )
}

/// The `encryptionConfig` of the configuration `answer` reports, read through
/// [`encryption_members`], or `None` when it reports no configuration at all.
fn reported_encryption(answer: &Answer) -> Option<(bool, Option<String>, Option<String>)> {
    answer
        .body
        .pointer("/connectInstanceConfig/encryptionConfig")
        .map(encryption_members)
}

/// The table every row of the lifecycle is driven over: `(case, the instance id, the
/// encryption config the onboarding persists, how many times the gone configuration is
/// asked to be deleted again)`.
fn rows() -> Vec<(&'static str, String, Value, usize)> {
    vec![
        (
            "one character, the service's own key, one repeat delete",
            "v".to_string(),
            json!({"enabled": false}),
            1,
        ),
        (
            "uuid form, a customer KMS key, two repeat deletes",
            "4a1f7c52-6b83-4d19-9e07-b2c5d8307f64".to_string(),
            json!({"enabled": true, "encryptionType": "KMS", "keyArn": KEY_ARN}),
            2,
        ),
        (
            "every admitted punctuation, the supported type with no key, three repeat deletes",
            "u.v_w-X3".to_string(),
            json!({"enabled": false, "encryptionType": "KMS"}),
            3,
        ),
        (
            "36 characters (the attribute ceiling), a key with no type, one repeat delete",
            "n".repeat(36),
            json!({"enabled": true, "keyArn": KEY_ARN}),
            1,
        ),
    ]
}

#[tokio::test]
async fn the_whole_onboarding_lifecycle_ends_with_the_not_onboarded_refusal() {
    for (case, instance, encryption_config, repeat_deletes) in rows() {
        let harness = router();
        harness.register_connect_instance(REGION, &instance);
        let config_absent = CONFIG_ABSENT_WORDING.replace("{id}", &instance);

        // The job is owed by the clock, so a caller acting straight after the start still
        // sees it running — and an instance whose job has not finished has no
        // configuration yet.
        let started = start(&harness, &instance, &encryption_config).await;
        assert_eq!(
            (started.status, job_status(&started)),
            (200, ONBOARDING_STATUS_IN_PROGRESS),
            "case {case:?}: expected a started job reported as running, got {} {}",
            started.status,
            started.body
        );
        hold_the_job_unfinished(&harness, &instance);
        let too_early = read_config(&harness, &instance).await;
        assert_eq!(
            (too_early.status, too_early.message().to_string()),
            (404, config_absent.clone()),
            "case {case:?}: expected no config while the job is unfinished, got {} {}",
            too_early.status,
            too_early.body
        );

        // The start is `@idempotent`: repeated while the job is under way it reports the
        // job under way rather than refusing or starting a second one.
        let repeated = start(&harness, &instance, &encryption_config).await;
        assert_eq!(
            (repeated.status, job_status(&repeated)),
            (200, ONBOARDING_STATUS_IN_PROGRESS),
            "case {case:?}: expected the repeated start to report the running job, got {} {}",
            repeated.status,
            repeated.body
        );

        // The clock reaches what the job was due at, and the configuration is then the
        // finished record projected — the encryption config the start persisted included.
        reach_the_due_instant(&harness, &instance);
        let polled = status(&harness, &instance).await;
        assert_eq!(
            (polled.status, job_status(&polled)),
            (200, ONBOARDING_STATUS_SUCCEEDED),
            "case {case:?}: expected the finished job, got {} {}",
            polled.status,
            polled.body
        );
        let served = read_config(&harness, &instance).await;
        assert_eq!(
            (
                served.status,
                served
                    .body
                    .pointer("/connectInstanceConfig/connectInstanceId")
                    .and_then(Value::as_str),
                reported_encryption(&served),
            ),
            (
                200,
                Some(instance.as_str()),
                Some(encryption_members(&encryption_config))
            ),
            "case {case:?}: expected the onboarded config to be the one persisted, got {} {}",
            served.status,
            served.body
        );

        // Deleting the configuration ends the onboarding: the delete answers the modelled
        // Unit output, so no body at all.
        let deleted = delete_config(&harness, &instance).await;
        assert_eq!(
            (deleted.status, deleted.body.clone()),
            (200, Value::Null),
            "case {case:?}: expected the config delete to be served with no body, got {} {}",
            deleted.status,
            deleted.body
        );

        // What the delete ended, asked for through the operation that REPORTS a
        // configuration: its own sentence, naming the configuration and the id asked about.
        let read_back = read_config(&harness, &instance).await;
        assert_eq!(
            (
                read_back.status,
                read_back.error_code.ends_with("ResourceNotFoundException"),
                read_back.message().to_string(),
            ),
            (404, true, config_absent.clone()),
            "case {case:?}: expected the read of the deleted config to be \
             {config_absent:?}, got {} {:?} {}",
            read_back.status,
            read_back.error_code,
            read_back.body
        );

        // And asked again through the DELETE: not a silent success, and not the read's
        // sentence either — the onboarding condition in fixed words, the same however many
        // times it is asked and whatever id the path label carried.
        for attempt in 1..=repeat_deletes {
            let again = delete_config(&harness, &instance).await;
            assert_eq!(
                (
                    again.status,
                    again.error_code.ends_with("ResourceNotFoundException"),
                    again.message().to_string(),
                ),
                (404, true, NOT_ONBOARDED_WORDING.to_string()),
                "case {case:?} (delete attempt {attempt} after the served one): expected \
                 HTTP 404 ResourceNotFoundException with {NOT_ONBOARDED_WORDING:?}, got \
                 {} {:?} {}",
                again.status,
                again.error_code,
                again.body
            );
            assert!(
                !again.message().contains(instance.as_str()),
                "case {case:?} (delete attempt {attempt}): expected the refusal to carry \
                 nothing of the request, got {:?}",
                again.message()
            );
            assert_ne!(
                again.message(),
                read_back.message(),
                "case {case:?} (delete attempt {attempt}): expected the delete and the read \
                 to keep their own sentences, both read {:?}",
                again.message()
            );
        }

        // The lifecycle has a way back in: the instance can be onboarded again, and the
        // configuration it then reports is the new job's own.
        let reonboarded = start(&harness, &instance, &json!({"enabled": false})).await;
        assert_eq!(
            (reonboarded.status, job_status(&reonboarded)),
            (200, ONBOARDING_STATUS_IN_PROGRESS),
            "case {case:?}: expected a fresh onboarding job after the delete, got {} {}",
            reonboarded.status,
            reonboarded.body
        );
        reach_the_due_instant(&harness, &instance);
        let after = read_config(&harness, &instance).await;
        assert_eq!(
            (
                after.status,
                reported_encryption(&after),
            ),
            (200, Some(encryption_members(&json!({"enabled": false})))),
            "case {case:?}: expected the re-onboarded config, got {} {}",
            after.status,
            after.body
        );
    }
}
