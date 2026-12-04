// SPDX-License-Identifier: CC0-1.0

//! The Connect-instance onboarding job, end to end over the wire.
//!
//! Every case drives real HTTP through the router the production entrypoint serves,
//! so each assertion exercises the restJson1 wire protocol, the modelled constraints
//! and the handlers together. The rules under test:
//!
//! * `StartInstanceOnboardingJob` PERSISTS the `encryptionConfig` it is given as the
//!   named instance's onboarding record and reports that record's job status, which
//!   is `IN_PROGRESS` until the job is due to have settled — whatever the instance id
//!   or the encryption config — and `SUCCEEDED` from then on for a job whose encryption
//!   key the service can use (what a job whose key it cannot use settles on is
//!   `onboarding_job_failure`'s rule);
//! * `GetInstanceOnboardingJobStatus` only REPORTS: polling it never starts or moves
//!   a job, repeated reads at the same point of the job agree, and an instance with
//!   no record is HTTP 404 `ResourceNotFoundException`;
//! * the record a start call leaves is that ONE call's: repeating the call with the
//!   config the instance is already on changes nothing (the operation is
//!   `@idempotent`), while a call that asks for a different config starts the job that
//!   puts the instance on it, so the record carries that call's config and that job's
//!   outcome together (what a changed KEY's outcome is, is `onboarding_job_failure`'s
//!   rule);
//! * a `keyArn` is required when encryption is `enabled`, and the only encryption
//!   type is the one `EncryptionType`'s catalog declares; a config that breaks
//!   either rule is HTTP 400 `ValidationException` and persists nothing.

