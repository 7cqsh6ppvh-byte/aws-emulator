// SPDX-License-Identifier: CC0-1.0

//! WHICH KMS key a write may name: end to end over the wire through the real
//! `MultiServiceRouter`, with Amazon SQS, IAM and KMS mounted beside EventBridge Scheduler on
//! ONE engine — so every key a request names is minted, moved and resolved by KMS's own
//! handlers.
//!
//! RULE: `KmsKeyArn` names "the customer managed KMS key that EventBridge Scheduler will use
//! to encrypt and decrypt your data", which the service does by having a data key generated
//! under that key, so a write is taken only where KMS reports the key it resolves to as a
//! symmetric encryption key that is usable right now. Three facts refuse it, each with its own
//! sentence and persisting nothing: a key whose material is a key PAIR is an asymmetric key
//! and is refused 400 `ValidationException` with the service's asymmetric sentence
//! ([`state::asymmetric_kms_key_refusal`](service_com_amazonaws_scheduler_awschronosservice::state::asymmetric_kms_key_refusal));
//! a key in a `KeyState` that admits no cryptographic use is refused 400 `ValidationException`
//! naming the key and the state KMS reported it in
//! ([`state::unusable_kms_key_refusal`](service_com_amazonaws_scheduler_awschronosservice::state::unusable_kms_key_refusal))
//! — for as long as it stays in that state, so the identical write is taken once the key's
//! owner enables it again; and a key of any other kind no data key is generated under is
//! refused with the sentence this service words for a key it cannot reach
//! ([`state::kms_key_refusal`](service_com_amazonaws_scheduler_awschronosservice::state::kms_key_refusal)).
//!
//! The rows span the class rather than the one recorded case: they differ along the KIND of
//! key the identifier resolves to (one row per key family the KMS `KeySpec` enum carries,
//! under a usage that family admits), along the FORM of the identifier (a key ARN, an alias
//! ARN pointing at the same key), along the `KeyState` the key is in, and along the WRITE that
//! names it (create, update).

use serde_json::{json, Value};
use service_com_amazonaws_scheduler_awschronosservice::state::{
    asymmetric_kms_key_refusal, kms_key_refusal, unusable_kms_key_refusal,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::kms_key_resolution::{emulator_with_kms, kms};
use crate::schedule_invocation::{
    at_expression_body, given_execution_role_for, given_queue, schedule_read, scheduler,
    seconds_from_now, REGION,
};
use crate::wire_harness::{account_id, error_code, error_message};

/// The group a schedule lands in when a write names none.
const DEFAULT_GROUP: &str = "default";

/// The error code every write of this service declares for an input it does not admit
/// (`smithy_query(query="operation", operation="CreateSchedule")`: `ValidationException`,
/// `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// How far ahead the schedules below state their one occurrence: far enough that no occurrence
/// falls due while the suite writes and reads them, because what is asserted here is the
/// WRITE.
const OCCURRENCE_IN: u64 = 3_600;

/// One kind of key an identifier may resolve to: the `KeySpec` the key is minted with and a
/// `KeyUsage` that spec admits.
#[derive(Debug, Clone, Copy)]
struct Kind {
    /// The `KeySpec` KMS mints the key's material for.
    key_spec: &'static str,
    /// The operations the key may perform.
    key_usage: &'static str,
}

/// What a write naming a key of one kind is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The write is taken and the schedule reports that key back.
    Served,
    /// The write is refused with the service's ASYMMETRIC sentence around the key the request
    /// named.
    RefusedAsAsymmetric,
    /// The write is refused with the sentence this service words for a key it cannot reach.
    RefusedAsUnusable,
}

/// One row: the kind of key the write names, and what the write is answered with.
struct Row {
    case: &'static str,
    kind: Kind,
    expected: Expected,
}

/// One row per key family the KMS `KeySpec` enum carries, under a usage that family admits —
/// the symmetric encryption key, a MAC key, an RSA pair, a NIST elliptic-curve pair, an SM2
/// pair and an ML-KEM pair.
///
/// Source for the spec and usage names: `smithy_query(query="shape",shape="KeySpec")` and
/// `smithy_query(query="shape",shape="KeyUsageType")` of the key service's model.
const ROWS: &[Row] = &[
    Row {
        case: "a symmetric encryption key",
        kind: Kind {
            key_spec: "SYMMETRIC_DEFAULT",
            key_usage: "ENCRYPT_DECRYPT",
        },
        expected: Expected::Served,
    },
    // An asymmetric pair under the very usage a schedule's encryption needs: the usage alone
    // is not enough, because no data key is generated under a key pair.
    Row {
        case: "an RSA encryption key pair",
        kind: Kind {
            key_spec: "RSA_2048",
            key_usage: "ENCRYPT_DECRYPT",
        },
        expected: Expected::RefusedAsAsymmetric,
    },
    Row {
        case: "an RSA signing key pair",
        kind: Kind {
            key_spec: "RSA_2048",
            key_usage: "SIGN_VERIFY",
        },
        expected: Expected::RefusedAsAsymmetric,
    },
    Row {
        case: "an elliptic-curve signing key pair",
        kind: Kind {
            key_spec: "ECC_NIST_P384",
            key_usage: "SIGN_VERIFY",
        },
        expected: Expected::RefusedAsAsymmetric,
    },
    Row {
        case: "a key-agreement key pair",
        kind: Kind {
            key_spec: "ECC_NIST_P256",
            key_usage: "KEY_AGREEMENT",
        },
        expected: Expected::RefusedAsAsymmetric,
    },
    Row {
        case: "an SM2 encryption key pair",
        kind: Kind {
            key_spec: "SM2",
            key_usage: "ENCRYPT_DECRYPT",
        },
        expected: Expected::RefusedAsAsymmetric,
    },
    Row {
        case: "a key-encapsulation key pair",
        kind: Kind {
            key_spec: "ML_KEM_512",
            key_usage: "ENCAPSULATE_DECAPSULATE",
        },
        expected: Expected::RefusedAsAsymmetric,
    },
    // A MAC key is a SYMMETRIC key, so it is not refused as an asymmetric one — but it
    // authenticates rather than encrypts, so it is still a key no data key is generated under.
    Row {
        case: "a MAC key",
        kind: Kind {
            key_spec: "HMAC_256",
            key_usage: "GENERATE_VERIFY_MAC",
        },
        expected: Expected::RefusedAsUnusable,
    },
];

/// Mint a key of `kind` through the mounted KMS service's `region` endpoint, and answer its
/// ARN as KMS reports it.
async fn given_key_of_kind(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    kind: Kind,
) -> String {
    let (status, created) = kms(
        router,
        region,
        "CreateKey",
        &json!({ "KeySpec": kind.key_spec, "KeyUsage": kind.key_usage }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateKey of a {}/{} key answered {status} {created}",
        kind.key_spec, kind.key_usage
    );
    created["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no KeyMetadata.Arn in {created}"))
        .to_string()
}

/// Point a new alias at `target` and answer the ALIAS ARN — the other form the modelled
/// `KmsKeyArn` pattern admits, so a row can state a key through the alias naming it.
async fn given_alias(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    name: &str,
    target: &str,
) -> String {
    let (status, created) = kms(
        router,
        region,
        "CreateAlias",
        &json!({ "AliasName": format!("alias/{name}"), "TargetKeyId": target }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateAlias answered {status} {created}"
    );
    format!("arn:aws:kms:{region}:{}:alias/{name}", account_id())
}

/// One KMS write of this suite — the calls that move a key into a `KeyState` and the one that
/// re-points an alias — asserted to have been taken, so what a schedule's write is judged
/// against is what KMS really holds.
async fn kms_key_call(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) {
    let (status, answered) = kms(router, REGION, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} answered {status} {answered}"
    );
}