use serde_json::{json, Value};
use service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::ops::types::INSTANCE_ONBOARDING_JOB_STATUS_CODE_VALUES;
use service_com_amazonaws_connectcampaignsv2_amazonconnectcampaignservicev2::state::{
    ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State, ONBOARDING_JOB_DURATION,
    ONBOARDING_STATUS_IN_PROGRESS, ONBOARDING_STATUS_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

use super::common::{call, error_code, router_with_engine, Harness};

/// The region every case here signs for; nothing in the onboarding record is
/// region-dependent, so one is enough.
const REGION: &str = "us-east-1";

/// `StartInstanceOnboardingJob` for `instance_id` with `encryption_config`, on an
/// instance registered in the account's Connect registry first — onboarding resolves
/// the `connectInstanceId` against it, and the suite covering THAT rule is
/// `instance_onboarding_requires_a_connect_instance`.
async fn start(
    router: &Harness,
    instance_id: &str,
    encryption_config: &Value,
) -> (u16, Value) {
    router.register_connect_instance(REGION, instance_id);
    call(
        router,
        REGION,
        "PUT",
        &format!("/v2/connect-instance/{instance_id}/onboarding"),
        &json!({"encryptionConfig": encryption_config}),
    )
    .await
}

/// `GetInstanceOnboardingJobStatus` for `instance_id`.
async fn get_status(router: &MultiServiceRouter, instance_id: &str) -> (u16, Value) {
    call(
        router,
        REGION,
        "GET",
        &format!("/v2/connect-instance/{instance_id}/onboarding"),
        &Value::Null,
    )
    .await
}

/// The `connectInstanceOnboardingJobStatus$status` a success body carries.
fn job_status(response: &Value) -> &str {
    response
        .get("connectInstanceOnboardingJobStatus")
        .and_then(|status| status.get("status"))
        .and_then(Value::as_str)
        .unwrap_or("<no status>")
}

/// How long past the job's own due instant a case keeps looking for the settled status
/// before it gives up. Generous: nothing these cases assert depends on how fast the
/// host runs, only on the job having reached the instant its record carries.
const SETTLE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

/// How long a case waits between two polls of the job's status.
const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(20);

/// Look again until `instance_id`'s job has left `IN_PROGRESS`, and answer the settled
/// read.
///
/// The wait is on the CONDITION the record's own due instant produces rather than on a
/// span of the clock: nothing in the emulator sleeps for the transition, and reporting
/// the status is a pure read, so polling it cannot move the job.
async fn settled_status(router: &Harness, instance_id: &str, case: &str) -> Value {
    let deadline = std::time::Instant::now() + ONBOARDING_JOB_DURATION + SETTLE_DEADLINE;
    loop {
        let (status, body) = get_status(router, instance_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetInstanceOnboardingJobStatus, \
             got {status} {body}"
        );
        if job_status(&body) != ONBOARDING_STATUS_IN_PROGRESS {
            return body;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the job never left {ONBOARDING_STATUS_IN_PROGRESS}, last read {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `enabled: false` — the service encrypts with its own key, so no `keyArn`.
fn service_key_config() -> Value {
    json!({"enabled": false})
}

/// Instance ids spanning `InstanceId` (len 1..256, pattern `^[-_.a-zA-Z0-9]+$`, from
/// `smithy_query(query="operation", operation="StartInstanceOnboardingJob")`): the
/// shortest id, the uuid form a Connect instance id takes, every punctuation
/// character the pattern admits, and the longest id the length bound allows.
fn instance_ids() -> Vec<(&'static str, String)> {
    vec![
        ("one character (length minimum)", "a".to_string()),
        (
            "uuid form",
            "11111111-2222-3333-4444-555555555555".to_string(),
        ),
        ("every admitted punctuation", "A-z_0.9".to_string()),
        ("256 characters (length maximum)", "i".repeat(256)),
    ]
}

#[test]
fn the_reported_statuses_are_the_modelled_wire_values() {
    // The wire contract, pinned against the model's own catalog
    // (`InstanceOnboardingJobStatusCode`: IN_PROGRESS, SUCCEEDED, FAILED) and against
    // the literals a client matches on, so the constants the cases below compare with
    // cannot drift off the model.
    assert_eq!(
        ONBOARDING_STATUS_IN_PROGRESS, "IN_PROGRESS",
        "case \"unfinished job\": expected the modelled wire value, got {ONBOARDING_STATUS_IN_PROGRESS:?}"
    );
    assert_eq!(
        ONBOARDING_STATUS_SUCCEEDED, "SUCCEEDED",
        "case \"finished job\": expected the modelled wire value, got {ONBOARDING_STATUS_SUCCEEDED:?}"
    );
    for status in [ONBOARDING_STATUS_IN_PROGRESS, ONBOARDING_STATUS_SUCCEEDED] {
        assert!(
            INSTANCE_ONBOARDING_JOB_STATUS_CODE_VALUES.contains(&status),
            "case {status:?}: expected a value from InstanceOnboardingJobStatusCode's catalog \
             {INSTANCE_ONBOARDING_JOB_STATUS_CODE_VALUES:?}"
        );
    }
}

#[tokio::test]
async fn a_started_job_is_in_progress_and_the_clock_moves_it_to_succeeded() {
    for (case, instance_id) in instance_ids() {
        let (router, engine) = router_with_engine();

        let (status, body) = start(&router, &instance_id, &service_key_config()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from StartInstanceOnboardingJob, got {status} {body}"
        );
        assert_eq!(
            job_status(&body),
            ONBOARDING_STATUS_IN_PROGRESS,
            "case {case:?}: a job the call has only just started is not finished yet, got {body}"
        );
        assert_eq!(
            body["connectInstanceOnboardingJobStatus"]["connectInstanceId"].as_str(),
            Some(instance_id.as_str()),
            "case {case:?}: the status names the instance it onboards, got {body}"
        );
        assert!(
            body["connectInstanceOnboardingJobStatus"]
                .get("failureCode")
                .is_none_or(Value::is_null),
            "case {case:?}: a job that has not failed carries no failureCode, got {body}"
        );

        // The record, not the response, is the source of truth: the config the call
        // carried is what the store holds for this instance.
        {
            let state = engine
                .state::<ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State>();
            let store = state.lock();
            let stored = store
                .instance_onboarding(REGION, &instance_id)
                .unwrap_or_else(|| panic!("case {case:?}: the start call stored no record"));
            assert!(
                !stored.encryption_config.enabled,
                "case {case:?}: expected the stored config to be the one sent (enabled=false), \
                 got {:?}",
                stored.encryption_config
            );
            assert_eq!(
                stored.encryption_config.key_arn, None,
                "case {case:?}: expected no stored keyArn, got {:?}",
                stored.encryption_config
            );
        }

        // Reporting the status does not finish the job: the span is never zero, so a
        // caller polling straight after the start call still sees the transient state.
        let (status, body) = get_status(&router, &instance_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetInstanceOnboardingJobStatus, \
             got {status} {body}"
        );
        assert_eq!(
            job_status(&body),
            ONBOARDING_STATUS_IN_PROGRESS,
            "case {case:?}: polling must not finish the job, got {body}"
        );

        let settled = settled_status(&router, &instance_id, case).await;
        assert_eq!(
            job_status(&settled),
            ONBOARDING_STATUS_SUCCEEDED,
            "case {case:?}: expected the job to have finished, got {settled}"
        );

        // Past the due instant the job has finished, and it stays finished: a read
        // is stable, so a second read of the same record agrees with the first.
        for read in 1..=2 {
            let (status, body) = get_status(&router, &instance_id).await;
            assert_eq!(
                status, 200,
                "case {case:?} read {read}: expected HTTP 200, got {status} {body}"
            );
            assert_eq!(
                job_status(&body),
                ONBOARDING_STATUS_SUCCEEDED,
                "case {case:?} read {read}: expected the job to have finished, got {body}"
            );
        }
    }
}

#[tokio::test]
async fn an_instance_with_no_onboarding_job_is_not_found() {
    let (router, _engine) = router_with_engine();

    // One onboarded instance does not onboard any other: each record is keyed by its
    // own instance id.
    let (status, body) = start(&router, "onboarded-instance", &service_key_config()).await;
    assert_eq!(
        status, 200,
        "case \"onboard one instance\": expected HTTP 200, got {status} {body}"
    );

    for case in ["never-onboarded", "onboarded-instance-with-a-suffix", "x"] {
        let (status, body) = get_status(&router, case).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected HTTP 404 for an instance with no onboarding job, \
             got {status} {body}"
        );
        assert!(
            error_code(&body).ends_with("ResourceNotFoundException"),
            "case {case:?}: expected ResourceNotFoundException, got {}",
            error_code(&body)
        );
    }
}

/// `GetConnectInstanceConfig` for `instance_id` — the read only a finished onboarding
/// job publishes.
async fn get_config(router: &MultiServiceRouter, instance_id: &str) -> (u16, Value) {
    call(
        router,
        REGION,
        "GET",
        &format!("/v2/connect-instance/{instance_id}/config"),
        &Value::Null,
    )
    .await
}

/// The record a `StartInstanceOnboardingJob` call leaves is that ONE call's: a repeat
/// asking for the config the instance is already on changes nothing, while a call asking
/// for a different config starts the job that puts the instance on it, so the config the
/// record publishes and the job it reports are always the same call's.
///
/// The rows differ along what the rule generalises over: whether the second call asks for
/// the config the record already holds or a different one, and — for a different one —
/// which member of `EncryptionConfig` differs (`encryptionType`, `keyArn`, the key's
/// value), since the record publishes the config verbatim. Every row stays on the
/// service's OWN key (`enabled: false`), which needs no key of the caller's and so
/// resolves for every row alike: which outcome a job on a CUSTOMER key settles on is
/// decided by KMS's own store, and that half of the rule is `onboarding_job_failure`'s.
#[tokio::test]
async fn a_repeat_start_changes_nothing_and_a_different_config_starts_the_job_again() {
    let key_arn = "arn:aws:kms:us-east-1:000000000000:key/11111111-2222-3333-4444-555555555555";
    let other_key = "arn:aws:kms:us-east-1:000000000000:key/22222222-3333-4444-5555-666666666666";
    // (case, the config the instance is onboarded on, the config the second call asks
    // for, whether that second call asks for something else than the record holds)
    let cases: Vec<(&str, Value, Value, bool)> = vec![
        (
            "the same config twice",
            service_key_config(),
            service_key_config(),
            false,
        ),
        (
            "the same config twice, every member named",
            json!({"enabled": false, "encryptionType": "KMS", "keyArn": key_arn}),
            json!({"enabled": false, "encryptionType": "KMS", "keyArn": key_arn}),
            false,
        ),
        (
            "the encryption type now named",
            service_key_config(),
            json!({"enabled": false, "encryptionType": "KMS"}),
            true,
        ),
        (
            "a key now named",
            service_key_config(),
            json!({"enabled": false, "keyArn": key_arn}),
            true,
        ),
        (
            "another key",
            json!({"enabled": false, "keyArn": key_arn}),
            json!({"enabled": false, "keyArn": other_key}),
            true,
        ),
        (
            "the same key with the encryption type now named",
            json!({"enabled": false, "keyArn": key_arn}),
            json!({"enabled": false, "encryptionType": "KMS", "keyArn": key_arn}),
            true,
        ),
        (
            "the key no longer named",
            json!({"enabled": false, "encryptionType": "KMS", "keyArn": key_arn}),
            json!({"enabled": false, "encryptionType": "KMS"}),
            true,
        ),
    ];

    for (case, first, second, differs) in cases {
        let (router, engine) = router_with_engine();
        let instance_id = "repeated-start-instance";

        let (status, body) = start(&router, instance_id, &first).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the first start, got {status} {body}"
        );
        let settled = settled_status(&router, instance_id, case).await;
        assert_eq!(
            job_status(&settled),
            ONBOARDING_STATUS_SUCCEEDED,
            "case {case:?}: expected the first job to have finished, got {settled}"
        );

        let (status, repeated) = start(&router, instance_id, &second).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the second start, got {status} {repeated}"
        );
        // A call that asks for a different config starts the job that applies it, and
        // the span is never zero — so the caller sees the transient status, and the
        // instance publishes no configuration while that job is unfinished. A call that
        // asks for the config the record already holds started nothing, so the finished
        // job stays finished and its configuration stays published.
        let expected = if differs {
            ONBOARDING_STATUS_IN_PROGRESS
        } else {
            ONBOARDING_STATUS_SUCCEEDED
        };
        assert_eq!(
            job_status(&repeated),
            expected,
            "case {case:?}: expected the second call to report {expected}, got {repeated}"
        );
        let (status, body) = get_status(&router, instance_id).await;
        assert_eq!(
            (status, job_status(&body)),
            (200, expected),
            "case {case:?}: expected the status read to agree with the call, got {status} {body}"
        );
        let (status, body) = get_config(&router, instance_id).await;
        if differs {
            assert_eq!(
                (status, error_code(&body)),
                (404, "ResourceNotFoundException"),
                "case {case:?}: an instance whose job is running again publishes no \
                 configuration, got {status} {body}"
            );
        } else {
            assert_eq!(
                (status, body.pointer("/connectInstanceConfig/encryptionConfig")),
                (200, Some(&second)),
                "case {case:?}: a repeat publishes the configuration it already had, \
                 got {status} {body}"
            );
        }

        // Either way the record is the second call's: its config, and the outcome of the
        // job that was last put on that config.
        let settled = settled_status(&router, instance_id, case).await;
        assert_eq!(
            (
                job_status(&settled),
                settled.pointer("/connectInstanceOnboardingJobStatus/failureCode")
            ),
            (ONBOARDING_STATUS_SUCCEEDED, None),
            "case {case:?}: expected the job on the second config to have succeeded, \
             got {settled}"
        );
        let (status, body) = get_config(&router, instance_id).await;
        assert_eq!(
            (status, body.pointer("/connectInstanceConfig/encryptionConfig")),
            (200, Some(&second)),
            "case {case:?}: expected the published configuration to be the second call's, \
             got {status} {body}"
        );
        let state =
            engine.state::<ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State>();
        let store = state.lock();
        let stored = store
            .instance_onboarding(REGION, instance_id)
            .unwrap_or_else(|| panic!("case {case:?}: the record is still stored"));
        let held = json!({
            "enabled": stored.encryption_config.enabled,
            "encryptionType": stored.encryption_config.encryption_type,
            "keyArn": stored.encryption_config.key_arn,
        });
        let asked = json!({
            "enabled": second.get("enabled").and_then(Value::as_bool).unwrap_or(false),
            "encryptionType": second.get("encryptionType"),
            "keyArn": second.get("keyArn"),
        });
        assert_eq!(
            held, asked,
            "case {case:?}: expected the stored config to be the second call's {asked}, \
             got {held}"
        );
        assert!(
            stored.failure_code.is_none(),
            "case {case:?}: expected the record to carry the outcome resolved for its own \
             config, got {:?}",
            stored.failure_code
        );
    }
}

#[tokio::test]
async fn a_kms_key_is_required_exactly_when_encryption_is_enabled() {
    // `keyArn` values are KMS key ARNs; `encryptionType` values are from
    // `EncryptionType`'s catalog (`ENCRYPTION_TYPE_VALUES`, "KMS" alone), plus two
    // values outside it.
    let key_arn = "arn:aws:kms:us-east-1:000000000000:key/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let cases: Vec<(&str, Value, bool)> = vec![
        ("disabled, no type, no key", json!({"enabled": false}), true),
        (
            "disabled with the supported type and no key",
            json!({"enabled": false, "encryptionType": "KMS"}),
            true,
        ),
        (
            "enabled with the supported type and a key",
            json!({"enabled": true, "encryptionType": "KMS", "keyArn": key_arn}),
            true,
        ),
        (
            "enabled with a key and no type",
            json!({"enabled": true, "keyArn": key_arn}),
            true,
        ),
        (
            "enabled with no key",
            json!({"enabled": true, "encryptionType": "KMS"}),
            false,
        ),
        (
            "enabled with an empty key",
            json!({"enabled": true, "keyArn": ""}),
            false,
        ),
        (
            "disabled with a key (no documented rule forbids it)",
            json!({"enabled": false, "keyArn": key_arn}),
            true,
        ),
        (
            "a type outside the catalog",
            json!({"enabled": true, "encryptionType": "AES256", "keyArn": key_arn}),
            false,
        ),
        (
            "a lowercased catalog value",
            json!({"enabled": true, "encryptionType": "kms", "keyArn": key_arn}),
            false,
        ),
    ];

    for (case, config, accepted) in cases {
        let (router, engine) = router_with_engine();
        let instance_id = "encryption-config-instance";
        let (status, body) = start(&router, instance_id, &config).await;

        if accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} {body}"
            );
            assert_eq!(
                job_status(&body),
                ONBOARDING_STATUS_IN_PROGRESS,
                "case {case:?}: expected a job that has just started, got {body}"
            );
            let state = engine
                .state::<ComAmazonawsConnectcampaignsv2Amazonconnectcampaignservicev2State>();
            let stored = state
                .lock()
                .instance_onboarding(REGION, instance_id)
                .map(|record| {
                    (
                        record.encryption_config.enabled,
                        record.encryption_config.key_arn.clone(),
                        record.encryption_config.encryption_type.clone(),
                    )
                });
            let sent = (
                config.get("enabled").and_then(Value::as_bool).unwrap_or(false),
                config
                    .get("keyArn")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                config
                    .get("encryptionType")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            );
            assert_eq!(
                stored,
                Some(sent.clone()),
                "case {case:?}: expected the accepted config to be persisted exactly as sent \
                 ({sent:?}), got {stored:?}"
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} {body}"
            );
            assert!(
                error_code(&body).ends_with("ValidationException"),
                "case {case:?}: expected ValidationException, got {}",
                error_code(&body)
            );
            // A refusal persists nothing, so the instance still has no job at all.
            let (status, body) = get_status(&router, instance_id).await;
            assert_eq!(
                status, 404,
                "case {case:?}: a refused start stores nothing, so the status read is a 404, \
                 got {status} {body}"
            );
        }
    }
}