/// The `KeyState` KMS reports the key `key_id` in, read through `DescribeKey` so the suite
/// asserts against the state the service itself resolves.
async fn key_state(router: &MultiServiceRouter, case: &str, key_id: &str) -> String {
    let (status, described) = kms(router, REGION, "DescribeKey", &json!({ "KeyId": key_id })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeKey answered {status} {described}"
    );
    described["KeyMetadata"]["KeyState"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no KeyMetadata.KeyState in {described}"))
        .to_string()
}

/// The schedule body a write states: one occurrence far enough ahead that nothing is invoked
/// while the suite runs, the target the suite's role may reach, and the key the row is about.
fn schedule_body(target_arn: &str, role_arn: &str, kms_key_arn: &str) -> Value {
    json!({
        "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(OCCURRENCE_IN))),
        "ScheduleExpressionTimezone": "UTC",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "ENABLED",
        "Target": {
            "Arn": target_arn,
            "RoleArn": role_arn,
            "Input": "{}",
        },
        "KmsKeyArn": kms_key_arn,
    })
}

/// The sentence the asymmetric refusal states, pinned as AWS words it rather than re-asserted
/// from the handler's own helper: fixed text with the key the request named as its one
/// variable part. The rows differ along the FORM of that key, so nothing about the sentence
/// depends on it.
#[test]
fn the_asymmetric_refusal_states_aws_wording_around_the_key_the_request_named() {
    let rows = [
        format!(
            "arn:aws:kms:{REGION}:{}:key/55555555-5555-4555-8555-555555555555",
            account_id()
        ),
        format!(
            "arn:aws:kms:us-west-2:{}:key/mrk-6666666666666666666666666666666",
            account_id()
        ),
        format!("arn:aws:kms:{REGION}:{}:alias/a-named-alias", account_id()),
    ];
    for key_arn in rows {
        let expected = format!(
            "The KMS key {key_arn} you provided is an asymmetric key. EventBridge Scheduler \
             requires symmetric keys to encrypt and decrypt data."
        );
        let sentence = asymmetric_kms_key_refusal(&key_arn);
        assert_eq!(
            sentence, expected,
            "case {key_arn:?}: expected {expected:?}, got {sentence:?}"
        );
    }
}

/// The sentence a key-state refusal states, pinned as AWS words it: fixed text around the key
/// the request named and the state KMS reported it in, that state stated as its own words. The
/// rows are the `KeyState` values a key a client holds can be reported in, so no one state has
/// a sentence of its own (source: `smithy_query(query="shape",shape="KeyState")` of the key
/// service's model).
#[test]
fn the_key_state_refusal_states_aws_wording_around_the_state_kms_reported() {
    let key_arn = format!(
        "arn:aws:kms:{REGION}:{}:key/77777777-7777-4777-8777-777777777777",
        account_id()
    );
    // (the `KeyState` KMS reported, that state as the sentence states it)
    let rows: [(&str, &str); 7] = [
        ("Disabled", "disabled"),
        ("Creating", "creating"),
        ("PendingDeletion", "pending deletion"),
        ("PendingImport", "pending import"),
        ("PendingReplicaDeletion", "pending replica deletion"),
        ("Unavailable", "unavailable"),
        ("Updating", "updating"),
    ];
    for (state, prose) in rows {
        let expected = format!(
            "The KMS key {key_arn} you provided is {prose}. EventBridge Scheduler requires \
             enabled keys to encrypt and decrypt data."
        );
        let sentence = unusable_kms_key_refusal(&key_arn, state);
        assert_eq!(
            sentence, expected,
            "case {state:?}: expected {expected:?}, got {sentence:?}"
        );
    }
}

/// Every row: a create naming a key of one kind is taken only for the symmetric encryption
/// key, and a refused create stores no schedule at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_takes_only_a_key_a_data_key_can_be_generated_under() {
    let emulator = emulator_with_kms(true);
    let (_, target_arn) = given_queue(&emulator, "the suite", "kms-kind-target").await;
    let role =
        given_execution_role_for(&emulator, "the suite", "kms-kind-role", &[&target_arn]).await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let key_arn = given_key_of_kind(&emulator, case, REGION, row.kind).await;
        let name = format!("kms-kind-create-{index}");
        let (status, answered) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &role, &key_arn)),
        )
        .await;
        let (read_status, read) = schedule_read(&emulator, DEFAULT_GROUP, &name).await;

        match row.expected {
            Expected::Served => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the create to be served, got {status} {answered}"
                );
                assert_eq!(
                    (read_status, read["KmsKeyArn"].as_str()),
                    (200, Some(key_arn.as_str())),
                    "case {case:?}: expected the stored key {key_arn:?}, got {read_status} {read}"
                );
            }
            Expected::RefusedAsAsymmetric | Expected::RefusedAsUnusable => {
                let expected = if row.expected == Expected::RefusedAsAsymmetric {
                    asymmetric_kms_key_refusal(&key_arn)
                } else {
                    kms_key_refusal(&key_arn)
                };
                assert_eq!(
                    (status, error_code(&answered).as_str()),
                    (400, VALIDATION_EXCEPTION),
                    "case {case:?}: expected the modelled refusal, got {status} {answered}"
                );
                assert_eq!(
                    error_message(&answered),
                    expected,
                    "case {case:?}: expected {expected:?}, got {answered}"
                );
                assert_eq!(
                    read_status, 404,
                    "case {case:?}: a refused create must store no schedule, got {read_status} \
                     {read}"
                );
            }
        }
    }
}

/// An ALIAS is judged by the key it points at: an alias ARN naming an asymmetric key is
/// refused with the alias the request stated, while an alias naming a symmetric encryption key
/// takes the identical write and the schedule reports the alias it was written with.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_alias_is_judged_by_the_key_it_points_at() {
    let emulator = emulator_with_kms(true);
    let (_, target_arn) = given_queue(&emulator, "the suite", "kms-alias-target").await;
    let role =
        given_execution_role_for(&emulator, "the suite", "kms-alias-role", &[&target_arn]).await;
    // (case, the kind of key the alias points at, whether a write naming the alias is served)
    let rows: [(&str, Kind, bool); 2] = [
        (
            "an alias naming an asymmetric key",
            Kind {
                key_spec: "RSA_2048",
                key_usage: "ENCRYPT_DECRYPT",
            },
            false,
        ),
        (
            "an alias naming a symmetric encryption key",
            Kind {
                key_spec: "SYMMETRIC_DEFAULT",
                key_usage: "ENCRYPT_DECRYPT",
            },
            true,
        ),
    ];

    for (index, (case, kind, served)) in rows.into_iter().enumerate() {
        let key_arn = given_key_of_kind(&emulator, case, REGION, kind).await;
        let alias = given_alias(
            &emulator,
            case,
            REGION,
            &format!("kms-kind-alias-{index}"),
            &key_arn,
        )
        .await;

        let name = format!("kms-kind-alias-schedule-{index}");
        let (status, answered) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &role, &alias)),
        )
        .await;
        let (read_status, read) = schedule_read(&emulator, DEFAULT_GROUP, &name).await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the create to be served, got {status} {answered}"
            );
            // The schedule reports the identifier the write STATED, which is the alias.
            assert_eq!(
                (read_status, read["KmsKeyArn"].as_str()),
                (200, Some(alias.as_str())),
                "case {case:?}: expected the stored key {alias:?}, got {read_status} {read}"
            );
        } else {
            // The refusal names what the request provided — the alias, not the key behind it.
            let expected = asymmetric_kms_key_refusal(&alias);
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, VALIDATION_EXCEPTION),
                "case {case:?}: expected the modelled refusal, got {status} {answered}"
            );
            assert_eq!(
                error_message(&answered),
                expected,
                "case {case:?}: expected {expected:?}, got {answered}"
            );
            assert_eq!(
                read_status, 404,
                "case {case:?}: a refused create must store no schedule, got {read_status} {read}"
            );
        }
    }
}

/// What a write is answered with for each `KeyState` a key can be moved into through KMS's own
/// API: a key in a state that admits no cryptographic use refuses the write and stores
/// nothing, and the enabled key is the control that what refuses it is the state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_is_refused_while_the_key_admits_no_cryptographic_use() {
    let emulator = emulator_with_kms(true);
    let (_, target_arn) = given_queue(&emulator, "the suite", "kms-state-target").await;
    let role =
        given_execution_role_for(&emulator, "the suite", "kms-state-role", &[&target_arn]).await;
    let symmetric = Kind {
        key_spec: "SYMMETRIC_DEFAULT",
        key_usage: "ENCRYPT_DECRYPT",
    };
    // (case, the KMS call that moves the key into the state, the state KMS then reports,
    // whether a write naming the key is served)
    let rows: [(&str, Option<&str>, &str, bool); 3] = [
        ("a key its owner left enabled", None, "Enabled", true),
        (
            "a key its owner disabled",
            Some("DisableKey"),
            "Disabled",
            false,
        ),
        (
            "a key whose deletion is scheduled",
            Some("ScheduleKeyDeletion"),
            "PendingDeletion",
            false,
        ),
    ];

    for (index, (case, moved_by, state, served)) in rows.into_iter().enumerate() {
        let key_arn = given_key_of_kind(&emulator, case, REGION, symmetric).await;
        if let Some(operation) = moved_by {
            kms_key_call(&emulator, case, operation, &json!({ "KeyId": key_arn })).await;
        }
        let reported = key_state(&emulator, case, &key_arn).await;
        assert_eq!(
            reported, state,
            "case {case:?}: expected KMS to report the key {state:?}, got {reported:?}"
        );

        let name = format!("kms-state-create-{index}");
        let (status, answered) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &role, &key_arn)),
        )
        .await;
        let (read_status, read) = schedule_read(&emulator, DEFAULT_GROUP, &name).await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the create to be served, got {status} {answered}"
            );
            assert_eq!(
                (read_status, read["KmsKeyArn"].as_str()),
                (200, Some(key_arn.as_str())),
                "case {case:?}: expected the stored key {key_arn:?}, got {read_status} {read}"
            );
        } else {
            let expected = unusable_kms_key_refusal(&key_arn, state);
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (400, VALIDATION_EXCEPTION),
                "case {case:?}: expected the modelled refusal, got {status} {answered}"
            );
            assert_eq!(
                error_message(&answered),
                expected,
                "case {case:?}: expected {expected:?}, got {answered}"
            );
            assert_eq!(
                read_status, 404,
                "case {case:?}: a refused create must store no schedule, got {read_status} {read}"
            );
        }
    }
}

/// The state refuses the write only for as long as the key is in it: the IDENTICAL request
/// that was refused while the key was disabled is taken once its owner enables it, and the
/// schedule then reports that key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_identical_write_is_taken_once_the_key_is_enabled_again() {
    let case = "a key disabled and then enabled";
    let emulator = emulator_with_kms(true);
    let (_, target_arn) = given_queue(&emulator, "the suite", "kms-enable-target").await;
    let role =
        given_execution_role_for(&emulator, "the suite", "kms-enable-role", &[&target_arn]).await;
    let key_arn = given_key_of_kind(
        &emulator,
        case,
        REGION,
        Kind {
            key_spec: "SYMMETRIC_DEFAULT",
            key_usage: "ENCRYPT_DECRYPT",
        },
    )
    .await;
    kms_key_call(&emulator, case, "DisableKey", &json!({ "KeyId": key_arn })).await;

    let name = "kms-key-until-enabled";
    let body = schedule_body(&target_arn, &role, &key_arn);
    let (status, answered) = scheduler(
        &emulator,
        "POST",
        &format!("/schedules/{name}"),
        Some(body.clone()),
    )
    .await;
    let expected = unusable_kms_key_refusal(&key_arn, "Disabled");
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, VALIDATION_EXCEPTION),
        "case {case:?}: expected the modelled refusal while the key is disabled, got {status} \
         {answered}"
    );
    assert_eq!(
        error_message(&answered),
        expected,
        "case {case:?}: expected {expected:?}, got {answered}"
    );
    let (read_status, read) = schedule_read(&emulator, DEFAULT_GROUP, name).await;
    assert_eq!(
        read_status, 404,
        "case {case:?}: a refused create must store no schedule, got {read_status} {read}"
    );

    kms_key_call(&emulator, case, "EnableKey", &json!({ "KeyId": key_arn })).await;
    let (status, answered) =
        scheduler(&emulator, "POST", &format!("/schedules/{name}"), Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the identical create to be served once the key is enabled, got \
         {status} {answered}"
    );
    let (read_status, read) = schedule_read(&emulator, DEFAULT_GROUP, name).await;
    assert_eq!(
        (read_status, read["KmsKeyArn"].as_str()),
        (200, Some(key_arn.as_str())),
        "case {case:?}: expected the stored key {key_arn:?}, got {read_status} {read}"
    );
}

/// An UPDATE states the schedule's whole configuration, so it is held to the same rule as the
/// create — and a refused update leaves the stored key as the last accepted write left it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_is_held_to_the_same_rule_as_the_create() {
    let emulator = emulator_with_kms(true);
    let (_, target_arn) = given_queue(&emulator, "the suite", "kms-update-kind-target").await;
    let role = given_execution_role_for(
        &emulator,
        "the suite",
        "kms-update-kind-role",
        &[&target_arn],
    )
    .await;
    let original = given_key_of_kind(
        &emulator,
        "the suite",
        REGION,
        Kind {
            key_spec: "SYMMETRIC_DEFAULT",
            key_usage: "ENCRYPT_DECRYPT",
        },
    )
    .await;
    let asymmetric = given_key_of_kind(
        &emulator,
        "an asymmetric key",
        REGION,
        Kind {
            key_spec: "RSA_2048",
            key_usage: "ENCRYPT_DECRYPT",
        },
    )
    .await;
    let disabled = given_key_of_kind(
        &emulator,
        "a disabled key",
        REGION,
        Kind {
            key_spec: "SYMMETRIC_DEFAULT",
            key_usage: "ENCRYPT_DECRYPT",
        },
    )
    .await;
    kms_key_call(
        &emulator,
        "a disabled key",
        "DisableKey",
        &json!({ "KeyId": disabled }),
    )
    .await;

    // (case, the key the update states, the sentence it is refused with)
    let rows = [
        (
            "an asymmetric key",
            asymmetric.clone(),
            asymmetric_kms_key_refusal(&asymmetric),
        ),
        (
            "a disabled key",
            disabled.clone(),
            unusable_kms_key_refusal(&disabled, "Disabled"),
        ),
    ];

    for (index, (case, stated, expected)) in rows.into_iter().enumerate() {
        let name = format!("kms-kind-update-{index}");
        let (status, created) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &role, &original)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateSchedule answered {status} {created}"
        );

        let (status, answered) = scheduler(
            &emulator,
            "PUT",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &role, &stated)),
        )
        .await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {case:?}: expected the modelled refusal, got {status} {answered}"
        );
        assert_eq!(
            error_message(&answered),
            expected,
            "case {case:?}: expected {expected:?}, got {answered}"
        );
        // A refused update touched nothing: the schedule keeps the key the create took.
        let (read_status, read) = schedule_read(&emulator, DEFAULT_GROUP, &name).await;
        assert_eq!(
            (read_status, read["KmsKeyArn"].as_str()),
            (200, Some(original.as_str())),
            "case {case:?}: expected the stored key {original:?}, got {read_status} {read}"
        );
    }
}
